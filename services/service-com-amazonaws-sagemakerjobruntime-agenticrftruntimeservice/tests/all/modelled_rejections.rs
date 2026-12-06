// SPDX-License-Identifier: CC0-1.0

//! How this service claims a request, and the modelled rejections each of its four
//! operations answers once the request reaches it.
//!
//! Four rules, each asserted over a TABLE whose rows differ along what the rule
//! generalises over:
//!
//! 1. CLAIMING — this service claims a request only when the resolved routing key names
//!    it (the shared `sagemaker` signing name, or its own `job-runtime.sagemaker`
//!    endpoint) AND the request addresses one of the four URI paths its model binds. The
//!    signing name is shared with every other SageMaker-family service, so a claim on
//!    the signing name alone makes every sibling claim every request and the router
//!    answers `500 AmbiguousService` for all of it.
//! 2. JOB RESOLUTION — the `JobArn` a call carries is resolved against the jobs the
//!    SageMaker control plane created, since this data plane binds no operation that
//!    creates one. That rule has its own suites in `job_resolution.rs` and
//!    `job_arn_is_the_callers_job.rs`; what this one pins is the refusal a value OUTSIDE
//!    the member's modelled constraints gets.
//! 3. TRAJECTORY RESOLUTION — `CompleteRollout` and `UpdateReward` answer
//!    `404 ResourceNotFoundException` for a `(JobArn, TrajectoryId)` pair the store
//!    holds no trajectory for, with a message naming the trajectory and the account.
//! 4. INPUT VALIDATION BEFORE RESOURCE RESOLUTION — a value outside what the model
//!    declares (a `TrajectoryId` outside `@length` 1..256, a `Status` outside the
//!    `CompletionStatus` enum) or an empty `Rewards` list is refused
//!    `400 ValidationException`, naming the member and the requirement, whether or not
//!    the trajectory it names exists.
//!
//! Every answer goes over the wire through a [`MultiServiceRouter`], so what is pinned
//! is the emulator's HTTP behaviour: the status, the restJson1 `x-amzn-errortype` and
//! `application/json` envelope, and the `Message` member.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::state;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState as ServiceState;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::EmulatedService;
use smithy_server_runtime::{MultiServiceRouter, Service};

// The shared harness: the wire-answer reduction and the job-directory setup every suite
// of this crate drives (`tests/all/harness.rs`).
use crate::harness::{
    authorization, create_job_at_arn as create_job, mounted_service, send, Reply,
    COMPLETE_ROLLOUT_PATH, JOB_ARN_HEADER, SAMPLE_PATH, SAMPLE_STREAM_PATH, TRAJECTORY_ID_HEADER,
    UPDATE_REWARD_PATH,
};

/// A job ARN in the `aws` partition satisfying the modelled
/// `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
/// pattern, so a row can vary the region, the account and the job name.
fn job_arn(region: &str, account: &str, job: &str, run: &str) -> String {
    crate::harness::job_arn("aws", region, account, job, run)
}

/// A `JobArn` satisfying every modelled constraint, in the emulator's own region and
/// account.
fn emulator_job(run: &str) -> String {
    job_arn("us-east-1", "000000000000", "AgentRFT", run)
}

async fn sample(
    router: &MultiServiceRouter,
    path: &str,
    job: &str,
    trajectory_id: &str,
    payload: &[u8],
) -> Reply {
    send(
        router,
        path,
        &[
            (JOB_ARN_HEADER, job),
            (TRAJECTORY_ID_HEADER, trajectory_id),
            ("content-type", "application/json"),
        ],
        payload.to_vec(),
    )
    .await
}

async fn complete_rollout(
    router: &MultiServiceRouter,
    job: &str,
    trajectory_id: &str,
    status: Option<&str>,
) -> Reply {
    let mut body = json!({ "TrajectoryId": trajectory_id, "ClientToken": "tok" });
    if let Some(status) = status {
        body["Status"] = Value::String(status.to_string());
    }
    send(
        router,
        COMPLETE_ROLLOUT_PATH,
        &[(JOB_ARN_HEADER, job), ("content-type", "application/json")],
        serde_json::to_vec(&body).expect("a serializable body"),
    )
    .await
}

async fn update_reward(
    router: &MultiServiceRouter,
    job: &str,
    trajectory_id: &str,
    rewards: &[f64],
) -> Reply {
    let body = json!({
        "TrajectoryId": trajectory_id,
        "Rewards": rewards,
        "ClientToken": "tok",
    });
    send(
        router,
        UPDATE_REWARD_PATH,
        &[(JOB_ARN_HEADER, job), ("content-type", "application/json")],
        serde_json::to_vec(&body).expect("a serializable body"),
    )
    .await
}

/// An OpenAI-compatible chat-completions request body.
fn chat_payload(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "messages": [{ "role": "user", "content": text }],
    }))
    .expect("a serializable payload")
}

// ---------------------------------------------------------------------------
// 1. Claiming
// ---------------------------------------------------------------------------

/// RULE: this service claims a request only when the resolved routing key names it (the
/// shared `sagemaker` signing name, or its own endpoint) AND the request addresses one
/// of the URI paths its model binds.
#[tokio::test]
async fn the_service_claims_its_own_path_space_under_the_shared_signing_name() {
    let service = EmulatedService::new(Arc::new(engine::InMemoryEngine::new()));

    // Rows differ along the routing-key SOURCE (a SigV4 credential scope, or an
    // endpoint host for an unsigned request) and along the path: the four paths this
    // model binds, a path another service sharing the signing name owns, the root path
    // the awsJson1_1 control plane answers on, and a path no SageMaker service binds.
    let rows: [(&str, Option<&str>, &str, &str, bool); 11] = [
        ("sigv4 sagemaker, /sample", Some("sagemaker"), "job-runtime.sagemaker.us-east-1.amazonaws.com", SAMPLE_PATH, true),
        ("sigv4 sagemaker, /sample-with-response-stream", Some("sagemaker"), "job-runtime.sagemaker.us-east-1.amazonaws.com", SAMPLE_STREAM_PATH, true),
        ("sigv4 sagemaker, /complete-rollout", Some("sagemaker"), "job-runtime.sagemaker.us-east-1.amazonaws.com", COMPLETE_ROLLOUT_PATH, true),
        ("sigv4 sagemaker, /update-reward", Some("sagemaker"), "job-runtime.sagemaker.us-east-1.amazonaws.com", UPDATE_REWARD_PATH, true),
        ("unsigned, addressed at this endpoint host", None, "job-runtime.sagemaker.us-east-1.amazonaws.com", SAMPLE_PATH, true),
        ("sigv4 sagemaker, the runtime sibling's path", Some("sagemaker"), "runtime.sagemaker.us-east-1.amazonaws.com", "/endpoints/my-endpoint/invocations", false),
        ("sigv4 sagemaker, the A2I sibling's path", Some("sagemaker"), "a2i-runtime.sagemaker.us-east-1.amazonaws.com", "/human-loops", false),
        ("sigv4 sagemaker, the FeatureStore sibling's path", Some("sagemaker"), "featurestore-runtime.sagemaker.us-east-1.amazonaws.com", "/FeatureGroup/fg-1", false),
        ("sigv4 sagemaker, the control plane's root path", Some("sagemaker"), "api.sagemaker.us-east-1.amazonaws.com", "/", false),
        ("sigv4 sagemaker, a path no SageMaker service binds", Some("sagemaker"), "api.sagemaker.us-east-1.amazonaws.com", "/not-a-modelled-path", false),
        ("sigv4 another signing name, this service's path", Some("bedrock"), "bedrock.us-east-1.amazonaws.com", SAMPLE_PATH, false),
    ];

    for (case, signing_name, host, path, expected) in rows {
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}{path}"))
            .header("host", host);
        if let Some(signing_name) = signing_name {
            request = request.header("authorization", authorization(signing_name));
        }
        let (parts, _body) = request
            .body(bytes::Bytes::new())
            .expect("a well-formed test request")
            .into_parts();
        let actual = service.can_handle(&parts);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected can_handle={expected} for {path}, got {actual}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. Trajectory resolution
// ---------------------------------------------------------------------------

/// RULE: `UpdateReward` answers `404 ResourceNotFoundException` for a
/// `(JobArn, TrajectoryId)` pair the store holds no trajectory for, with a `Message`
/// naming the trajectory and the account the call is served for — and so does a
/// `CompleteRollout` claiming that rollout completed successfully, which is a claim about
/// a rollout that ran; the `failed` mark, which ESTABLISHES a trajectory rather than
/// reading one, seals a trajectory of its own under that pair instead.
#[tokio::test]
async fn an_unknown_trajectory_is_reported_as_not_found() {
    // Rows differ along WHY the pair is unknown: nothing was ever sampled, the id
    // differs in case, the id differs in length, the job differs — and along the job
    // ARN, whose rows span two runs of the same job and a job of another account.
    let job = emulator_job("agentic-rft-rollout-1");
    let second_job = emulator_job("agentic-rft-rollout-2");
    let rows: [(&str, String, String); 5] = [
        (
            "never sampled",
            job.clone(),
            "never-sampled".to_string(),
        ),
        (
            "trajectory id differing by case",
            job.clone(),
            "TRAJ-1".to_string(),
        ),
        (
            "trajectory id at the modelled 256 maximum",
            job.clone(),
            "t".repeat(256),
        ),
        (
            "another job of the same runtime",
            second_job,
            "traj-1".to_string(),
        ),
        (
            "a job of another account",
            job_arn(
                "us-east-1",
                "210987654321",
                "AgentRFT",
                "wire-sjr-traj-778a2a85",
            ),
            "traj-1".to_string(),
        ),
    ];

    for (case, arn, trajectory_id) in rows {
        let (engine, router) = mounted_service();
        create_job(&engine, &job);
        // One trajectory exists, under the first job and the id `traj-1`, so a
        // row that is not found is not found because of its own pair.
        let seeded = sample(&router, SAMPLE_PATH, &job, "traj-1", &chat_payload("go")).await;
        assert_eq!(
            seeded.status,
            200,
            "case {case:?}: expected the seeding Sample to answer 200, got {} / {}",
            seeded.status,
            seeded.text()
        );

        // Both the reward submission and the seal that claims success name a trajectory
        // the store holds nothing for; only the `failed` mark establishes one.
        let rewarded = update_reward(&router, &arn, &trajectory_id, &[1.0]).await;
        let claimed = complete_rollout(&router, &arn, &trajectory_id, Some("ready")).await;
        let not_found = vec![("UpdateReward", rewarded), ("CompleteRollout", claimed)];

        for (operation, reply) in not_found {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?}/{operation}: expected 404 ResourceNotFoundException, got {} {:?} \
                 / {}",
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/json"),
                "case {case:?}/{operation}: expected a restJson1 error document, got {:?}",
                reply.content_type
            );
            assert_eq!(
                reply.message(),
                format!("Trajectory {trajectory_id} not found for account 000000000000"),
                "case {case:?}/{operation}: expected the trajectory-not-found message, got {:?}",
                reply.message()
            );
        }

        // The `failed` mark of that same pair IS served, and it is what establishes a
        // trajectory under it.
        let marked = complete_rollout(&router, &arn, &trajectory_id, Some("failed")).await;
        assert_eq!(
            marked.status,
            200,
            "case {case:?}/CompleteRollout failed: expected the mark to establish the \
             trajectory, got {} {:?} / {}",
            marked.status,
            marked.error_type,
            marked.text()
        );

        // The seeded trajectory is the one the seeding `Sample` captured, plus the one the
        // served mark established under its own pair.
        let store = engine.state::<ServiceState>();
        let held = store.lock().trajectories.len();
        assert_eq!(
            held, 2,
            "case {case:?}: expected 2 trajectories, got {held}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3b. The retained-payload bound
// ---------------------------------------------------------------------------

/// RULE: a captured turn retains the caller's payload for the life of the process, so
/// the payload's SIZE is bounded: a `Body` over `state::MAX_TURN_BODY_BYTES` is refused
/// with nothing written, and what IS captured is counted against the store's
/// retained-byte total.
#[tokio::test]
async fn a_payload_too_large_to_retain_is_refused_and_captured_bytes_are_counted() {
    let job = emulator_job("payload-bound-run");

    // Rows differ along the size relative to the bound: just over it, far over it, and
    // AT it (which must be accepted, so the refusals above are about the bound and not
    // about size in general).
    let rows: [(&str, usize, bool); 3] = [
        ("one byte over the per-turn bound", state::MAX_TURN_BODY_BYTES + 1, false),
        ("far over the per-turn bound", state::MAX_TURN_BODY_BYTES * 4, false),
        ("exactly at the per-turn bound", state::MAX_TURN_BODY_BYTES, true),
    ];

    for (case, size, accepted) in rows {
        for path in [SAMPLE_PATH, SAMPLE_STREAM_PATH] {
            let (engine, router) = mounted_service();
            create_job(&engine, &job);
            let payload = vec![b'x'; size];
            let reply = sample(&router, path, &job, "traj-1", &payload).await;
            let store = engine.state::<ServiceState>();
            let guard = store.lock();
            if accepted {
                assert_eq!(
                    reply.status,
                    200,
                    "case {case:?} on {path}: expected a payload at the bound to be captured, \
                     got {} / {}",
                    reply.status,
                    reply.text()
                );
                let retained = guard.retained_body_bytes();
                assert!(
                    retained >= size,
                    "case {case:?} on {path}: expected the captured payload to be counted \
                     (>= {size} bytes), got {retained}"
                );
            } else {
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (400, "ValidationException"),
                    "case {case:?} on {path}: expected 400 ValidationException, got {} {:?}",
                    reply.status,
                    reply.error_type
                );
                assert!(
                    reply.message().contains(&size.to_string())
                        && reply
                            .message()
                            .contains(&state::MAX_TURN_BODY_BYTES.to_string()),
                    "case {case:?} on {path}: expected the message to state the size and the \
                     bound, got {:?}",
                    reply.message()
                );
                assert_eq!(
                    guard.trajectories.len(),
                    0,
                    "case {case:?} on {path}: expected a refused call to write nothing"
                );
                assert_eq!(
                    guard.retained_body_bytes(),
                    0,
                    "case {case:?} on {path}: expected a refused call to retain nothing, got {}",
                    guard.retained_body_bytes()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. A value that is not an ARN
// ---------------------------------------------------------------------------

/// RULE: a `JobArn` that fails the modelled ARN `@pattern` is refused
/// `400 ValidationException` and reported as a malformed ARN naming the value the
/// request sent — on every operation, each of which binds that member.
#[tokio::test]
async fn a_job_arn_that_is_not_an_arn_is_reported_as_malformed() {
    // Rows differ along WHERE the value misses the modelled pattern
    // `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
    // (smithy_query(query="operation",operation="Sample")): not an ARN at all, another
    // service's namespace, an account that is not twelve digits, a missing job-run
    // segment, and a resource that is not a job.
    let malformed = [
        ("not an ARN at all", "not-a-valid-job-arn"),
        (
            "another service's namespace",
            "arn:aws:bedrock:us-east-1:000000000000:job/AgentRFT/run-1",
        ),
        (
            "an account that is not twelve digits",
            "arn:aws:sagemaker:us-east-1:12345:job/AgentRFT/run-1",
        ),
        (
            "no job-run segment",
            "arn:aws:sagemaker:us-east-1:000000000000:job/AgentRFT",
        ),
        (
            "a resource that is not a job",
            "arn:aws:sagemaker:us-east-1:000000000000:endpoint/AgentRFT/run-1",
        ),
    ];

    for (case, arn) in malformed {
        // Every operation binds `JobArn`, so the rule holds on all four paths.
        for (operation, reply) in [
            (
                "Sample",
                {
                    let (_engine, router) = mounted_service();
                    sample(&router, SAMPLE_PATH, arn, "traj-1", &chat_payload("go")).await
                },
            ),
            (
                "SampleWithResponseStream",
                {
                    let (_engine, router) = mounted_service();
                    sample(&router, SAMPLE_STREAM_PATH, arn, "traj-1", &chat_payload("go")).await
                },
            ),
            (
                "CompleteRollout",
                {
                    let (_engine, router) = mounted_service();
                    complete_rollout(&router, arn, "traj-1", Some("ready")).await
                },
            ),
            (
                "UpdateReward",
                {
                    let (_engine, router) = mounted_service();
                    update_reward(&router, arn, "traj-1", &[1.0]).await
                },
            ),
        ] {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "ValidationException"),
                "case {case:?}/{operation}: expected 400 ValidationException, got {} {:?} / {}",
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/json"),
                "case {case:?}/{operation}: expected a restJson1 error document, got {:?}",
                reply.content_type
            );
            assert_eq!(
                reply.message(),
                format!("Input arn {arn} is malformed"),
                "case {case:?}/{operation}: expected the malformed-ARN sentence, got {:?}",
                reply.message()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Input validation, before any resource is resolved
// ---------------------------------------------------------------------------

/// RULE: a value outside what the model declares, or an empty `Rewards` list, is refused
/// `400 ValidationException` naming the member and the requirement — before any job or
/// trajectory is resolved, so the refusal does not depend on the resource existing.
#[tokio::test]
async fn a_value_outside_the_model_is_refused_as_invalid() {
    // A trajectory id over the modelled maximum, in two sizes, and one under the
    // minimum. Source of the bound: smithy_query(query="shape",shape="TrajectoryId") —
    // string, @length min 1 max 256.
    let over_max_257 = "t".repeat(257);
    let over_max_280 = "t".repeat(280);
    let at_max = "t".repeat(256);
    let other_region_job = job_arn("us-west-2", "000000000000", "AgentRFT", "other-region-run");

    // Each row names the fragments the refusal's `Message` must state: the member path
    // and the requirement it failed.
    for (case, path, trajectory_id, expected) in [
        (
            "TrajectoryId one past the 256 maximum",
            SAMPLE_PATH,
            over_max_257.clone(),
            vec![
                "at 'trajectoryId'",
                "Member must have length less than or equal to 256",
            ],
        ),
        (
            "TrajectoryId far past the 256 maximum, streaming",
            SAMPLE_STREAM_PATH,
            over_max_280.clone(),
            vec![
                "at 'trajectoryId'",
                "Member must have length less than or equal to 256",
            ],
        ),
        (
            "TrajectoryId below the 1 minimum",
            SAMPLE_STREAM_PATH,
            String::new(),
            vec!["trajectoryId"],
        ),
    ] {
        let (engine, router) = mounted_service();
        // The job ARN is addressed to another Region and names a job nothing has ever
        // sampled: a modelled-constraint violation is refused before any state is touched
        // and before the ARN's addressing is judged, so the message must still be about
        // the constraint.
        let reply = sample(
            &router,
            path,
            &other_region_job,
            &trajectory_id,
            &chat_payload("go"),
        )
        .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} {:?} / {}",
            reply.status,
            reply.error_type,
            reply.text()
        );
        assert_eq!(
            reply.content_type.as_deref(),
            Some("application/json"),
            "case {case:?}: expected a restJson1 error document, got {:?}",
            reply.content_type
        );
        for fragment in expected {
            assert!(
                reply.message().contains(fragment),
                "case {case:?}: expected the message to state {fragment:?}, got {:?}",
                reply.message()
            );
        }
        let held = engine.state::<ServiceState>().lock().trajectories.len();
        assert_eq!(
            held, 0,
            "case {case:?}: expected a refused call to write nothing, got {held} trajectory/ies"
        );
    }

    // A trajectory id AT the maximum is accepted, which is what makes the rows above
    // about the bound and not about length in general.
    let (engine, router) = mounted_service();
    let job = emulator_job("modelled-values-run");
    create_job(&engine, &job);
    let accepted = sample(&router, SAMPLE_PATH, &job, &at_max, &chat_payload("go")).await;
    assert_eq!(
        accepted.status,
        200,
        "case \"TrajectoryId at the 256 maximum\": expected 200, got {} / {}",
        accepted.status,
        accepted.text()
    );
    let held = engine.state::<ServiceState>().lock().trajectories.len();
    assert_eq!(
        held, 1,
        "case \"TrajectoryId at the 256 maximum\": expected the turn to be captured, got {held} \
         trajectory/ies"
    );

    // `Status` outside the modelled `CompletionStatus` enum. Source of the value set:
    // smithy_query(query="shape",shape="CompletionStatus") — members READY (`ready`) and
    // FAILED (`failed`). Rows differ along HOW the value misses the set: a value of its
    // own, the right word in the wrong case, and an empty string.
    for (case, value) in [
        ("a status of its own", "bogus-status"),
        ("the right word, capitalised", "Ready"),
        ("the right word, upper case", "FAILED"),
        ("an empty status", ""),
    ] {
        let (engine, router) = mounted_service();
        // A trajectory that does NOT exist: the enum check comes first.
        let reply = complete_rollout(&router, &job, "no-such-trajectory", Some(value)).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} {:?} / {}",
            reply.status,
            reply.error_type,
            reply.text()
        );
        assert_eq!(
            reply.message(),
            format!(
                "1 validation error detected: Value '{value}' at 'status' failed to satisfy \
                 constraint: Member must satisfy enum value set: [ready, failed]"
            ),
            "case {case:?}: expected the enum-value-set clause, got {:?}",
            reply.message()
        );
        let sealed = engine
            .state::<ServiceState>()
            .lock()
            .trajectory(&job, "no-such-trajectory")
            .is_some();
        assert!(
            !sealed,
            "case {case:?}: expected a refused CompleteRollout to create nothing"
        );
    }

    // Every value the enum DOES declare is accepted on a trajectory that exists.
    for value in ["ready", "failed"] {
        let (engine, router) = mounted_service();
        create_job(&engine, &job);
        assert_eq!(
            sample(&router, SAMPLE_PATH, &job, "traj-1", &chat_payload("go"))
                .await
                .status,
            200,
            "case {value:?}: expected the seeding Sample to answer 200"
        );
        let sealed = complete_rollout(&router, &job, "traj-1", Some(value)).await;
        assert_eq!(
            sealed.status,
            200,
            "case {value:?}: expected a modelled Status to seal the trajectory, got {} / {}",
            sealed.status,
            sealed.text()
        );
        let store = engine.state::<ServiceState>();
        let guard = store.lock();
        let recorded = guard
            .trajectory(&job, "traj-1")
            .and_then(|trajectory| trajectory.completion_status)
            .map(state::CompletionStatus::as_str);
        assert_eq!(
            recorded,
            Some(value),
            "case {value:?}: expected the sealed status in state, got {recorded:?}"
        );
    }

    // An empty `Rewards` list. `Rewards` is @required targeting `DoubleList`, which
    // declares no @length minimum, so the empty list satisfies every modelled
    // constraint and the service refuses it itself.
    for (case, trajectory_id) in [
        ("empty Rewards, trajectory does not exist", "no-such-trajectory"),
        ("empty Rewards, trajectory exists", "traj-1"),
    ] {
        let (engine, router) = mounted_service();
        create_job(&engine, &job);
        assert_eq!(
            sample(&router, SAMPLE_PATH, &job, "traj-1", &chat_payload("go"))
                .await
                .status,
            200,
            "case {case:?}: expected the seeding Sample to answer 200"
        );
        let reply = update_reward(&router, &job, trajectory_id, &[]).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} {:?} / {}",
            reply.status,
            reply.error_type,
            reply.text()
        );
        assert_eq!(
            reply.message(),
            "Rewards list cannot be empty",
            "case {case:?}: expected the empty-rewards sentence, got {:?}",
            reply.message()
        );
        let store = engine.state::<ServiceState>();
        let guard = store.lock();
        let rewards = guard
            .trajectory(&job, "traj-1")
            .and_then(|trajectory| trajectory.rewards.clone());
        assert!(
            rewards.is_none(),
            "case {case:?}: expected a refused UpdateReward to record nothing, got {rewards:?}"
        );
    }
}

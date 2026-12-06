// SPDX-License-Identifier: CC0-1.0

//! What every operation of this data plane resolves about the `JobArn` it carries — and
//! what only the calls that route a turn resolve.
//!
//! RULE (the ARN itself): an input ARN is read before anything it names is looked up, so a
//! value the member's own `@pattern` admits but that this endpoint cannot serve a call for
//! is refused as a bad request with a sentence naming the value: an ARN addressed to a
//! Region other than the one serving the call names a resource of another endpoint, and one
//! whose resource path names a category no resource of this kind is created under names no
//! resource at all. `JobArn` is `@required`, `@length` 1..256 and patterned
//! `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
//! on all four operations (`smithy_query(query="operation",
//! operation="Sample,SampleWithResponseStream,CompleteRollout,UpdateReward")`), so the
//! Region and the category segments it admits are the service's to judge, and all four
//! operations judge them alike. (Its partition segment is the service's to judge too, and
//! `job_arn_is_the_callers_job.rs` pins that rule over the same four operations.)
//!
//! RULE (what the ARN names): resolving the JOB belongs to the calls that have to route the
//! request to it. `Sample` and `SampleWithResponseStream` route a turn to the job's model
//! session, so a `JobArn` the SageMaker control plane never minted is refused
//! `400 ValidationException` naming the ARN; `CompleteRollout` and `UpdateReward` route
//! nothing — they move the lifecycle status of a trajectory THIS service owns — so they are
//! served from this service's own records and the only absence they report is the
//! trajectory's, `404 ResourceNotFoundException` naming the trajectory and the account.
//! Marking a rollout `failed` is what establishes such a record, so it is served for a pair
//! nothing sampled; claiming one completed successfully is a claim about a rollout that ran,
//! so it is not.
//!
//! Every answer goes over the wire through a [`MultiServiceRouter`], and the store is read
//! afterwards the way the NEXT request would read it, so what is pinned is the emulator's
//! HTTP behaviour and that the answer came from persisted state.

use serde_json::json;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::state;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState as ServiceState;
use smithy_server_runtime::MultiServiceRouter;

// The shared harness: the wire-answer reduction and the job-directory setup every suite
// of this crate drives (`tests/all/harness.rs`).
use crate::harness::{
    delete_job, job_arn, mounted_service, register_job, send_in_region, Reply, ACCOUNT,
    COMPLETE_ROLLOUT_PATH, JOB_ARN_HEADER, REGION, SAMPLE_PATH, SAMPLE_STREAM_PATH,
    TRAJECTORY_ID_HEADER, UPDATE_REWARD_PATH,
};

/// The `JobCategory` values the SageMaker control plane creates a job under.
///
/// Catalog source: `smithy_query(query="shape",shape="JobCategory",
/// model_path="services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json")`
/// — exactly `AgentRFT` and `AgentRFTEvaluation`.
const JOB_CATEGORIES: [&str; 2] = ["AgentRFT", "AgentRFTEvaluation"];

/// An OpenAI-compatible chat-completions request body.
fn chat_payload(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "messages": [{ "role": "user", "content": text }] }))
        .expect("a serializable payload")
}

/// The four operations, each as one call carrying `job_arn` and `trajectory_id`, dispatched
/// in the Region `region` — which is the Region the call is served in, and so the Region the
/// ARN has to agree with.
async fn call(
    router: &MultiServiceRouter,
    operation: &str,
    region: &str,
    job_arn: &str,
    trajectory_id: &str,
    status: &str,
) -> Reply {
    let json_header = ("content-type", "application/json");
    match operation {
        "Sample" | "SampleWithResponseStream" => {
            let path = if operation == "Sample" {
                SAMPLE_PATH
            } else {
                SAMPLE_STREAM_PATH
            };
            send_in_region(
                router,
                region,
                path,
                &[
                    (JOB_ARN_HEADER, job_arn),
                    (TRAJECTORY_ID_HEADER, trajectory_id),
                    json_header,
                ],
                chat_payload("go"),
            )
            .await
        }
        "CompleteRollout" => {
            let body = json!({
                "TrajectoryId": trajectory_id,
                "Status": status,
                "ClientToken": "tok-complete",
            });
            send_in_region(
                router,
                region,
                COMPLETE_ROLLOUT_PATH,
                &[(JOB_ARN_HEADER, job_arn), json_header],
                serde_json::to_vec(&body).expect("a serializable body"),
            )
            .await
        }
        "UpdateReward" => {
            let body = json!({
                "TrajectoryId": trajectory_id,
                "Rewards": [1.0],
                "ClientToken": "tok-reward",
            });
            send_in_region(
                router,
                region,
                UPDATE_REWARD_PATH,
                &[(JOB_ARN_HEADER, job_arn), json_header],
                serde_json::to_vec(&body).expect("a serializable body"),
            )
            .await
        }
        other => panic!("this model binds no operation named {other:?}"),
    }
}

/// The four operations this model binds, in the order the service digest lists them.
const OPERATIONS: [&str; 4] = [
    "Sample",
    "SampleWithResponseStream",
    "CompleteRollout",
    "UpdateReward",
];

/// The sentence an ARN addressed to another Region is refused with: fixed text "Input arn "
/// / " does not match the current region ", the ARN exactly as the request spelled it and
/// the Region the call is served in. Written out here rather than taken from the service, so
/// the suite pins the wording.
fn region_sentence(job_arn: &str, region: &str) -> String {
    format!("Input arn {job_arn} does not match the current region {region}")
}

/// The sentence an ARN naming an unknown job category is refused with: fixed text
/// "Unrecognized job category '" / "' in ARN: ", the category the ARN spelled and the ARN
/// itself.
fn category_sentence(category: &str, job_arn: &str) -> String {
    format!("Unrecognized job category '{category}' in ARN: {job_arn}")
}

/// RULE: every operation of this data plane refuses a `JobArn` addressed to a Region other
/// than the one serving the call, `400 ValidationException` naming the ARN and that Region,
/// before anything the ARN names is resolved — and serves one addressed to the Region of
/// the call whatever partition or account it was addressed through, because neither of
/// those names a Region.
///
/// Rows differ along the Region the ARN names against the Region the call is served in
/// (equal, another Region in the same partition, another Region addressed through another
/// account, the empty Region field the `@pattern` admits, which is a Region of no endpoint)
/// and along the account, which the rule does not range over.
#[tokio::test]
async fn every_operation_refuses_a_job_arn_addressed_to_another_region() {
    // (case, partition, the ARN's Region, account, the Region serving the call, refused)
    let rows: [(&str, &str, &str, &str, &str, bool); 6] = [
        (
            "the Region the call is served in",
            "aws",
            REGION,
            ACCOUNT,
            REGION,
            false,
        ),
        (
            "the serving Region, addressed through another account",
            "aws",
            REGION,
            "123456789012",
            REGION,
            false,
        ),
        (
            "another Region of the same partition",
            "aws",
            "eu-west-1",
            ACCOUNT,
            REGION,
            true,
        ),
        (
            "another Region, addressed through another account",
            "aws",
            "ap-southeast-2",
            "123456789012",
            REGION,
            true,
        ),
        (
            "the call served in that other Region instead",
            "aws",
            "eu-west-1",
            ACCOUNT,
            "eu-west-1",
            false,
        ),
        (
            "the empty Region the pattern admits, which is no Region of this endpoint",
            "aws",
            "",
            ACCOUNT,
            REGION,
            true,
        ),
    ];

    for (case, partition, arn_region, account, serving_region, refused) in rows {
        let arn = job_arn(partition, arn_region, account, JOB_CATEGORIES[0], "run-1");
        for operation in OPERATIONS {
            let (engine, router) = mounted_service();
            // The job EXISTS wherever it can be registered, so a row is refused for how its
            // ARN is addressed and not for a job that was never created.
            register_job(&engine, JOB_CATEGORIES[0], "run-1", &arn);
            let reply = call(
                &router,
                operation,
                serving_region,
                &arn,
                "traj-1",
                "failed",
            )
            .await;
            let sentence = region_sentence(&arn, serving_region);
            if refused {
                assert_eq!(
                    (reply.status, reply.error_code(), reply.message()),
                    (400, "ValidationException".to_string(), sentence.clone()),
                    "case {case:?}/{operation}: expected 400 ValidationException {sentence:?}, \
                     got {} {:?} / {}",
                    reply.status,
                    reply.error_type,
                    reply.text()
                );
                let held = engine.state::<ServiceState>().lock().trajectories.len();
                assert_eq!(
                    held, 0,
                    "case {case:?}/{operation}: expected the refused call to write nothing, got \
                     {held} trajectory/ies"
                );
            } else {
                assert_ne!(
                    reply.message(),
                    sentence,
                    "case {case:?}/{operation}: expected an ARN addressed to the serving Region \
                     not to be refused for its Region, got {} / {}",
                    reply.status,
                    reply.text()
                );
            }
        }
    }
}

/// RULE: every operation of this data plane refuses a `JobArn` whose resource path names a
/// job category no job is created under, `400 ValidationException` naming the category and
/// the ARN, before anything the ARN names is resolved — and gets past that check for either
/// category the control plane does create jobs under.
///
/// Rows differ along the category segment: each modelled value, a value outside the
/// vocabulary, one differing only in case, and ones using the `_` and `-` characters the
/// `@pattern` admits there.
#[tokio::test]
async fn every_operation_refuses_a_job_arn_naming_an_unknown_job_category() {
    // (case, the category the ARN spells, whether the category is one jobs are created
    // under)
    let rows: [(&str, &str, bool); 6] = [
        ("the training category", JOB_CATEGORIES[0], true),
        ("the evaluation category", JOB_CATEGORIES[1], true),
        ("a category of another resource kind", "Widget", false),
        (
            "the training category in another case",
            "agentrft",
            false,
        ),
        ("a hyphenated value the pattern admits", "agentic-rft", false),
        ("an underscored value the pattern admits", "rft_job_2", false),
    ];

    for (case, category, recognised) in rows {
        let arn = job_arn("aws", REGION, ACCOUNT, category, "run-1");
        for operation in OPERATIONS {
            let (engine, router) = mounted_service();
            // The job EXISTS under whatever category the row names, so a row is refused for
            // the category being unknown to the service and not for a missing registration.
            register_job(&engine, category, "run-1", &arn);
            let reply = call(&router, operation, REGION, &arn, "traj-1", "failed").await;
            let sentence = category_sentence(category, &arn);
            if recognised {
                assert_ne!(
                    reply.message(),
                    sentence,
                    "case {case:?}/{operation}: expected a modelled job category not to be \
                     refused, got {} / {}",
                    reply.status,
                    reply.text()
                );
            } else {
                assert_eq!(
                    (reply.status, reply.error_code(), reply.message()),
                    (400, "ValidationException".to_string(), sentence.clone()),
                    "case {case:?}/{operation}: expected 400 ValidationException {sentence:?}, \
                     got {} {:?} / {}",
                    reply.status,
                    reply.error_type,
                    reply.text()
                );
                let held = engine.state::<ServiceState>().lock().trajectories.len();
                assert_eq!(
                    held, 0,
                    "case {case:?}/{operation}: expected the refused call to write nothing, got \
                     {held} trajectory/ies"
                );
            }
        }
    }
}

/// What the control plane's job directory holds by the time the calls under test are made.
#[derive(Debug, Clone, Copy)]
enum Directory {
    /// The job was never created.
    NeverCreated,
    /// The job was created and then deleted.
    Deleted,
    /// The job was created, deleted, and the same NAME re-created under the other job
    /// category, so the row's ARN names no job the directory holds.
    RecreatedUnderOtherCategory,
}

/// RULE: resolving the job belongs to the calls that route a turn to it. A `JobArn` the
/// control plane holds no job for is refused by the sampling operations,
/// `400 ValidationException` naming the ARN, while the rollout-lifecycle pair is served
/// from this service's own trajectory records: the `failed` mark establishes one and is
/// served, and the reward submission and the seal that claims success report the
/// trajectory absent for the account.
///
/// Rows differ along WHY the directory holds no job for the ARN (never created, created
/// then deleted, the name re-created under the other category) and along the trajectory
/// id's length, including the modelled 256-character maximum.
#[tokio::test]
async fn the_job_lookup_belongs_to_the_calls_that_route_a_turn() {
    let at_max_id = "t".repeat(256);
    let rows: [(&str, Directory, &str, &str); 4] = [
        (
            "no job was ever created",
            Directory::NeverCreated,
            "ghost-run",
            "traj-1",
        ),
        (
            "the job was created and then deleted",
            Directory::Deleted,
            "deleted-run",
            "traj-1",
        ),
        (
            "the name was re-created under the other job category",
            Directory::RecreatedUnderOtherCategory,
            "moved-run",
            "traj-1",
        ),
        (
            "a trajectory id at the modelled 256 maximum",
            Directory::NeverCreated,
            "absent-run",
            at_max_id.as_str(),
        ),
    ];

    for (case, directory, job_name, trajectory_id) in rows {
        let arn = job_arn("aws", REGION, ACCOUNT, JOB_CATEGORIES[0], job_name);
        let (engine, router) = mounted_service();
        match directory {
            Directory::NeverCreated => {}
            Directory::Deleted => {
                register_job(&engine, JOB_CATEGORIES[0], job_name, &arn);
                delete_job(&engine, JOB_CATEGORIES[0], job_name);
            }
            Directory::RecreatedUnderOtherCategory => {
                register_job(&engine, JOB_CATEGORIES[0], job_name, &arn);
                delete_job(&engine, JOB_CATEGORIES[0], job_name);
                let other_arn = job_arn("aws", REGION, ACCOUNT, JOB_CATEGORIES[1], job_name);
                register_job(&engine, JOB_CATEGORIES[1], job_name, &other_arn);
            }
        }

        // The calls that route a turn resolve the job, and name the ARN they could not
        // resolve.
        for operation in ["Sample", "SampleWithResponseStream"] {
            let refused = call(&router, operation, REGION, &arn, trajectory_id, "failed").await;
            assert_eq!(
                (refused.status, refused.error_code(), refused.message()),
                (
                    400,
                    "ValidationException".to_string(),
                    format!("Could not find job with jobArn {arn}")
                ),
                "case {case:?}/{operation}: expected the job-not-found refusal naming the ARN, \
                 got {} {:?} / {}",
                refused.status,
                refused.error_type,
                refused.text()
            );
        }

        // The calls that route nothing are served from this service's own records: a pair it
        // holds no trajectory under is reported absent to the reward submission and to the
        // seal that claims the rollout completed successfully.
        for (operation, status) in [("UpdateReward", "failed"), ("CompleteRollout", "ready")] {
            let absent = call(&router, operation, REGION, &arn, trajectory_id, status).await;
            assert_eq!(
                (absent.status, absent.error_code(), absent.message()),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    state::trajectory_not_found_message(trajectory_id)
                ),
                "case {case:?}/{operation}: expected the trajectory-absent refusal, got {} {:?} \
                 / {}",
                absent.status,
                absent.error_type,
                absent.text()
            );
        }
        assert_eq!(
            engine.state::<ServiceState>().lock().trajectories.len(),
            0,
            "case {case:?}: expected the refused calls to write nothing"
        );

        // And the mark that ESTABLISHES the trajectory is served, whatever the directory
        // holds: what it leaves behind is a turn-less trajectory sealed failed, which the
        // next caller reads.
        let marked = call(
            &router,
            "CompleteRollout",
            REGION,
            &arn,
            trajectory_id,
            "failed",
        )
        .await;
        assert_eq!(
            (marked.status, marked.text()),
            (200, "{}".to_string()),
            "case {case:?}: expected the failed mark to be served with the empty body, got {} / \
             {}",
            marked.status,
            marked.text()
        );
        {
            let store = engine.state::<ServiceState>();
            let guard = store.lock();
            let trajectory = guard
                .trajectory(&arn, trajectory_id)
                .unwrap_or_else(|| panic!("case {case:?}: expected the mark to establish the \
                                           trajectory"));
            assert_eq!(
                (
                    trajectory.turns.len(),
                    trajectory.status.as_str(),
                    trajectory
                        .completion_status
                        .map(state::CompletionStatus::as_str)
                ),
                (0, "failed", Some("failed")),
                "case {case:?}: expected a turn-less trajectory sealed failed, got {trajectory:?}"
            );
        }

        // The reward submission of that same pair now reaches the trajectory and is refused
        // by the status the mark established, not by the pair being absent.
        let rewarded = call(
            &router,
            "UpdateReward",
            REGION,
            &arn,
            trajectory_id,
            "failed",
        )
        .await;
        assert_eq!(
            (rewarded.status, rewarded.error_code(), rewarded.message()),
            (
                400,
                "ValidationException".to_string(),
                format!(
                    "Cannot transition trajectory {trajectory_id} to reward_received from current \
                     status: failed"
                )
            ),
            "case {case:?}/UpdateReward: expected the transition refusal, got {} {:?} / {}",
            rewarded.status,
            rewarded.error_type,
            rewarded.text()
        );
    }
}

/// RULE: a seal the trajectory's current status does not admit is refused
/// `400 ValidationException`, and WHICH sentence it carries follows from what the caller
/// asked for: asking to make a trajectory the platform already failed eligible for reward
/// submission is answered by naming that termination, while every other inadmissible seal
/// is answered by the transition it asked for.
///
/// Rows span the lifecycle statuses a trajectory can hold when a later seal arrives
/// (`failed`, `ready`, `reward_received`) against both terminal statuses a seal can ask
/// for.
#[tokio::test]
async fn a_seal_that_would_revive_a_platform_failed_rollout_names_the_termination() {
    // (case, how the trajectory reached its status, its current status, the Status the
    // later seal asks for, the sentence it is refused with)
    let platform_sentence = |trajectory_id: &str| {
        format!(
            "Trajectory {trajectory_id} was terminated by the platform. Contact AWS support with \
             this trajectory id if the issue persists."
        )
    };
    let transition_sentence = |trajectory_id: &str, target: &str, current: &str| {
        format!("Cannot transition trajectory {trajectory_id} to {target} from current status: {current}")
    };

    // (case, the seal that establishes the status, whether a reward follows it, the status
    // the trajectory then holds, the Status the later seal asks for)
    let rows: [(&str, &str, bool, &str, &str); 6] = [
        ("failed, asked for failed again", "failed", false, "failed", "failed"),
        ("failed, asked for ready", "failed", false, "failed", "ready"),
        ("ready, asked for ready again", "ready", false, "ready", "ready"),
        ("ready, asked for failed", "ready", false, "ready", "failed"),
        (
            "rewarded, asked for ready",
            "ready",
            true,
            "reward_received",
            "ready",
        ),
        (
            "rewarded, asked for failed",
            "ready",
            true,
            "reward_received",
            "failed",
        ),
    ];

    for (case, seal, rewarded, current, target) in rows {
        let arn = job_arn("aws", REGION, ACCOUNT, JOB_CATEGORIES[0], "seal-run");
        let (engine, router) = mounted_service();
        register_job(&engine, JOB_CATEGORIES[0], "seal-run", &arn);

        // One captured turn, so a `ready` seal and the reward submission that may follow it
        // are not refused for their own rules.
        assert_eq!(
            call(&router, "Sample", REGION, &arn, "traj-1", seal)
                .await
                .status,
            200,
            "case {case:?}: expected the seeding turn to answer 200"
        );
        assert_eq!(
            call(&router, "CompleteRollout", REGION, &arn, "traj-1", seal)
                .await
                .status,
            200,
            "case {case:?}: expected the seeding seal to answer 200"
        );
        if rewarded {
            assert_eq!(
                call(&router, "UpdateReward", REGION, &arn, "traj-1", seal)
                    .await
                    .status,
                200,
                "case {case:?}: expected the seeding reward submission to answer 200"
            );
        }

        let refused = call(&router, "CompleteRollout", REGION, &arn, "traj-1", target).await;
        let expected = if (current, target) == ("failed", "ready") {
            platform_sentence("traj-1")
        } else {
            transition_sentence("traj-1", target, current)
        };
        assert_eq!(
            (refused.status, refused.error_code(), refused.message()),
            (400, "ValidationException".to_string(), expected.clone()),
            "case {case:?}: expected 400 ValidationException {expected:?}, got {} {:?} / {}",
            refused.status,
            refused.error_type,
            refused.text()
        );

        // The refused seal changed nothing the next caller reads.
        let store = engine.state::<ServiceState>();
        let guard = store.lock();
        let trajectory = guard
            .trajectory(&arn, "traj-1")
            .unwrap_or_else(|| panic!("case {case:?}: expected the trajectory in state"));
        assert_eq!(
            trajectory.status.as_str(),
            current,
            "case {case:?}: expected the refused seal to leave the status at {current:?}, got \
             {trajectory:?}"
        );
    }
}

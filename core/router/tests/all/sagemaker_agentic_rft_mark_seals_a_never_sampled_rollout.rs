// SPDX-License-Identifier: CC0-1.0

//! Marking a rollout of a minted AgenticRFT job that was never sampled, on the assembled
//! emulator: the SageMaker CONTROL plane mints the job and the AgenticRFT job runtime DATA
//! plane seals its rollout — both over the wire, with no in-process help.
//!
//! RULE: a lifecycle call whose own effect ESTABLISHES a resource's terminal status needs
//! no prior record of that resource — it creates the record and applies the transition as
//! one atomic step, so of any number of simultaneous identical calls exactly ONE commits
//! and every other is refused by the status the winner established — while a call that only
//! READS or SCORES that resource, or that CLAIMS it reached a status it can only have
//! reached by running, reports it absent until the record exists. Here that is
//! `CompleteRollout` marking FAILED the `(JobArn, TrajectoryId)` pair of a job
//! `SageMaker.CreateJob` minted and no `Sample` call ever materialised — the failure path a
//! rollout takes before it issues any inference call — against the same mark asking for
//! `ready` and against `UpdateReward`, each of which can only be served by a trajectory
//! that exists.
//!
//! Only this suite can observe it end to end: the job half and the rollout half are
//! separate crates with separate stores, and they agree solely because the control plane
//! records the job in ONE shared directory (`service_common::agentic_rft_jobs`) the data
//! plane reads. So both halves are driven through the SAME [`MultiServiceRouter`] and the
//! SAME engine `core/router/src/lib.rs` mounts them on, and every job here comes to exist
//! the way a client makes one: an HTTP `CreateJob` whose answer is the ARN the rollout
//! calls then carry.
//!
//! The rows span what the rule generalises over rather than one recorded race: how many
//! marks arrive at once (a pair, five, and more than the runtime has worker threads), the
//! terminal status they ask for (both values the model declares), the job's category, and
//! the trajectory id's shape.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The host every request here is addressed to: the claim each service makes is resolved
/// from the SigV4 credential scope and the URI path space, not from this name.
const HOST: &str = "emulator.local";

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// A `RoleArn` satisfying `CreateJob`'s modelled pattern
/// `^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/service-role/AmazonSageMaker-ExecutionRole";

/// A `JobConfigSchemaVersion` satisfying the modelled `^\d+\.\d+\.\d+$` and `len 5..16`.
const SCHEMA_VERSION: &str = "1.0.0";

/// The `JobCategory` values a job can be created under.
///
/// Catalog source: `smithy_query(query="shape",shape="JobCategory",
/// model_path="services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json")`
/// — exactly `AgentRFT` and `AgentRFTEvaluation`.
const JOB_CATEGORIES: [&str; 2] = ["AgentRFT", "AgentRFTEvaluation"];

/// The header the runtime binds `JobArn` to.
const JOB_ARN_HEADER: &str = "x-amzn-sagemaker-job-arn";

/// The two rollout-lifecycle paths the runtime model binds.
const COMPLETE_ROLLOUT_PATH: &str = "/complete-rollout";
const UPDATE_REWARD_PATH: &str = "/update-reward";

/// The media type both models render their documents in.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The one account this emulator serves, which is the account a minted job ARN names and
/// the account the runtime's not-found sentence reports a trajectory for.
const ACCOUNT: &str = "000000000000";

/// A SigV4 `Authorization` header whose credential scope names the signing name the whole
/// SageMaker family shares (`sagemaker`) and the Region the call is made in. Request
/// authentication is off on this router, so the signature itself is never checked; the
/// scope is what the router reads to resolve the route and what the control plane takes
/// the Region of a minted ARN from.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sagemaker/aws4_request, \
         SignedHeaders=host, \
         Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// The SageMaker control plane and the AgenticRFT job runtime, mounted on one engine as
/// `core/router/src/lib.rs` mounts them.
fn build_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(
        Arc::clone(engine),
    ));
    router.register_service(
        service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::EmulatedService::new(
            Arc::clone(engine),
        ),
    );
    router
}

/// The emulator as it is ASSEMBLED, on one engine
/// (`aws_emulator_router::build_router`): every service the binary serves, so the job the
/// control plane mints is resolved by the data plane exactly as it is on a booted
/// emulator and no other service claims the rollout paths.
fn assembled_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(Arc::clone(engine));
    router.set_request_authentication(false);
    router
}

/// One HTTP answer, reduced to what this suite asserts on.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The bare error code: restJson1 carries it in `x-amzn-errortype` (which may also
    /// carry a namespace or a Coral shape-id suffix), awsJson1_1 in the body's `__type`.
    fn error_code(&self) -> String {
        let raw = match &self.error_type {
            Some(value) => value.clone(),
            None => self
                .json()
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        };
        raw.split(':')
            .next()
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// The prose of an error document, which both models name `Message`.
    fn message(&self) -> String {
        self.json()
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

/// Send one request through the whole router.
async fn dispatch(
    router: &MultiServiceRouter,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://{HOST}{path}"))
        .header("host", HOST)
        .header("content-type", JSON_CONTENT_TYPE)
        .header("authorization", authorization());
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string);
    Answer {
        status,
        error_type,
        body: response.into_body().to_vec(),
    }
}

/// `CreateJob` on the control plane, in its awsJson1_1 RPC form — the ONE call that makes
/// a job exist for the data plane.
async fn create_job(router: &MultiServiceRouter, category: &str, name: &str) -> Answer {
    dispatch(
        router,
        "/",
        &[("x-amz-target", "SageMaker.CreateJob")],
        serde_json::to_vec(&json!({
            "JobName": name,
            "JobCategory": category,
            "JobConfigSchemaVersion": SCHEMA_VERSION,
            // A document conforming to the schema `DescribeJobSchemaVersion` publishes,
            // which `CreateJob` admits a configuration document against.
            "JobConfigDocument": json!({
                "AgentConfig": { "MaxTurns": 8 },
                "InputDataConfig": { "S3Uri": "s3://prompts/train" },
                "ModelPackageConfig": { "BaseModel": "demo-model" },
                "OutputDataConfig": { "S3Uri": "s3://artifacts/out" },
                "TrainingConfig": { "Epochs": 1 },
            })
            .to_string(),
            "RoleArn": ROLE_ARN,
        }))
        .expect("a serializable CreateJob body"),
    )
    .await
}

/// One `CompleteRollout` call: the job ARN in a header, the rest in the JSON body.
async fn complete_rollout(
    router: &MultiServiceRouter,
    job_arn: &str,
    trajectory_id: &str,
    status: &str,
    client_token: &str,
) -> Answer {
    dispatch(
        router,
        COMPLETE_ROLLOUT_PATH,
        &[(JOB_ARN_HEADER, job_arn)],
        serde_json::to_vec(&json!({
            "TrajectoryId": trajectory_id,
            "Status": status,
            "ClientToken": client_token,
        }))
        .expect("a serializable CompleteRollout body"),
    )
    .await
}

/// One `UpdateReward` call.
async fn update_reward(
    router: &MultiServiceRouter,
    job_arn: &str,
    trajectory_id: &str,
    rewards: &[f64],
) -> Answer {
    dispatch(
        router,
        UPDATE_REWARD_PATH,
        &[(JOB_ARN_HEADER, job_arn)],
        serde_json::to_vec(&json!({
            "TrajectoryId": trajectory_id,
            "Rewards": rewards,
            "ClientToken": "mark-reward",
        }))
        .expect("a serializable UpdateReward body"),
    )
    .await
}

/// The `JobArn` a successful `CreateJob` answered with.
fn minted_arn(answer: &Answer) -> String {
    answer
        .json()
        .get("JobArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The sentence a rollout-lifecycle call is refused with when the trajectory's current
/// status does not admit the transition it asks for: the fixed text
/// "Cannot transition trajectory " / " to " / " from current status: ", the status the
/// call would move the trajectory to, and the status the stored trajectory holds.
fn transition_sentence(trajectory_id: &str, target: &str, current: &str) -> String {
    format!("Cannot transition trajectory {trajectory_id} to {target} from current status: {current}")
}

/// One row of the race table.
struct Row {
    case: &'static str,
    category: &'static str,
    job_name: &'static str,
    trajectory_id: String,
    /// How many identical marks are released together.
    marks: usize,
    /// The terminal status every mark of the row asks for.
    status: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two marks of a failed rollout",
            category: JOB_CATEGORIES[0],
            job_name: "race-run-a",
            trajectory_id: "traj-race-a".to_string(),
            marks: 2,
            status: "failed",
        },
        Row {
            case: "five marks of a failed rollout, evaluation category",
            category: JOB_CATEGORIES[1],
            job_name: "race-eval",
            // The trajectory id at its modelled `@length` 1..256 maximum.
            trajectory_id: "t".repeat(256),
            marks: 5,
            status: "failed",
        },
        Row {
            case: "nine marks claiming success for a never-sampled rollout, id at the length minimum",
            category: JOB_CATEGORIES[0],
            job_name: "race-run-b",
            trajectory_id: "t".to_string(),
            marks: 9,
            status: "ready",
        },
    ]
}

/// RULE, on the emulator as it is ASSEMBLED: the same race resolves the same way with
/// every service of the binary mounted — the job the control plane minted is the job the
/// data plane resolves, and exactly one simultaneous mark of its never-sampled rollout
/// commits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_assembled_emulator_commits_one_mark_of_a_minted_jobs_rollout() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = assembled_router(&engine);
    let category = JOB_CATEGORIES[0];
    let job_name = "assembled-race-run";
    let trajectory_id = "traj-assembled-race";
    let marks = 5usize;

    let created = create_job(&router, category, job_name).await;
    assert_eq!(
        created.status,
        200,
        "case \"CreateJob on the assembled emulator\": expected 200, got {} {:?} / {}",
        created.status,
        created.error_code(),
        created.text()
    );
    let arn = minted_arn(&created);
    assert_eq!(
        arn,
        format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:job/{category}/{job_name}"),
        "case \"CreateJob on the assembled emulator\": expected the minted job ARN, got {arn:?}"
    );

    let barrier = Arc::new(tokio::sync::Barrier::new(marks));
    let mut tasks = Vec::with_capacity(marks);
    for mark in 0..marks {
        let router = router.clone();
        let arn = arn.clone();
        let barrier = Arc::clone(&barrier);
        let token = format!("assembled-mark-{mark}");
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            complete_rollout(&router, &arn, trajectory_id, "failed", &token).await
        }));
    }
    let mut accepted = 0usize;
    let mut refused = Vec::new();
    for task in tasks {
        let answer = task.await.expect("a mark task to run to completion");
        if answer.status == 200 {
            accepted += 1;
        } else {
            refused.push(answer);
        }
    }
    assert_eq!(
        accepted,
        1,
        "case \"the assembled emulator\": expected exactly 1 of {marks} simultaneous marks to be \
         accepted, got {accepted} accepted and {} refused ({:?})",
        refused.len(),
        refused
            .iter()
            .map(|answer| (answer.status, answer.error_code(), answer.message()))
            .collect::<Vec<_>>()
    );
    let sentence = transition_sentence(trajectory_id, "failed", "failed");
    for answer in &refused {
        assert_eq!(
            (
                answer.status,
                answer.error_code().as_str(),
                answer.message().as_str()
            ),
            (400, "ValidationException", sentence.as_str()),
            "case \"the assembled emulator\": expected every losing mark to be refused 400 \
             ValidationException {sentence:?}, got {} {:?} / {}",
            answer.status,
            answer.error_code(),
            answer.text()
        );
    }
}

/// RULE: the FAILED mark of a rollout the control plane's job holds but no sampling call
/// materialised is served — it creates the trajectory and seals it as one transition — so
/// exactly one of N simultaneous identical marks is accepted, the others are refused
/// `400 ValidationException` with the transition sentence, and the reward submission that
/// follows is answered by the status the winning mark established. A mark claiming such a
/// rollout completed successfully establishes nothing, so every one of N of those reports
/// the trajectory absent instead. Before any mark exists there is no trajectory to score at
/// all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_marks_of_a_minted_jobs_rollout_commit_exactly_once() {
    for Row {
        case,
        category,
        job_name,
        trajectory_id,
        marks,
        status,
    } in rows()
    {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = build_router(&engine);

        // The job comes to exist the way a client makes one, and the ARN it answers is the
        // only identifier the rollout calls carry.
        let created = create_job(&router, category, job_name).await;
        assert_eq!(
            created.status,
            200,
            "case {case:?}: expected CreateJob to answer 200, got {} {:?} / {}",
            created.status,
            created.error_code(),
            created.text()
        );
        let arn = minted_arn(&created);
        assert_eq!(
            arn,
            format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:job/{category}/{job_name}"),
            "case {case:?}: expected CreateJob to answer the minted job ARN, got {arn:?}"
        );

        // Nothing has marked the rollout yet, so there is no trajectory to score.
        let early = update_reward(&router, &arn, &trajectory_id, &[0.5]).await;
        assert_eq!(
            (
                early.status,
                early.error_code().as_str(),
                early.message().as_str()
            ),
            (
                404,
                "ResourceNotFoundException",
                format!("Trajectory {trajectory_id} not found for account {ACCOUNT}").as_str()
            ),
            "case {case:?}: expected UpdateReward to report the pair absent before any mark, \
             got {} {:?} / {}",
            early.status,
            early.error_code(),
            early.text()
        );

        // Every mark waits at the barrier, so they are released together rather than one
        // after another.
        let barrier = Arc::new(tokio::sync::Barrier::new(marks));
        let mut tasks = Vec::with_capacity(marks);
        for mark in 0..marks {
            let router = router.clone();
            let arn = arn.clone();
            let trajectory_id = trajectory_id.clone();
            let barrier = Arc::clone(&barrier);
            let token = format!("mark-{mark}");
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                complete_rollout(&router, &arn, &trajectory_id, status, &token).await
            }));
        }

        let mut accepted = Vec::new();
        let mut refused = Vec::new();
        for task in tasks {
            let answer = task.await.expect("a mark task to run to completion");
            if answer.status == 200 {
                accepted.push(answer);
            } else {
                refused.push(answer);
            }
        }

        // What the race resolves to follows from the status the marks ask for: the `failed`
        // mark ESTABLISHES the trajectory, so exactly one commits and the rest are refused
        // by the status the winner made, while a mark claiming the rollout completed
        // successfully is served only by a record that already stands — of which a
        // never-sampled rollout has none, so every one of them reports the pair absent.
        let establishes = status == "failed";
        let absent_sentence = format!("Trajectory {trajectory_id} not found for account {ACCOUNT}");
        let expected_accepted = usize::from(establishes);
        assert_eq!(
            accepted.len(),
            expected_accepted,
            "case {case:?}: expected exactly {expected_accepted} of {marks} simultaneous marks \
             to be accepted, got {} accepted and {} refused ({:?})",
            accepted.len(),
            refused.len(),
            refused
                .iter()
                .map(|answer| (answer.status, answer.error_code()))
                .collect::<Vec<_>>()
        );
        let expected_refusal = if establishes {
            (
                400,
                "ValidationException".to_string(),
                transition_sentence(&trajectory_id, status, status),
            )
        } else {
            (
                404,
                "ResourceNotFoundException".to_string(),
                absent_sentence.clone(),
            )
        };
        for answer in &refused {
            assert_eq!(
                (answer.status, answer.error_code(), answer.message()),
                expected_refusal,
                "case {case:?}: expected every mark that did not commit to be answered \
                 {expected_refusal:?}, got {} {:?} / {}",
                answer.status,
                answer.error_code(),
                answer.text()
            );
        }

        // The reward submission is answered by what the race left behind: a rollout sealed
        // `failed` is terminal and admits no reward, and where no mark established anything
        // there is still no trajectory to score.
        let rewarded = update_reward(&router, &arn, &trajectory_id, &[0.5]).await;
        let expected_reward = if establishes {
            (
                400,
                "ValidationException".to_string(),
                transition_sentence(&trajectory_id, "reward_received", status),
            )
        } else {
            (
                404,
                "ResourceNotFoundException".to_string(),
                absent_sentence,
            )
        };
        assert_eq!(
            (rewarded.status, rewarded.error_code(), rewarded.message()),
            expected_reward,
            "case {case:?}: expected the reward submission to be answered {expected_reward:?}, \
             got {} {:?} / {}",
            rewarded.status,
            rewarded.error_code(),
            rewarded.text()
        );

        // And the same mark for a job the control plane never minted names a pair of its
        // OWN: these calls route nothing to a model session, so they are served from this
        // service's own trajectory records — the `failed` mark establishes one under that
        // pair, while the mark claiming the rollout completed successfully is served only by
        // a record that already stands and reports the trajectory absent.
        let ghost = format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:job/{category}/ghost-run");
        let ghost_mark = complete_rollout(&router, &ghost, &trajectory_id, status, "ghost").await;
        let expected_ghost = if status == "failed" {
            (200, String::new(), String::new())
        } else {
            (
                404,
                "ResourceNotFoundException".to_string(),
                format!("Trajectory {trajectory_id} not found for account {ACCOUNT}"),
            )
        };
        assert_eq!(
            (
                ghost_mark.status,
                ghost_mark.error_code(),
                ghost_mark.message()
            ),
            expected_ghost,
            "case {case:?}: expected the {status} mark of a pair under an unminted job to be \
             answered {expected_ghost:?}, got {} {:?} / {}",
            ghost_mark.status,
            ghost_mark.error_code(),
            ghost_mark.text()
        );
    }
}

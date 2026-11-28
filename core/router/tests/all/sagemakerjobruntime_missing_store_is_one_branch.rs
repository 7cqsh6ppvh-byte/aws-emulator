// SPDX-License-Identifier: CC0-1.0

//! A store that answers nothing is reported by ONE branch of the AgenticRFT job runtime.
//!
//! RULE: the lookup that hands a handler this service's store owns the answer for the one
//! engine it cannot be reached on — `state::require_service_state` reports it as the
//! CALLING operation's own modelled `InternalServiceError` (the server error every
//! operation of this model binds, at its modelled 500) carrying one sentence — so all four
//! operations answer that condition with the same status, the same error code and the same
//! `Message`, before any check of their own, whatever the request carried; and where the
//! store IS reachable the same lookup hands it over, so those checks still decide the
//! answer.
//!
//! The rows span what the rule generalises over rather than one call: each of the four
//! operations the model binds, the partition, Region and account the `JobArn` is addressed
//! through, the length of the `TrajectoryId`, whether the sampling payload carries an
//! inference request at all, whether `CompleteRollout` states a `Status`, and how many
//! reward values `UpdateReward` submits — including two rows an operation's OWN rules
//! refuse `400`, which is what shows the shared lookup is answered first.
//!
//! Why it lives beside the router's suites: this target compiles a new suite from the file
//! alone, while the runtime crate's own suites are declared by hand in a file this change
//! leaves untouched. Both halves are driven through a [`MultiServiceRouter`], the same
//! assembly `core/router/src/lib.rs` performs, and the job the served half addresses comes
//! to exist the way a client makes one: an HTTP `CreateJob` on the SageMaker control plane,
//! whose answer is the ARN the runtime calls then carry.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The host every request here is addressed to: each service's claim is resolved from the
/// SigV4 credential scope and the URI path space, not from this name.
const HOST: &str = "emulator.local";

/// The Region every call below is signed for, which is the Region the control plane mints
/// the job's ARN in.
const REGION: &str = "us-east-1";

/// The headers the runtime model binds `JobArn` and `TrajectoryId` to.
const JOB_ARN_HEADER: &str = "x-amzn-sagemaker-job-arn";
const TRAJECTORY_ID_HEADER: &str = "x-amzn-sagemaker-trajectory-id";

/// The four URIs the runtime model binds, one per operation.
const SAMPLE_PATH: &str = "/sample";
const SAMPLE_STREAM_PATH: &str = "/sample-with-response-stream";
const COMPLETE_ROLLOUT_PATH: &str = "/complete-rollout";
const UPDATE_REWARD_PATH: &str = "/update-reward";

/// A `RoleArn` satisfying `CreateJob`'s modelled
/// `^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/service-role/AmazonSageMaker-ExecutionRole";

/// A `JobConfigSchemaVersion` satisfying the modelled `^\d+\.\d+\.\d+$` and `@length` 5..16.
const SCHEMA_VERSION: &str = "1.0.0";

/// What the runtime answers a request it cannot reach a store for.
///
/// `InternalServiceError` is the server error every operation of this model binds
/// (`smithy_query(query="digest",
/// model_path="services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/smithy-model/com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice.json")`),
/// at the `httpError` 500 its shape declares. The sentence is pinned here, as the wire
/// behaviour this change must leave exactly as it was.
const MISSING_STORE_STATUS: u16 = 500;
const MISSING_STORE_CODE: &str = "InternalServiceError";
const MISSING_STORE_MESSAGE: &str = "the AgenticRFT runtime emulator has no state store";

/// The error code an operation's OWN rules refuse a request with, which the rows that get
/// past the shared lookup are answered by.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// An engine that holds NO state at all: the one condition the runtime's store lookup
/// answers nothing for, since it reaches this service's store by downcasting the engine it
/// was mounted on to the shared in-memory engine. A service mounted on this one is a
/// service whose store no request can reach.
#[derive(Debug)]
struct StorelessEngine;

/// A SigV4 `Authorization` header whose credential scope names the signing name the whole
/// SageMaker family shares and the Region the call is made in. Request authentication is
/// off on this router, so the signature itself is never checked; the scope is what the
/// router reads to resolve the route.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sagemaker/aws4_request, \
         SignedHeaders=host, \
         Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// The AgenticRFT job runtime mounted on an engine that holds no state, beside the
/// SageMaker control plane on the same engine — so the mounting differs from the served one
/// in nothing but the engine's ability to hold a store.
fn storeless_router() -> MultiServiceRouter {
    let engine = Arc::new(StorelessEngine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// The same two services on the shared in-memory engine, as `core/router/src/lib.rs`
/// mounts them: the store IS reachable here.
fn store_backed_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One HTTP answer, reduced to what this suite asserts on.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The bare error code: restJson1 carries it in `x-amzn-errortype`, which may also
    /// carry a namespace or a Coral shape-id suffix, and awsJson1_1 in the body's `__type`.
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

    /// The prose of an error document, read under the name both models declare.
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
        .header("content-type", "application/json")
        .header("authorization", authorization());
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string)
    };
    let error_type = header("x-amzn-errortype");
    let content_type = header("content-type");
    Answer {
        status,
        error_type,
        content_type,
        body: response.into_body().to_vec(),
    }
}

/// `CreateJob` on the SageMaker control plane, the ONE call that makes a job exist for this
/// data plane, answering the ARN the runtime calls then carry.
async fn create_job(router: &MultiServiceRouter, category: &str, name: &str) -> String {
    let answer = dispatch(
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
    .await;
    assert_eq!(
        answer.status,
        200,
        "creating the job {name:?}: expected 200, got {} {:?} / {}",
        answer.status,
        answer.error_type,
        answer.text()
    );
    let arn = answer
        .json()
        .get("JobArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    assert!(
        !arn.is_empty(),
        "creating the job {name:?}: expected the minted JobArn in the answer, got {}",
        answer.text()
    );
    arn
}

/// A job ARN assembled from the parts the runtime's modelled
/// `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:job/[a-zA-Z0-9_\-]+/[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
/// lets vary, so a row can address the job through another partition, Region and account.
fn job_arn(partition: &str, region: &str, account: &str, category: &str, name: &str) -> String {
    format!("arn:{partition}:sagemaker:{region}:{account}:job/{category}/{name}")
}

/// The call one row makes, in the form that operation's model binds its members: the
/// sampling operations carry `TrajectoryId` in a header and the inference request as the
/// payload, the rollout operations carry both in the JSON body.
enum Call {
    /// A sampling call, streamed or not; `payload` is `None` for a request that carries no
    /// inference request at all.
    Sample {
        streamed: bool,
        trajectory_id: String,
        payload: Option<Value>,
    },
    /// A sealing call, stating a terminal `Status` or leaving the member absent.
    CompleteRollout {
        trajectory_id: String,
        status: Option<&'static str>,
    },
    /// A reward submission of `rewards.len()` scores.
    UpdateReward {
        trajectory_id: String,
        rewards: Vec<f64>,
    },
}

impl Call {
    /// The operation this call reaches, for a failure message.
    const fn operation(&self) -> &'static str {
        match self {
            Self::Sample { streamed: false, .. } => "Sample",
            Self::Sample { streamed: true, .. } => "SampleWithResponseStream",
            Self::CompleteRollout { .. } => "CompleteRollout",
            Self::UpdateReward { .. } => "UpdateReward",
        }
    }

    /// The trajectory the call names.
    fn trajectory_id(&self) -> &str {
        match self {
            Self::Sample { trajectory_id, .. }
            | Self::CompleteRollout { trajectory_id, .. }
            | Self::UpdateReward { trajectory_id, .. } => trajectory_id,
        }
    }
}

/// Make the row's call against `arn`.
async fn make_call(router: &MultiServiceRouter, arn: &str, call: &Call) -> Answer {
    match call {
        Call::Sample {
            streamed,
            trajectory_id,
            payload,
        } => {
            let path = if *streamed {
                SAMPLE_STREAM_PATH
            } else {
                SAMPLE_PATH
            };
            let body = match payload {
                Some(value) => serde_json::to_vec(value).expect("a serializable payload"),
                None => Vec::new(),
            };
            dispatch(
                router,
                path,
                &[
                    (JOB_ARN_HEADER, arn),
                    (TRAJECTORY_ID_HEADER, trajectory_id),
                ],
                body,
            )
            .await
        }
        Call::CompleteRollout {
            trajectory_id,
            status,
        } => {
            let mut body = json!({
                "TrajectoryId": trajectory_id,
                "ClientToken": "one-branch-complete",
            });
            if let Some(status) = status {
                body["Status"] = json!(status);
            }
            dispatch(
                router,
                COMPLETE_ROLLOUT_PATH,
                &[(JOB_ARN_HEADER, arn)],
                serde_json::to_vec(&body).expect("a serializable CompleteRollout body"),
            )
            .await
        }
        Call::UpdateReward {
            trajectory_id,
            rewards,
        } => dispatch(
            router,
            UPDATE_REWARD_PATH,
            &[(JOB_ARN_HEADER, arn)],
            serde_json::to_vec(&json!({
                "TrajectoryId": trajectory_id,
                "Rewards": rewards,
                "ClientToken": "one-branch-reward",
            }))
            .expect("a serializable UpdateReward body"),
        )
        .await,
    }
}

/// One row: a call, the ARN it addresses on the storeless mounting, and what the SAME call
/// answers once the store is reachable.
struct Row {
    case: &'static str,
    /// The ARN the storeless half addresses the job through. Nothing resolves it there —
    /// the shared lookup is answered before any resolution — so a row may name any ARN the
    /// member's pattern admits.
    arn: String,
    call: Call,
    /// The status and error code the row answers on the store-backed mounting, where the
    /// operation's own rules decide it: `200` and no code for a call it serves, `400`
    /// `ValidationException` for one those rules refuse.
    served_status: u16,
    served_code: &'static str,
}

/// An OpenAI-compatible chat-completions request body, the form the runtime's `Body` member
/// is documented to carry.
fn chat_payload(text: &str) -> Value {
    json!({ "messages": [{ "role": "user", "content": text }] })
}

fn rows() -> Vec<Row> {
    // A trajectory id at the modelled maximum (`TrajectoryId`: `@length` 1..256).
    let at_max_id = "t".repeat(256);
    vec![
        Row {
            case: "Sample carrying an inference request",
            arn: job_arn("aws", REGION, "000000000000", "AgentRFT", "one-branch-run"),
            call: Call::Sample {
                streamed: false,
                trajectory_id: "traj-1".to_string(),
                payload: Some(chat_payload("go")),
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "Sample carrying no inference request at all",
            arn: job_arn(
                "aws-cn",
                "cn-north-1",
                "123456789012",
                "AgentRFT",
                "one-branch-far",
            ),
            call: Call::Sample {
                streamed: false,
                trajectory_id: "traj-empty".to_string(),
                payload: None,
            },
            served_status: 400,
            served_code: VALIDATION_EXCEPTION,
        },
        Row {
            case: "SampleWithResponseStream through another partition, Region and account",
            arn: job_arn(
                "aws-us-gov",
                "us-gov-west-1",
                "210987654321",
                "AgentRFTEvaluation",
                "one-branch-eval",
            ),
            call: Call::Sample {
                streamed: true,
                trajectory_id: "traj-2".to_string(),
                payload: Some(chat_payload("stream me")),
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "SampleWithResponseStream for a trajectory id at the modelled maximum",
            arn: job_arn("aws", REGION, "000000000000", "AgentRFT", "one-branch-run"),
            call: Call::Sample {
                streamed: true,
                trajectory_id: at_max_id.clone(),
                payload: Some(chat_payload("a long id")),
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "CompleteRollout stating a terminal Status",
            arn: job_arn("aws", REGION, "000000000000", "AgentRFT", "one-branch-run"),
            call: Call::CompleteRollout {
                trajectory_id: "traj-1".to_string(),
                status: Some("ready"),
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "CompleteRollout leaving Status absent",
            arn: job_arn(
                "aws",
                "eu-central-1",
                "123456789012",
                "AgentRFTEvaluation",
                "one-branch-default",
            ),
            call: Call::CompleteRollout {
                trajectory_id: at_max_id.clone(),
                status: None,
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "UpdateReward submitting one score per captured turn",
            arn: job_arn("aws", REGION, "000000000000", "AgentRFT", "one-branch-run"),
            call: Call::UpdateReward {
                trajectory_id: "traj-1".to_string(),
                rewards: vec![0.5],
            },
            served_status: 200,
            served_code: "",
        },
        Row {
            case: "UpdateReward submitting no score at all",
            arn: job_arn("aws", REGION, "000000000000", "AgentRFT", "one-branch-run"),
            call: Call::UpdateReward {
                trajectory_id: at_max_id,
                rewards: Vec::new(),
            },
            served_status: 400,
            served_code: VALIDATION_EXCEPTION,
        },
    ]
}

/// Put the store-backed mounting in the state the row's call needs before it is made: a
/// rollout call reaches a trajectory a sampling call captured a turn on, and a reward
/// submission reaches one `CompleteRollout` has sealed.
async fn seed(router: &MultiServiceRouter, arn: &str, row: &Row) {
    let trajectory_id = row.call.trajectory_id().to_string();
    let seeding = match row.call {
        Call::Sample { .. } => return,
        Call::CompleteRollout { .. } | Call::UpdateReward { .. } => Call::Sample {
            streamed: false,
            trajectory_id: trajectory_id.clone(),
            payload: Some(chat_payload("a seeded turn")),
        },
    };
    let served = make_call(router, arn, &seeding).await;
    assert_eq!(
        served.status,
        200,
        "case {:?}: expected the seeding Sample to answer 200, got {} {:?} / {}",
        row.case,
        served.status,
        served.error_type,
        served.text()
    );
    if matches!(row.call, Call::UpdateReward { .. }) {
        let sealed = make_call(
            router,
            arn,
            &Call::CompleteRollout {
                trajectory_id,
                status: Some("ready"),
            },
        )
        .await;
        assert_eq!(
            sealed.status,
            200,
            "case {:?}: expected the seeding CompleteRollout to answer 200, got {} {:?} / {}",
            row.case,
            sealed.status,
            sealed.error_type,
            sealed.text()
        );
    }
}

/// RULE (the one branch): on a mounting whose store cannot be reached, every operation of
/// this runtime answers the same modelled server error, with the same status, code and
/// sentence, whatever the call carried and whatever its own rules would have made of it.
#[tokio::test]
async fn every_operation_reports_an_unreachable_store_identically() {
    let router = storeless_router();
    let mut answers: Vec<(&'static str, u16, String, String)> = Vec::new();

    for row in rows() {
        let operation = row.call.operation();
        let answer = make_call(&router, &row.arn, &row.call).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (MISSING_STORE_STATUS, MISSING_STORE_CODE),
            "case {:?} ({operation}): expected {MISSING_STORE_STATUS} {MISSING_STORE_CODE} for a \
             store that cannot be reached, got {} {:?} / {}",
            row.case,
            answer.status,
            answer.error_type,
            answer.text()
        );
        assert_eq!(
            answer.message(),
            MISSING_STORE_MESSAGE,
            "case {:?} ({operation}): expected the sentence {MISSING_STORE_MESSAGE:?}, got {:?}",
            row.case,
            answer.message()
        );
        assert_eq!(
            answer.content_type.as_deref(),
            Some("application/json"),
            "case {:?} ({operation}): expected a restJson1 error document, got {:?}",
            row.case,
            answer.content_type
        );
        answers.push((
            row.case,
            answer.status,
            answer.error_code(),
            answer.message(),
        ));
    }

    // The rows are not only each correct: they are all the SAME answer, which is what one
    // branch means. Compared against the first row, so a divergence names both.
    let (first_case, first_status, first_code, first_message) = answers[0].clone();
    for (case, status, code, message) in &answers {
        assert_eq!(
            (*status, code.as_str(), message.as_str()),
            (first_status, first_code.as_str(), first_message.as_str()),
            "case {case:?}: expected the answer case {first_case:?} got — \
             {first_status}/{first_code:?}/{first_message:?} — got {status}/{code:?}/{message:?}"
        );
    }
}

/// RULE (the other arm of the same lookup): where the store IS reachable the lookup hands
/// it over, so no call is answered the server error and each operation's own rules decide
/// it — the calls those rules serve answer 200, and the two the rules refuse answer their
/// modelled 400.
#[tokio::test]
async fn a_reachable_store_is_handed_to_every_operation() {
    for row in rows() {
        let operation = row.call.operation();
        // Each row on its own mounting, in the order a rollout runs, so what the call under
        // test answers is its own and not a leftover of another row's write.
        let router = store_backed_router();
        let arn = create_job(&router, "AgentRFT", "one-branch-served").await;
        seed(&router, &arn, &row).await;

        let answer = make_call(&router, &arn, &row.call).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (row.served_status, row.served_code),
            "case {:?} ({operation}): expected {} {:?} once the store is reachable, got {} {:?} \
             / {}",
            row.case,
            row.served_status,
            row.served_code,
            answer.status,
            answer.error_type,
            answer.text()
        );
        assert_ne!(
            answer.message(),
            MISSING_STORE_MESSAGE,
            "case {:?} ({operation}): expected a reachable store never to be reported missing, \
             got {}",
            row.case,
            answer.text()
        );
    }
}

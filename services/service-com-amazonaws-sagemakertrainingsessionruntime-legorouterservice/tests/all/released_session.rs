// SPDX-License-Identifier: CC0-1.0

//! What this DATA PLANE answers once the control plane has RELEASED a training session.
//!
//! RULE: a training session exists only while the SageMaker control plane holds it — this
//! runtime API models no create and no delete — so once `DeleteTrainingSession` has
//! released it, every data-plane call naming it resolves to nothing: the two submits and
//! the two inference surfaces report the session (`404 ResourceNotFoundException`), the two
//! result reads report the operation they resolve, and the call that finds the session
//! released releases the operations, queue and checkpoints this plane kept for it, so a
//! session created again under the same name has run nothing.
//!
//! The rows span what the rule generalises over rather than one call: every surface of this
//! service, an operation of each kind that really completed before the release, and the
//! session re-created under the same name afterwards.
//!
//! The sibling suites cover the other two answers a session can give: `session_resolution`
//! a name nothing ever created, and `session_lifecycle_admission` a session the control
//! plane still holds in a state that cannot accept work — which a READ is still served
//! from, the difference this suite is about.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sagemakertrainingsessionruntime_legorouterservice::EmulatedService;

/// The account id every generated emulator presents.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every call here signs for.
const REGION: &str = "us-west-2";

/// How many polls a terminal status is waited for, and how long each one waits.
const POLL_BUDGET: u32 = 400;
/// See [`POLL_BUDGET`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a shared engine with this service mounted on the production router.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Register `name`, the way the control plane's `CreateTrainingSession` does.
    fn create_session(&self, name: &str) {
        self.engine
            .state::<service_common::training_sessions::TrainingSessionDirectory>()
            .lock()
            .register(service_common::training_sessions::TrainingSessionRecord {
                name: name.to_string(),
                arn: engine::emulator_arn("sagemaker", REGION, &format!("training-session/{name}")),
                lifecycle: service_common::training_sessions::TrainingSessionLifecycle::settled(
                    "Running",
                ),
                base_model_arn: format!(
                    "arn:aws:sagemaker:{REGION}:aws:hub-content/SageMakerPublicHub/Model/\
                     meta-textgeneration-llama-3-8b/1.0.0"
                ),
            });
    }

    /// Release `name`, the way the control plane's `DeleteTrainingSession` does: the
    /// session no longer exists, so the directory no longer holds it.
    fn delete_session(&self, name: &str) {
        self.engine
            .state::<service_common::training_sessions::TrainingSessionDirectory>()
            .lock()
            .forget(name);
    }
}

/// What the emulator answered.
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn error_code(&self) -> String {
        let raw = self.error_type.clone().unwrap_or_else(|| {
            self.json()
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        });
        raw.rsplit('#')
            .next()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    fn member(&self, member: &str) -> String {
        self.json()
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn call(emulator: &Emulator, method: &str, path: &str, body: &[u8]) -> Answer {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sagemaker/aws4_request, \
         SignedHeaders=host, Signature=00"
    );
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://training-session-runtime.sagemaker.{REGION}.amazonaws.com{path}"
        ))
        .header("authorization", authorization)
        .header("content-type", "application/json")
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("the test request builds");
    let response = emulator.router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        error_type: response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body: response.body().to_vec(),
    }
}

fn training_submit(sequence: i64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "sequenceNumber": sequence,
        "operationConfig": {"saveState": {"description": "a resumable checkpoint"}},
    }))
    .expect("the body serializes")
}

fn sampling_submit() -> Vec<u8> {
    serde_json::to_vec(&json!({"operationConfig": {"sample": {
        "prompt": {"chunks": [{"tokens": [464, 3290], "type": "encoded_text"}]},
        "numSamples": 1,
        "samplingParams": {"maxTokens": 512},
    }}}))
    .expect("the body serializes")
}

fn inference_request() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "model": "openai/gpt-oss-20b",
        "messages": [{"role": "user", "content": "Name one primary color."}],
        "max_tokens": 12,
    }))
    .expect("the body serializes")
}

/// Submit one operation of each kind and poll each to its terminal status, answering the
/// ids they minted: work that really ran before the session was released.
async fn run_work(emulator: &Emulator, session: &str) -> (String, String) {
    let training = call(
        emulator,
        "POST",
        &format!("/v1/training-sessions/{session}/operations"),
        &training_submit(1),
    )
    .await;
    let sampling = call(
        emulator,
        "POST",
        &format!("/v1/training-sessions/{session}/sampling-operations"),
        &sampling_submit(),
    )
    .await;
    assert_eq!(
        (training.status, sampling.status),
        (200, 200),
        "both submits must be accepted while the session exists, got {} {} and {} {}",
        training.status,
        training.text(),
        sampling.status,
        sampling.text()
    );
    let training_id = training.member("operationId");
    let sampling_id = sampling.member("operationId");

    // Poll for the CONDITION each operation settles on rather than for a fixed time.
    for (route, id) in [
        ("operations", &training_id),
        ("sampling-operations", &sampling_id),
    ] {
        let mut settled = false;
        for _ in 0..POLL_BUDGET {
            let poll = call(
                emulator,
                "GET",
                &format!("/v1/training-sessions/{session}/{route}/{id}"),
                &[],
            )
            .await;
            if matches!(
                poll.member("status").as_str(),
                "Completed" | "Failed" | "Skipped"
            ) {
                settled = true;
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        assert!(
            settled,
            "case {route}: the submitted operation must reach a terminal status"
        );
    }
    (training_id, sampling_id)
}

/// RULE: once the control plane has released a session, every surface of this data plane
/// resolves its name to nothing — including the result reads, which a session merely
/// STOPPED is still served from.
#[tokio::test]
async fn every_surface_refuses_a_session_the_control_plane_released() {
    let emulator = Emulator::new();
    let session = "released";
    emulator.create_session(session);
    let (training_id, sampling_id) = run_work(&emulator, session).await;

    // Both reads answer while the session exists, so the refusals below are the release
    // and not a blanket answer.
    for (case, route, id) in [
        ("the training result", "operations", &training_id),
        ("the sampling result", "sampling-operations", &sampling_id),
    ] {
        let answer = call(
            &emulator,
            "GET",
            &format!("/v1/training-sessions/{session}/{route}/{id}"),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: a live session's operation is readable, got {} {}",
            answer.status,
            answer.text()
        );
    }

    emulator.delete_session(session);

    // (case, method, path, body, the whole message the refusal must carry)
    let session_identity = format!("Session not found: {session}-{ACCOUNT}-{REGION}");
    let rows: Vec<(&str, &str, String, Vec<u8>, String)> = vec![
        (
            "a training submit",
            "POST",
            format!("/v1/training-sessions/{session}/operations"),
            training_submit(2),
            session_identity.clone(),
        ),
        (
            "a sampling submit",
            "POST",
            format!("/v1/training-sessions/{session}/sampling-operations"),
            sampling_submit(),
            session_identity.clone(),
        ),
        (
            "a synchronous inference call",
            "POST",
            format!("/training-sessions/{session}/sample"),
            inference_request(),
            session_identity.clone(),
        ),
        (
            "a streaming inference call",
            "POST",
            format!("/training-sessions/{session}/sample-with-response-stream"),
            inference_request(),
            session_identity.clone(),
        ),
        (
            "a training result read",
            "GET",
            format!("/v1/training-sessions/{session}/operations/{training_id}"),
            Vec::new(),
            format!("Operation not found: {training_id}"),
        ),
        (
            "a sampling result read",
            "GET",
            format!("/v1/training-sessions/{session}/sampling-operations/{sampling_id}"),
            Vec::new(),
            format!("Sample request not found: {sampling_id}"),
        ),
    ];

    for (case, method, path, body, message) in rows {
        let answer = call(&emulator, method, &path, &body).await;
        assert_eq!(
            (answer.status, answer.error_code(), answer.member("message")),
            (404, "ResourceNotFoundException".to_string(), message),
            "case {case:?}: expected the modelled not-found for a released session, got {} {}",
            answer.status,
            answer.text()
        );
        assert!(
            !answer.text().contains("data: "),
            "case {case:?}: a refusal carries no stream event, got {}",
            answer.text()
        );
    }
}

/// RULE: a call that finds the session released releases the records this plane kept for
/// it, so a session created again under the same name has run nothing — its predecessor's
/// operation ids resolve to nothing and its training queue starts at the first sequence
/// number again.
#[tokio::test]
async fn a_session_created_again_under_the_same_name_has_run_nothing() {
    let emulator = Emulator::new();
    let session = "recreated";
    emulator.create_session(session);
    let (training_id, sampling_id) = run_work(&emulator, session).await;

    emulator.delete_session(session);
    // One call against the released session, as any client of a deleted session makes: it
    // is refused, and what the session held goes with it.
    let refused = call(
        &emulator,
        "GET",
        &format!("/v1/training-sessions/{session}/operations/{training_id}"),
        &[],
    )
    .await;
    assert_eq!(
        refused.status,
        404,
        "a call against the released session must be refused, got {} {}",
        refused.status,
        refused.text()
    );
    emulator.create_session(session);

    for (case, route, id) in [
        ("the training result", "operations", &training_id),
        ("the sampling result", "sampling-operations", &sampling_id),
    ] {
        let answer = call(
            &emulator,
            "GET",
            &format!("/v1/training-sessions/{session}/{route}/{id}"),
            &[],
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (404, "ResourceNotFoundException".to_string()),
            "case {case:?}: an operation of the released session must not resolve on the \
             new one, got {} {}",
            answer.status,
            answer.text()
        );
    }

    // The queue of the new session starts where a session that has received nothing does:
    // the first sequence number is free again.
    let resubmitted = call(
        &emulator,
        "POST",
        &format!("/v1/training-sessions/{session}/operations"),
        &training_submit(1),
    )
    .await;
    assert_eq!(
        resubmitted.status,
        200,
        "the first sequence number of a newly created session must be free, got {} {}",
        resubmitted.status,
        resubmitted.text()
    );
    assert!(
        !resubmitted.member("operationId").is_empty()
            && resubmitted.member("operationId") != training_id,
        "the new session mints its own operation id, got {}",
        resubmitted.text()
    );
}

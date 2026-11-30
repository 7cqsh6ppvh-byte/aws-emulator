// SPDX-License-Identifier: CC0-1.0

//! In which ORDER this data plane answers, and in which envelope it reports a resource it
//! cannot resolve.
//!
//! RULE: every call here acts on resources another call created — a training session the
//! SageMaker control plane minted, an operation an earlier submit minted — so the call is
//! decided by RESOLVING the identifiers its URI carries before the request body it carries
//! is judged, and an identifier that resolves to nothing is answered
//! `404 ResourceNotFoundException` naming the resource the call was for, in the envelope
//! the protocol defines for a modelled error: the `x-amzn-errortype` header AND the
//! exception's `message`.
//!
//! The rows span what the rule generalises over rather than one recorded call: both submit
//! surfaces, both result reads, and both inference surfaces; every kind of body refusal a
//! submit holds back until resolution has run (a union member count the request could not
//! name, and the prose rules the model states for the variant that was set); and both
//! sides of the gate, so the refusal is shown to be resolution and not a blanket answer.
//!
//! The sibling suites pin the refusals themselves — `session_resolution` the session
//! identity a submit reports, `operation_result_not_found` the per-route wording of an
//! unresolvable read, `operation_config_refusals` the arity rule's own sentence. This one
//! pins the ORDER they are decided in and the wire envelope they are carried in.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sagemakertrainingsessionruntime_legorouterservice::EmulatedService;

/// The account id every generated emulator presents, which is the account half of the
/// session identity a refusal states.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every call here signs for, and so the Region half of that identity.
const REGION: &str = "us-west-2";

/// The session the control plane DID create, against which a held-back body refusal is
/// shown to still be a body refusal.
const LIVE_SESSION: &str = "live";

/// One emulator: a shared engine with this service mounted on the production router.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The cases assert behaviour, not signatures; the emulator verifies signatures
        // itself and a service never checks them.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Register `name` the way the SageMaker control plane's `CreateTrainingSession` does,
    /// which is the only thing that makes a training session exist: this runtime API
    /// models no create of its own.
    fn create_session(&self, name: &str) {
        self.engine
            .state::<service_common::training_sessions::TrainingSessionDirectory>()
            .lock()
            .register(service_common::training_sessions::TrainingSessionRecord {
                name: name.to_string(),
                arn: engine::emulator_arn(
                    "sagemaker",
                    REGION,
                    &format!("training-session/{name}"),
                ),
                // A session whose compute the control plane has brought up: "The session
                // must be in Running or Blocked state to accept requests."
                lifecycle: service_common::training_sessions::TrainingSessionLifecycle::settled(
                    "Running",
                ),
                // A base model of a family this emulator publishes no context window for,
                // so no window ceiling is in play in the cases below.
                base_model_arn: format!(
                    "arn:aws:sagemaker:{REGION}:aws:hub-content/SageMakerPublicHub/Model/\
                     meta-textgeneration-llama-3-8b/1.0.0"
                ),
            });
    }
}

/// What the emulator answered.
struct Answer {
    status: u16,
    /// The `x-amzn-errortype` header, which is half of the restJson1 error envelope and
    /// what a client branches on — absent when the response carried none.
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

    /// The error code the HEADER states, by its short shape name: a header value may carry
    /// the namespace or a trailing URI, neither of which is the code.
    fn header_code(&self) -> Option<String> {
        self.error_type.as_deref().map(|raw| {
            raw.rsplit('#')
                .next()
                .unwrap_or_default()
                .split(':')
                .next()
                .unwrap_or_default()
                .to_string()
        })
    }

    fn message(&self) -> String {
        self.json()
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Send one request whose SigV4 credential scope names [`REGION`].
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

/// A prompt the model accepts, so a row is about the member it is there to exercise.
fn prompt() -> Value {
    json!({"chunks": [{"tokens": [1, 2], "type": "encoded_text"}]})
}

/// A `sample` variant the boundary accepts.
fn sample_variant() -> Value {
    json!({
        "prompt": prompt(),
        "numSamples": 1,
        "samplingParams": {"maxTokens": 512, "temperature": 0.7},
    })
}

/// A submit whose body this surface refuses only after it has resolved the session.
struct HeldBackBody {
    case: &'static str,
    /// The URI segment the submit hangs off `/v1/training-sessions/<name>/`.
    route: &'static str,
    body: Value,
}

/// Every kind of body refusal a submit holds back until resolution has run, on both submit
/// surfaces.
///
/// A member count the request could not name is one
/// (`SampleOperationConfig` / `OperationConfig` are unions: "Exactly one member must be
/// set"), and the rules the model states in PROSE for the variant that was set are the
/// others: `topkPromptLogprobs` is "the number of top-k log-probabilities to return per
/// prompt token" and `modelPackageArn` "must be a valid SageMaker model package ARN in the
/// format arn:aws:sagemaker:REGION:ACCOUNT:model-package/PACKAGE_NAME/VERSION"
/// (smithy_query(query="shape",shape="SampleConfig,LoadWeightsForSamplingConfig,LoadStateConfig")),
/// neither of which the model carries as a trait, so neither is refused at the boundary.
fn held_back_bodies() -> Vec<HeldBackBody> {
    vec![
        HeldBackBody {
            case: "a sampling submit naming two operation kinds at once",
            route: "sampling-operations",
            body: json!({"operationConfig": {
                "sample": sample_variant(),
                "computeLogprobs": {"prompt": prompt()},
            }}),
        },
        HeldBackBody {
            case: "a sampling submit whose model package ARN is not one",
            route: "sampling-operations",
            body: json!({"operationConfig": {
                "loadWeightsForSampling": {"modelPackageArn": "not-an-arn"},
            }}),
        },
        HeldBackBody {
            case: "a sampling submit asking for a negative number of scores",
            route: "sampling-operations",
            body: json!({"operationConfig": {"sample": {
                "prompt": prompt(),
                "numSamples": 1,
                "samplingParams": {"maxTokens": 512},
                "topkPromptLogprobs": -1,
            }}}),
        },
        HeldBackBody {
            case: "a training submit naming two operation kinds at once",
            route: "operations",
            body: json!({"sequenceNumber": 1, "operationConfig": {
                "saveState": {"description": "a resumable checkpoint"},
                "saveWeights": {},
            }}),
        },
        HeldBackBody {
            case: "a training submit whose model package ARN is not one",
            route: "operations",
            body: json!({"sequenceNumber": 1, "operationConfig": {
                "loadState": {"modelPackageArn": "not-an-arn", "loadOptimizer": false},
            }}),
        },
    ]
}

/// RULE: a submit against a session that resolves to nothing reports the SESSION, whatever
/// is wrong with its body — resolution is decided first — and the very same body against a
/// session the control plane created is then refused on the body, so the 404 was the order
/// of the walk and not a blanket refusal.
#[tokio::test]
async fn a_submit_reports_the_session_before_it_judges_the_body() {
    let emulator = Emulator::new();
    emulator.create_session(LIVE_SESSION);
    let absent = "never-created";

    for row in held_back_bodies() {
        let body = serde_json::to_vec(&row.body).expect("the body serializes");

        let unresolved = call(
            &emulator,
            "POST",
            &format!("/v1/training-sessions/{absent}/{}", row.route),
            &body,
        )
        .await;
        assert_eq!(
            unresolved.status,
            404,
            "case {:?}: expected HTTP 404 for a session nothing created, got {} {}",
            row.case,
            unresolved.status,
            unresolved.text()
        );
        assert_eq!(
            unresolved.header_code().as_deref(),
            Some("ResourceNotFoundException"),
            "case {:?}: expected the modelled not-found code on the wire, got {:?} {}",
            row.case,
            unresolved.error_type,
            unresolved.text()
        );
        assert_eq!(
            unresolved.message(),
            format!("Session not found: {absent}-{ACCOUNT}-{REGION}"),
            "case {:?}: expected the session identity in the refusal, got {:?}",
            row.case,
            unresolved.message()
        );

        let resolved = call(
            &emulator,
            "POST",
            &format!("/v1/training-sessions/{LIVE_SESSION}/{}", row.route),
            &body,
        )
        .await;
        assert_eq!(
            (resolved.status, resolved.header_code().as_deref()),
            (400, Some("ValidationException")),
            "case {:?}: against a session that exists the body is what is left to \
             report, got {} {:?} {}",
            row.case,
            resolved.status,
            resolved.error_type,
            resolved.text()
        );
        assert!(
            resolved.json().get("operationId").is_none(),
            "case {:?}: a refused submit mints no operation id, got {}",
            row.case,
            resolved.text()
        );
    }
}

/// One surface of this service, and the resource a call against it resolves.
struct Unresolvable {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Vec<u8>,
    /// The whole `message` the refusal must carry.
    message: String,
}

/// Every surface in this resolution path, each driven at an identifier that resolves to
/// nothing — including, on the surfaces that resolve their labels rather than checking
/// their syntax, one outside the modelled identifier syntax.
fn unresolvable_calls() -> Vec<Unresolvable> {
    let absent_session = |name: &str| format!("Session not found: {name}-{ACCOUNT}-{REGION}");
    let sampling_body = serde_json::to_vec(&json!({"operationConfig": {
        "sample": sample_variant(),
    }}))
    .expect("the body serializes");
    let training_body = serde_json::to_vec(&json!({
        "sequenceNumber": 1,
        "operationConfig": {"saveState": {}},
    }))
    .expect("the body serializes");

    vec![
        Unresolvable {
            case: "a sampling submit against a session nothing created",
            method: "POST",
            path: "/v1/training-sessions/absent/sampling-operations".to_string(),
            body: sampling_body,
            message: absent_session("absent"),
        },
        Unresolvable {
            case: "a training submit against a session nothing created",
            method: "POST",
            path: "/v1/training-sessions/absent/operations".to_string(),
            body: training_body,
            message: absent_session("absent"),
        },
        Unresolvable {
            case: "a synchronous sample against a session nothing created",
            method: "POST",
            path: "/training-sessions/absent/sample".to_string(),
            body: b"{}".to_vec(),
            message: absent_session("absent"),
        },
        Unresolvable {
            case: "a streaming sample against a session nothing created",
            method: "POST",
            path: "/training-sessions/absent/sample-with-response-stream".to_string(),
            body: b"{}".to_vec(),
            message: absent_session("absent"),
        },
        Unresolvable {
            case: "a streaming sample against a name outside the identifier syntax",
            method: "POST",
            path: "/training-sessions/bad_name/sample-with-response-stream".to_string(),
            body: b"{}".to_vec(),
            message: absent_session("bad_name"),
        },
        Unresolvable {
            case: "a training result read of an operation nothing minted",
            method: "GET",
            path: format!("/v1/training-sessions/{LIVE_SESSION}/operations/op-1"),
            body: Vec::new(),
            message: "Operation not found: op-1".to_string(),
        },
        Unresolvable {
            case: "a sampling result read of an operation nothing minted",
            method: "GET",
            path: format!("/v1/training-sessions/{LIVE_SESSION}/sampling-operations/op-1"),
            body: Vec::new(),
            message: "Sample request not found: op-1".to_string(),
        },
        Unresolvable {
            case: "a training result read of labels outside the identifier syntax",
            method: "GET",
            path: "/v1/training-sessions/bad_name/operations/not_an_id".to_string(),
            body: Vec::new(),
            message: "Operation not found: not_an_id".to_string(),
        },
        Unresolvable {
            case: "a sampling result read of labels outside the identifier syntax",
            method: "GET",
            path: "/v1/training-sessions/bad_name/sampling-operations/not_an_id".to_string(),
            body: Vec::new(),
            message: "Sample request not found: not_an_id".to_string(),
        },
    ]
}

/// RULE: an identifier that resolves to nothing is reported in the envelope the protocol
/// defines for the modelled error — the `x-amzn-errortype` header AND the exception's
/// `message` — on every surface of this resolution path, so a client that branches on
/// either sees the same answer.
#[tokio::test]
async fn an_unresolvable_identifier_is_reported_in_the_modelled_envelope() {
    let emulator = Emulator::new();
    emulator.create_session(LIVE_SESSION);

    for row in unresolvable_calls() {
        let answer = call(&emulator, row.method, &row.path, &row.body).await;
        assert_eq!(
            answer.status,
            404,
            "case {:?}: expected HTTP 404, got {} {}",
            row.case,
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.header_code().as_deref(),
            Some("ResourceNotFoundException"),
            "case {:?}: expected the modelled not-found code in the header, got {:?} {}",
            row.case,
            answer.error_type,
            answer.text()
        );
        assert_eq!(
            answer.message(),
            row.message,
            "case {:?}: expected the resource the call was for, got {:?}",
            row.case,
            answer.message()
        );
    }
}

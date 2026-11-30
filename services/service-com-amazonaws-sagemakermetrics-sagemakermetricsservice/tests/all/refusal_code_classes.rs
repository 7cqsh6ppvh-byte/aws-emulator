// SPDX-License-Identifier: CC0-1.0

//! Which error CODE each class of whole-call refusal of this service carries.
//!
//! The rule under test: this service's constraint-style 4xx refusals — the ones it takes
//! after reading the request, about what the request named or asked for — all carry one
//! code ([`INVALID_RESOURCE_ARN_CODE`], the single constant both the envelope layer and
//! the `BatchGetMetrics` handler word their refusal with), while the other classes carry
//! their own: a value the codec never read is a DESERIALIZATION failure at the same 400
//! status under a different code, and a call this service has nothing to answer is a 5xx
//! under a third. So the code is what tells a client whether to fix the request, fix the
//! body's JSON types, or retry.
//!
//! Both operations are driven for each class, because the constraint code is worded in two
//! places — `BatchPutMetrics` through the envelope layer's refusal table, `BatchGetMetrics`
//! through its handler's resource-reference check — and one constant has to serve both.
//!
//! The third 4xx class, the `403 AccessDeniedException` IAM answers a caller it refuses
//! ahead of any of this, needs the identity services a caller is made with and is pinned by
//! `envelope_refusal_authorization.rs`; nothing here changes it.
//!
//! Every case drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request), so the codec, the envelope layer and both handlers are all exercised.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::ops::batch_get_metrics::{
    INVALID_RESOURCE_ARN_CODE, INVALID_RESOURCE_ARN_MESSAGE,
};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// An epoch second the data points in these bodies are stamped with.
const T0: i64 = 1_700_000_000;

/// The code a value whose JSON type its member's shape cannot be read from carries, spelled
/// here rather than read off the crate under test: the framework's own name for a JSON body
/// it cannot process.
const SERIALIZATION_EXCEPTION: &str = "SerializationException";

/// The code a call this service has nothing to answer carries — the AWS front door's name
/// for a request its application code never answered.
const INTERNAL_FAILURE: &str = "InternalFailure";

/// The constant sentence refusing a put that names no trial component, as a caller reads it
/// off the wire.
const INVALID_RESOURCE: &str = "Invalid resource.";

/// The constant sentence refusing a call that carries no data to work on.
const UNHANDLED_INTERNAL_FAILURE: &str = "Unhandled internal failure";

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what these tests pin.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What one call answered: the status, the error code (the restJson1 `__type` and the
/// `x-amzn-errortype` header, which must agree) and the parsed body.
struct Answer {
    status: u16,
    error_type: Option<String>,
    header_error_type: Option<String>,
    body: Value,
}

impl Answer {
    /// A body member as text, or `None` when the body does not carry it. Case matters: the
    /// member a refusal states its sentence in is part of the contract.
    fn member(&self, name: &str) -> Option<&str> {
        self.body.get(name).and_then(Value::as_str)
    }
}

/// Dispatch one restJson1 request whose body is sent exactly as written.
async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://metrics.sagemaker.us-east-1.amazonaws.com{path}"
        ))
        .header("host", "metrics.sagemaker.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is how the router picks the service; the signature
        // itself is not verified here (authentication is off above).
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20261129/us-east-1/sagemaker/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .body(bytes::Bytes::from(body.to_owned()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header_error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|e| {
            panic!(
                "{method} {path}: response body is not JSON ({e}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    Answer {
        status,
        error_type: parsed
            .get("__type")
            .and_then(Value::as_str)
            .map(str::to_string),
        header_error_type,
        body: parsed,
    }
}

/// A SageMaker trial-component ARN whose final path segment is `name` — inside the
/// expression `SageMakerResourceArn` is constrained by, so nothing about the reference is
/// what refuses a row carrying it.
fn trial_component_arn(name: &str) -> String {
    format!("arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{name}")
}

/// One well-formed data point.
fn point(step: i32) -> Value {
    json!({
        "MetricName": "loss",
        "Timestamp": T0 + i64::from(step),
        "Step": step,
        "Value": 7.5,
    })
}

/// One well-formed query over `resource_arn`.
fn query(resource_arn: &str) -> Value {
    json!({
        "MetricName": "loss",
        "ResourceArn": resource_arn,
        "MetricStat": "Last",
        "Period": "IterationNumber",
        "XAxisType": "IterationNumber",
    })
}

/// Which class a refusal belongs to: what the code a client reads is telling it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// The request was READ and then judged wrong about what it named or asked for.
    Constraint,
    /// A value the codec never read, so no judgement about the request was reached.
    Unreadable,
    /// The call carries nothing this service can answer.
    NothingToAnswer,
}

impl Class {
    /// The status and the code this class is answered with, and the body member its
    /// sentence travels in.
    fn code(self) -> &'static str {
        match self {
            // The one constant both places that word a constraint refusal read.
            Self::Constraint => INVALID_RESOURCE_ARN_CODE,
            Self::Unreadable => SERIALIZATION_EXCEPTION,
            Self::NothingToAnswer => INTERNAL_FAILURE,
        }
    }
}

/// One request, the operation it is sent to, and the refusal class it earns.
struct Row {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    body: String,
    class: Class,
    status: u16,
    /// The body member the sentence travels in and the sentence, or `None` for the refusal
    /// that states no detail at all.
    detail: Option<(&'static str, String)>,
}

/// Every class of whole-call refusal this service answers, for BOTH operations: the two
/// places the constraint code is worded (the envelope's refusal of a put naming no resource,
/// the get handler's refusal of a reference outside its modelled expression), each at
/// several spellings of its fault, crossed with the two classes that carry another code.
fn rows() -> Vec<Row> {
    let arn = trial_component_arn("tc-refusal-codes");
    let sent = |body: Value| body.to_string();
    vec![
        // --- the constraint class, worded by the envelope layer (BatchPutMetrics) ---
        Row {
            case: "put: no trial component member",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"MetricData": [point(0)]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE.to_string())),
        },
        Row {
            case: "put: the trial component is null",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": Value::Null, "MetricData": [point(1)]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE.to_string())),
        },
        Row {
            case: "put: the trial component is blank text",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": "  ", "MetricData": [point(2)]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE.to_string())),
        },
        // --- the constraint class, worded by the handler (BatchGetMetrics) ---
        Row {
            case: "get: a reference that is not an ARN at all",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": [query("not-an-arn")]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE_ARN_MESSAGE.to_string())),
        },
        Row {
            case: "get: another service's ARN",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": [query("arn:aws:s3:::my-bucket/metrics")]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE_ARN_MESSAGE.to_string())),
        },
        Row {
            case: "get: one malformed reference beside a well-formed one",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": [
                query(&arn),
                query("arn:aws:sagemaker:us-east-1:12345:experiment-trial-component/tc"),
            ]})),
            class: Class::Constraint,
            status: 400,
            detail: Some(("message", INVALID_RESOURCE_ARN_MESSAGE.to_string())),
        },
        // --- a value the codec never read: the same 400, a different code ---
        Row {
            case: "put: a flag where a name is modelled",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": true, "MetricData": [point(3)]})),
            class: Class::Unreadable,
            status: 400,
            detail: Some((
                "Message",
                "BOOLEAN_VALUE is not an expected Json type".to_string(),
            )),
        },
        Row {
            case: "put: text where a point's value is modelled",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({
                "TrialComponentName": "tc-refusal-codes",
                "MetricData": [{
                    "MetricName": "loss",
                    "Timestamp": T0,
                    "Step": 0,
                    "Value": "not-a-number",
                }],
            })),
            class: Class::Unreadable,
            status: 400,
            detail: Some((
                "Message",
                "STRING_VALUE is not an expected Json type".to_string(),
            )),
        },
        Row {
            case: "get: a number where the query list is modelled",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": 7})),
            class: Class::Unreadable,
            status: 400,
            detail: Some((
                "Message",
                "NUMBER_VALUE is not an expected Json type".to_string(),
            )),
        },
        Row {
            case: "get: a flag where a query's name is modelled",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": [{"MetricName": false}]})),
            class: Class::Unreadable,
            status: 400,
            detail: Some((
                "Message",
                "BOOLEAN_VALUE is not an expected Json type".to_string(),
            )),
        },
        // --- nothing to answer: a third code, at a 5xx status ---
        Row {
            case: "put: no data points to ingest",
            method: "PUT",
            path: "/BatchPutMetrics",
            body: sent(json!({"TrialComponentName": "tc-refusal-codes", "MetricData": []})),
            class: Class::NothingToAnswer,
            status: 500,
            detail: Some(("message", UNHANDLED_INTERNAL_FAILURE.to_string())),
        },
        Row {
            case: "get: no queries to answer",
            method: "POST",
            path: "/BatchGetMetrics",
            body: sent(json!({"MetricQueries": []})),
            class: Class::NothingToAnswer,
            status: 500,
            detail: None,
        },
    ]
}

/// RULE: a client tells this service's refusal classes apart by the error code — every
/// constraint-style refusal carries the one code, wherever it is worded, and the classes
/// that are not constraint judgements carry their own.
#[tokio::test]
async fn each_refusal_class_carries_its_own_error_code() {
    let router = emulator();

    for row in rows() {
        let answer = call(&router, row.method, row.path, &row.body).await;
        let case = row.case;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected status {}, got {} ({:?})",
            row.status, answer.status, answer.body
        );
        assert_eq!(
            answer.error_type.as_deref(),
            Some(row.class.code()),
            "case {case:?}: expected __type {:?}, got {:?}",
            row.class.code(),
            answer.error_type
        );
        assert_eq!(
            answer.header_error_type, answer.error_type,
            "case {case:?}: the header and the body must name one error type, got {:?} / {:?}",
            answer.header_error_type, answer.error_type
        );
        match &row.detail {
            Some((member, sentence)) => assert_eq!(
                answer.member(member),
                Some(sentence.as_str()),
                "case {case:?}: expected {sentence:?} under {member:?}, got {:?}",
                answer.body
            ),
            None => assert_eq!(
                answer.body.get("message").or(answer.body.get("Message")),
                None,
                "case {case:?}: this refusal states no detail at all, got {:?}",
                answer.body
            ),
        }
        // A refusal that is NOT a constraint judgement never carries the constraint code,
        // whatever its status: that is what makes the classes tellable apart.
        if row.class != Class::Constraint {
            assert_ne!(
                answer.error_type.as_deref(),
                Some(INVALID_RESOURCE_ARN_CODE),
                "case {case:?}: expected a code other than {INVALID_RESOURCE_ARN_CODE}, \
                 got {:?}",
                answer.body
            );
        }
    }
}

/// RULE: the constraint code is ONE value for this whole service — the two places that word
/// such a refusal, the envelope layer in front of `BatchPutMetrics` and the
/// `BatchGetMetrics` handler, answer the same code as each other and as the crate's one
/// constant.
#[tokio::test]
async fn both_operations_word_a_constraint_refusal_with_the_same_code() {
    let router = emulator();

    let from_envelope = call(
        &router,
        "PUT",
        "/BatchPutMetrics",
        &json!({"MetricData": [point(0)]}).to_string(),
    )
    .await;
    let from_handler = call(
        &router,
        "POST",
        "/BatchGetMetrics",
        &json!({"MetricQueries": [query("not-an-arn")]}).to_string(),
    )
    .await;

    for (case, answer) in [
        ("BatchPutMetrics naming no resource", &from_envelope),
        ("BatchGetMetrics given a malformed reference", &from_handler),
    ] {
        assert_eq!(
            (answer.status, answer.error_type.as_deref()),
            (400, Some(INVALID_RESOURCE_ARN_CODE)),
            "case {case:?}: expected 400 {INVALID_RESOURCE_ARN_CODE}, got {} {:?}",
            answer.status,
            answer.error_type
        );
    }
    assert_eq!(
        from_envelope.error_type, from_handler.error_type,
        "the two places that word a constraint refusal must answer one code, got {:?} / {:?}",
        from_envelope.error_type, from_handler.error_type
    );
    // Each keeps its own sentence and its own body member: one code is not one message.
    assert_eq!(
        from_envelope.member("message"),
        Some(INVALID_RESOURCE),
        "the envelope refusal keeps its own sentence, got {:?}",
        from_envelope.body
    );
    assert_eq!(
        from_handler.member("message"),
        Some(INVALID_RESOURCE_ARN_MESSAGE),
        "the handler refusal keeps its own sentence, got {:?}",
        from_handler.body
    );
}

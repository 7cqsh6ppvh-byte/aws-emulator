// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a STRING shorter than its member's modelled `@length` minimum,
//! end to end over restJson1.
//!
//! The rule under test: such a value is refused with HTTP 400
//! `InvalidParameterValueException` in this API's own parameter sentence — "The value
//! supplied for parameter '<member>' is not valid. <member> must be longer than or equal to
//! <min> characters" — naming the parameter as the API addresses it and the length the value
//! had to reach, rather than the framework's own constraint report. The rule is about the
//! CLASS of constraint and not about one member, so a value AT the minimum is served and
//! every operation that carries such a member states the same sentence.
//!
//! Where each clause comes from:
//! `smithy_query(query="operation",operation="ListWorkflowStepExecutions")` reports
//! `nextToken` targeting `PaginationToken` (`@length` 1..65535) and
//! `smithy_query(query="shape",shape="InvalidParameterValueException")` the error it is
//! refused with (a client error, `@httpError` 400, carrying one `message`). Every string
//! bounded below in this model is bounded at one character, so the bound the sentence states
//! is read off the violation rather than from a table; a longer minimum is covered where that
//! reading lives (`src/service/parameter_refusal.rs`).
//!
//! The rows differ along what the rule generalises over: which operation carried the value
//! (three listings, two creates and a policy write), which member it sat in (`nextToken`,
//! `clientToken`, `description`, `policy`), whether the operation also needs a resource that
//! does not exist (the value is judged before any lookup), and whether the value is one
//! character short of the bound or exactly at it.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every case signs for.
const REGION: &str = "us-west-2";

/// The error a refused parameter value carries.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// A workflow-execution id of the modelled form, naming no execution this store holds: the
/// pagination token is judged before the execution is resolved.
const WORKFLOW_EXECUTION_ID: &str = "wf-01234567-89ab-cdef-0123-456789abcdef";

/// A component document the creates below carry, so nothing but the member under test can
/// decide the answer.
const COMPONENT_DOCUMENT: &str = "name: Minimum\nschemaVersion: 1.0\nphases:\n  - name: build\n    steps:\n      - name: Run\n        action: ExecuteBash\n        inputs:\n          commands:\n            - echo hello\n";

/// A workflow document the workflow create carries, for the same reason.
const WORKFLOW_DOCUMENT: &str = "name: minimum\nschemaVersion: 1.0\nsteps:\n  - name: Run\n    action: ExecuteBash\n    onFailure: Abort\n";

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// Status and parsed body of one call, with the `x-amzn-errortype` header folded into
/// `__type` so one accessor reads either.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The error code a refusal carries, from `__type` (restJson1 renders the shape there,
/// optionally namespace-qualified).
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` a response carries, or the empty string when it carries none.
fn message(body: &Value) -> &str {
    body.get("message").and_then(Value::as_str).unwrap_or("")
}

/// One case: the operation addressed, the member under test, the modelled minimum its value
/// had to reach, and the request body carrying a value one character short of it.
struct Row {
    case: &'static str,
    method: &'static str,
    operation: &'static str,
    member: &'static str,
    minimum: i64,
    body: fn(&str) -> Value,
}

/// The sentence this service states for a value shorter than `member`'s `@length` minimum.
fn refusal(member: &str, minimum: i64) -> String {
    format!(
        "The value supplied for parameter '{member}' is not valid. {member} must be longer \
         than or equal to {minimum} characters"
    )
}

/// The cases, each carrying `value` in the member under test.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a pagination token on the step-execution listing",
            method: "POST",
            operation: "ListWorkflowStepExecutions",
            member: "nextToken",
            minimum: 1,
            body: |value| json!({ "workflowExecutionId": WORKFLOW_EXECUTION_ID,
                                  "nextToken": value }),
        },
        Row {
            case: "a pagination token on the component listing",
            method: "POST",
            operation: "ListComponents",
            member: "nextToken",
            minimum: 1,
            body: |value| json!({ "nextToken": value }),
        },
        Row {
            case: "a pagination token on the workflow listing",
            method: "POST",
            operation: "ListWorkflows",
            member: "nextToken",
            minimum: 1,
            body: |value| json!({ "nextToken": value }),
        },
        Row {
            case: "an idempotency token on the workflow create",
            method: "PUT",
            operation: "CreateWorkflow",
            member: "clientToken",
            minimum: 1,
            body: |value| json!({
                "name": "minimum-flow",
                "semanticVersion": "1.0.0",
                "type": "BUILD",
                "data": WORKFLOW_DOCUMENT,
                "clientToken": value,
            }),
        },
        Row {
            case: "a description on the component create",
            method: "PUT",
            operation: "CreateComponent",
            member: "description",
            minimum: 1,
            body: |value| json!({
                "name": "minimum-component",
                "semanticVersion": "1.0.0",
                "platform": "Linux",
                "clientToken": "minimum-0001",
                "data": COMPONENT_DOCUMENT,
                "description": value,
            }),
        },
        Row {
            case: "a policy document on the component policy write",
            method: "PUT",
            operation: "PutComponentPolicy",
            member: "policy",
            minimum: 1,
            body: |value| json!({
                "componentArn":
                    format!("arn:aws:imagebuilder:{REGION}:000000000000:component/minimum/1.0.0/1"),
                "policy": value,
            }),
        },
    ]
}

#[tokio::test]
async fn a_string_under_its_length_minimum_is_refused_as_that_parameters_value() {
    let router = emulator();

    for row in rows() {
        let case = row.case;
        let body = (row.body)("");
        let (status, answer) = call(&router, row.method, &format!("/{}", row.operation), &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {answer}"
        );
        let code = error_code(case, &answer);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE}, got {code:?} with {answer}"
        );
        let expected = refusal(row.member, row.minimum);
        let actual = message(&answer);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_string_at_its_length_minimum_is_not_refused_for_its_length() {
    let router = emulator();

    // The control: a value of exactly the modelled minimum is inside the bound, so whatever
    // the operation answers, the length of that member is not what refused it.
    for row in rows() {
        let case = row.case;
        let shortest = "x".repeat(usize::try_from(row.minimum).expect("a non-negative minimum"));
        let body = (row.body)(&shortest);
        let (status, answer) = call(&router, row.method, &format!("/{}", row.operation), &body).await;
        let unexpected = refusal(row.member, row.minimum);
        let actual = message(&answer);
        assert_ne!(
            actual, unexpected,
            "case {case:?}: a value at the minimum must not be refused for its length, got \
             {status} with {answer}"
        );
    }
}

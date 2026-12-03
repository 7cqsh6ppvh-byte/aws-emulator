// SPDX-License-Identifier: CC0-1.0

//! What an on-demand evaluation reports when the evaluator's own function CANNOT RUN,
//! across the three services that own the halves: AgentCore Control holds the evaluator,
//! Lambda owns the function it names, and the AgentCore DATA plane's `Evaluate` runs it.
//!
//! THE RULE: the verdict is the FUNCTION's, so an evaluation whose function produced none
//! reports why instead — it is never a rating nothing produced, and never a success that
//! hides the failure. The companion suite in the data plane's own crate
//! (`tests/all/code_based_evaluator.rs`) pins what an evaluator whose function DOES run
//! answers; here the function is one Lambda holds and cannot execute, which is a case only
//! these three services mounted together can produce.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern, for every service here.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/evaluator-exec";

/// A deployment package as `Code.ZipFile` carries it: base64 in a `restJson1` JSON body.
/// These bytes are no readable archive, so the function they deploy cannot run — which is
/// exactly the case this suite is about.
const UNREADABLE_PACKAGE: &str = "UEsDBAoAAAAAAAAAAAA=";

/// The session the submitted span belongs to.
const SESSION: &str = "session-unrunnable-evaluator";

/// The trace and span the submitted span carries: `TraceId` is 32 hexadecimal characters
/// and `SpanId` 16.
const TRACE: &str = "cccccccccccccccccccccccccccccc03";
/// See [`TRACE`].
const SPAN: &str = "cccccccccccc0001";

/// The `errorCode` a result carries when the evaluator's function never answered.
const NOT_INVOKED: &str = "LambdaInvocationFailed";

type Control =
    service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService<
        engine::InMemoryEngine,
    >;
type Data = service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore::EmulatedService<
    engine::InMemoryEngine,
>;
type Lambda =
    service_com_amazonaws_lambda_awsgirapiservice::EmulatedService<engine::InMemoryEngine>;

/// The three services over ONE shared engine, as `router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Data::new(Arc::clone(&engine)));
    router.register_service(Lambda::new(engine));
    router
}

/// One call to the service whose signing name is `signing_name`.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (u16, Value) {
    let payload = if body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(body.to_string())
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        )
        .body(payload)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// RULE: an evaluation whose evaluator function did not answer carries no rating — the
/// result says the function was not invoked, and `Evaluate` reports the context it was
/// asked about rather than a score nothing produced.
#[tokio::test]
async fn an_evaluator_whose_function_cannot_run_is_reported_unrated() {
    let router = emulator();

    // A function Lambda HOLDS — so the create of the evaluator naming it is accepted — and
    // cannot execute, so the evaluation reaches no verdict.
    let (status, created) = call(
        &router,
        "lambda",
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": "unrunnable-evaluator",
            "Role": ROLE_ARN,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": {"ZipFile": UNREADABLE_PACKAGE},
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: Lambda must hold the function, got {status} with {created}"
    );
    let function = created["FunctionArn"]
        .as_str()
        .expect("setup: the create reports a FunctionArn")
        .to_string();

    let (status, evaluator) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        "/evaluators/create",
        json!({
            "evaluatorName": "unrunnableeval",
            "level": "SESSION",
            "evaluatorConfig": {"codeBased": {"lambdaConfig": {"lambdaArn": function}}},
        }),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: the evaluator naming a function Lambda holds must be created, got {status} \
         with {evaluator}"
    );
    let evaluator_id = evaluator["evaluatorId"]
        .as_str()
        .expect("setup: the create mints an evaluatorId")
        .to_string();

    let (status, answered) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        &format!("/evaluations/evaluate/{evaluator_id}"),
        json!({"evaluationInput": {"sessionSpans": [{
            "spanId": SPAN,
            "traceId": TRACE,
            "name": "the one submitted span",
            "startTimeUnixNano": "1",
            "attributes": [
                {"key": "session.id", "value": {"stringValue": SESSION}},
                {"key": "gen_ai.completion", "value": {"stringValue": "the answer"}},
            ],
        }]}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "Evaluate must be served, got {status} with {answered}"
    );
    let result = answered["evaluationResults"][0].clone();
    assert_eq!(
        (
            result["errorCode"].as_str(),
            result["label"].clone(),
            result["value"].clone(),
            result.pointer("/context/spanContext/sessionId").cloned(),
        ),
        (
            Some(NOT_INVOKED),
            Value::Null,
            Value::Null,
            Some(json!(SESSION))
        ),
        "an evaluation whose function did not answer must report that rather than a rating, \
         got {result}"
    );
    assert!(
        result["errorMessage"]
            .as_str()
            .unwrap_or_default()
            .contains("was not invoked"),
        "the result must say the function was not invoked, got {result}"
    );
}

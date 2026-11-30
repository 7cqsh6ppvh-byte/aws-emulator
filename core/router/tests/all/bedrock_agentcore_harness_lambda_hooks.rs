// SPDX-License-Identifier: CC0-1.0

//! What a harness hook decides when its target answers NOTHING, across the services that
//! own the two halves: AgentCore Control holds the harness and the hooks configured on it,
//! AWS Lambda owns the functions those hooks name, and the AgentCore DATA plane's
//! `InvokeHarness` applies them.
//!
//! THE RULE: a Lambda hook target "invokes an Amazon Web Services Lambda function
//! synchronously and waits for its response", and `failureMode` is "the behavior when the
//! Lambda function times out, returns an error, or returns an invalid response. The default
//! is DENY" (`smithy_query(query="shape", shape="HarnessHookLambdaTarget,\
//! HarnessHookFailureMode")` on the control plane's model). So an invocation that produced
//! no decision is settled by the mode in force — never reported as an allow nobody gave —
//! and the decision applied is reported as a `hookEvent` like any other.
//!
//! Neither half can be seen with one service mounted: Lambda has to be there for the
//! invocation to be attempted at all, and the function behind it has to be one that cannot
//! answer. The companion suite in the AgentCore data plane's own crate
//! (`tests/all/harness_lambda_hooks.rs`) pins what a target that DOES answer decides.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern, for every service here.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/harness-exec";

/// A deployment package as `Code.ZipFile` carries it: base64 in a `restJson1` JSON body.
/// These bytes are no readable archive, so the function they deploy cannot run — which is
/// one of the two ways a hook target answers nothing.
const UNREADABLE_PACKAGE: &str = "UEsDBAoAAAAAAAAAAAA=";

/// A function ARN inside `HarnessLambdaFunctionArn`'s pattern that nothing creates: the
/// other way a hook target answers nothing.
const ABSENT_FUNCTION: &str = "arn:aws:lambda:us-west-2:000000000000:function:no-such-hook";

/// The session every invocation runs in: `SessionId` is `@length(33..100)`.
const RUNTIME_SESSION: &str = "harness-failure-mode-session-00001";

/// `HarnessStopReason` members this suite asserts.
const STOP_END_TURN: &str = "end_turn";
/// See [`STOP_END_TURN`].
const STOP_HOOK_STOPPED: &str = "hook_stopped";

/// The reason reported for a decision the target's `failureMode` settled rather than the
/// target itself.
const FAILURE_MODE_REASON: &str = "The hook target did not return a valid decision.";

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
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Data::new(Arc::clone(&engine)));
    router.register_service(Lambda::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`. The
/// signature is never checked: the router here runs with request authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One call to the service whose signing name is `signing_name`.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (u16, Vec<u8>) {
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(payload).expect("the test request is well formed");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// One call whose answer is a JSON document.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let (status, raw) = send(router, signing_name, method, uri, &[], body).await;
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Percent-encode one `@httpQuery` value the way an AWS SDK does.
fn label(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Create a function whose deployment package cannot be read, and answer the ARN Lambda
/// minted for it.
async fn create_unrunnable_function(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        router,
        "lambda",
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE_ARN,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": {"ZipFile": UNREADABLE_PACKAGE},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: the create reports a FunctionArn, got {created}"))
        .to_string()
}

/// Create a harness with one `before_invocation` hook pointed at `arn` under
/// `failure_mode`, and answer its `harnessArn`.
async fn create_harness(
    router: &MultiServiceRouter,
    name: &str,
    arn: &str,
    failure_mode: Option<&str>,
) -> String {
    let mut target = json!({"arn": arn});
    if let (Some(members), Some(mode)) = (target.as_object_mut(), failure_mode) {
        members.insert("failureMode".to_string(), json!(mode));
    }
    let (status, created) = call(
        router,
        "bedrock-agentcore",
        "POST",
        "/harnesses",
        Some(json!({
            "harnessName": name,
            "executionRoleArn": ROLE_ARN,
            "model": {"bedrockModelConfig": {"modelId": "amazon.nova-pro-v1:0"}},
            "hooks": [{"beforeInvocation": {"name": "screen", "target": {"lambda": target}}}],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from CreateHarness, got {status} ({created})"
    );
    created["harness"]["arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("setup {name:?}: the create reports the harness ARN, got {created}")
        })
        .to_string()
}

/// `InvokeHarness` on the data plane, answering the frames of the stream it served. The
/// frames are read by the ONE reader of that framing this test binary shares
/// (`crate::event_stream_frames`).
async fn invoke_harness(
    router: &MultiServiceRouter,
    case: &str,
    harness_arn: &str,
) -> Vec<crate::event_stream_frames::Frame> {
    let (status, body) = send(
        router,
        "bedrock-agentcore",
        "POST",
        &format!("/harnesses/invoke?harnessArn={}", label(harness_arn)),
        &[(
            "X-Amzn-Bedrock-AgentCore-Runtime-Session-Id",
            RUNTIME_SESSION,
        )],
        Some(json!({
            "messages": [{"role": "user", "content": [{"text": "look it up"}]}],
        })),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: expected InvokeHarness to be served, got {status} ({:?})",
        String::from_utf8_lossy(&body)
    );
    crate::event_stream_frames::frames(case, &body)
}

/// RULE: a hook target that answers nothing is settled by the `failureMode` in force, and
/// the decision that mode applies is reported as a `hookEvent` and acted on.
#[tokio::test]
async fn a_hook_target_that_answers_nothing_is_settled_by_its_failure_mode() {
    let router = router();
    let unrunnable = create_unrunnable_function(&router, "unrunnable-hook").await;

    // (case, the function the hook names, the mode in force, the decision applied, the
    // stop reason the turn ends on)
    //
    // The rows span the two ways a target answers nothing — a function whose package
    // cannot be read and a function that does not exist at all — under both values
    // `HarnessHookFailureMode` declares, plus the default a target that states none gets.
    let rows: Vec<(&str, &str, Option<&str>, &str, &str)> = vec![
        (
            "a function that cannot run, under the documented default",
            unrunnable.as_str(),
            None,
            "deny",
            STOP_HOOK_STOPPED,
        ),
        (
            "a function that cannot run, under a mode that continues",
            unrunnable.as_str(),
            Some("allow"),
            "allow",
            STOP_END_TURN,
        ),
        (
            "a function that cannot run, under a mode that denies",
            unrunnable.as_str(),
            Some("deny"),
            "deny",
            STOP_HOOK_STOPPED,
        ),
        (
            "a function nothing created, under the documented default",
            ABSENT_FUNCTION,
            None,
            "deny",
            STOP_HOOK_STOPPED,
        ),
        (
            "a function nothing created, under a mode that continues",
            ABSENT_FUNCTION,
            Some("allow"),
            "allow",
            STOP_END_TURN,
        ),
    ];
    for (index, (case, arn, mode, decision, stop)) in rows.into_iter().enumerate() {
        let harness = create_harness(&router, &format!("settled{index}"), arn, mode).await;
        let frames = invoke_harness(&router, case, &harness).await;
        let kinds: Vec<&str> = frames
            .iter()
            .map(|frame| frame.event_type.as_str())
            .collect();
        let reported: Vec<(String, String, String)> = frames
            .iter()
            .filter(|frame| frame.event_type == "hookEvent")
            .map(|frame| {
                let member = |name: &str| {
                    frame.payload[name]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                };
                (member("name"), member("decision"), member("reason"))
            })
            .collect();
        assert_eq!(
            reported,
            vec![(
                "screen".to_string(),
                decision.to_string(),
                FAILURE_MODE_REASON.to_string(),
            )],
            "case {case:?}: expected the mode's own decision to be reported, got the event \
             kinds {kinds:?}"
        );
        let stops: Vec<String> = frames
            .iter()
            .filter(|frame| frame.event_type == "messageStop")
            .map(|frame| {
                frame.payload["stopReason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            stops,
            vec![stop.to_string()],
            "case {case:?}: expected the turn to end on {stop:?}, got the event kinds \
             {kinds:?}"
        );
    }
}

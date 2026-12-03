// SPDX-License-Identifier: CC0-1.0

//! What a gateway serves when an interceptor configured on it CANNOT RUN, across the two
//! services that own the halves: AgentCore Control holds the gateway and its interceptor
//! configuration, Lambda owns the function that configuration names.
//!
//! THE RULE: an interceptor is part of serving the call, so a call whose interceptor did not
//! answer FAILS — it is never served as though no interceptor had been configured, which is
//! what would let a policy a client enforces through an interceptor be skipped silently. The
//! companion suite in the control plane's own crate (`tests/all/gateway_interceptors.rs`)
//! pins what an interceptor that DOES run decides; here the function is one Lambda holds and
//! cannot execute, which is a case only these two services mounted together can produce.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern, for both services.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/gateway-exec";

/// How long the setup waits for a clock-owed `CREATING` -> `READY` transition to be due,
/// and how long it waits between two looks. Generous: it waits for the CONDITION, so it
/// finishes as soon as the transition is due.
const READY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`READY_DEADLINE`].
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A deployment package as `Code.ZipFile` carries it: base64 in a `restJson1` JSON body.
/// These bytes are no readable archive, so the function they deploy cannot run — which is
/// exactly the case this suite is about.
const UNREADABLE_PACKAGE: &str = "UEsDBAoAAAAAAAAAAAA=";

/// The tool the target declares, and the name the gateway advertises it under.
const TOOL: &str = "echo";

/// What a caller is told when an interceptor's output could not be applied.
const INTERCEPTION_FAILED: &str =
    "InterceptorException - Received invalid response from interceptor";

type Control =
    service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService<
        engine::InMemoryEngine,
    >;
type Lambda =
    service_com_amazonaws_lambda_awsgirapiservice::EmulatedService<engine::InMemoryEngine>;

/// The two services over ONE shared engine, as `router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Lambda::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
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
        .header("authorization", authorization(signing_name))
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

/// Create a function Lambda HOLDS and cannot execute, and answer its ARN.
async fn unrunnable_function(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        router,
        "lambda",
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": name,
            "Role": ROLE_ARN,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": {"ZipFile": UNREADABLE_PACKAGE},
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: Lambda must hold {name:?}, got {status} with {created}"
    );
    created["FunctionArn"]
        .as_str()
        .expect("setup: the create reports a FunctionArn")
        .to_string()
}

/// Wait until the resource at `uri` reports `READY`, looking again until it does or a
/// generous deadline passes: a gateway takes no target and a target serves no tool until
/// the transition the clock owes it is due.
async fn await_ready(router: &MultiServiceRouter, uri: &str) {
    let deadline = std::time::Instant::now() + READY_DEADLINE;
    loop {
        let (status, read) = call(router, "bedrock-agentcore", "GET", uri, Value::Null).await;
        if status == 200 && read["status"].as_str() == Some("READY") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "setup: {uri} must reach READY, last read {status} with {read}"
        );
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
}

/// RULE: a `tools/call` whose configured interceptor did not answer fails inside the
/// gateway — the caller is told the interception failed and is never handed the target's
/// own result as though no interceptor had been configured.
#[tokio::test]
async fn a_call_whose_interceptor_cannot_run_is_not_served_unintercepted() {
    let router = emulator();
    let target = unrunnable_function(&router, "interceptor-target").await;
    let interceptor = unrunnable_function(&router, "unrunnable-interceptor").await;

    let (status, gateway) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        "/gateways/",
        json!({
            "name": "heldgateway",
            "roleArn": ROLE_ARN,
            "protocolType": "MCP",
            "authorizerType": "AWS_IAM",
            "interceptorConfigurations": [{
                "interceptor": {"lambda": {"arn": interceptor}},
                "interceptionPoints": ["REQUEST"],
                "inputConfiguration": {"passRequestHeaders": false},
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: CreateGateway must be accepted, got {status} with {gateway}"
    );
    let gateway_id = gateway["gatewayId"]
        .as_str()
        .expect("setup: the create reports a gatewayId")
        .to_string();
    let url = gateway["gatewayUrl"]
        .as_str()
        .expect("setup: the create publishes a gatewayUrl")
        .to_string();
    await_ready(&router, &format!("/gateways/{gateway_id}/")).await;

    let (status, created) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        &format!("/gateways/{gateway_id}/targets/"),
        json!({
            "name": "heldtarget",
            "credentialProviderConfigurations": [{"credentialProviderType": "GATEWAY_IAM_ROLE"}],
            "targetConfiguration": {"mcp": {"lambda": {
                "lambdaArn": target,
                "toolSchema": {"inlinePayload": [{
                    "name": TOOL,
                    "description": "a tool nothing reaches here",
                    "inputSchema": {"type": "object"},
                }]},
            }}},
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: CreateGatewayTarget must be accepted, got {status} with {created}"
    );
    let target_id = created["targetId"]
        .as_str()
        .expect("setup: the create reports a targetId")
        .to_string();
    await_ready(
        &router,
        &format!("/gateways/{gateway_id}/targets/{target_id}/"),
    )
    .await;

    let rest = url
        .strip_prefix("https://")
        .expect("the published gateway URL is an https URL");
    let (host, path) = match rest.find('/') {
        Some(at) => (rest[..at].to_string(), rest[at..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    };
    let request = http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", host)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("authorization", authorization("bedrock-agentcore"))
        .body(Bytes::from(
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {"name": format!("heldtarget___{TOOL}"), "arguments": {}},
            })
            .to_string(),
        ))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        (
            status,
            answer.pointer("/result/isError").and_then(Value::as_bool),
            answer
                .pointer("/result/content/0/text")
                .and_then(Value::as_str),
            answer["id"].clone(),
        ),
        (500, Some(true), Some(INTERCEPTION_FAILED), json!(11)),
        "a call whose interceptor did not answer must fail inside the gateway, under the id \
         it arrived with, got {status} with {answer}"
    );
}

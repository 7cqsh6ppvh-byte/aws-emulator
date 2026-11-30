// SPDX-License-Identifier: CC0-1.0

//! The CONTRACT a `tools/call` on a gateway's published MCP endpoint is answered under:
//! which calls reach the target at all, what a failed invocation reports, and which
//! transport the answer travels on.
//!
//! Three rules, each driven end to end through [`MultiServiceRouter::dispatch`] against the
//! URL `CreateGateway` published:
//!
//! 1. ARGUMENTS ARE CHECKED AGAINST THE DECLARED SCHEMA FIRST. A call whose `arguments`
//!    leave out a member the called tool's `inputSchema` REQUIRES is answered as a tool
//!    error (`isError`) naming the missing members, and the target is not invoked at all.
//!    Nothing here mounts Lambda, so a call that DID reach the target reports the failed
//!    invocation instead — which is what makes "not invoked" observable.
//! 2. A FAILED INVOCATION CARRIES NO DETAIL OF ITS OWN. The tool error of an invocation
//!    that produced no response is one fixed sentence, whatever went wrong behind it.
//! 3. THE ANSWER TRAVELS ON THE TRANSPORT THE REQUEST ACCEPTS. MCP's streamable-HTTP
//!    transport lets a server answer a `POST` as a single JSON document or as an event
//!    stream, and the client states which it can read in `Accept`: a client that accepts
//!    `text/event-stream` is answered as one, carrying the same JSON-RPC message as the
//!    `data` of one SSE event.
//!
//! Sources: `smithy_query(query="shape", shape="SchemaDefinition")` for the `required`
//! member a tool's input schema declares its mandatory properties in, and
//! `smithy_query(query="operation", operation="CreateGateway,CreateGatewayTarget")` for the
//! routes and members the setup drives.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::{
    state, EmulatedService,
};

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GatewayRole";

/// A function ARN inside the Lambda ARN grammar. No Lambda is mounted in this suite, so
/// nothing resolves it: an invocation of it never produces a response.
const LAMBDA_ARN: &str = "arn:aws:lambda:us-west-2:000000000000:function:mcp-tools";

/// The sentence a gateway answers a tool invocation that produced no response with. Fixed
/// text, carrying no value of its own.
const TOOL_INVOCATION_FAILED: &str = "An internal error occurred. Please retry later.";

/// The media types the two transports carry a JSON-RPC message on.
const JSON_MEDIA_TYPE: &str = "application/json";
/// See [`JSON_MEDIA_TYPE`].
const EVENT_STREAM_MEDIA_TYPE: &str = "text/event-stream";

fn router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// A SigV4 `Authorization` header for this service, which the gateway's `AWS_IAM`
/// authorizer admits on presence.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One control-plane call.
async fn control(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header("content-type", JSON_MEDIA_TYPE)
        .header("authorization", authorization())
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        crate::gateway_mcp_endpoint::mcp_message(response.body()),
    )
}

/// The `(host, path)` a published gateway URL addresses.
fn split_url(url: &str) -> (String, String) {
    let rest = url
        .strip_prefix("https://")
        .expect("the published gateway URL is an https URL");
    match rest.find('/') {
        Some(at) => (rest[..at].to_string(), rest[at..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    }
}

/// One JSON-RPC `POST` to a published gateway endpoint, driven with the `Accept` header
/// `accepts` — `None` for a client that states none at all. Answers the status, the media
/// type of the answer and its body as it arrived on the wire.
async fn mcp_raw(
    router: &MultiServiceRouter,
    url: &str,
    accepts: Option<&str>,
    message: &Value,
) -> (u16, String, String) {
    let (host, path) = split_url(url);
    let mut request = http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", host)
        .header("content-type", JSON_MEDIA_TYPE)
        .header("authorization", authorization());
    if let Some(accepts) = accepts {
        request = request.header("accept", accepts);
    }
    let request = request
        .body(Bytes::from(message.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let media = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    (
        status,
        media,
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One JSON-RPC `POST` driven as the recorded MCP client drives it (accepting both
/// transports), with the message read off whichever transport answered.
async fn mcp(router: &MultiServiceRouter, url: &str, message: &Value) -> (u16, Value) {
    let (status, _, body) = mcp_raw(
        router,
        url,
        Some("application/json, text/event-stream"),
        message,
    )
    .await;
    (
        status,
        crate::gateway_mcp_endpoint::mcp_message(&Bytes::from(body)),
    )
}

/// A JSON-RPC request object.
fn call(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create a gateway and answer `(gatewayId, gatewayUrl)` as the create reported them.
async fn create_gateway(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let (status, created) = control(
        router,
        "POST",
        "/gateways/",
        Some(&json!({
            "name": name,
            "roleArn": ROLE_ARN,
            "protocolType": "MCP",
            "authorizerType": "AWS_IAM",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: setup CreateGateway must succeed, got {status} with {created}"
    );
    (text(&created, "gatewayId"), text(&created, "gatewayUrl"))
}

/// Create an MCP Lambda target declaring `tools` inline.
async fn create_target(
    router: &MultiServiceRouter,
    case: &str,
    gateway_id: &str,
    name: &str,
    tools: &Value,
) {
    let (status, created) = control(
        router,
        "POST",
        &format!("/gateways/{gateway_id}/targets/"),
        Some(&json!({
            "name": name,
            "targetConfiguration": {"mcp": {"lambda": {
                "lambdaArn": LAMBDA_ARN,
                "toolSchema": {"inlinePayload": tools},
            }}},
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: setup CreateGatewayTarget must succeed, got {status} with {created}"
    );
}

/// Make every clock-owed `CREATING` -> `READY` transition fall due, so the next request
/// materialises `READY` without waiting it out on the wall clock. Writes only the due
/// instant the emulator itself stores.
fn settle_now(engine: &Arc<engine::InMemoryEngine>) {
    let store = engine
        .state::<state::ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState>();
    let mut store = store.lock();
    let past = SystemTime::now() - Duration::from_millis(1);
    for gateway in store.gateways.values_mut() {
        gateway.settles_at = past;
        for target in gateway.targets.values_mut() {
            target.settles_at = past;
        }
    }
}

/// The tool this suite's target declares: two required properties and one optional, so a
/// call can leave out one, both or neither of the required ones.
fn declared_tools() -> Value {
    json!([
        {
            "name": "add",
            "description": "add two operands",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "left": {"type": "integer"},
                    "right": {"type": "integer"},
                    "label": {"type": "string"},
                },
                "required": ["left", "right"],
            },
        },
        {
            "name": "ping",
            "description": "a tool whose schema requires nothing",
            "inputSchema": {"type": "object", "properties": {"note": {"type": "string"}}},
        },
    ])
}

/// The gateway endpoint of a gateway serving [`declared_tools`], ready to be called.
async fn serving_gateway(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
) -> String {
    let (gateway_id, url) = create_gateway(router, case, name).await;
    // A gateway takes a target only once the transition out of `CREATING` has come due.
    settle_now(engine);
    create_target(router, case, &gateway_id, "calc", &declared_tools()).await;
    settle_now(engine);
    url
}

/// The `isError` flag and the text items of a `tools/call` result.
fn tool_result(answer: &Value) -> (bool, Vec<String>) {
    let items = answer["result"]["content"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| text(item, "text"))
        .collect();
    (
        answer["result"]["isError"].as_bool().unwrap_or_default(),
        items,
    )
}

/// RULE 1: a `tools/call` is checked against the schema the called tool is DECLARED with
/// before anything is invoked — a call missing a required member is a tool error naming
/// exactly the missing members, in the order the schema declares them, and the target is
/// not reached.
#[tokio::test]
async fn arguments_are_checked_against_the_declared_schema_before_the_target_is_invoked() {
    let (router, engine) = router();
    let url = serving_gateway(&router, &engine, "schema checks", "schemagateway").await;

    // (case, the tool called, the arguments sent, the missing members the answer names)
    //
    // The rows span the class the rule generalises over: which required members are left
    // out, how many of them, whether the object is empty or absent, and a tool whose
    // schema requires nothing at all. `None` is a call the schema admits, which reaches
    // the target.
    let rows: Vec<(&str, &str, Option<Value>, Option<&str>)> = vec![
        (
            "one required member left out",
            "calc___add",
            Some(json!({"left": 2})),
            Some("'right'"),
        ),
        (
            "the other required member left out",
            "calc___add",
            Some(json!({"right": 3})),
            Some("'left'"),
        ),
        (
            "both required members left out",
            "calc___add",
            Some(json!({"label": "sum"})),
            Some("'left', 'right'"),
        ),
        (
            "an empty argument object",
            "calc___add",
            Some(json!({})),
            Some("'left', 'right'"),
        ),
        (
            "no arguments member at all",
            "calc___add",
            None,
            Some("'left', 'right'"),
        ),
        (
            "every required member carried",
            "calc___add",
            Some(json!({"left": 2, "right": 3})),
            None,
        ),
        (
            "the optional member carried beside them",
            "calc___add",
            Some(json!({"left": 2, "right": 3, "label": "sum"})),
            None,
        ),
        (
            "a tool whose schema requires nothing",
            "calc___ping",
            Some(json!({})),
            None,
        ),
    ];
    for (index, (case, tool, arguments, missing)) in rows.into_iter().enumerate() {
        let mut params = json!({"name": tool});
        if let Some(arguments) = arguments {
            params["arguments"] = arguments;
        }
        let id = 100 + index as u64;
        let (status, answer) = mcp(&router, &url, &call(id, "tools/call", params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the JSON-RPC exchange itself succeeds, got {status} ({answer})"
        );
        let (is_error, items) = tool_result(&answer);
        match missing {
            Some(named) => {
                let expected = format!(
                    "ValidationException - Parameter validation failed: Invalid request \
                     parameters:\n- Missing required field(s): {named}"
                );
                assert_eq!(
                    (is_error, items.as_slice()),
                    (true, [expected.clone()].as_slice()),
                    "case {case:?}: expected the one validation item {expected:?}, got \
                     ({is_error}, {items:?})"
                );
            }
            None => assert_eq!(
                (is_error, items.as_slice()),
                (true, [TOOL_INVOCATION_FAILED.to_string()].as_slice()),
                "case {case:?}: a call the schema admits must reach the target, whose \
                 invocation nothing here performs, got ({is_error}, {items:?})"
            ),
        }
    }
}

/// RULE 2: the tool error of an invocation that produced no response is the one fixed
/// sentence, carrying nothing of the failure behind it — no error type, no runtime message,
/// no limit.
#[tokio::test]
async fn a_failed_invocation_reports_one_fixed_sentence_and_no_detail() {
    let (router, engine) = router();
    let url = serving_gateway(&router, &engine, "failed invocation", "failgateway").await;

    let (status, answer) = mcp(
        &router,
        &url,
        &call(
            1,
            "tools/call",
            json!({"name": "calc___add", "arguments": {"left": 2, "right": 3}}),
        ),
    )
    .await;
    let (is_error, items) = tool_result(&answer);
    assert_eq!(
        (status, is_error, items.as_slice()),
        (200, true, [TOOL_INVOCATION_FAILED.to_string()].as_slice()),
        "case \"an invocation nothing performed\": expected the fixed tool error, got \
         {status} ({is_error}, {items:?})"
    );
    let reported = items.join(" ");
    // Nothing of the target's own failure reaches the caller: these are the words a
    // runtime failure, a refused invocation and a payload limit would have carried.
    for leaked in ["Unhandled", "errorType", "errorMessage", "Lambda", "payload"] {
        assert!(
            !reported.contains(leaked),
            "case \"an invocation nothing performed\": the tool error must carry no detail \
             of its own, got {reported:?} carrying {leaked:?}"
        );
    }
}

/// RULE 3: the answer travels on the transport the request accepts — an event stream for a
/// client that accepts one, a single JSON document otherwise — and carries the same
/// JSON-RPC message either way.
#[tokio::test]
async fn the_answer_travels_on_the_transport_the_request_accepts() {
    let (router, engine) = router();
    let url = serving_gateway(&router, &engine, "transport", "transportgateway").await;

    // (case, the Accept header, the media type the answer carries)
    //
    // The rows span what the header can state: both transports, either one alone, none at
    // all, a wildcard that names neither, quality parameters, another case and a value
    // offering the stream among several types.
    let rows: Vec<(&str, Option<&str>, &str)> = vec![
        (
            "both transports, as the recorded client states them",
            Some("application/json, text/event-stream"),
            EVENT_STREAM_MEDIA_TYPE,
        ),
        (
            "the event stream alone",
            Some("text/event-stream"),
            EVENT_STREAM_MEDIA_TYPE,
        ),
        ("JSON alone", Some("application/json"), JSON_MEDIA_TYPE),
        ("no Accept header at all", None, JSON_MEDIA_TYPE),
        ("a wildcard naming neither", Some("*/*"), JSON_MEDIA_TYPE),
        (
            "the stream behind a quality parameter",
            Some("application/json;q=0.9, text/event-stream;q=0.1"),
            EVENT_STREAM_MEDIA_TYPE,
        ),
        (
            "the stream written in another case",
            Some("TEXT/EVENT-STREAM"),
            EVENT_STREAM_MEDIA_TYPE,
        ),
        (
            "the stream among several types",
            Some("text/plain, text/event-stream, application/json"),
            EVENT_STREAM_MEDIA_TYPE,
        ),
    ];
    // Every method this surface serves is answered on the negotiated transport, so each
    // row is driven over all three.
    let methods: Vec<(&str, Value)> = vec![
        ("initialize", json!({})),
        ("tools/list", json!({})),
        (
            "tools/call",
            json!({"name": "calc___add", "arguments": {"left": 2, "right": 3}}),
        ),
    ];
    for (index, (case, accepts, media)) in rows.into_iter().enumerate() {
        for (method, params) in &methods {
            let case = format!("{case} / {method}");
            let id = 200 + index as u64;
            let (status, answered_media, body) =
                mcp_raw(&router, &url, accepts, &call(id, method, params.clone())).await;
            assert_eq!(
                (status, answered_media.as_str()),
                (200, media),
                "case {case:?}: expected {media:?}, got {status} with {answered_media:?} \
                 and {body:?}"
            );
            if media == EVENT_STREAM_MEDIA_TYPE {
                assert!(
                    body.starts_with("event: message\ndata: ") && body.ends_with("\n\n"),
                    "case {case:?}: an event-stream answer frames the message as one SSE \
                     event, got {body:?}"
                );
            } else {
                assert!(
                    body.starts_with('{'),
                    "case {case:?}: a JSON answer is the message itself, got {body:?}"
                );
            }
            // Whichever transport carried it, the message is the same JSON-RPC response to
            // the same id.
            let message = crate::gateway_mcp_endpoint::mcp_message(&Bytes::from(body.clone()));
            assert_eq!(
                (message["jsonrpc"].clone(), message["id"].clone()),
                (json!("2.0"), json!(id)),
                "case {case:?}: expected the JSON-RPC response to id {id}, got {message}"
            );
            assert!(
                !message["result"].is_null(),
                "case {case:?}: expected a result on the negotiated transport, got {message}"
            );
        }
    }
}

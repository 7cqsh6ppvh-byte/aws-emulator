// SPDX-License-Identifier: CC0-1.0

//! The INTERCEPTORS a gateway runs around a call on its MCP surface, and the metadata it
//! hands the Lambda target it routes the call to.
//!
//! THE RULE: "Gateway interceptors allow custom code to be invoked at specific points
//! during a gateway invocation" (`CreateGateway$interceptorConfigurations`), so a gateway
//! with an interceptor attached INVOKES it at the point it is attached at and HONOURS what
//! it answers: a transformed request is what the target receives, an answer the interceptor
//! returns at the REQUEST point is what the caller reads with the target never invoked, a
//! rewritten answer at the RESPONSE point is what the caller reads, and an output that does
//! not declare the one contract revision this surface speaks fails the call instead of
//! letting it through. The interceptor's input carries the call — the request both parsed
//! and as it arrived, the method and the path — and the caller's own headers only where the
//! configuration passes them, and the answer the RESPONSE point sees only where its payload
//! filter does not exclude it.
//!
//! Beside it: the gateway invokes the target with the tool arguments as the event and a
//! client context naming the gateway, the target, the QUALIFIED tool name
//! (`<targetName>___<toolName>` — the only name the gateway advertises), the id of the MCP
//! message, the gateway's own request id and the revision of that metadata.
//!
//! Lambda is mounted beside this service here, because an interceptor only has an effect if
//! its function really runs: every function below is created through Lambda's own API and
//! invoked through the gateway's in-process callback into this same router.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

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

/// How long the setup waits for a created function to reach the state an invocation needs,
/// and how long it waits between two looks. Generous: it waits for the CONDITION, so it
/// finishes as soon as the transition the clock owes is due.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);
/// See [`ACTIVE_DEADLINE`].
const ACTIVE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The tool the target declares, and the name the gateway advertises it under.
const TOOL: &str = "echo";

/// The handler every TARGET of this suite runs: it answers the event it was handed and the
/// custom values of the client context it was invoked with, so one call shows both what the
/// gateway delivered and what it said about the call.
const TARGET_HANDLER: &str = r#"
def handler(event, context):
    client = getattr(context, "client_context", None)
    custom = getattr(client, "custom", None) if client is not None else None
    return {"delivered": event, "custom": custom or {}}
"#;

/// The handler every INTERCEPTOR of this suite runs. What it answers is its own `MODE`, and
/// what it REPORTS is the input it was handed — the contract revision, the members the
/// event and its `mcp` object carry, how many of the caller's headers reached it, the MCP
/// method and path it saw, whether the body it was handed raw is the body it was handed
/// parsed, and whether an answer was part of its input together with that answer's status
/// and body. An assertion on the report could not pass unless the gateway really handed it
/// those.
const INTERCEPTOR_HANDLER: &str = r#"
import json
import os


def _seen(event):
    mcp = event.get("mcp") or {}
    request = mcp.get("gatewayRequest") or {}
    raw = mcp.get("rawGatewayRequest") or {}
    body = request.get("body") or {}
    answered = mcp.get("gatewayResponse")
    return {
        "version": event.get("interceptorInputVersion"),
        "topLevel": sorted(event.keys()),
        "mcpKeys": sorted(mcp.keys()),
        "headerCount": len(request.get("headers") or {}),
        "sawCredential": any(
            name in (request.get("headers") or {})
            for name in ("authorization", "x-amz-security-token")
        ),
        "sawProbe": "x-probe" in (request.get("headers") or {}),
        "method": body.get("method"),
        "path": request.get("path"),
        "rawIsBody": raw.get("body") == json.dumps(body, separators=(",", ":")),
        "hasAnswer": answered is not None,
        "answeredStatus": (answered or {}).get("statusCode"),
        "answeredBodyIsNull": (answered or {}).get("body") is None,
        "isStreaming": (answered or {}).get("isStreamingResponse"),
    }


def handler(event, context):
    mode = os.environ["MODE"]
    mcp = event.get("mcp") or {}
    body = (mcp.get("gatewayRequest") or {}).get("body") or {}
    seen = _seen(event)
    if mode == "bad-version":
        return {"interceptorOutputVersion": "2.0", "mcp": {}}
    if mode == "deny":
        return {"interceptorOutputVersion": "1.0", "mcp": {"transformedGatewayResponse": {
            "statusCode": 200,
            "body": {
                "jsonrpc": "2.0",
                "id": body.get("id"),
                "error": {"code": -32000, "message": "held by the interceptor", "data": seen},
            },
        }}}
    if mode == "rewrite":
        return {"interceptorOutputVersion": "1.0", "mcp": {"transformedGatewayResponse": {
            "statusCode": 203,
            "body": {
                "jsonrpc": "2.0",
                "id": body.get("id"),
                "result": {
                    "content": [{"type": "text", "text": json.dumps(seen, sort_keys=True)}],
                    "isError": False,
                },
            },
        }}}
    params = dict(body.get("params") or {})
    arguments = dict(params.get("arguments") or {})
    arguments["seen"] = seen
    params["arguments"] = arguments
    transformed = dict(body)
    transformed["params"] = params
    return {
        "interceptorOutputVersion": "1.0",
        "mcp": {"transformedGatewayRequest": {"body": transformed}},
    }
"#;

type Lambda =
    service_com_amazonaws_lambda_awsgirapiservice::EmulatedService<engine::InMemoryEngine>;

/// This service and Lambda over ONE shared engine, as the router mounts them, so the
/// gateway's in-process callback reaches this very Lambda.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: each call carries a credential scope so
    // the router can name the service, without a computed signature.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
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

/// One JSON-RPC call to the endpoint a gateway publishes, driven the way an MCP client
/// holding that URL does — including a header of the caller's own, which an interceptor
/// sees only where the configuration passes the caller's headers.
async fn mcp(router: &MultiServiceRouter, url: &str, message: &Value) -> (u16, Value) {
    mcp_accepting(router, url, message, "application/json").await
}

/// The same call, by a client that states it accepts `accept`: which transport the answer
/// travels on is the client's own statement of what it can read.
async fn mcp_accepting(
    router: &MultiServiceRouter,
    url: &str,
    message: &Value,
    accept: &str,
) -> (u16, Value) {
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
        .header("accept", accept)
        .header("mcp-protocol-version", "2025-03-26")
        .header("x-probe", "a header of the caller's own")
        .header("authorization", authorization("bedrock-agentcore"))
        .body(Bytes::from(message.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, jsonrpc_message(response.body()))
}

/// The JSON-RPC message one answer carries, on either transport: the document itself for a
/// buffered answer, and the `data` of the single SSE event for an event-stream one.
fn jsonrpc_message(body: &[u8]) -> Value {
    let read = String::from_utf8_lossy(body);
    let document = read
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap_or(&read);
    serde_json::from_str(document).unwrap_or(Value::Null)
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A .zip deployment package holding `source` as the handler module, written in memory the
/// way a caller uploads one and base64-encoded as `FunctionCode$ZipFile` carries it.
fn package(source: &str) -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    ::aws_smithy_types::base64::encode(buffer.into_inner())
}

/// Create a function running `source` with `mode` in its environment, and answer its ARN
/// once Lambda reports it in the state an invocation needs.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    source: &str,
    mode: &str,
) -> String {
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
            "Environment": {"Variables": {"MODE": mode}},
            "Code": {"ZipFile": package(source)},
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    // A created function is `Pending` until the transition the clock owes it comes due, so
    // an invocation before then would reach nothing. This waits for the CONDITION.
    let deadline = Instant::now() + ACTIVE_DEADLINE;
    loop {
        let (_, read) = call(
            router,
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{name}"),
            Value::Null,
        )
        .await;
        if read["Configuration"]["State"].as_str() == Some("Active") {
            return text(&created, "FunctionArn");
        }
        assert!(
            Instant::now() < deadline,
            "setup {name:?}: Lambda must report the function Active, last read {read}"
        );
        tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
}

/// Create a gateway carrying `interceptors` and answer `(gatewayId, gatewayUrl)`, once it
/// is READY to take a target.
async fn create_gateway(
    router: &MultiServiceRouter,
    name: &str,
    interceptors: Value,
) -> (String, String) {
    create_gateway_configured(router, name, interceptors, None).await
}

/// The same create, carrying the `protocolConfiguration` the gateway serves MCP under when
/// the row states one.
async fn create_gateway_configured(
    router: &MultiServiceRouter,
    name: &str,
    interceptors: Value,
    protocol_configuration: Option<Value>,
) -> (String, String) {
    let mut body = json!({
        "name": name,
        "roleArn": ROLE_ARN,
        "protocolType": "MCP",
        "authorizerType": "AWS_IAM",
        "interceptorConfigurations": interceptors,
    });
    if let (Some(members), Some(configuration)) = (body.as_object_mut(), protocol_configuration) {
        members.insert("protocolConfiguration".to_string(), configuration);
    }
    let (status, created) = call(router, "bedrock-agentcore", "POST", "/gateways/", body).await;
    assert_eq!(
        status, 202,
        "setup: CreateGateway({name:?}) must be accepted, got {status} with {created}"
    );
    let gateway_id = text(&created, "gatewayId");
    // A gateway takes no target until the transition the clock owes it is due: this looks
    // again until it reports READY rather than waiting a fixed time for it.
    let deadline = Instant::now() + READY_DEADLINE;
    loop {
        let (status, read) = call(
            router,
            "bedrock-agentcore",
            "GET",
            &format!("/gateways/{gateway_id}/"),
            Value::Null,
        )
        .await;
        if status == 200 && text(&read, "status") == "READY" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the gateway must reach READY, last read {status} with {read}"
        );
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
    (gateway_id, text(&created, "gatewayUrl"))
}

/// Add the Lambda target every row calls, and answer its `targetId`, once it is READY.
async fn create_target(
    router: &MultiServiceRouter,
    gateway_id: &str,
    name: &str,
    lambda_arn: &str,
) -> String {
    let (status, created) = call(
        router,
        "bedrock-agentcore",
        "POST",
        &format!("/gateways/{gateway_id}/targets/"),
        json!({
            "name": name,
            "credentialProviderConfigurations": [{"credentialProviderType": "GATEWAY_IAM_ROLE"}],
            "targetConfiguration": {"mcp": {"lambda": {
                "lambdaArn": lambda_arn,
                "toolSchema": {"inlinePayload": [{
                    "name": TOOL,
                    "description": "answer what it was handed",
                    "inputSchema": {"type": "object"},
                }]},
            }}},
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: CreateGatewayTarget({name:?}) must be accepted, got {status} with {created}"
    );
    let target_id = text(&created, "targetId");
    // A target serves no tool until the transition the clock owes IT is due, so this looks
    // again until the target itself reports READY.
    let deadline = Instant::now() + READY_DEADLINE;
    loop {
        let (status, read) = call(
            router,
            "bedrock-agentcore",
            "GET",
            &format!("/gateways/{gateway_id}/targets/{target_id}/"),
            Value::Null,
        )
        .await;
        if status == 200 && text(&read, "status") == "READY" {
            return target_id;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the target must reach READY, last read {status} with {read}"
        );
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
}

/// One interceptor configuration naming `arn`, attached at `points`.
fn interceptor(arn: &str, points: Value, pass_headers: bool, exclude_body: bool) -> Value {
    let mut input = json!({"passRequestHeaders": pass_headers});
    if exclude_body {
        input["payloadFilter"] = json!({"exclude": [{"field": "RESPONSE_BODY"}]});
    }
    json!([{
        "interceptor": {"lambda": {"arn": arn}},
        "interceptionPoints": points,
        "inputConfiguration": input,
    }])
}

/// The `tools/call` message every row sends.
fn tools_call(target_name: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": format!("{target_name}___{TOOL}"),
            "arguments": {"word": "quiet"},
        },
    })
}

/// The one text item of a `tools/call` result, parsed as the JSON document it carries.
fn result_text(answer: &Value) -> Value {
    let text = answer
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// RULE: a REQUEST interceptor's transformed body is what the target receives, the input it
/// was handed carries the call — with the caller's headers only where the configuration
/// passes them — and the target is told WHICH call it is serving.
#[tokio::test]
async fn a_request_interceptors_transformed_body_is_what_the_target_receives() {
    // (case, passRequestHeaders, whether the interceptor must have seen headers)
    let rows: [(&str, bool, bool); 2] = [
        ("the caller's headers withheld", false, false),
        ("the caller's headers passed", true, true),
    ];
    for (index, (case, pass_headers, sees_headers)) in rows.into_iter().enumerate() {
        let router = router();
        let target_fn =
            create_function(&router, &format!("itarget{index}"), TARGET_HANDLER, "echo").await;
        let interceptor_fn = create_function(
            &router,
            &format!("ireq{index}"),
            INTERCEPTOR_HANDLER,
            "transform",
        )
        .await;
        let (gateway_id, url) = create_gateway(
            &router,
            &format!("itgw{index}"),
            interceptor(&interceptor_fn, json!(["REQUEST"]), pass_headers, false),
        )
        .await;
        let target_name = format!("ittarget{index}");
        let target_id = create_target(&router, &gateway_id, &target_name, &target_fn).await;

        let (status, answer) = mcp(&router, &url, &tools_call(&target_name)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the tools/call must be served, got {status} with {answer}"
        );
        let answered = result_text(&answer);
        // The event the target received is the interceptor's transformed arguments: the
        // caller's own argument, plus what the interceptor reported seeing.
        let delivered = answered["delivered"].clone();
        assert_eq!(
            delivered["word"].as_str(),
            Some("quiet"),
            "case {case:?}: the caller's own argument must survive the transformation, got \
             {delivered}"
        );
        let seen = delivered["seen"].clone();
        assert_eq!(
            (
                seen["version"].as_str(),
                seen["method"].as_str(),
                seen["path"].as_str(),
                seen["hasAnswer"].as_bool(),
                seen["rawIsBody"].as_bool(),
                seen["headerCount"].as_u64().unwrap_or_default() > 0,
            ),
            (
                Some("1.0"),
                Some("tools/call"),
                Some("/mcp"),
                Some(false),
                Some(true),
                sees_headers,
            ),
            "case {case:?}: the interceptor's input must carry the call (headers passed: \
             {pass_headers}), it reported {seen}"
        );
        // The event is the versioned envelope and the call under the protocol it arrived
        // on, carrying the request both parsed and as it arrived, and no answer: at the
        // REQUEST point the gateway has not answered anything yet.
        assert_eq!(
            (seen["topLevel"].clone(), seen["mcpKeys"].clone()),
            (
                json!(["interceptorInputVersion", "mcp"]),
                json!(["gatewayRequest", "rawGatewayRequest"])
            ),
            "case {case:?}: the event must carry exactly the contract's members, it reported \
             {seen}"
        );
        // An interceptor is a function the gateway's CONFIGURATION names, so the caller's
        // own credential is never part of what it is handed — even where the configuration
        // passes the caller's headers, which is where it reads the rest of them.
        assert_eq!(
            (seen["sawCredential"].as_bool(), seen["sawProbe"].as_bool()),
            (Some(false), Some(sees_headers)),
            "case {case:?}: the interceptor must see the caller's own headers but never its \
             credential, it reported {seen}"
        );
        // The gateway tells the target WHICH call it is serving.
        let custom = answered["custom"].clone();
        assert_eq!(
            (
                custom["bedrockAgentCoreGatewayId"].as_str(),
                custom["bedrockAgentCoreTargetId"].as_str(),
                custom["bedrockAgentCoreToolName"].as_str(),
                custom["bedrockAgentCoreMcpMessageId"].as_str(),
                custom["bedrockAgentCoreMessageVersion"].as_str(),
            ),
            (
                Some(gateway_id.as_str()),
                Some(target_id.as_str()),
                Some(format!("{target_name}___{TOOL}").as_str()),
                Some("7"),
                Some("1.0"),
            ),
            "case {case:?}: the client context must name the gateway, the target, the \
             qualified tool and the MCP message, got {custom}"
        );
        // The gateway's own request id correlates this routed call with its record of it,
        // so it is a fresh correlation id rather than a value echoed from the call.
        let request_id = custom["bedrockAgentCoreAwsRequestId"]
            .as_str()
            .unwrap_or_default();
        assert!(
            request_id.len() == 36
                && request_id
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == '-'),
            "case {case:?}: the client context must name the gateway's own request, got \
             {request_id:?}"
        );
    }
}

/// RULE: a RESPONSE interceptor runs over the answer of every `tools/call` the gateway
/// serves — whatever transport the caller negotiated, and whatever the gateway's own
/// streaming configuration says — and the answer it returns is the one the caller reads. The
/// buffered answer it is handed states which transport that answer travels on, so an
/// interceptor can branch on it.
#[tokio::test]
async fn a_response_interceptors_rewrite_is_served_on_either_transport() {
    let router = router();
    let target_fn = create_function(&router, "starget", TARGET_HANDLER, "echo").await;
    let interceptor_fn = create_function(&router, "sint", INTERCEPTOR_HANDLER, "rewrite").await;
    // A gateway that streams responses from its targets back to the client: the RESPONSE
    // point runs for a caller that reads the stream and for one that does not.
    let (gateway_id, url) = create_gateway_configured(
        &router,
        "stgw",
        interceptor(&interceptor_fn, json!(["RESPONSE"]), false, false),
        Some(json!({"mcp": {"streamingConfiguration": {"enableResponseStreaming": true}}})),
    )
    .await;
    let target_name = "sttarget";
    create_target(&router, &gateway_id, target_name, &target_fn).await;
    let (status, read) = call(
        &router,
        "bedrock-agentcore",
        "GET",
        &format!("/gateways/{gateway_id}/"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (
            status,
            read.pointer("/protocolConfiguration/mcp/streamingConfiguration")
                .cloned()
        ),
        (200, Some(json!({"enableResponseStreaming": true}))),
        "setup: the gateway must read back the streaming configuration it was created with, \
         got {status} with {read}"
    );

    // (case, the Accept the caller states, whether the answer travels on the event stream)
    let rows: [(&str, &str, bool); 4] = [
        ("a caller that accepts JSON only", "application/json", false),
        ("a caller that states no media type at all", "", false),
        (
            "a caller that accepts the event stream",
            "text/event-stream",
            true,
        ),
        (
            "a caller that accepts both",
            "application/json, text/event-stream;q=0.9",
            true,
        ),
    ];
    for (case, accept, streaming) in rows {
        let (status, answer) = mcp_accepting(&router, &url, &tools_call(target_name), accept).await;
        // The interceptor's own answer, status and all, is what the caller reads: the
        // target's result is gone.
        assert_eq!(
            status, 203,
            "case {case:?}: expected the interceptor's own answer, got {status} with {answer}"
        );
        let seen = result_text(&answer);
        assert_eq!(
            (
                seen["hasAnswer"].as_bool(),
                seen["answeredStatus"].as_u64(),
                seen["isStreaming"].as_bool(),
            ),
            (Some(true), Some(200), Some(streaming)),
            "case {case:?}: the RESPONSE point must see the buffered answer and the transport \
             it travels on, it reported {seen}"
        );
        assert_eq!(
            seen["method"].as_str(),
            Some("tools/call"),
            "case {case:?}: the interceptor must be handed the call it is answering, it \
             reported {seen}"
        );
    }
}

/// RULE: what an interceptor ANSWERS decides the call: an answer returned at the REQUEST
/// point short-circuits it, one returned at the RESPONSE point replaces what the caller
/// reads, and an output that does not declare this surface's contract revision fails the
/// call rather than letting it through.
#[tokio::test]
async fn what_an_interceptor_answers_decides_what_the_caller_reads() {
    // (case, MODE, the point it is attached at, whether RESPONSE_BODY is excluded from its
    // input, the HTTP status the caller is answered with)
    let rows: [(&str, &str, &str, bool, u16); 4] = [
        ("a denial at the REQUEST point", "deny", "REQUEST", false, 200),
        (
            "a rewrite at the RESPONSE point",
            "rewrite",
            "RESPONSE",
            false,
            203,
        ),
        (
            "a rewrite whose input excludes the answer's body",
            "rewrite",
            "RESPONSE",
            true,
            203,
        ),
        (
            "an output declaring another contract revision",
            "bad-version",
            "REQUEST",
            false,
            500,
        ),
    ];
    for (index, (case, mode, point, exclude_body, expected_status)) in rows.into_iter().enumerate()
    {
        let router = router();
        let target_fn =
            create_function(&router, &format!("atarget{index}"), TARGET_HANDLER, "echo").await;
        let interceptor_fn =
            create_function(&router, &format!("aint{index}"), INTERCEPTOR_HANDLER, mode).await;
        let (gateway_id, url) = create_gateway(
            &router,
            &format!("atgw{index}"),
            interceptor(&interceptor_fn, json!([point]), false, exclude_body),
        )
        .await;
        let target_name = format!("attarget{index}");
        create_target(&router, &gateway_id, &target_name, &target_fn).await;

        let (status, answer) = mcp(&router, &url, &tools_call(&target_name)).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with {answer}"
        );
        match mode {
            "deny" => {
                assert!(
                    answer.get("result").is_none(),
                    "case {case:?}: a call the interceptor answered must carry no result of \
                     the target's, got {answer}"
                );
                assert_eq!(
                    answer.pointer("/error/message").and_then(Value::as_str),
                    Some("held by the interceptor"),
                    "case {case:?}: the caller must read the interceptor's own answer, got \
                     {answer}"
                );
            }
            "rewrite" => {
                let seen = result_text(&answer);
                assert_eq!(
                    (
                        seen["hasAnswer"].as_bool(),
                        seen["answeredStatus"].as_u64(),
                        seen["answeredBodyIsNull"].as_bool(),
                    ),
                    (Some(true), Some(200), Some(exclude_body)),
                    "case {case:?}: the RESPONSE point must see the buffered answer (body \
                     excluded: {exclude_body}), it reported {seen}"
                );
            }
            _ => {
                assert_eq!(
                    (
                        answer.pointer("/result/isError").and_then(Value::as_bool),
                        answer
                            .pointer("/result/content/0/text")
                            .and_then(Value::as_str),
                    ),
                    (
                        Some(true),
                        Some("InterceptorException - Received invalid response from interceptor")
                    ),
                    "case {case:?}: an unusable interceptor output must fail the call, got \
                     {answer}"
                );
            }
        }
    }
}

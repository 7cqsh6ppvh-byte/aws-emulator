// SPDX-License-Identifier: CC0-1.0

//! The TOOL NAME a gateway delivers to the Lambda target it routes a `tools/call` to.
//!
//! THE RULE: a gateway aggregates a Lambda target's declared tools under
//! `<targetName>___<toolName>` — the only name it advertises and the only name a caller can
//! invoke — and the client context it invokes the function with carries THAT name in
//! `bedrockAgentCoreToolName`, beside the gateway and the target that routed the call. A
//! function serving several targets' identically named tools therefore tells the calls
//! apart, and code that splits the delivered name on the separator finds it.
//!
//! The rows span what the rule generalises over: the form of the target name (a plain one, a
//! hyphenated one carrying digits, a single-character one), the form of the tool name
//! (camel case, upper case, one carrying an underscore, one carrying the separator itself),
//! how many tools one target declares, and two targets declaring the SAME tool name behind
//! ONE function.
//!
//! Sources: `smithy_query(query="shape", shape="TargetName,ToolDefinition")` for the target
//! name's grammar (`^([0-9a-zA-Z][-]?){1,100}$`, so a target name carries no underscore) and
//! for the `name` a target's `toolSchema.inlinePayload` declares each tool under.
//!
//! Lambda is mounted beside this service here, because the delivered name is only observable
//! if the target function really runs: the function below is created through Lambda's own API
//! and invoked through the gateway's in-process callback into this same router.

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

/// The separator a gateway qualifies an aggregated tool name with.
const SEPARATOR: &str = "___";

/// How long the setup waits for a clock-owed transition (a created function reaching the
/// state an invocation needs, a gateway or a target reaching `READY`) to be due, and how
/// long it waits between two looks. Generous: it waits for the CONDITION, so it finishes as
/// soon as the transition is due.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
/// See [`SETTLE_DEADLINE`].
const SETTLE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The handler every target of this suite runs: it answers the event it was handed and the
/// custom values of the client context it was invoked with, so one call shows both what the
/// gateway delivered and what it said about the call.
const TARGET_HANDLER: &str = r#"
def handler(event, context):
    client = getattr(context, "client_context", None)
    custom = getattr(client, "custom", None) if client is not None else None
    return {"delivered": event, "custom": custom or {}}
"#;

/// One target of this suite: the name it is created under and the tools it declares.
struct TargetCase {
    name: &'static str,
    tools: &'static [&'static str],
}

/// The targets every test here creates, all behind ONE function.
const TARGETS: &[TargetCase] = &[
    TargetCase {
        name: "parcels",
        tools: &["describeParcel", "deep___tool"],
    },
    // A hyphenated name carrying digits, declaring the SAME tool name as the first target:
    // the one function serves both, and only the delivered qualified name tells them apart.
    TargetCase {
        name: "parcels-eu2",
        tools: &["describeParcel"],
    },
    TargetCase {
        name: "p",
        tools: &["describe_parcel", "SHIP"],
    },
];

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
/// holding that URL does.
async fn mcp(router: &MultiServiceRouter, url: &str, message: &Value) -> (u16, Value) {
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
        .header("mcp-protocol-version", "2025-03-26")
        .header("authorization", authorization("bedrock-agentcore"))
        .body(Bytes::from(message.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let read = String::from_utf8_lossy(response.body());
    let document = read
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap_or(&read);
    (status, serde_json::from_str(document).unwrap_or(Value::Null))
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

/// Look again until `ready` holds of what `read` answers, or the deadline passes. Waits for
/// the CONDITION rather than for a fixed time.
async fn settled<F>(
    router: &MultiServiceRouter,
    what: &str,
    read: (&str, String),
    ready: F,
) -> Value
where
    F: Fn(&Value) -> bool,
{
    let (signing_name, uri) = read;
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(router, signing_name, "GET", &uri, Value::Null).await;
        if status == 200 && ready(&body) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "setup: {what} must settle, last read {status} with {body}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// Create the one function every target of this suite is backed by, and answer its ARN once
/// Lambda reports it in the state an invocation needs.
async fn create_function(router: &MultiServiceRouter, name: &str) -> String {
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
            "Code": {"ZipFile": package(TARGET_HANDLER)},
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    settled(
        router,
        &format!("the function {name:?}"),
        ("lambda", format!("/2015-03-31/functions/{name}")),
        |read| read["Configuration"]["State"].as_str() == Some("Active"),
    )
    .await;
    text(&created, "FunctionArn")
}

/// Create a gateway and answer `(gatewayId, gatewayUrl)`, once it is `READY` to take a
/// target.
async fn create_gateway(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let (status, created) = call(
        router,
        "bedrock-agentcore",
        "POST",
        "/gateways/",
        json!({
            "name": name,
            "roleArn": ROLE_ARN,
            "protocolType": "MCP",
            "authorizerType": "AWS_IAM",
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: CreateGateway({name:?}) must be accepted, got {status} with {created}"
    );
    let gateway_id = text(&created, "gatewayId");
    settled(
        router,
        "the gateway",
        ("bedrock-agentcore", format!("/gateways/{gateway_id}/")),
        |read| text(read, "status") == "READY",
    )
    .await;
    (gateway_id, text(&created, "gatewayUrl"))
}

/// Create one Lambda target declaring `case`'s tools inline, and answer its `targetId`.
async fn create_target(
    router: &MultiServiceRouter,
    gateway_id: &str,
    case: &TargetCase,
    lambda_arn: &str,
) -> String {
    let tools: Vec<Value> = case
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool,
                "description": "answer what it was handed",
                "inputSchema": {"type": "object", "properties": {"ref": {"type": "string"}}},
            })
        })
        .collect();
    let name = case.name;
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
                "toolSchema": {"inlinePayload": tools},
            }}},
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: CreateGatewayTarget({name:?}) must be accepted, got {status} with {created}"
    );
    text(&created, "targetId")
}

/// A gateway serving [`TARGETS`], all behind one function: the gateway's id, its published
/// URL and the `targetId` of each target, in the order [`TARGETS`] declares them.
async fn serving_gateway(
    router: &MultiServiceRouter,
    suffix: &str,
) -> (String, String, Vec<String>) {
    let lambda_arn = create_function(router, &format!("tools{suffix}")).await;
    let (gateway_id, url) = create_gateway(router, &format!("toolgw{suffix}")).await;
    let mut target_ids = Vec::new();
    for case in TARGETS {
        target_ids.push(create_target(router, &gateway_id, case, &lambda_arn).await);
    }
    // Every target is created before any is waited on, so the transitions the clock owes
    // them run together rather than one after another.
    for (case, target_id) in TARGETS.iter().zip(&target_ids) {
        settled(
            router,
            &format!("the target {:?}", case.name),
            (
                "bedrock-agentcore",
                format!("/gateways/{gateway_id}/targets/{target_id}/"),
            ),
            |read| text(read, "status") == "READY",
        )
        .await;
    }
    (gateway_id, url, target_ids)
}

/// The `(target, tool, qualified name)` of every tool the suite's targets declare.
fn rows() -> Vec<(&'static TargetCase, &'static str, String)> {
    TARGETS
        .iter()
        .flat_map(|case| {
            case.tools
                .iter()
                .map(move |tool| (case, *tool, format!("{}{SEPARATOR}{tool}", case.name)))
        })
        .collect()
}

/// A JSON-RPC `tools/call` of `name`.
fn tools_call(id: u64, name: &str, reference: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": name, "arguments": {"ref": reference}},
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

/// RULE: the client context of a Lambda target's invocation carries the QUALIFIED tool name
/// the caller invoked — `<targetName>___<toolName>`, whatever the two names look like — so
/// one function behind several targets tells the calls apart, beside the gateway and target
/// that routed each one and the id of the MCP message it arrived as.
#[tokio::test]
async fn the_client_context_carries_the_qualified_tool_name_the_caller_invoked() {
    let router = router();
    let (gateway_id, url, target_ids) = serving_gateway(&router, "a").await;

    for (index, (case, tool, qualified)) in rows().into_iter().enumerate() {
        let id = 100 + index as u64;
        let reference = format!("call-{index}");
        let (status, answer) = mcp(&router, &url, &tools_call(id, &qualified, &reference)).await;
        assert_eq!(
            status, 200,
            "case {qualified:?}: the tools/call must be served, got {status} with {answer}"
        );
        let answered = result_text(&answer);
        assert_eq!(
            answered["delivered"],
            json!({"ref": reference}),
            "case {qualified:?}: the event must be the call's own arguments, got {answered}"
        );
        let custom = answered["custom"].clone();
        let target_id = TARGETS
            .iter()
            .position(|declared| declared.name == case.name)
            .and_then(|at| target_ids.get(at))
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            (
                custom["bedrockAgentCoreToolName"].as_str(),
                custom["bedrockAgentCoreGatewayId"].as_str(),
                custom["bedrockAgentCoreTargetId"].as_str(),
                custom["bedrockAgentCoreMcpMessageId"].as_str(),
                custom["bedrockAgentCoreMessageVersion"].as_str(),
            ),
            (
                Some(qualified.as_str()),
                Some(gateway_id.as_str()),
                Some(target_id.as_str()),
                Some(id.to_string().as_str()),
                Some("1.0"),
            ),
            "case {qualified:?}: the delivered client context must name the qualified tool \
             (bare name {tool:?}), the gateway, the target and the MCP message, got {custom}"
        );
        // The delivered name carries the separator, so a handler that splits it on the
        // separator finds the target it was routed by and the tool its own schema declares.
        let split = custom["bedrockAgentCoreToolName"]
            .as_str()
            .unwrap_or_default()
            .split_once(SEPARATOR);
        assert_eq!(
            split,
            Some((case.name, tool)),
            "case {qualified:?}: the delivered name must split on the separator into the \
             target and the tool, got {split:?}"
        );
    }
}

/// RULE, from the other side: the qualified name is the ONLY name of such a tool — it is
/// what `tools/list` advertises, and a call naming the schema's bare tool name reaches no
/// tool at all, so the function is never invoked for it.
#[tokio::test]
async fn only_the_qualified_name_is_advertised_and_callable() {
    let router = router();
    let (_, url, _) = serving_gateway(&router, "b").await;

    let (status, listed) = mcp(
        &router,
        &url,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"tools/list\": the listing must be served, got {status} with {listed}"
    );
    let mut advertised: Vec<String> = listed["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|tool| text(tool, "name"))
        .collect();
    advertised.sort();
    let mut expected: Vec<String> = rows().into_iter().map(|(_, _, name)| name).collect();
    expected.sort();
    assert_eq!(
        advertised, expected,
        "case \"tools/list\": the gateway must advertise every tool under its qualified name \
         and under no other, got {advertised:?}"
    );

    for (index, (_, tool, qualified)) in rows().into_iter().enumerate() {
        let id = 200 + index as u64;
        let (status, answer) = mcp(&router, &url, &tools_call(id, tool, "bare")).await;
        assert_eq!(
            (
                status,
                answer.pointer("/error/code").cloned(),
                answer
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                answer.pointer("/result").is_some(),
            ),
            (
                200,
                Some(json!(-32602)),
                format!("Unknown tool: {tool}"),
                false,
            ),
            "case {tool:?}: the bare name of {qualified:?} must reach no tool, got {answer}"
        );
    }
}

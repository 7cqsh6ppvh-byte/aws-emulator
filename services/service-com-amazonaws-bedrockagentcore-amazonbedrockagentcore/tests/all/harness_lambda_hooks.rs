// SPDX-License-Identifier: CC0-1.0

//! The LIFECYCLE HOOKS of a harness, driven end to end across the components that own the
//! three halves of one invocation: the AgentCore CONTROL plane holds the harness and the
//! hooks configured on it, AWS Lambda owns the functions those hooks invoke, and this
//! plane's `InvokeHarness` applies them and frames what they decided.
//!
//! Three rules, read off the model rather than off any one recorded request
//! (`smithy_query(query="shape", shape="HarnessHookEvent,HarnessHookDecision,\
//! HarnessHookEventType,HarnessStopReason,InvokeHarnessStreamOutput")` and
//! `smithy_query(query="shape", shape="HarnessHookLambdaTarget,HarnessHookFailureMode")`
//! on the control plane's model for the target's `failureMode` and its documented default):
//!
//! 1. EVERY HOOK OF A POINT FIRES, AND EVERY DECISION IS REPORTED. The hooks attached to one
//!    point of the agent loop are all invoked, and each applied decision is one `hookEvent`
//!    of the stream carrying the hook's name, the point it was attached to, the decision and
//!    the reason. The decision is the one the target STATED; a target that states neither of
//!    the two the model declares is settled by its own `failureMode`.
//! 2. A DENY STOPS WHAT IT WAS ASKED ABOUT. One deny among the hooks of `before_invocation`
//!    stops the turn on the `hook_stopped` stop reason, whatever the others answered; one
//!    among the hooks of `before_tool_call` skips the tool the turn asked for while the loop
//!    carries on.
//! 3. THE EVENT CARRIES WHAT THE HOOK DECIDES ON. The functions here answer with a reason
//!    built out of their OWN event — the conversation for a hook of the invocation, the tool
//!    request for a hook of a tool call, and the POINT of the loop the event was raised at —
//!    so a reason that comes back empty is an event that carried neither.

use std::io::Write;
use std::sync::Arc;

use aws_smithy_eventstream::frame::read_message_from;
use aws_smithy_types::event_stream::HeaderValue;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern, for every service here.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/harness-exec";

/// The session every invocation runs in: `SessionId` is `@length(33..100)` with
/// `@pattern(^[a-zA-Z0-9][a-zA-Z0-9-_]*$)`.
const RUNTIME_SESSION: &str = "harness-hooks-session-0000000000001";

/// The prompt every invocation carries. The hook functions answer with it, so a reason that
/// does not carry it is an event that did not carry the conversation.
pub(crate) const PROMPT: &str = "look up the code for the dock";

/// The tool the harness registers.
const TOOL_NAME: &str = "lookup_code";

/// The Lambda runtime and handler the hook functions are deployed with.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "index.handler";

/// `HarnessStopReason` members this suite asserts.
pub(crate) const STOP_END_TURN: &str = "end_turn";
/// See [`STOP_END_TURN`].
pub(crate) const STOP_TOOL_USE: &str = "tool_use";
/// See [`STOP_END_TURN`].
pub(crate) const STOP_TOOL_RESULT: &str = "tool_result";
/// See [`STOP_END_TURN`].
pub(crate) const STOP_HOOK_STOPPED: &str = "hook_stopped";

/// The reason reported for a decision a target's `failureMode` settled rather than the
/// target itself.
const FAILURE_MODE_REASON: &str = "The hook target did not return a valid decision.";

/// The media type an event-stream answer carries.
const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// How long the setup waits for a created function to reach the state an invocation needs,
/// and how long it waits between two looks. Generous: the setup waits for the CONDITION, so
/// it finishes as soon as the transition the clock owes is due.
const ACTIVE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
/// See [`ACTIVE_DEADLINE`].
const ACTIVE_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// A hook function stating `decision`, whose reason is built from the CONVERSATION its own
/// event carried.
fn invocation_hook_source(decision: &str) -> String {
    format!(
        "def handler(event, context):\n\
         \x20   said = \"\"\n\
         \x20   held = (event.get(\"context\") or {{}}).get(\"messages\") or []\n\
         \x20   for message in held:\n\
         \x20       for block in message.get(\"content\") or []:\n\
         \x20           said = said + (block.get(\"text\") or \"\")\n\
         \x20   return {{\"decision\": \"{decision}\", \"reason\": \"seen:\" + said}}\n"
    )
}

/// A hook function stating a decision the model does not declare, so the target's
/// `failureMode` settles what is applied.
const UNREADABLE_HOOK_SOURCE: &str =
    "def handler(event, context):\n    return {\"decision\": \"maybe\"}\n";

/// A hook function whose reason is the POINT its own event names, the way a function serving
/// several points branches on it: a reason carrying `None` is an event that named no point.
const POINT_HOOK_SOURCE: &str = "def handler(event, context):\n\
     \x20   return {\"decision\": \"allow\", \"reason\": \"point:\" + str(event.get(\"event\"))}\n";

/// A hook function stating `decision`, whose reason is built from the TOOL CALL its own
/// event said it was being asked about: the point of the loop, the tool proposed, the kind
/// of tool it is, the id the request was issued under and the names of the arguments it
/// carries, joined. A segment that comes back as Python's `None` is a member the event did
/// not carry, so this is a per-tool policy's view of the call it is deciding.
fn tool_hook_source(decision: &str) -> String {
    format!(
        "def handler(event, context):\n\
         \x20   ctx = event.get(\"context\") or {{}}\n\
         \x20   held = [str(event.get(\"event\")), str(ctx.get(\"toolName\")),\n\
         \x20           str(ctx.get(\"toolType\")), str(ctx.get(\"toolUseId\")),\n\
         \x20           \",\".join(sorted((ctx.get(\"toolInput\") or {{}}).keys()))]\n\
         \x20   return {{\"decision\": \"{decision}\", \"reason\": \"|\".join(held)}}\n"
    )
}

/// The reason [`tool_hook_source`] builds out of the event it was handed, for a hook raised
/// at `point` about a call to the tool `name` of kind `tool_type`, issued under
/// `tool_use_id` and carrying the arguments `arguments` (their names, comma-separated).
fn tool_hook_reason(
    point: &str,
    name: &str,
    tool_type: &str,
    tool_use_id: &str,
    arguments: &str,
) -> String {
    format!("{point}|{name}|{tool_type}|{tool_use_id}|{arguments}")
}

type Control =
    service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService<
        engine::InMemoryEngine,
    >;
type Data = service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore::EmulatedService<
    engine::InMemoryEngine,
>;
type Lambda =
    service_com_amazonaws_lambda_awsgirapiservice::EmulatedService<engine::InMemoryEngine>;

/// The three services over ONE shared engine, as the router mounts them.
pub(crate) fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Data::new(Arc::clone(&engine)));
    router.register_service(Lambda::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`. The
/// signature is never checked here: the router runs with request authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One call to the service whose signing name is `signing_name`: the status, the media type
/// and the body as they arrived.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (u16, String, Vec<u8>) {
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
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let media = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    (
        response.status().as_u16(),
        media,
        response.body().to_vec(),
    )
}

/// One call whose answer is a JSON document.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let (status, _, raw) = send(router, signing_name, method, uri, &[], body).await;
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Percent-encode one `@httpQuery` value the way an AWS SDK does, so an ARN's `:` and `/`
/// reach the server as part of the value.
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

/// Create a Lambda function whose handler is `source`, and answer the ARN Lambda minted —
/// once the function has reached the state an invocation needs.
pub(crate) async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    source: &str,
) -> String {
    let (status, created) = call(
        router,
        "lambda",
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE_ARN,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Code": {"ZipFile": package(source)},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    await_active(router, name).await;
    created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: the create reports a FunctionArn, got {created}"))
        .to_string()
}

/// Wait until Lambda reports `name` in the state an invocation needs.
///
/// A created function is `Pending` until the transition the clock owes it comes due, so a
/// hook invoked before then would reach nothing. This waits for the CONDITION — looking
/// again until the state is `Active` or a generous deadline passes — rather than for a
/// fixed time, so it finishes as soon as the transition is due.
async fn await_active(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVE_DEADLINE;
    loop {
        let (status, read) = call(
            router,
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{name}"),
            None,
        )
        .await;
        let state = read["Configuration"]["State"].as_str().unwrap_or_default();
        if status == 200 && state == "Active" {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "setup {name:?}: expected Lambda to report the function Active, got {status} \
             ({state:?})"
        );
        ::tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
}

/// A `lambda` hook target invoking `arn`, carrying `failure_mode` when the row states one.
pub(crate) fn lambda_target(arn: &str, failure_mode: Option<&str>) -> Value {
    let mut target = json!({"arn": arn});
    if let (Some(members), Some(mode)) = (target.as_object_mut(), failure_mode) {
        members.insert("failureMode".to_string(), json!(mode));
    }
    json!({"lambda": target})
}

/// A hook of `event` named `name`, pointed at the target `target`.
pub(crate) fn hook(event: &str, name: &str, target: Value) -> Value {
    json!({event: {"name": name, "target": target}})
}

/// The inline-function tool a harness registers.
pub(crate) fn registered_tool() -> Value {
    registered_tool_of("inline_function", TOOL_NAME)
}

/// One tool a harness registers: the KIND it is (`HarnessTool$type`, a `HarnessToolType`
/// member), the name it is registered under, and the configuration
/// `HarnessToolConfiguration` holds for that kind.
pub(crate) fn registered_tool_of(tool_type: &str, name: &str) -> Value {
    let config = match tool_type {
        // `HarnessInlineFunctionConfig`, whose `description` and `inputSchema` are both
        // `@required`; the schema is what a request's arguments instantiate.
        "inline_function" => json!({"inlineFunction": {
            "description": "look up a station code",
            "inputSchema": {
                "type": "object",
                "properties": {"station": {"type": "string"}},
                "required": ["station"],
            },
        }}),
        // `HarnessAgentCoreGatewayConfig$gatewayArn` is `@required`, inside `GatewayArn`'s
        // own pattern.
        "agentcore_gateway" => json!({"agentCoreGateway": {
            "gatewayArn":
                format!("arn:aws:bedrock-agentcore:{REGION}:000000000000:gateway/station-0123456789"),
        }}),
        // `HarnessRemoteMcpConfig$url` is `@required`.
        "remote_mcp" => json!({"remoteMcp": {"url": "https://mcp.example.test/mcp"}}),
        other => panic!("the suite configures no {other:?} tool"),
    };
    json!({"type": tool_type, "name": name, "config": config})
}

/// Create a harness carrying `hooks`, and `tools` when the row registers any; answer its
/// `harnessArn`.
pub(crate) async fn create_harness(
    router: &MultiServiceRouter,
    name: &str,
    hooks: Value,
    tools: Option<Value>,
) -> String {
    let mut body = json!({
        "harnessName": name,
        "executionRoleArn": ROLE_ARN,
        "model": {"bedrockModelConfig": {"modelId": "amazon.nova-pro-v1:0"}},
        "hooks": hooks,
    });
    if let (Some(members), Some(tools)) = (body.as_object_mut(), tools) {
        members.insert("tools".to_string(), tools);
    }
    let (status, created) = call(router, "bedrock-agentcore", "POST", "/harnesses", Some(body)).await;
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

/// One frame of the stream an invocation served: its event type and its payload.
pub(crate) type Frame = (String, Value);

/// `InvokeHarness` over `messages`, answering the frames of the stream it served.
pub(crate) async fn invoke_harness(
    router: &MultiServiceRouter,
    case: &str,
    harness_arn: &str,
    messages: Value,
) -> Vec<Frame> {
    let uri = format!("/harnesses/invoke?harnessArn={}", label(harness_arn));
    let (status, media, body) = send(
        router,
        "bedrock-agentcore",
        "POST",
        &uri,
        &[(
            "X-Amzn-Bedrock-AgentCore-Runtime-Session-Id",
            RUNTIME_SESSION,
        )],
        Some(json!({"messages": messages})),
    )
    .await;
    assert_eq!(
        (status, media.as_str()),
        (200, EVENT_STREAM),
        "case {case:?}: expected an event-stream answer from InvokeHarness, got {status} \
         ({media:?}) with {:?}",
        String::from_utf8_lossy(&body)
    );
    decode_frames(case, &body)
}

/// Decode an event-stream body with the maintained decoder this crate declares, asserting
/// the frame headers an SDK decoder requires.
fn decode_frames(case: &str, body: &[u8]) -> Vec<Frame> {
    let mut buffer = Bytes::copy_from_slice(body);
    let mut frames = Vec::new();
    while !buffer.is_empty() {
        let message = read_message_from(&mut buffer).unwrap_or_else(|error| {
            panic!("case {case:?}: the body must decode as event-stream frames: {error}")
        });
        let header = |name: &str| {
            message
                .headers()
                .iter()
                .find(|header| header.name().as_str() == name)
                .map(|header| match header.value() {
                    HeaderValue::String(value) => value.as_str().to_string(),
                    other => format!("{other:?}"),
                })
        };
        assert_eq!(
            header(":message-type").as_deref(),
            Some("event"),
            "case {case:?}: a response frame must be an event, got {:?}",
            header(":message-type")
        );
        let event_type = header(":event-type")
            .unwrap_or_else(|| panic!("case {case:?}: a response frame named no :event-type"));
        let payload: Value = serde_json::from_slice(message.payload()).unwrap_or_else(|error| {
            panic!("case {case:?}: the {event_type} payload must be JSON: {error}")
        });
        frames.push((event_type, payload));
    }
    frames
}

/// The conversation an invocation carries: one user turn stating [`PROMPT`].
pub(crate) fn conversation() -> Value {
    json!([{"role": "user", "content": [{"text": PROMPT}]}])
}

/// The `(name, type, decision, reason)` of every `hookEvent` the stream carried, in order.
pub(crate) fn hook_events(frames: &[Frame]) -> Vec<(String, String, String, String)> {
    frames
        .iter()
        .filter(|(event_type, _)| event_type == "hookEvent")
        .map(|(_, payload)| {
            let member = |name: &str| payload[name].as_str().unwrap_or_default().to_string();
            (
                member("name"),
                member("type"),
                member("decision"),
                member("reason"),
            )
        })
        .collect()
}

/// The stop reason of every `messageStop` the stream carried, in order.
pub(crate) fn stop_reasons(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|(event_type, _)| event_type == "messageStop")
        .map(|(_, payload)| {
            payload["stopReason"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The kinds of event the stream carried, in order.
pub(crate) fn event_kinds(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .map(|(event_type, _)| event_type.clone())
        .collect()
}

/// The TOOL REQUEST the turn made, as the block that opened carries it, or `Null` for a
/// turn that asked for no tool.
fn requested_tool_use(frames: &[Frame]) -> Value {
    frames
        .iter()
        .find(|(event_type, payload)| {
            event_type == "contentBlockStart" && !payload["start"]["toolUse"].is_null()
        })
        .map(|(_, payload)| payload["start"]["toolUse"].clone())
        .unwrap_or(Value::Null)
}

/// RULES 1-3 over the hooks of `before_invocation`: every hook fires, every applied decision
/// is reported with the reason its own event let the target build, and one deny stops the
/// turn.
#[tokio::test]
async fn every_invocation_hook_fires_and_its_decision_is_reported() {
    let router = router();
    let allowing = create_function(&router, "allowing-hook", &invocation_hook_source("allow")).await;
    let denying = create_function(&router, "denying-hook", &invocation_hook_source("deny")).await;
    let unreadable = create_function(&router, "unreadable-hook", UNREADABLE_HOOK_SOURCE).await;

    /// One row: the case, the hooks configured, the decisions expected and the stop reason.
    type Row = (
        &'static str,
        Value,
        Vec<(&'static str, &'static str, String)>,
        &'static str,
    );

    // The reason a hook that read its own event answers with.
    let seen = format!("seen:{PROMPT}");
    // The rows span the class the rule generalises over: which decision a target states,
    // how many hooks one point carries, where the deny sits among them, and what settles a
    // target that states no decision at all — its `failureMode`, in both its values.
    let rows: Vec<Row> = vec![
        (
            "one hook allowing",
            json!([hook("beforeInvocation", "screen", lambda_target(&allowing, None))]),
            vec![("screen", "allow", seen.clone())],
            STOP_END_TURN,
        ),
        (
            "one hook denying",
            json!([hook("beforeInvocation", "screen", lambda_target(&denying, None))]),
            vec![("screen", "deny", seen.clone())],
            STOP_HOOK_STOPPED,
        ),
        (
            "a deny after an allow",
            json!([
                hook("beforeInvocation", "first", lambda_target(&allowing, None)),
                hook("beforeInvocation", "second", lambda_target(&denying, None)),
            ]),
            vec![
                ("first", "allow", seen.clone()),
                ("second", "deny", seen.clone()),
            ],
            STOP_HOOK_STOPPED,
        ),
        (
            "a deny before an allow",
            json!([
                hook("beforeInvocation", "first", lambda_target(&denying, None)),
                hook("beforeInvocation", "second", lambda_target(&allowing, None)),
            ]),
            vec![
                ("first", "deny", seen.clone()),
                ("second", "allow", seen.clone()),
            ],
            STOP_HOOK_STOPPED,
        ),
        (
            "a target stating no decision, under the documented default failure mode",
            json!([hook(
                "beforeInvocation",
                "screen",
                lambda_target(&unreadable, None)
            )]),
            vec![("screen", "deny", FAILURE_MODE_REASON.to_string())],
            STOP_HOOK_STOPPED,
        ),
        (
            "a target stating no decision, under a failure mode that continues",
            json!([hook(
                "beforeInvocation",
                "screen",
                lambda_target(&unreadable, Some("allow"))
            )]),
            vec![("screen", "allow", FAILURE_MODE_REASON.to_string())],
            STOP_END_TURN,
        ),
    ];
    for (index, (case, hooks, expected, stop)) in rows.into_iter().enumerate() {
        let harness = create_harness(&router, &format!("hooked{index}"), hooks, None).await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let kinds = event_kinds(&frames);
        let reported = hook_events(&frames);
        let wanted: Vec<(String, String, String, String)> = expected
            .iter()
            .map(|(name, decision, reason)| {
                (
                    (*name).to_string(),
                    "before_invocation".to_string(),
                    (*decision).to_string(),
                    reason.clone(),
                )
            })
            .collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected {wanted:?}, got {reported:?} from the event kinds {kinds:?}"
        );
        assert_eq!(
            stop_reasons(&frames),
            vec![stop.to_string()],
            "case {case:?}: expected the turn to end on {stop:?}, got the event kinds {kinds:?}"
        );
        // Every reported decision is identified: `HarnessHookEvent$hookEventId` is
        // `@required` and a version-4 UUID, and no two events of one invocation share one.
        let ids: Vec<String> = frames
            .iter()
            .filter(|(event_type, _)| event_type == "hookEvent")
            .map(|(_, payload)| {
                payload["hookEventId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let mut distinct = ids.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            ids.len(),
            "case {case:?}: expected one id per reported decision, got {ids:?}"
        );
        for id in &ids {
            assert!(
                id.len() == 36 && id.split('-').map(str::len).eq([8, 4, 4, 4, 12]),
                "case {case:?}: expected a UUID hookEventId, got {id:?}"
            );
        }
        // A stopped turn serves no content at all; a turn that ran serves its text.
        assert_eq!(
            kinds.contains(&"contentBlockDelta".to_string()),
            stop != STOP_HOOK_STOPPED,
            "case {case:?}: expected content only for a turn no hook stopped, got the event \
             kinds {kinds:?}"
        );
    }
}

/// RULE 3, on the POINT of the agent loop: the event a hook target is handed names the point
/// it was raised at, so ONE function attached to several points can tell them apart — and the
/// point it names is the point the `hookEvent` reporting its decision is reported under.
///
/// One function, attached to BOTH points of one invocation, is what makes this the rule rather
/// than one point's spelling: the two decisions it answers differ only in the point its own
/// event named. The remaining points are covered by the unit test over every member of
/// `HarnessHook` beside the payload builder, so this suite deploys one function and serves one
/// invocation rather than one of each per point.
#[tokio::test]
async fn the_event_a_hook_is_handed_names_the_point_it_was_raised_at() {
    let router = router();
    let reporting = create_function(&router, "point-hook", POINT_HOOK_SOURCE).await;
    let case = "both points of an invocation, one function serving them";
    let harness = create_harness(
        &router,
        "pointed",
        json!([
            hook("beforeInvocation", "screen", lambda_target(&reporting, None)),
            hook("afterInvocation", "audit", lambda_target(&reporting, None)),
        ]),
        None,
    )
    .await;
    let frames = invoke_harness(&router, case, &harness, conversation()).await;
    let kinds = event_kinds(&frames);
    let reported = hook_events(&frames);
    // What the target read out of its own event (its reason), beside the point the decision is
    // reported under: the two name the same point.
    let read: Vec<(String, String)> = reported
        .iter()
        .map(|(_, point, _, reason)| (point.clone(), reason.clone()))
        .collect();
    let wanted: Vec<(String, String)> = ["before_invocation", "after_invocation"]
        .iter()
        .map(|point| ((*point).to_string(), format!("point:{point}")))
        .collect();
    assert_eq!(
        read, wanted,
        "case {case:?}: expected each target to read the point its event was raised at, got \
         {reported:?} from the event kinds {kinds:?}"
    );
}

/// RULES 1-3 over the hooks of `before_tool_call`: the turn asks for the tool the harness
/// registers, the hooks of the call decide on THAT request, and a deny skips the tool while
/// the loop carries on.
#[tokio::test]
async fn the_tool_a_turn_asks_for_is_decided_by_the_before_tool_call_hooks() {
    let router = router();
    let allowing = create_function(&router, "tool-allowing", &tool_hook_source("allow")).await;
    let denying = create_function(&router, "tool-denying", &tool_hook_source("deny")).await;

    /// One row: the case, the hooks configured, the decision expected and the stop reasons.
    type Row = (&'static str, Value, &'static str, Vec<&'static str>);

    // A deny skips the tool and the loop goes on to the turn that answers without it; an
    // allow leaves the request standing, which the caller answers with a tool result.
    let rows: Vec<Row> = vec![
        (
            "the call denied",
            json!([hook("beforeToolCall", "guard", lambda_target(&denying, None))]),
            "deny",
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "the call allowed",
            json!([hook("beforeToolCall", "guard", lambda_target(&allowing, None))]),
            "allow",
            vec![STOP_TOOL_USE],
        ),
    ];
    for (index, (case, hooks, decision, stops)) in rows.into_iter().enumerate() {
        let harness = create_harness(
            &router,
            &format!("tooled{index}"),
            hooks,
            Some(json!([registered_tool()])),
        )
        .await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let kinds = event_kinds(&frames);

        // The turn ASKS for the registered tool: the block that opens as a tool USE carries
        // the tool's own name under the id the request is issued with. (A denied call opens
        // a second block, for the tool RESULT the loop feeds back, which names no tool.)
        let asked: Vec<String> = frames
            .iter()
            .filter(|(event_type, payload)| {
                event_type == "contentBlockStart" && !payload["start"]["toolUse"].is_null()
            })
            .map(|(_, payload)| {
                payload["start"]["toolUse"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            asked,
            vec![TOOL_NAME.to_string()],
            "case {case:?}: expected the turn to request {TOOL_NAME:?}, got the event kinds \
             {kinds:?}"
        );
        let requested = requested_tool_use(&frames);
        assert!(
            requested["toolUseId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the request to carry the id it was issued under, got \
             {requested}"
        );
        // The arguments it carries are the instantiation of the schema the tool DECLARES,
        // so the property that schema requires is a member of them.
        let arguments: Value = frames
            .iter()
            .find(|(event_type, payload)| {
                event_type == "contentBlockDelta" && !payload["delta"]["toolUse"].is_null()
            })
            .and_then(|(_, payload)| payload["delta"]["toolUse"]["input"].as_str())
            .and_then(|input| serde_json::from_str(input).ok())
            .unwrap_or(Value::Null);
        assert!(
            arguments.get("station").is_some(),
            "case {case:?}: expected the arguments the tool's own schema describes, got \
             {arguments}"
        );

        // The hooks of the call decided on THAT request, and the decision is reported: the
        // reason each one answered is built out of the call its own event named.
        let decided = tool_hook_reason(
            "before_tool_call",
            TOOL_NAME,
            "inline_function",
            requested["toolUseId"].as_str().unwrap_or_default(),
            "station",
        );
        assert_eq!(
            hook_events(&frames),
            vec![(
                "guard".to_string(),
                "before_tool_call".to_string(),
                decision.to_string(),
                decided.clone(),
            )],
            "case {case:?}: expected the decision of the tool call to be reported, got the \
             event kinds {kinds:?}"
        );
        assert_eq!(
            stop_reasons(&frames),
            stops
                .iter()
                .map(|stop| (*stop).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the loop to end as {stops:?}, got the event kinds \
             {kinds:?}"
        );
    }
}

/// RULE: a turn that is handed a tool's RESULT asks for no tool — the loop answers in text
/// instead, and the hooks of a tool call have nothing to decide on.
#[tokio::test]
async fn a_turn_handed_a_tool_result_asks_for_no_tool() {
    let router = router();
    let denying = create_function(&router, "idle-tool-hook", &tool_hook_source("deny")).await;
    let harness = create_harness(
        &router,
        "answered",
        json!([hook("beforeToolCall", "guard", lambda_target(&denying, None))]),
        Some(json!([registered_tool()])),
    )
    .await;
    let case = "a conversation whose latest turn answers a tool request";
    let frames = invoke_harness(
        &router,
        case,
        &harness,
        json!([
            {"role": "user", "content": [{"text": PROMPT}]},
            {"role": "assistant", "content": [{"toolUse": {
                "name": TOOL_NAME,
                "toolUseId": "tooluse_0000000000000001",
                "input": {"station": "dock-5"},
            }}]},
            {"role": "user", "content": [{"toolResult": {
                "toolUseId": "tooluse_0000000000000001",
                "content": [{"text": "dock-5 is open"}],
            }}]},
        ]),
    )
    .await;
    let kinds = event_kinds(&frames);
    assert!(
        !kinds.contains(&"contentBlockStart".to_string()),
        "case {case:?}: expected no tool request, got the event kinds {kinds:?}"
    );
    assert_eq!(
        hook_events(&frames),
        Vec::new(),
        "case {case:?}: expected no decision where there was no tool call, got the event \
         kinds {kinds:?}"
    );
    assert_eq!(
        stop_reasons(&frames),
        vec![STOP_END_TURN.to_string()],
        "case {case:?}: expected the turn to answer in text, got the event kinds {kinds:?}"
    );
}

/// RULE 3, on the TOOL a hook of a tool call decides about: the event names the call it is
/// being asked about — which tool, the kind of tool it is, the id the request was issued
/// under and the arguments it carries — so one function can allow one tool and deny
/// another, whatever kind the harness configured the tool as.
///
/// One function serves every row, so what differs between them is only the tool the harness
/// registered: the reason it answers is the view of the call its own event gave it, and a
/// reason carrying `None` is an event that named no tool at all.
#[tokio::test]
async fn the_event_a_tool_hook_is_handed_names_the_tool_it_decides_on() {
    let router = router();
    let reporting = create_function(&router, "tool-context", &tool_hook_source("deny")).await;

    /// One row: the case, the `HarnessToolType` member the tool is configured as, the name
    /// it is registered under, and the argument names the request carries.
    type Row = (&'static str, &'static str, &'static str, &'static str);

    // The kinds come from the control plane's `smithy_query(query="shape",
    // shape="HarnessToolType")`; only an `inline_function` declares the schema its input
    // takes, so only its request carries arguments.
    let rows: Vec<Row> = vec![
        (
            "an inline function declaring the schema its input takes",
            "inline_function",
            TOOL_NAME,
            "station",
        ),
        (
            "a tool served by an AgentCore gateway",
            "agentcore_gateway",
            "charge-card",
            "",
        ),
        (
            "a tool served by a remote MCP server",
            "remote_mcp",
            "open_page",
            "",
        ),
    ];
    for (index, (case, tool_type, name, arguments)) in rows.into_iter().enumerate() {
        let harness = create_harness(
            &router,
            &format!("tooltyped{index}"),
            json!([hook(
                "beforeToolCall",
                "guard",
                lambda_target(&reporting, None)
            )]),
            Some(json!([registered_tool_of(tool_type, name)])),
        )
        .await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let kinds = event_kinds(&frames);
        let requested = requested_tool_use(&frames);
        assert_eq!(
            requested["name"].as_str(),
            Some(name),
            "case {case:?}: expected the turn to request {name:?}, got {requested} from the \
             event kinds {kinds:?}"
        );
        let tool_use_id = requested["toolUseId"].as_str().unwrap_or_default();
        assert_eq!(
            hook_events(&frames),
            vec![(
                "guard".to_string(),
                "before_tool_call".to_string(),
                "deny".to_string(),
                tool_hook_reason("before_tool_call", name, tool_type, tool_use_id, arguments),
            )],
            "case {case:?}: expected the hook to read the call it was asked about, got the \
             event kinds {kinds:?}"
        );
    }
}

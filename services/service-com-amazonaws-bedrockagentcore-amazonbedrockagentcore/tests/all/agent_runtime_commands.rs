// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `InvokeAgentRuntimeCommand`: `POST
//! /runtimes/{agentRuntimeArn}/commands`, the call that performs a shell command line ON an
//! agent runtime and streams what it produced back.
//!
//! THE RULE under test: a command invocation is answered from what PERFORMING the command
//! line produced in the runtime session it was sent to — the lines the shell wrote to each of
//! its two streams, the status it exited with, and `COMPLETED` or `TIMED_OUT` depending on
//! whether the runtime had to end it for passing the time the invocation allowed — and the
//! runtime it is sent to is resolved against the plane that OWNS agent runtimes first, so an
//! ARN naming no runtime of this account, a qualifier naming no endpoint on one, and a
//! deployment nothing here can run are each refused in their own modelled class instead of
//! being answered with output nothing produced.
//!
//! The rows span what the rule generalises over: the FORM of the command (a write to
//! standard output, a read of the deployment's environment, a pipeline, a command that
//! fails, a command the environment provides no program for, one the runtime ends for
//! time), WHICH stream it wrote to, whether the invocation named a session of its own, and
//! which pre-condition a refused call broke.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the route, the status, the `vnd.amazon.eventstream` framing and the `restJson1`
//! error bodies are exercised — not just the handler function.

use aws_smithy_eventstream::frame::read_message_from;
use aws_smithy_types::event_stream::HeaderValue;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control;

use super::harness::label;

/// The region every case signs for.
const REGION: &str = "us-east-1";

/// The media type an event-stream body carries.
const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// The `InvokeAgentRuntimeCommandStreamOutput` member every event of a served command
/// arrives on (source: smithy_query query="shape"
/// shape="InvokeAgentRuntimeCommandStreamOutput").
const CHUNK: &str = "chunk";

/// The header the session a command runs in travels in, on the request and on the response
/// (source: smithy_query query="operation" operation="InvokeAgentRuntimeCommand").
const SESSION_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Runtime-Session-Id";

/// One environment variable the runtime under test is configured with, which a command of it
/// reads because that is the environment the runtime gives anything running in it.
const STAGE_VARIABLE: &str = "AGENT_STAGE";
/// See [`STAGE_VARIABLE`].
const STAGE_VALUE: &str = "probe";

/// The `AgentManagedRuntimeType` the code deployments below name (source: smithy_query
/// query="shape" shape="AgentManagedRuntimeType").
const PYTHON_RUNTIME: &str = "PYTHON_3_12";

/// The role every created runtime carries, inside `RoleArn`'s own pattern.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AgentRuntimeRole";

/// The emulator: the runtime DATA plane under test plus the CONTROL plane that owns agent
/// runtimes, over one shared engine, exactly as the router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(control::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcore::EmulatedService::new(engine));
    router
}

/// One HTTP exchange.
struct Call {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Call {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }

    fn media_type(&self) -> String {
        self.header("content-type")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    }

    /// The modelled error code of a refusal: the `x-amzn-errortype` header restJson1 sets.
    fn error_code(&self) -> String {
        let header = self.header("x-amzn-errortype");
        let code = if header.is_empty() {
            self.json()
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        } else {
            header
        };
        code.rsplit(['#', '/']).next().unwrap_or_default().to_string()
    }

    fn message(&self) -> String {
        self.json()
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// Send one request to either plane; the SigV4 credential scope is what routes it, and the
/// HOST is what separates the two planes that share this signing name.
async fn send(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Call {
    let payload = body.map_or_else(bytes::Bytes::new, |value| {
        bytes::Bytes::from(value.to_string())
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .dispatch(request.body(payload).expect("build the request"))
        .await;
    let (parts, body) = response.into_parts();
    Call {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// `PUT /runtimes/` on the CONTROL plane — `CreateAgentRuntime` — and the ARN it minted.
async fn create_runtime(router: &MultiServiceRouter, name: &str, artifact: Value) -> String {
    let created = send(
        router,
        &format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        "PUT",
        "/runtimes/",
        &[],
        Some(json!({
            "agentRuntimeName": name,
            "roleArn": ROLE_ARN,
            "agentRuntimeArtifact": artifact,
            "networkConfiguration": {"networkMode": "PUBLIC"},
            "environmentVariables": {STAGE_VARIABLE: STAGE_VALUE},
        })),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "setup: CreateAgentRuntime({name:?}) must be accepted, got {} with {:?}",
        created.status,
        created.json()
    );
    created.json()["agentRuntimeArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateAgentRuntime answered no ARN: {:?}", created.json()))
        .to_string()
}

/// A code deployment, which is a runtime this emulator runs commands in.
fn code_artifact() -> Value {
    json!({
        "codeConfiguration": {
            "code": {"s3": {"bucket": "agent-code", "prefix": "probe/"}},
            "runtime": PYTHON_RUNTIME,
            "entryPoint": ["main.py"],
        }
    })
}

/// `POST /runtimes/{agentRuntimeArn}/commands` on the DATA plane.
async fn invoke_command(
    router: &MultiServiceRouter,
    agent_runtime_arn: &str,
    qualifier: Option<&str>,
    session: Option<&str>,
    body: Value,
) -> Call {
    let path = match qualifier {
        Some(qualifier) => format!(
            "/runtimes/{}/commands?qualifier={}",
            label(agent_runtime_arn),
            label(qualifier)
        ),
        None => format!("/runtimes/{}/commands", label(agent_runtime_arn)),
    };
    let headers: Vec<(&str, &str)> = match session {
        Some(session) => vec![(SESSION_HEADER, session)],
        None => Vec::new(),
    };
    send(
        router,
        &format!("bedrock-agentcore.{REGION}.amazonaws.com"),
        "POST",
        &path,
        &headers,
        Some(body),
    )
    .await
}

/// Decode an event-stream body into `(event type, payload)`, asserting the frame headers an
/// SDK decoder requires.
fn decode_frames(case: &str, body: &[u8]) -> Vec<(String, Value)> {
    let mut buffer = bytes::Bytes::copy_from_slice(body);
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

/// What one served command answered, read off its frames after the whole wire shape around
/// them is asserted: every frame is a `chunk`, the first opens the content, the last closes
/// it, and the ones in between are the increments of the two streams.
struct Served {
    stdout: String,
    stderr: String,
    exit_code: i64,
    status: String,
    session: String,
}

fn served(case: &str, call: &Call) -> Served {
    assert_eq!(
        call.status,
        200,
        "case {case:?}: expected HTTP 200 from InvokeAgentRuntimeCommand, got {} with {:?}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    assert_eq!(
        call.media_type(),
        EVENT_STREAM,
        "case {case:?}: expected an event-stream body, got {:?}",
        call.header("content-type")
    );
    let frames = decode_frames(case, &call.body);
    assert!(
        frames.len() >= 2,
        "case {case:?}: expected at least the opening and closing events, got {frames:?}"
    );
    for (event_type, _) in &frames {
        assert_eq!(
            event_type, CHUNK,
            "case {case:?}: every event is the union's `chunk` member, got {event_type:?}"
        );
    }
    let first = &frames[0].1;
    assert!(
        first.get("contentStart").is_some(),
        "case {case:?}: the first chunk opens the content, got {first:?}"
    );
    let last = &frames[frames.len() - 1].1;
    let stop = last
        .get("contentStop")
        .unwrap_or_else(|| panic!("case {case:?}: the last chunk closes the content: {last:?}"));

    let mut stdout = String::new();
    let mut stderr = String::new();
    for (_, payload) in &frames[1..frames.len() - 1] {
        let delta = payload.get("contentDelta").unwrap_or_else(|| {
            panic!("case {case:?}: every chunk between the two carries an increment: {payload:?}")
        });
        if let Some(text) = delta.get("stdout").and_then(Value::as_str) {
            stdout.push_str(text);
        }
        if let Some(text) = delta.get("stderr").and_then(Value::as_str) {
            stderr.push_str(text);
        }
    }
    Served {
        stdout,
        stderr,
        exit_code: stop.get("exitCode").and_then(Value::as_i64).unwrap_or(-1),
        status: stop
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        session: call.header(SESSION_HEADER),
    }
}

/// One row of the table below.
struct Row {
    case: &'static str,
    /// The command line the invocation sends.
    command: &'static str,
    /// How long it allows it, where the row is about the allowance.
    timeout: Option<i32>,
    /// What the command wrote to standard output.
    stdout: &'static str,
    /// Whether it wrote anything at all to standard error.
    wrote_errors: bool,
    /// The status it exited with.
    exit_code: i64,
    /// The `CommandExecutionStatus` the answer closes with.
    status: &'static str,
}

/// A command invocation is answered from what performing the command line produced: the lines
/// it wrote, the status it exited with and whether the runtime had to end it for time.
#[tokio::test]
async fn a_command_is_answered_from_what_performing_it_produced() {
    let router = emulator();
    let runtime = create_runtime(&router, "commandProbe", code_artifact()).await;

    let rows = [
        Row {
            case: "a command writing to standard output",
            command: "echo hello",
            timeout: None,
            stdout: "hello\n",
            wrote_errors: false,
            exit_code: 0,
            status: agentcore::state::COMMAND_COMPLETED,
        },
        Row {
            case: "a command reading the environment the deployment configures",
            command: "echo \"$AGENT_STAGE\"",
            timeout: None,
            stdout: "probe\n",
            wrote_errors: false,
            exit_code: 0,
            status: agentcore::state::COMMAND_COMPLETED,
        },
        Row {
            case: "a pipeline of two commands",
            command: "printf 'b\\na\\n' | sort",
            timeout: Some(60),
            stdout: "a\nb\n",
            wrote_errors: false,
            exit_code: 0,
            status: agentcore::state::COMMAND_COMPLETED,
        },
        Row {
            case: "a command that runs and answers failure",
            command: "false",
            timeout: None,
            stdout: "",
            wrote_errors: false,
            exit_code: 1,
            status: agentcore::state::COMMAND_COMPLETED,
        },
        Row {
            case: "a command the runtime provides no program for",
            command: "definitely-not-a-utility",
            timeout: None,
            stdout: "",
            wrote_errors: true,
            exit_code: 127,
            status: agentcore::state::COMMAND_COMPLETED,
        },
        Row {
            case: "a command whose own waits pass the time the invocation allows it",
            command: "echo before; sleep 600; echo after",
            timeout: Some(1),
            stdout: "before\n",
            wrote_errors: false,
            // A command the runtime ENDED carries the status of a process stopped by its
            // runtime rather than one of its own.
            exit_code: 143,
            status: agentcore::state::COMMAND_TIMED_OUT,
        },
        Row {
            // The same wait INSIDE what the invocation allows: the command reaches its own
            // end, so it completed — the answer states no duration at all (the model declares
            // no member for one), and how long this call spent answering is the caller's
            // concern rather than the command's result.
            case: "a command whose own waits stay inside the time it is allowed",
            command: "echo before; sleep 600; echo after",
            timeout: Some(3_600),
            stdout: "before\nafter\n",
            wrote_errors: false,
            exit_code: 0,
            status: agentcore::state::COMMAND_COMPLETED,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            command,
            timeout,
            stdout,
            wrote_errors,
            exit_code,
            status,
        } = row;
        // One session per row, so what a row is answered is its own command's doing and not
        // an earlier row's. `SessionType` is 33..256 characters.
        let session = format!("command-probe-session-{index:0>12}");
        let mut body = json!({"command": command});
        if let Some(timeout) = timeout {
            body["timeout"] = json!(timeout);
        }
        let call = invoke_command(&router, &runtime, None, Some(&session), body).await;
        let answered = served(case, &call);
        assert_eq!(
            answered.stdout, stdout,
            "case {case:?}: expected standard output {stdout:?}, got {:?}",
            answered.stdout
        );
        assert_eq!(
            !answered.stderr.is_empty(),
            wrote_errors,
            "case {case:?}: expected wrote_errors={wrote_errors}, got {:?}",
            answered.stderr
        );
        assert_eq!(
            answered.exit_code, exit_code,
            "case {case:?}: expected exit code {exit_code}, got {}",
            answered.exit_code
        );
        assert_eq!(
            answered.status, status,
            "case {case:?}: expected status {status:?}, got {:?}",
            answered.status
        );
        assert_eq!(
            answered.session, session,
            "case {case:?}: expected the answer to name the session the command ran in, got {:?}",
            answered.session
        );
    }
}

/// The working tree belongs to the SESSION: a file one command wrote is a file the next
/// command of that session reads, and no command of another session can see it. An invocation
/// that names no session of its own runs in one this service mints for it.
#[tokio::test]
async fn the_working_tree_belongs_to_the_session_the_command_ran_in() {
    let router = emulator();
    let runtime = create_runtime(&router, "treeProbe", code_artifact()).await;
    let session = "command-tree-session-0123456789abc";
    let other = "command-tree-session-9876543210zyx";

    let wrote = invoke_command(
        &router,
        &runtime,
        None,
        Some(session),
        json!({"command": "echo written-by-the-first-command > notes.txt"}),
    )
    .await;
    let answered = served("the first command of the session", &wrote);
    assert_eq!(
        (answered.exit_code, answered.stdout.as_str()),
        (0, ""),
        "case \"the first command of the session\": expected a silent success, got {:?}",
        answered.stdout
    );

    let read = invoke_command(
        &router,
        &runtime,
        None,
        Some(session),
        json!({"command": "cat notes.txt"}),
    )
    .await;
    let answered = served("the next command of the same session", &read);
    assert_eq!(
        answered.stdout, "written-by-the-first-command\n",
        "case \"the next command of the same session\": expected the file the first command \
         wrote, got {:?}",
        answered.stdout
    );

    let elsewhere = invoke_command(
        &router,
        &runtime,
        None,
        Some(other),
        json!({"command": "cat notes.txt"}),
    )
    .await;
    let answered = served("a command of another session", &elsewhere);
    assert_eq!(
        answered.stdout, "",
        "case \"a command of another session\": expected it to read nothing, got {:?}",
        answered.stdout
    );
    assert_ne!(
        answered.exit_code, 0,
        "case \"a command of another session\": expected a failure, got {:?}",
        answered.exit_code
    );

    // An invocation naming no session runs in one this service minted, which the answer
    // reports so a later call can address it.
    let minted = invoke_command(&router, &runtime, None, None, json!({"command": "echo hi"})).await;
    let answered = served("an invocation naming no session", &minted);
    assert!(
        (1..=100).contains(&answered.session.len())
            && answered
                .session
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')),
        "case \"an invocation naming no session\": expected a minted session id inside \
         `SessionId`, got {:?}",
        answered.session
    );
}

/// A session a `StopRuntimeSession` ENDED runs nothing more: a command naming it establishes
/// a fresh session under that id, so nothing the stopped session's tree held is readable
/// through it afterwards.
#[tokio::test]
async fn a_stopped_session_is_not_revived_by_a_later_command() {
    let router = emulator();
    let runtime = create_runtime(&router, "stoppedProbe", code_artifact()).await;
    let session = "command-stopped-session-0123456789";

    let wrote = invoke_command(
        &router,
        &runtime,
        None,
        Some(session),
        json!({"command": "echo held-by-the-stopped-session > notes.txt"}),
    )
    .await;
    let answered = served("the command of the session that is stopped next", &wrote);
    assert_eq!(
        answered.exit_code, 0,
        "case \"the command of the session that is stopped next\": expected a success, got {:?}",
        answered.exit_code
    );

    // `StopRuntimeSession`: `POST /runtimes/{agentRuntimeArn}/stopruntimesession` (source:
    // smithy_query query="operation" operation="StopRuntimeSession": `http`).
    let stopped = send(
        &router,
        &format!("bedrock-agentcore.{REGION}.amazonaws.com"),
        "POST",
        &format!("/runtimes/{}/stopruntimesession", label(&runtime)),
        &[(SESSION_HEADER, session)],
        Some(json!({})),
    )
    .await;
    assert_eq!(
        stopped.status,
        200,
        "setup: the stop must be served, got {} with {:?}",
        stopped.status,
        stopped.json()
    );

    let after = invoke_command(
        &router,
        &runtime,
        None,
        Some(session),
        json!({"command": "cat notes.txt"}),
    )
    .await;
    let answered = served("a command naming the stopped session", &after);
    assert_eq!(
        answered.stdout, "",
        "case \"a command naming the stopped session\": expected the stopped session's tree to \
         be gone, got {:?}",
        answered.stdout
    );
    assert_ne!(
        answered.exit_code, 0,
        "case \"a command naming the stopped session\": expected a failure, got {:?}",
        answered.exit_code
    );
}

/// A command sent to a runtime this account does not hold, or to an alias no endpoint of one
/// answers, is refused with the modelled 404 that names the alias it asked for and the agent
/// it asked for it on — in this service's own `restJson1` error envelope.
#[tokio::test]
async fn a_command_naming_no_runtime_or_no_endpoint_is_refused_with_404() {
    let router = emulator();
    let held = create_runtime(&router, "refusalProbe", code_artifact()).await;
    let ghost = "arn:aws:bedrock-agentcore:us-east-1:000000000000:runtime/ghostRuntime-9z8y7x6w5v";

    // (case, the ARN the request addressed, the qualifier it named, the alias the refusal
    //  names)
    let rows: [(&str, &str, Option<&str>, &str); 4] = [
        (
            "an ARN naming a runtime nothing created",
            ghost,
            None,
            "DEFAULT",
        ),
        (
            "an ARN naming a runtime nothing created, under an alias of its own",
            ghost,
            Some("prod"),
            "prod",
        ),
        (
            "a value that is no ARN at all",
            "not-an-arn",
            None,
            "DEFAULT",
        ),
        (
            "a runtime the account holds, under an alias no endpoint of it answers",
            &held,
            Some("staging"),
            "staging",
        ),
    ];
    for (case, arn, qualifier, alias) in rows {
        let call = invoke_command(
            &router,
            arn,
            qualifier,
            Some("command-refusal-session-0123456789"),
            json!({"command": "echo hello"}),
        )
        .await;
        assert_eq!(
            call.status,
            404,
            "case {case:?}: expected HTTP 404, got {} with {:?}",
            call.status,
            call.json()
        );
        assert_eq!(
            call.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected the modelled 404 shape, got {:?}",
            call.error_code()
        );
        assert_eq!(
            call.media_type(),
            "application/json",
            "case {case:?}: expected this service's restJson1 error envelope, got {:?}",
            call.header("content-type")
        );
        let expected =
            format!("No endpoint or agent found with qualifier '{alias}' for agent '{arn}'");
        assert_eq!(
            call.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            call.message()
        );
    }
}

/// A runtime deployed from a container image runs no command here — this emulator starts no
/// container — so the invocation is refused in the modelled class for a runtime client that
/// could not reach what it was configured against, rather than answered with output nothing
/// produced.
#[tokio::test]
async fn a_runtime_deployed_from_a_container_image_runs_no_command() {
    let router = emulator();
    let runtime = create_runtime(
        &router,
        "containerProbe",
        json!({
            "containerConfiguration": {
                "containerUri": "000000000000.dkr.ecr.us-east-1.amazonaws.com/agent:1"
            }
        }),
    )
    .await;

    let call = invoke_command(
        &router,
        &runtime,
        None,
        Some("command-container-session-0123456"),
        json!({"command": "echo hello"}),
    )
    .await;
    assert_eq!(
        call.status,
        424,
        "expected the modelled 424 for a deployment nothing here runs, got {} with {:?}",
        call.status,
        call.json()
    );
    assert_eq!(
        call.error_code(),
        "RuntimeClientError",
        "expected RuntimeClientError, got {:?}",
        call.error_code()
    );
    assert!(
        call.message().contains("container"),
        "expected the refusal to say what could not be run, got {:?}",
        call.message()
    );
}

/// A request the model refuses before any handler runs is still refused as this service's
/// modelled `ValidationException`: the command is `@required` on the body the invocation
/// carries.
#[tokio::test]
async fn an_invocation_carrying_no_command_is_refused_with_400() {
    let router = emulator();
    let runtime = create_runtime(&router, "validationProbe", code_artifact()).await;

    let call = invoke_command(
        &router,
        &runtime,
        None,
        Some("command-validation-session-01234"),
        json!({}),
    )
    .await;
    assert_eq!(
        call.status,
        400,
        "expected HTTP 400 for a body naming no command, got {} with {:?}",
        call.status,
        call.json()
    );
    assert_eq!(
        call.error_code(),
        "ValidationException",
        "expected ValidationException, got {:?}",
        call.error_code()
    );
    assert_eq!(
        call.message(),
        "1 validation error detected: Value at 'body.command' failed to satisfy constraint: \
         Member must not be null",
        "expected the member path of the absent member, got {:?}",
        call.message()
    );
}

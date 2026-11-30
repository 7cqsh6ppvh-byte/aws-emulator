// SPDX-License-Identifier: CC0-1.0

//! The two halves of `Api$DisableExecuteApiEndpoint`, driven on a STARTED emulator through the
//! addresses the control plane announces: an HTTP api's stages and a WEBSOCKET api's signed
//! RFC 6455 opening handshake.
//!
//! RULE 1 (the HTTP half): **"to require that clients use a custom domain name to invoke your
//! API, disable the default endpoint" (`Api$DisableExecuteApiEndpoint`) — so while the member is
//! set, the api's default endpoint serves NOTHING of that api on EVERY stage of it at once, a
//! stage still pinned to a deployment released before the member changed included, with no
//! redeployment: `404` `{"message":"Not Found"}`, decided before the route's integration is
//! reached.**
//!
//! RULE 2 (the WEBSOCKET half): **a WEBSOCKET api's endpoint is refused by the member its
//! SERVING STAGE'S DEPLOYMENT froze, so a stage pinned to a deployment released before the
//! member was set keeps COMPLETING the opening handshake — `101 Switching Protocols` — until a
//! deployment released after the change is the one that stage serves, and only then is the
//! handshake refused `403` with a body naming the call it refused: `message`, the `connectionId`
//! of the connection the handshake would have opened, and the `requestId`.**
//!
//! RULE 3 (what admits either call): **a route whose `AuthorizationType` is `AWS_IAM` — "AWS_IAM
//! for using AWS IAM permissions" (`Route$AuthorizationType`) — admits its caller on a
//! credential the emulator serving the request can VERIFY under the data plane's own signing
//! name, at EVERY address that api is served at: the api's own WebSocket socket included, which
//! is handed the connection's bytes and verifies them against the emulator it was opened by.**
//!
//! The statuses and envelopes the `execute-api` data planes answer are recorded behaviour; that
//! data plane is not modelled in Smithy. What the model fixes is the member
//! (`Api$DisableExecuteApiEndpoint`, `UpdateApi`/`GetApi`), the endpoint an api announces
//! (`Api$ApiEndpoint`) and the stage-to-deployment binding (`CreateStage`/`UpdateStage`,
//! `Stage$DeploymentId`).
//!
//! Four crates have to agree for any of it to hold — CloudFormation archives the inline handler
//! into a package this emulator can run, AWS Lambda holds and RUNS the function, API Gateway V2
//! mints both apis and serves both planes, and the emulator's own authenticator verifies the
//! caller's signature — so the suite lives here; and it is driven on a STARTED emulator because
//! the position under test is a client that was handed the announced addresses, signs its calls
//! and dials them over real sockets, answered by the binary rather than by an in-process router.
//!
//! The legs span what the rules generalise over: the HTTP stage a request reaches (the reserved
//! `$default` stage with `AutoDeploy` on, and a manually released stage pinned to a deployment of
//! its own), which direction the member moves in, and whether the WebSocket stage has been
//! redeployed since the member changed.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::opt_element;

/// The account this emulator serves, which each grant's `SourceArn` names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The signing name an invoke of a deployed stage — an opening handshake included — is signed
/// under: the `execute-api` service AWS publishes the invoke endpoint and the
/// `execute-api:Invoke` action under.
const INVOKE_SIGNING_NAME: &str = "execute-api";

/// The status the HTTP route's function answers with, and the body it returns: an answer carrying
/// them is the FUNCTION's own rather than one the gateway decided.
const SERVED: u16 = 200;
const MARKER: &str = "served-by-the-disable-execute-api-endpoint-function";

/// The gateway's own answer for an address an HTTP api serves nothing at, which every request to
/// an api whose default endpoint is turned off earns.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The status and sentence a WEBSOCKET api's endpoint refuses an opening handshake it serves
/// nothing for with, and the members that refusal names the call by.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";
const REFUSAL_MEMBERS: [&str; 3] = ["connectionId", "message", "requestId"];

/// The status RFC 6455 §4.2.2 requires of a COMPLETED opening handshake.
const SWITCHING_PROTOCOLS: u16 = 101;

/// The `Sec-WebSocket-Key` each handshake offers: "a base64-encoded value that, when decoded, is
/// 16 bytes in length" (RFC 6455 §4.1), published by §1.3 as that specification's own example.
const CLIENT_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

/// The reserved stage "that serves an api's root", and the stage a client releases itself.
const DEFAULT_STAGE: &str = "$default";
const MANUAL_STAGE: &str = "manual";

/// The WEBSOCKET api's own stage, released by its caller.
const WEBSOCKET_STAGE: &str = "live";

/// The HTTP api's route, and the path within a stage a client asks for.
const ROUTE_KEY: &str = "GET /hit";
const ROUTE_PATH: &str = "/hit";

/// How long one invocation of the function is given, as its own `Timeout`.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long to wait for work the emulator owes — a stack settling, a function reaching `Active`,
/// an address settling on what it answers — and how long between two looks. Generous on purpose,
/// so a loaded host never decides the outcome; nothing here asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How many consecutive identical answers make a SETTLED answer: a client that polls an address
/// reads one answer more than once before it believes it, which is what tells an address that has
/// taken a change from one that happened to answer once.
const SETTLED_SAMPLES: usize = 3;

/// How long a dial of an announced socket waits for the handshake's answer: far above what
/// answering one costs, and bounding nothing a leg asserts on.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(60);

/// How many bytes of answer a handshake reads before giving up: far above the few hundred of a
/// response head and the refusal body behind it.
const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// The handler both apis front: it answers the marker its own environment names for an HTTP
/// request, and admits the connection request a WEBSOCKET `$connect` route hands it.
const ANSWERS_THE_MARKER: &str = r#"import os


def handler(event, context):
    return {"statusCode": 200, "body": os.environ["MARKER"]}
"#;

/// The template the function is deployed by: CloudFormation archives the inline source into a
/// deployment package this emulator can run, and the function's environment names the marker.
fn template(function: &str) -> String {
    json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            "Backend": {
                "Type": "AWS::Serverless::Function",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": FUNCTION_TIMEOUT,
                    "InlineCode": ANSWERS_THE_MARKER,
                    "Environment": { "Variables": { "MARKER": MARKER } },
                },
            },
        },
    })
    .to_string()
}

/// A required non-empty string member of an answer.
fn member(what: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what:?}: must carry a non-empty {name:?}, got {body}"))
}

/// One signed API Gateway v2 control-plane call that has to answer `expected`, parsed.
fn apigatewayv2(
    emulator: &Started,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let (status, text) = emulator.call(
        "apigateway",
        method,
        path,
        &[("content-type", "application/json")],
        payload.into_bytes(),
    );
    assert_eq!(
        status, expected,
        "setup {what:?}: must answer HTTP {expected}, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Deploy the function as a stack of its own and answer the ARN Lambda reports for it, once it
/// reports it `Active` — "the function is ready to be invoked"
/// (`FunctionConfiguration$State`), which is the condition this waits on.
fn given_function(emulator: &Started, stack: &str, function: &str) -> String {
    let body = template(function);
    let (status, text) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
        ],
    );
    assert_eq!(
        status, 200,
        "setup: CreateStack must be accepted, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let deadline = Instant::now() + BUDGET;
    let mut reported = String::new();
    let mut described = String::new();
    while Instant::now() < deadline {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", stack)]);
        assert_eq!(
            status, 200,
            "setup: DescribeStacks must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if reported == "CREATE_COMPLETE"
            || reported.ends_with("_FAILED")
            || reported.contains("ROLLBACK")
        {
            break;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        reported, "CREATE_COMPLETE",
        "setup: the stack must reach CREATE_COMPLETE, got {reported:?} with {described}; the \
         log:\n{}",
        emulator.log()
    );

    let deadline = Instant::now() + BUDGET;
    let configuration = loop {
        let (status, text) = emulator.call(
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({function:?}) must answer 200, got {status} {text}"
        );
        let reported: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if reported.get("State").and_then(Value::as_str) == Some("Active")
            || Instant::now() >= deadline
        {
            break reported;
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup: Lambda must report {function:?} Active, got {configuration}"
    );
    member("GetFunctionConfiguration", &configuration, "FunctionArn")
}

/// Grant `apigateway.amazonaws.com` the invocation of `function`, narrowed to every stage, method
/// and path of `api_id` — the grant a client makes beside each api it fronts a route with.
fn grant(emulator: &Started, function: &str, api_id: &str) {
    let source_arn = format!("arn:aws:execute-api:{REGION}:{ACCOUNT}:{api_id}/*/*");
    let (status, text) = emulator.call(
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        &[("content-type", "application/json")],
        json!({
            "StatementId": format!("may-invoke-{api_id}"),
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": source_arn,
        })
        .to_string()
        .into_bytes(),
    );
    assert_eq!(
        status, 201,
        "setup: AddPermission({function:?}, {source_arn:?}) must answer 201, got {status} {text}"
    );
}

/// The `authority` and the api's own data-plane PATH of an announced endpoint URI, so a leg dials
/// the address the control plane reported rather than one spelled out here.
fn announced(what: &str, endpoint: &str) -> (String, String) {
    let (_scheme, rest) = endpoint.split_once("://").unwrap_or_else(|| {
        panic!("setup {what:?}: an announced endpoint is an absolute URI, got {endpoint:?}")
    });
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority.to_string(), format!("/{path}")),
        None => (rest.to_string(), String::new()),
    };
    assert!(
        authority.starts_with(&format!("{}:", Ipv4Addr::LOCALHOST)),
        "setup {what:?}: a leg dials this machine's own loopback listener and nothing else, got \
         {endpoint:?}"
    );
    (authority, path)
}

/// The HTTP api of the scenario: one `AWS_IAM` `GET /hit` route over an `AWS_PROXY` integration on
/// `function_arn`, the reserved `$default` stage with `AutoDeploy` on, and a `manual` stage pinned
/// to a deployment of its own — a stage its caller released and never redeploys.
struct HttpApi {
    api_id: String,
    /// `host:port` of the address this api's data plane is announced at.
    authority: String,
    /// The path within that address the api is served under.
    base: String,
}

fn given_http_api(emulator: &Started, function: &str, function_arn: &str) -> HttpApi {
    let api = apigatewayv2(
        emulator,
        "CreateApi(HTTP)",
        "POST",
        "/v2/apis",
        Some(json!({ "name": "disable-endpoint-http", "protocolType": "HTTP" })),
        201,
    );
    let api_id = member("CreateApi(HTTP)", &api, "apiId");
    let endpoint = member("CreateApi(HTTP)", &api, "apiEndpoint");
    grant(emulator, function, &api_id);

    let integration = apigatewayv2(
        emulator,
        "CreateIntegration(HTTP)",
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function_arn,
            "integrationMethod": "POST",
            "payloadFormatVersion": "2.0",
        })),
        201,
    );
    let integration_id = member("CreateIntegration(HTTP)", &integration, "integrationId");
    apigatewayv2(
        emulator,
        "CreateRoute(HTTP)",
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": ROUTE_KEY,
            "target": format!("integrations/{integration_id}"),
            "authorizationType": "AWS_IAM",
        })),
        201,
    );
    apigatewayv2(
        emulator,
        "CreateStage($default)",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": DEFAULT_STAGE, "autoDeploy": true })),
        201,
    );
    let deployment = apigatewayv2(
        emulator,
        "CreateDeployment(HTTP)",
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({})),
        201,
    );
    let deployment_id = member("CreateDeployment(HTTP)", &deployment, "deploymentId");
    apigatewayv2(
        emulator,
        "CreateStage(manual)",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": MANUAL_STAGE, "deploymentId": deployment_id })),
        201,
    );
    let (authority, base) = announced("CreateApi(HTTP)", &endpoint);
    HttpApi {
        api_id,
        authority,
        base,
    }
}

/// The WEBSOCKET api of the scenario: one `AWS_IAM` `$connect` route over an `AWS_PROXY`
/// integration on `function_arn`, with `live` pinned to a deployment of its own.
struct WebSocketApi {
    api_id: String,
    /// `host:port` of the socket this api's `ApiEndpoint` announces.
    authority: String,
}

fn given_websocket_api(emulator: &Started, function: &str, function_arn: &str) -> WebSocketApi {
    let api = apigatewayv2(
        emulator,
        "CreateApi(WEBSOCKET)",
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "disable-endpoint-websocket",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action",
        })),
        201,
    );
    let api_id = member("CreateApi(WEBSOCKET)", &api, "apiId");
    let endpoint = member("CreateApi(WEBSOCKET)", &api, "apiEndpoint");
    grant(emulator, function, &api_id);

    let integration = apigatewayv2(
        emulator,
        "CreateIntegration(WEBSOCKET)",
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function_arn,
        })),
        201,
    );
    let integration_id = member("CreateIntegration(WEBSOCKET)", &integration, "integrationId");
    apigatewayv2(
        emulator,
        "CreateRoute($connect)",
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": "$connect",
            "target": format!("integrations/{integration_id}"),
            "authorizationType": "AWS_IAM",
        })),
        201,
    );
    let deployment = apigatewayv2(
        emulator,
        "CreateDeployment(WEBSOCKET)",
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({})),
        201,
    );
    let deployment_id = member("CreateDeployment(WEBSOCKET)", &deployment, "deploymentId");
    apigatewayv2(
        emulator,
        "CreateStage(live)",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": WEBSOCKET_STAGE, "deploymentId": deployment_id })),
        201,
    );
    let (authority, _base) = announced("CreateApi(WEBSOCKET)", &endpoint);
    WebSocketApi { api_id, authority }
}

/// Set `DisableExecuteApiEndpoint` on `api_id` and read the member back off `GetApi`, so each leg
/// starts from a value a client can read.
fn set_disabled(emulator: &Started, api_id: &str, disabled: bool) {
    // WHICH success status this PATCH answers is the owning crate's own subject: what matters
    // here is that the update succeeded and the member is readable.
    let (status, text) = emulator.call(
        "apigateway",
        "PATCH",
        &format!("/v2/apis/{api_id}"),
        &[("content-type", "application/json")],
        json!({ "disableExecuteApiEndpoint": disabled })
            .to_string()
            .into_bytes(),
    );
    assert!(
        (200..300).contains(&status),
        "setup: UpdateApi must succeed, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    let fetched = apigatewayv2(
        emulator,
        "GetApi",
        "GET",
        &format!("/v2/apis/{api_id}"),
        None,
        200,
    );
    assert_eq!(
        fetched.get("disableExecuteApiEndpoint").and_then(Value::as_bool),
        Some(disabled),
        "setup: GetApi must report disableExecuteApiEndpoint={disabled}, got {fetched}"
    );
}

/// What one request to an announced address was answered with.
#[derive(Debug, Clone)]
struct Answered {
    status: u16,
    body: String,
}

impl Answered {
    /// The `message` member the gateway's own refusals carry, or the empty string for a body that
    /// is not one of them.
    fn message(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn carries_the_functions_body(&self) -> bool {
        self.body == MARKER
    }
}

/// One SIGNED `GET /hit` on `stage` of the HTTP api, dialled at the address that api announced.
///
/// The reserved `$default` stage "serves an api's root", so it is reached with no stage segment at
/// all, and every other stage is named in the path.
fn signed_get(emulator: &Started, api: &HttpApi, stage: &str) -> Answered {
    let path = if stage == DEFAULT_STAGE {
        format!("{}{ROUTE_PATH}", api.base)
    } else {
        format!("{}/{stage}{ROUTE_PATH}", api.base)
    };
    let (status, body) = emulator
        .call_at(
            &api.authority,
            INVOKE_SIGNING_NAME,
            "GET",
            &path,
            &[],
            Vec::new(),
        )
        .unwrap_or_else(|error| panic!("the announced address {:?} answers: {error}", api.authority));
    Answered { status, body }
}

/// Look until `stage` answers `status` SETTLED — [`SETTLED_SAMPLES`] consecutive answers of that
/// status — and answer the last one seen, so a leg asserts on the CONDITION rather than on how
/// fast this host runs.
fn settled_get(emulator: &Started, api: &HttpApi, stage: &str, status: u16) -> Answered {
    let deadline = Instant::now() + BUDGET;
    let mut last = signed_get(emulator, api, stage);
    let mut run = usize::from(last.status == status);
    while run < SETTLED_SAMPLES && Instant::now() < deadline {
        std::thread::sleep(LOOK_AGAIN);
        last = signed_get(emulator, api, stage);
        run = if last.status == status { run + 1 } else { 0 };
    }
    last
}

/// How a leg dials the ONE address a WEBSOCKET api announces: in the clear, and with the TLS the
/// `wss://` scheme that api announces asks for. The same socket serves both, negotiating
/// encryption off the connection's first byte, so a client that verifies the certificate and one
/// that speaks plain HTTP reach the same data plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialled {
    InTheClear,
    Encrypted,
}

/// One SIGNED RFC 6455 opening handshake written to the WEBSOCKET api's announced socket, and the
/// answer read back off the wire.
///
/// The bytes are written and read directly rather than through a client library, because what a
/// leg pins is the STATUS LINE and the body behind it: a client library reports a refused upgrade
/// as an error and discards both.
///
/// The signature covers the method, the request target and the `Host` — the field a SigV4
/// signature always names — exactly as a WebSocket client signing its own handshake computes it;
/// the RFC 6455 fields beside it are no part of the canonical request.
fn signed_handshake(
    emulator: &Started,
    api: &WebSocketApi,
    stage: &str,
    dialled: Dialled,
) -> Answered {
    let path = format!("/{stage}");
    let credential = signed_fields(emulator, &api.authority, &path);
    let mut request = format!("GET {path} HTTP/1.1\r\n");
    for (name, value) in [
        ("host", api.authority.as_str()),
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-key", CLIENT_KEY),
        ("sec-websocket-version", "13"),
    ] {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    for (name, value) in &credential {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");

    // The PORT the announced address names, on the loopback interface this emulator's listeners
    // are bound on — which is the only address a leg here dials ([`announced`] has already
    // required that address to be the loopback one).
    let port = loopback_port(&api.authority);
    let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap_or_else(|error| {
        panic!(
            "the announced socket {:?} must accept a connection, got {error}; the log:\n{}",
            api.authority,
            emulator.log()
        )
    });
    socket
        .set_read_timeout(Some(HANDSHAKE_DEADLINE))
        .expect("the read deadline is set");
    let answered = match dialled {
        Dialled::InTheClear => exchanged(emulator, socket, &request),
        Dialled::Encrypted => {
            // A client handed an ADDRESS asks for no server name, which is what dialling a
            // `host:port` sends — and the certificate this start published covers that address.
            let endpoint = rustls::pki_types::ServerName::IpAddress(
                std::net::IpAddr::V4(Ipv4Addr::LOCALHOST).into(),
            );
            let encrypting =
                rustls::ClientConnection::new(std::sync::Arc::new(trust(emulator)), endpoint)
                    .expect("the encrypted client is built");
            exchanged(
                emulator,
                rustls::StreamOwned::new(encrypting, socket),
                &request,
            )
        }
    };
    let text = String::from_utf8_lossy(&answered).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| {
        panic!(
            "expected an HTTP response to the handshake, got {text:?}; the log:\n{}",
            emulator.log()
        )
    });
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("expected a status line, got {head:?}"));
    Answered {
        status,
        body: body.to_string(),
    }
}

/// Write `request` over `stream` and read what it is answered, whichever way the connection was
/// dialled.
fn exchanged<S: Read + Write>(emulator: &Started, mut stream: S, request: &str) -> Vec<u8> {
    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .unwrap_or_else(|error| {
            panic!(
                "the handshake must be written, got {error}; the log:\n{}",
                emulator.log()
            )
        });
    let mut answered: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    while answered.len() < MAX_ANSWER_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => answered.extend_from_slice(&chunk[..read]),
            Err(error) => {
                assert!(
                    whole(&answered),
                    "the opening handshake must be answered, got {error} after {:?}; the \
                     log:\n{}",
                    String::from_utf8_lossy(&answered),
                    emulator.log()
                );
                break;
            }
        }
        if whole(&answered) {
            break;
        }
    }
    answered
}

/// The PORT an announced `host:port` names, having required its host to be the loopback literal
/// the core binds its listeners on — so the dial above names that literal and reaches nothing
/// else.
fn loopback_port(authority: &str) -> u16 {
    let (host, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("expected an announced host:port, got {authority:?}"));
    assert_eq!(
        host,
        Ipv4Addr::LOCALHOST.to_string(),
        "a leg dials this machine's own loopback listener and nothing else, got {authority:?}"
    );
    port.parse()
        .unwrap_or_else(|_| panic!("expected an announced port, got {authority:?}"))
}

/// A TLS client configuration trusting only the certificate this start published, which is the
/// certificate every listener of that process presents — the ONE statement of what a client of
/// this emulator trusts, read from the harness that starts it.
fn trust(emulator: &Started) -> rustls::ClientConfig {
    crate::cfn_deployed_pipeline_on_a_started_emulator::trusting_tls(&emulator.certificate())
}

/// Whether `bytes` carry a whole answer, so there is nothing left to wait for: a `101` SWITCHED
/// the protocol, so whatever follows its head is frames; a declared `Content-Length` says how
/// many body bytes follow; and an answer declaring neither is whole once a complete JSON document
/// has arrived, which is what a refusal the gateway states carries.
fn whole(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
        if head.contains(&SWITCHING_PROTOCOLS.to_string()) {
            return true;
        }
        let declared = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse::<usize>().ok());
        match declared {
            Some(length) => body.len() >= length,
            None => !body.is_empty() && serde_json::from_str::<Value>(body).is_ok(),
        }
    })
}

/// The `Authorization` and `X-Amz-Date` fields a SigV4 signature over this handshake adds, signed
/// with the key pair this emulator published.
fn signed_fields(emulator: &Started, authority: &str, path: &str) -> Vec<(String, String)> {
    use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
    use aws_sigv4::sign::v4::SigningParams;

    let (key_id, secret) = emulator.credentials();
    let identity = aws_credential_types::Credentials::new(key_id, secret, None, None, "test").into();
    let params = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(INVOKE_SIGNING_NAME)
        .time(SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete");
    let uri = format!("https://{authority}{path}");
    let mut request = http::Request::builder()
        .method("GET")
        .uri(&uri)
        .header("host", authority)
        .body(Vec::<u8>::new())
        .expect("a well-formed request");
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        "GET",
        &uri,
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(&[]),
    )
    .expect("the handshake is signable");
    let (instructions, _signature) = sign(signable, &params.into())
        .expect("the handshake signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    // Only what SIGNING added travels as an extra field; the `Host` the writer states itself,
    // under the same name and value the signature was computed over.
    request
        .headers()
        .iter()
        .filter(|(name, _)| name.as_str() != "host")
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Assert a WEBSOCKET handshake was REFUSED `status`, in the envelope that names the call: the
/// sentence of the class, the three members [`REFUSAL_MEMBERS`] and nothing else.
fn assert_refused(case: &str, answered: &Answered, status: u16, message: &str) {
    assert_eq!(
        answered.status, status,
        "case {case:?}: expected the handshake refused {status}, got {answered:?}"
    );
    let document: Value = serde_json::from_str(&answered.body).unwrap_or(Value::Null);
    let object = document.as_object().unwrap_or_else(|| {
        panic!("case {case:?}: expected a JSON object naming the refused call, got {answered:?}")
    });
    let mut members: Vec<&str> = object.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        REFUSAL_MEMBERS.to_vec(),
        "case {case:?}: expected exactly the members {REFUSAL_MEMBERS:?}, got {answered:?}"
    );
    assert_eq!(
        object.get("message").and_then(Value::as_str),
        Some(message),
        "case {case:?}: expected the refusal worded {message:?}, got {answered:?}"
    );
}

/// RULES 1, 2 and 3 together, on the emulator a client starts: both HTTP stages are served by the
/// route's function and the WEBSOCKET stage completes the signed handshake; setting the member
/// takes both HTTP stages — the never-redeployed one included — to `404`
/// `{"message":"Not Found"}` at once while the WEBSOCKET stage keeps completing the handshake;
/// and only once a deployment released after the change is the one that stage serves is the
/// handshake refused `403`, with both HTTP stages still answering `404`.
#[test]
fn a_disabled_default_endpoint_refuses_every_http_stage_and_the_redeployed_websocket_stage() {
    let emulator = Started::start();
    let function = "apigwv2-disable-endpoint";
    let arn = given_function(&emulator, "apigwv2-disable-endpoint-stack", function);
    let http = given_http_api(&emulator, function, &arn);
    let websocket = given_websocket_api(&emulator, function, &arn);

    // The positive control: both stages of the HTTP api are served by the route's own function,
    // and the WEBSOCKET stage completes the signed handshake at the one address it announces,
    // dialled both ways that address is served.
    for stage in [DEFAULT_STAGE, MANUAL_STAGE] {
        let served = settled_get(&emulator, &http, stage, SERVED);
        assert_eq!(
            served.status, SERVED,
            "case {stage:?}: expected the stage served {SERVED}, got {served:?}; the log:\n{}",
            emulator.log()
        );
        assert!(
            served.carries_the_functions_body(),
            "case {stage:?}: expected the answer of the function itself, got {served:?}"
        );
    }
    for dialled in [Dialled::InTheClear, Dialled::Encrypted] {
        let opened = signed_handshake(&emulator, &websocket, WEBSOCKET_STAGE, dialled);
        assert_eq!(
            opened.status, SWITCHING_PROTOCOLS,
            "case \"the signed handshake before the member is set, {dialled:?}\": expected \
             {SWITCHING_PROTOCOLS}, got {opened:?}; the log:\n{}",
            emulator.log()
        );
    }

    // Both apis turn their own default endpoint off. Nothing of either is redeployed.
    set_disabled(&emulator, &http.api_id, true);
    set_disabled(&emulator, &websocket.api_id, true);

    // RULE 1: every stage of the HTTP api refuses at once, the never-redeployed one included.
    for stage in [DEFAULT_STAGE, MANUAL_STAGE] {
        let refused = settled_get(&emulator, &http, stage, NOT_FOUND);
        assert_eq!(
            (refused.status, refused.message().as_str()),
            (NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {stage:?}: expected {NOT_FOUND} {NOT_FOUND_MESSAGE:?} while the default \
             endpoint is off, got {refused:?}; the log:\n{}",
            emulator.log()
        );
        assert!(
            !refused.carries_the_functions_body(),
            "case {stage:?}: a refusal carries nothing of the function behind the route, got \
             {refused:?}"
        );
    }

    // RULE 2, first half: the WEBSOCKET stage keeps COMPLETING the handshake, read more than
    // once — the claim is that it goes on answering as it did, not that it happened to once —
    // and at both ways its one announced address is dialled.
    for read in 0..SETTLED_SAMPLES {
        for dialled in [Dialled::InTheClear, Dialled::Encrypted] {
            let still = signed_handshake(&emulator, &websocket, WEBSOCKET_STAGE, dialled);
            assert_eq!(
                still.status, SWITCHING_PROTOCOLS,
                "case \"the signed handshake on a stage nobody redeployed, {dialled:?} [read \
                 {read}]\": expected {SWITCHING_PROTOCOLS}, got {still:?}; the log:\n{}",
                emulator.log()
            );
        }
    }

    // RULE 2, second half: a deployment released AFTER the member changed becomes the one this
    // stage serves — `CreateDeployment`, then `UpdateStage` moving the stage onto it.
    let deployment = apigatewayv2(
        &emulator,
        "CreateDeployment(redeploy)",
        "POST",
        &format!("/v2/apis/{}/deployments", websocket.api_id),
        Some(json!({})),
        201,
    );
    let deployment_id = member("CreateDeployment(redeploy)", &deployment, "deploymentId");
    let updated = apigatewayv2(
        &emulator,
        "UpdateStage(live)",
        "PATCH",
        &format!("/v2/apis/{}/stages/{WEBSOCKET_STAGE}", websocket.api_id),
        Some(json!({ "deploymentId": deployment_id })),
        200,
    );
    assert_eq!(
        updated.get("deploymentId").and_then(Value::as_str),
        Some(deployment_id.as_str()),
        "setup UpdateStage: the stage must report the deployment released to it, got {updated}"
    );
    for read in 0..SETTLED_SAMPLES {
        for dialled in [Dialled::InTheClear, Dialled::Encrypted] {
            let refused = signed_handshake(&emulator, &websocket, WEBSOCKET_STAGE, dialled);
            assert_refused(
                &format!(
                    "the signed handshake once the stage was redeployed, {dialled:?} [read \
                     {read}]"
                ),
                &refused,
                FORBIDDEN,
                FORBIDDEN_MESSAGE,
            );
        }
    }

    // And the HTTP stages are unchanged by any of it.
    for stage in [DEFAULT_STAGE, MANUAL_STAGE] {
        let refused = signed_get(&emulator, &http, stage);
        assert_eq!(
            (refused.status, refused.message().as_str()),
            (NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {stage:?}: expected {NOT_FOUND} {NOT_FOUND_MESSAGE:?} after the WebSocket \
             redeploy, got {refused:?}; the log:\n{}",
            emulator.log()
        );
    }
}

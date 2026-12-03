// SPDX-License-Identifier: CC0-1.0

//! What a SIGNED RFC 6455 opening handshake earns at the socket a WEBSOCKET api announces,
//! on an emulator that VERIFIES request signatures.
//!
//! The rule under test, one level above the recorded case:
//!
//! > A route whose `AuthorizationType` is `AWS_IAM` — "AWS_IAM for using AWS IAM permissions"
//! > (`Route$AuthorizationType`) — admits its caller on a credential the emulator serving the
//! > request can VERIFY under the data plane's own signing name, and that question is decided
//! > the same way at EVERY address the api is served at: a surface holding a handle onto the
//! > emulator reaches the same authenticator and the same credential store through it, so a
//! > correctly signed call is admitted there and a credential that does not authenticate —
//! > an access key id the emulator holds no secret for, a signature over another request or
//! > for another signing name, none at all — earns that route's own refusal. The api's own
//! > socket is such a surface: it is handed the connection's bytes rather than a request
//! > served under a context, and the handle the operation that opened it was given is what
//! > the verification reads the accepted credentials off.
//!
//! For the WEBSOCKET plane that refusal is `403` `{"message":"Forbidden"}` beside the ids of
//! the call, and an admitted connection request is answered `101 Switching Protocols` once the
//! `$connect` route's own backend has admitted it.
//!
//! The second table is the deploy-gated half of `Api$DisableExecuteApiEndpoint` driven over
//! that same signed handshake: a stage pinned to a deployment released before the member was
//! set keeps COMPLETING the signed handshake until a deployment released after it is the one
//! that stage serves, and only then is the handshake refused. `disabled_execute_api_endpoint_
//! deploy_gating.rs` spans the stage shapes and both protocols of that member over an
//! unsigned handshake; what is added here is the leg a client of an `AWS_IAM` `$connect`
//! route actually drives, where the handshake has to be admitted on its signature first.
//!
//! The rows span what the rule generalises over: WHICH credential the handshake presents (the
//! one this emulator published, that key id with another secret, an access key id never
//! issued, none at all), WHICH signing name the signature is computed under (the data plane's
//! own and this service's control plane), WHETHER the request sent is the request signed (a
//! target changed after signing), and WHICH `AuthorizationType` the `$connect` route declares
//! (`AWS_IAM`, and the open access `NONE` leaves a route at).
//!
//! AWS Lambda is mounted beside this service on one engine because a connection request is
//! admitted by the REPLY the `$connect` route's integration produced, so a completed handshake
//! is one whose backend really ran.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::http_api_backend_dispatch::{activate, package};
use crate::websocket_connect_identity_source_socket_answer::{
    answered_at, Answered, SWITCHING_PROTOCOLS,
};
use crate::websocket_transport_data_plane::dial_loopback;

/// The Region every call below is signed for, and the Region the function's ARN names.
const REGION: &str = "us-east-1";

/// The signing name an invoke of a deployed stage — an opening handshake included — is signed
/// under: the `execute-api` service AWS publishes the invoke endpoint and the
/// `execute-api:Invoke` action under, which is NOT this service's own (its control plane's,
/// `apigateway`).
const INVOKE_SIGNING_NAME: &str = "execute-api";

/// This service's own control-plane signing name, which a handshake signed for it is NOT
/// signed under.
const CONTROL_PLANE_SIGNING_NAME: &str = "apigateway";

/// The status and sentence a WEBSOCKET api's `execute-api` endpoint refuses a connection
/// request it does not admit with.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The sentence the same status carries for a handshake that presented NO credential at all,
/// which is a different class to the client: it has yet to sign its request, where a refused
/// credential was presented and did not admit the call.
const MISSING_TOKEN_MESSAGE: &str = "Missing Authentication Token";

/// The members a refusal the gateway states on this plane carries, and nothing else: the
/// sentence, and the two ids that name the call. Both ids are per-request values.
const REFUSAL_MEMBERS: [&str; 3] = ["connectionId", "message", "requestId"];

/// The handler every deployment package below exposes, and a well-formed execution role ARN.
const HANDLER: &str = "lambda_function.lambda_handler";
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Timeout` the function is configured with, in seconds: one run's own wall clock, which
/// has to cover starting the runtime on a loaded host. No case asserts on it.
const FUNCTION_TIMEOUT_SECONDS: i32 = 29;

/// The `$connect` handler the routes front: it admits every connection request it is handed,
/// so what decides a handshake below is the AUTHORIZATION in front of it and the endpoint
/// gate, never the backend.
const ADMITS_THE_CONNECTION: &str =
    "def lambda_handler(event, context):\n    return {'statusCode': 200}\n";

/// An access key id in the prefix AWS mints long-term credentials under that this emulator
/// never issued, and a secret in the shape of one.
const NEVER_ISSUED_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";
const ANOTHER_SECRET: &str = "0123456789abcdef0123456789abcdef01234567";

/// How long a case keeps asking for the answer a step it is waiting on owes — a function whose
/// runtime is still starting makes the gateway answer its own `500` for the connection request
/// — and how long between two looks. Generous on purpose: nothing here asserts on how fast
/// this host runs, and what is waited for is the ANSWER rather than the clock.
const ADMISSION_BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How many times a case looks at an answer it expects to be UNCHANGED by a control-plane
/// call: more than once, because what the rule claims is that the stage keeps answering the
/// same way rather than that it happened to once.
const SETTLED_READS: usize = 3;

/// This service and AWS Lambda on ONE engine, VERIFYING request signatures — the emulator a
/// client that signs its calls talks to, and the only one on which what a credential decides
/// is observable at all.
fn verifying_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Turned on BEFORE anything is created: the handle a socket is opened with carries the
    // credentials the router vended at that moment, so an api minted by an emulator that
    // verified nothing would go on verifying nothing.
    router.set_request_authentication(true);
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The credential pair this emulator accepts, read off a handle onto it.
fn published_credential(callback: &EmbeddedEmulator) -> (String, String) {
    callback
        .credentials()
        .into_iter()
        .find_map(|credential| match credential {
            ::emulator_server::VendedCredentials::AwsAccessKey {
                access_key_id,
                secret_access_key,
            } => Some((access_key_id, secret_access_key)),
            _ => None,
        })
        .expect("an emulator verifying signatures publishes an access key")
}

/// One REALLY SIGNED request against the emulator, answered with its status and parsed body.
///
/// Every setup call is signed with the credential this emulator published, through the tree's
/// one in-process signer: with authentication on there is no other way in, and the api has to
/// be minted by the verifying emulator for its socket to verify anything.
async fn signed_call(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    signing_name: &str,
    what: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let payload = body
        .map(|value| value.to_string().into_bytes())
        .unwrap_or_default();
    let mut request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .body(payload)
        .expect("the request builds");
    ::service_common::in_process_sigv4::sign_callback_request(
        &mut request,
        signing_name,
        REGION,
        callback,
    )
    .await
    .unwrap_or_else(|error| panic!("setup {what}: the request must sign, got {error}"));
    let (parts, body) = request.into_parts();
    let response = emulator
        .dispatch(::http::Request::from_parts(
            parts,
            ::bytes::Bytes::from(body),
        ))
        .await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One control-plane call of THIS service that has to answer `expected`, parsed.
async fn control(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    what: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let (status, answered) = signed_call(
        emulator,
        callback,
        CONTROL_PLANE_SIGNING_NAME,
        what,
        method,
        uri,
        body,
    )
    .await;
    assert_eq!(
        status, expected,
        "setup {what}: must answer {expected}, got {status} {answered}"
    );
    answered
}

/// A required non-empty string member of an answer.
fn member(what: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what}: must carry a non-empty {name:?}, got {body}"))
}

/// Create the `$connect` handler, bring the activation the clock owes forward, and grant API
/// Gateway the invocation of it — the `AddPermission` a client makes beside the function it
/// fronts a route with. Answers its ARN.
async fn given_function(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) -> String {
    let (status, created) = signed_call(
        emulator,
        callback,
        "lambda",
        "CreateFunction",
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(ADMITS_THE_CONNECTION)),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: must answer 201, got {status} {created}"
    );
    activate(engine);
    let (status, granted) = signed_call(
        emulator,
        callback,
        "lambda",
        "AddPermission",
        "POST",
        &format!("/2015-03-31/functions/{name}/policy"),
        Some(json!({
            "StatementId": "apigateway-may-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission: must answer 201, got {status} {granted}"
    );
    member("CreateFunction", &created, "FunctionArn")
}

/// One WEBSOCKET api a case dials: its id, the stage it serves, and the `host:port` of the
/// socket its `ApiEndpoint` announces.
struct Served {
    api_id: String,
    stage: String,
    authority: String,
}

/// Create a WEBSOCKET api whose `$connect` route declares `authorization_type` over an
/// `AWS_PROXY` integration on `function_arn`, with `stage` pinned to a deployment of its own —
/// the two calls a client makes when it releases a stage itself.
async fn given_api(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    name: &str,
    authorization_type: &str,
    stage: &str,
    function_arn: &str,
) -> Served {
    let api = control(
        emulator,
        callback,
        "CreateApi",
        "POST",
        "/v2/apis",
        Some(json!({
            "name": name,
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action",
        })),
        201,
    )
    .await;
    let api_id = member("CreateApi", &api, "apiId");
    let announced = member("CreateApi", &api, "apiEndpoint");
    let authority = announced
        .strip_prefix("wss://")
        .unwrap_or_else(|| {
            panic!("setup CreateApi: a WEBSOCKET api announces a wss:// socket, got {announced:?}")
        })
        .to_string();

    let integration = control(
        emulator,
        callback,
        "CreateIntegration",
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function_arn,
        })),
        201,
    )
    .await;
    let integration_id = member("CreateIntegration", &integration, "integrationId");
    control(
        emulator,
        callback,
        "CreateRoute",
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": "$connect",
            "target": format!("integrations/{integration_id}"),
            "authorizationType": authorization_type,
        })),
        201,
    )
    .await;
    control(
        emulator,
        callback,
        "CreateStage",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": stage })),
        201,
    )
    .await;
    control(
        emulator,
        callback,
        "CreateDeployment",
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(json!({ "stageName": stage })),
        201,
    )
    .await;
    Served {
        api_id,
        stage: stage.to_string(),
        authority,
    }
}

/// The deployment `stage` reports serving, which is what says a redeploy reached it.
async fn serving(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    served: &Served,
) -> String {
    let fetched = control(
        emulator,
        callback,
        "GetStage",
        "GET",
        &format!("/v2/apis/{}/stages/{}", served.api_id, served.stage),
        None,
        200,
    )
    .await;
    member("GetStage", &fetched, "deploymentId")
}

/// How a row's handshake is signed, or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signed {
    /// With the credential this emulator published, under `signing_name`.
    Published(&'static str),
    /// With the published access key id and another secret.
    AnotherSecret,
    /// With an access key id this emulator never issued.
    NeverIssued,
    /// Not at all: the handshake carries no AWS credential.
    Not,
}

/// Write one opening handshake to `authority`'s `path`, signed as `how` says, and read the
/// answer off the wire.
///
/// `sent` is the request target the handshake actually ASKS for: the same as `path` for every
/// row but the one that alters the request after signing, where the signature is then one over
/// a request nobody sent.
async fn handshake(
    case: &str,
    authority: &str,
    path: &str,
    sent: &str,
    how: Signed,
    callback: &EmbeddedEmulator,
) -> Answered {
    // What the signature covers: the method, the request target and the `Host` — the one field
    // a SigV4 signature always names (the authority the request was addressed to). The RFC 6455
    // fields the writer adds beside it are no part of the canonical request, exactly as they are
    // not for a WebSocket client that signs its own handshake.
    let mut request = ::http::Request::builder()
        .method("GET")
        .uri(format!("ws://{authority}{path}"))
        .header("host", authority)
        .body(Vec::new())
        .expect("the handshake request builds");
    match how {
        Signed::Not => {}
        Signed::Published(signing_name) => {
            ::service_common::in_process_sigv4::sign_callback_request(
                &mut request,
                signing_name,
                REGION,
                callback,
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the handshake must sign, got {error}"));
        }
        Signed::AnotherSecret => {
            let (key_id, _secret) = published_credential(callback);
            ::service_common::in_process_sigv4::sign_in_process_request_as(
                &mut request,
                INVOKE_SIGNING_NAME,
                REGION,
                &key_id,
                ANOTHER_SECRET,
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the handshake must sign, got {error}"));
        }
        Signed::NeverIssued => {
            ::service_common::in_process_sigv4::sign_in_process_request_as(
                &mut request,
                INVOKE_SIGNING_NAME,
                REGION,
                NEVER_ISSUED_KEY_ID,
                ANOTHER_SECRET,
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the handshake must sign, got {error}"));
        }
    }
    // Only what SIGNING added travels as an extra field; the `Host` the writer states itself,
    // under the same name and value the signature was computed over.
    let credential: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter(|(name, _)| name.as_str() != "host")
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let fields: Vec<(&str, &str)> = credential
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let stream = dial_loopback(case, authority).await.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the announced socket {authority:?} must accept a connection, got \
             {error}"
        )
    });
    answered_at(case, stream, authority, sent, &fields).await
}

/// Assert the handshake COMPLETED: `101`, with the accept field RFC 6455 §4.2.2 requires of a
/// server that switched the protocol.
fn assert_completed(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, SWITCHING_PROTOCOLS,
        "case {case:?}: expected the handshake completed {SWITCHING_PROTOCOLS}, got {} with \
         head {:?} and body {:?}",
        answered.status, answered.head, answered.body
    );
    assert!(
        answered
            .head
            .to_ascii_lowercase()
            .contains("sec-websocket-accept"),
        "case {case:?}: a completed handshake carries the accept field, got {:?}",
        answered.head
    );
}

/// Assert the handshake was REFUSED `status`, in the envelope that names the call: the
/// sentence of the class, the three members [`REFUSAL_MEMBERS`] and nothing else.
fn assert_refused(case: &str, answered: &Answered, status: u16, message: &str) {
    assert_eq!(
        answered.status, status,
        "case {case:?}: expected the handshake refused {status}, got {} with head {:?} and \
         body {:?}",
        answered.status, answered.head, answered.body
    );
    let document: Value = serde_json::from_str(&answered.body).unwrap_or(Value::Null);
    let object = document.as_object().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected a JSON object naming the refused call, got {:?}",
            answered.body
        )
    });
    let mut members: Vec<&str> = object.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        REFUSAL_MEMBERS.to_vec(),
        "case {case:?}: expected exactly the members {REFUSAL_MEMBERS:?}, got {:?}",
        answered.body
    );
    assert_eq!(
        object.get("message").and_then(Value::as_str),
        Some(message),
        "case {case:?}: expected the refusal worded {message:?}, got {:?}",
        answered.body
    );
}

/// Look again until the correctly signed handshake is COMPLETED, and answer what was read
/// last: the `$connect` route's function has a runtime to start on its first call, which the
/// gateway answers its own `500` for while it is starting, so what a case waits for is the
/// ADMISSION rather than a span of the clock.
async fn completed_once_admitted(
    case: &str,
    served: &Served,
    callback: &EmbeddedEmulator,
) -> Answered {
    let path = format!("/{}", served.stage);
    let deadline = Instant::now() + ADMISSION_BUDGET;
    loop {
        let answered = handshake(
            case,
            &served.authority,
            &path,
            &path,
            Signed::Published(INVOKE_SIGNING_NAME),
            callback,
        )
        .await;
        if answered.status == SWITCHING_PROTOCOLS || Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row of the signature table: how the handshake is signed, whether the request is altered
/// after signing, and the answer that earns.
struct Row {
    case: &'static str,
    signed: Signed,
    altered: bool,
    /// `None` for a handshake that has to complete, and the status and sentence a refused one
    /// carries.
    refused: Option<(u16, &'static str)>,
}

const ROWS: &[Row] = &[
    Row {
        case: "the credential this emulator published, signed for the data plane's own name",
        signed: Signed::Published(INVOKE_SIGNING_NAME),
        altered: false,
        refused: None,
    },
    Row {
        case: "the same credential, signed for this service's control plane instead",
        signed: Signed::Published(CONTROL_PLANE_SIGNING_NAME),
        altered: false,
        refused: Some((FORBIDDEN, FORBIDDEN_MESSAGE)),
    },
    Row {
        case: "correctly signed, then the request target altered after signing",
        signed: Signed::Published(INVOKE_SIGNING_NAME),
        altered: true,
        refused: Some((FORBIDDEN, FORBIDDEN_MESSAGE)),
    },
    Row {
        case: "the published access key id with another secret",
        signed: Signed::AnotherSecret,
        altered: false,
        refused: Some((FORBIDDEN, FORBIDDEN_MESSAGE)),
    },
    Row {
        case: "an access key id this emulator never issued",
        signed: Signed::NeverIssued,
        altered: false,
        refused: Some((FORBIDDEN, FORBIDDEN_MESSAGE)),
    },
    Row {
        case: "no AWS credential at all",
        signed: Signed::Not,
        altered: false,
        // Nothing was presented to authenticate, which is the missing-token class rather than
        // the forbidden one a refused credential earns.
        refused: Some((FORBIDDEN, MISSING_TOKEN_MESSAGE)),
    },
    Row {
        case: "the credential this emulator published again, after every refusal above",
        signed: Signed::Published(INVOKE_SIGNING_NAME),
        altered: false,
        refused: None,
    },
];

/// RULE: an `AWS_IAM` `$connect` route admits the caller whose signature the emulator serving
/// the handshake can VERIFY — at the api's own announced socket as at every other address that
/// api is served at — and refuses every credential that does not authenticate with that
/// route's own `403` `{"message":"Forbidden"}`, while a route left at open access is reached
/// signed or not.
#[tokio::test]
async fn an_iam_connect_route_admits_the_signature_this_emulator_verifies() {
    let (emulator, engine) = verifying_emulator();
    let callback = EmbeddedEmulator::from_router(emulator.clone());
    let function = given_function(&emulator, &callback, &engine, "signed-connect-handler").await;
    let gated = given_api(
        &emulator,
        &callback,
        "signed-connect-gated",
        "AWS_IAM",
        "live",
        &function,
    )
    .await;
    let open = given_api(
        &emulator,
        &callback,
        "signed-connect-open",
        "NONE",
        "live",
        &function,
    )
    .await;

    // The precondition the whole table rests on: the correctly signed handshake completes, so
    // the function's runtime is up and every refusal below is about the credential.
    let admitted = completed_once_admitted(
        "the credential this emulator published [precondition]",
        &gated,
        &callback,
    )
    .await;
    assert_completed(
        "the credential this emulator published [precondition]",
        &admitted,
    );

    let path = format!("/{}", gated.stage);
    for row in ROWS {
        let case = row.case;
        // Altering the request AFTER it was signed leaves the signature one over a request
        // nobody sent: a query parameter the canonical request did not cover.
        let sent = if row.altered {
            format!("{path}?altered=1")
        } else {
            path.clone()
        };
        let answered = handshake(
            case,
            &gated.authority,
            &path,
            &sent,
            row.signed,
            &callback,
        )
        .await;
        match row.refused {
            None => assert_completed(case, &answered),
            Some((status, message)) => assert_refused(case, &answered, status, message),
        }
    }

    // The control: the same unsigned handshake at a `$connect` route left at open access is
    // completed, so what the rows above were refused by is the credential the route requires
    // and not the socket.
    let open_path = format!("/{}", open.stage);
    let case = "a $connect route at open access, carrying no credential at all";
    let answered = handshake(
        case,
        &open.authority,
        &open_path,
        &open_path,
        Signed::Not,
        &callback,
    )
    .await;
    // Its own backend has a runtime to start too, so the admission is what is waited for.
    let answered = if answered.status == SWITCHING_PROTOCOLS {
        answered
    } else {
        let deadline = Instant::now() + ADMISSION_BUDGET;
        loop {
            tokio::time::sleep(LOOK_AGAIN).await;
            let again = handshake(
                case,
                &open.authority,
                &open_path,
                &open_path,
                Signed::Not,
                &callback,
            )
            .await;
            if again.status == SWITCHING_PROTOCOLS || Instant::now() >= deadline {
                break again;
            }
        }
    };
    assert_completed(case, &answered);
}

/// RULE: the `DisableExecuteApiEndpoint` a WEBSOCKET stage refuses the handshake by is the one
/// its SERVING DEPLOYMENT froze, so a stage pinned to a deployment released before the member
/// was set keeps COMPLETING the signed handshake until a deployment released after it is the
/// one that stage serves — and only then is the handshake refused `403`
/// `{"message":"Forbidden"}` beside the ids of the call, with the credential deciding nothing
/// about it.
#[tokio::test]
async fn a_signed_handshake_keeps_completing_until_the_disabled_endpoint_is_deployed() {
    let (emulator, engine) = verifying_emulator();
    let callback = EmbeddedEmulator::from_router(emulator.clone());
    let function = given_function(&emulator, &callback, &engine, "deploy-gated-handler").await;
    let served = given_api(
        &emulator,
        &callback,
        "signed-connect-deploy-gated",
        "AWS_IAM",
        "manual",
        &function,
    )
    .await;
    let case = "a manually released stage, signed handshake";
    let admitted = completed_once_admitted(case, &served, &callback).await;
    assert_completed(case, &admitted);
    let pinned = serving(&emulator, &callback, &served).await;

    // The api turns its default endpoint off. Nothing of the stage is redeployed.
    let updated = control(
        &emulator,
        &callback,
        "UpdateApi",
        "PATCH",
        &format!("/v2/apis/{}", served.api_id),
        Some(json!({ "disableExecuteApiEndpoint": true })),
        201,
    )
    .await;
    assert_eq!(
        updated
            .get("disableExecuteApiEndpoint")
            .and_then(Value::as_bool),
        Some(true),
        "setup UpdateApi: must report the member it was given, got {updated}"
    );
    let fetched = control(
        &emulator,
        &callback,
        "GetApi",
        "GET",
        &format!("/v2/apis/{}", served.api_id),
        None,
        200,
    )
    .await;
    assert_eq!(
        fetched
            .get("disableExecuteApiEndpoint")
            .and_then(Value::as_bool),
        Some(true),
        "setup GetApi: must report the member the api was patched with, got {fetched}"
    );

    // The stage keeps COMPLETING the signed handshake, read more than once: the claim is that
    // it goes on answering as it did, not that it happened to once.
    for read in 0..SETTLED_READS {
        let case = format!("{case}, after the member was set [read {read}]");
        let answered = handshake(
            &case,
            &served.authority,
            &format!("/{}", served.stage),
            &format!("/{}", served.stage),
            Signed::Published(INVOKE_SIGNING_NAME),
            &callback,
        )
        .await;
        assert_completed(&case, &answered);
    }

    // Now a deployment released AFTER the member changed becomes the one this stage serves —
    // `CreateDeployment` with no stage, then `UpdateStage` moving the stage onto it, the two
    // calls a deployment pipeline makes.
    let deployment = control(
        &emulator,
        &callback,
        "CreateDeployment",
        "POST",
        &format!("/v2/apis/{}/deployments", served.api_id),
        Some(json!({})),
        201,
    )
    .await;
    let deployment_id = member("CreateDeployment", &deployment, "deploymentId");
    control(
        &emulator,
        &callback,
        "UpdateStage",
        "PATCH",
        &format!("/v2/apis/{}/stages/{}", served.api_id, served.stage),
        Some(json!({ "deploymentId": deployment_id })),
        200,
    )
    .await;
    let redeployed = serving(&emulator, &callback, &served).await;
    assert_ne!(
        redeployed, pinned,
        "setup UpdateStage: the stage must serve the deployment released to it, not the one it \
         served before"
    );

    for read in 0..SETTLED_READS {
        let case = format!("{case}, once the stage was redeployed [read {read}]");
        let answered = handshake(
            &case,
            &served.authority,
            &format!("/{}", served.stage),
            &format!("/{}", served.stage),
            Signed::Published(INVOKE_SIGNING_NAME),
            &callback,
        )
        .await;
        assert_refused(&case, &answered, FORBIDDEN, FORBIDDEN_MESSAGE);
    }
}

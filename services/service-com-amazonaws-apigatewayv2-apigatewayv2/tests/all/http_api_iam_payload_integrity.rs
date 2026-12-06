// SPDX-License-Identifier: CC0-1.0

//! What an `AWS_IAM` route of a deployed HTTP api stage admits, against an emulator that
//! VERIFIES request signatures: the signature covers the PAYLOAD, so a request whose body was
//! changed after it was signed is refused and its integration is never performed.
//!
//! The RULE these rows assert, one level above the recorded case (one tampered POST):
//!
//! > A route whose `AuthorizationType` is `AWS_IAM` admits exactly the caller whose SigV4
//! > signature the serving emulator can verify over THIS request, under the signing name an
//! > invoke of a deployed stage is signed with (`execute-api`). The canonical request a SigV4
//! > signature is computed over includes the hash of the payload, so a request altered in ANY
//! > part the signature covers — the body's bytes, its length, the query, the signing name —
//! > carries a signature over a request nobody sent and earns the route's own `403`
//! > `{"message":"Forbidden"}`, with the route's integration not performed; only the request as
//! > signed reaches the function.
//!
//! The rows span what the rule generalises over: WHICH part of the signed request was altered
//! (one byte of the body, bytes appended to it, bytes removed from it, the query string), the
//! signing name the signature was computed under, and the request as it was signed — against
//! both an `AWS_IAM` route and a route open to everyone, where the same alteration changes
//! nothing because no credential decides that route.
//!
//! Authentication is genuinely ON for the whole suite: every control-plane call is signed with
//! the credential this emulator vends, which is what makes the admitted rows evidence of
//! anything. That the ADMITTED request reaches the function is asserted on the function's own
//! answer, and the refused rows are asserted on the gateway's envelope, which carries nothing
//! the function produced.
//!
//! What this suite does not own: WHO the admitted credential speaks for, which is
//! `http_api_iam_route_caller_identity.rs`, and the credential FORMS an `AWS_IAM` route admits
//! at all, which is `http_api_signed_invoke.rs`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{http, EmbeddedEmulator, MultiServiceRouter};

use crate::http_api_backend_dispatch::{activate, package};
use crate::websocket_handshake_data_plane::{send_with_body, Answer};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The signing name an invoke of a deployed stage is signed under — the `execute-api` service
/// AWS publishes the invoke endpoint under — and this service's own, which its CONTROL plane is
/// signed under and which an invoke is therefore not.
const INVOKE_SIGNING_NAME: &str = "execute-api";
const CONTROL_SIGNING_NAME: &str = "apigateway";

/// The signing name AWS Lambda's own control plane is signed under: the suite creates the
/// function its routes front over the same emulator.
const LAMBDA_SIGNING_NAME: &str = "lambda";

/// The handler every row reaches, which answers the body it was handed: an admitted request is
/// observed by the function's own answer, and a refused one never reaches it.
const REPORTS_THE_BODY: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   return {'statusCode': 200, 'headers': {'content-type': 'application/json'},\n\
     \x20            'body': json.dumps({'served_by': 'function',\n\
     \x20                                'body': event.get('body')})}\n";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Timeout` the function is configured with, in seconds: a run's own wall clock, held
/// under the integration timeout the gateway defaults to, so the gateway's wait is what bounds
/// a route's answer. No row asserts on it.
const FUNCTION_TIMEOUT_SECONDS: i32 = 29;

/// The handler every deployment package exposes.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The stage the api is deployed to: the one that serves the api's root.
const STAGE: &str = "$default";

/// The status and sentence an `AWS_IAM` route earns a caller it does not admit.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The body as the client SIGNS it, and the alterations the rows make to it afterwards.
const SIGNED_BODY: &[u8] = br#"{"transfer": 10, "currency": "EUR"}"#;

/// This service and AWS Lambda on ONE engine, VERIFYING request signatures as a started
/// emulator with request authentication on does.
fn verifying_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.set_request_authentication(true);
    (router, engine)
}

/// One control-plane request SIGNED with the credential this emulator vends, which is what
/// every call below has to carry while request authentication is on.
async fn signed_call(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let payload = match &body {
        Some(value) => serde_json::to_vec(value).expect("the body serializes"),
        None => Vec::new(),
    };
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    ::service_common::in_process_sigv4::sign_callback_request(
        &mut request,
        signing_name,
        REGION,
        callback,
    )
    .await
    .unwrap_or_else(|error| panic!("the control-plane request must sign: {error}"));
    let (parts, payload) = request.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(payload));
    let response = emulator.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Create the function the routes front, bring the activation the clock owes forward, and give
/// the gateway the resource-based permission it needs to invoke it. Answers its ARN.
async fn given_function(
    emulator: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    callback: &EmbeddedEmulator,
    name: &str,
) -> String {
    let (status, created) = signed_call(
        emulator,
        callback,
        LAMBDA_SIGNING_NAME,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "Code": {
                "ZipFile": ::base64::Engine::encode(
                    &::base64::engine::general_purpose::STANDARD,
                    package(REPORTS_THE_BODY),
                ),
            },
        })),
    )
    .await;
    assert_eq!(status, 201, "CreateFunction answered {status} {created}");
    activate(engine);
    let (status, granted) = signed_call(
        emulator,
        callback,
        LAMBDA_SIGNING_NAME,
        "POST",
        &format!("/2015-03-31/functions/{name}/policy"),
        Some(json!({
            "StatementId": "gateway-may-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
        })),
    )
    .await;
    assert_eq!(status, 201, "AddPermission answered {status} {granted}");
    created
        .get("FunctionArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("CreateFunction answered no FunctionArn in {created}"))
        .to_string()
}

/// An api fronting that function through two `POST` routes — one `AWS_IAM`, one open to
/// everyone — on a stage that serves the api's root. Answers the host its `ApiEndpoint` names.
async fn deploy(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    function: &str,
) -> String {
    let (status, api) = signed_call(
        emulator,
        callback,
        CONTROL_SIGNING_NAME,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "payload-integrity-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(status, 201, "CreateApi answered {status} {api}");
    let api_id = api
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let host = api
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_once("://")
        .map(|(_scheme, rest)| rest.to_string())
        .unwrap_or_default();
    let (status, integration) = signed_call(
        emulator,
        callback,
        CONTROL_SIGNING_NAME,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": function,
            "payloadFormatVersion": "2.0",
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "CreateIntegration answered {status} {integration}"
    );
    let integration_id = integration
        .get("integrationId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    for (path, authorization_type) in [(GUARDED_PATH, "AWS_IAM"), (OPEN_PATH, "NONE")] {
        let (status, route) = signed_call(
            emulator,
            callback,
            CONTROL_SIGNING_NAME,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": format!("POST {path}"),
                "authorizationType": authorization_type,
                "target": format!("integrations/{integration_id}"),
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "CreateRoute(POST {path}) answered {status} {route}"
        );
    }
    let (status, stage) = signed_call(
        emulator,
        callback,
        CONTROL_SIGNING_NAME,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE, "autoDeploy": true })),
    )
    .await;
    assert_eq!(status, 201, "CreateStage answered {status} {stage}");
    host
}

/// The route that requires a credential of its caller, and the one open to everyone.
const GUARDED_PATH: &str = "/transfer";
const OPEN_PATH: &str = "/open";

/// What a row does to the request AFTER it was signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alteration {
    /// Nothing: the request is sent exactly as it was signed.
    None,
    /// One byte of the body is a different value, the body's length unchanged.
    BodyByteChanged,
    /// Bytes are appended to the body.
    BodyExtended,
    /// Bytes are taken off the body.
    BodyTruncated,
    /// A query parameter is added, which the signature does not cover either.
    QueryAdded,
}

impl Alteration {
    /// The body as the request is SENT, for the body this row was signed over.
    fn body(self) -> Vec<u8> {
        match self {
            Self::BodyByteChanged => br#"{"transfer": 90, "currency": "EUR"}"#.to_vec(),
            Self::BodyExtended => br#"{"transfer": 10, "currency": "EUR"}  "#.to_vec(),
            Self::BodyTruncated => br#"{"transfer": 1, "currency": "EUR"}"#.to_vec(),
            Self::None | Self::QueryAdded => SIGNED_BODY.to_vec(),
        }
    }
}

/// One row: what was altered after signing, which signing name the signature was computed
/// under, and whether the request still carries the signature of the request it IS.
struct Row {
    case: &'static str,
    signing_name: &'static str,
    altered: Alteration,
}

/// Every row this suite sends to both routes.
const ROWS: &[Row] = &[
    Row {
        case: "the request exactly as it was signed",
        signing_name: INVOKE_SIGNING_NAME,
        altered: Alteration::None,
    },
    Row {
        case: "one byte of the body changed after signing",
        signing_name: INVOKE_SIGNING_NAME,
        altered: Alteration::BodyByteChanged,
    },
    Row {
        case: "bytes appended to the body after signing",
        signing_name: INVOKE_SIGNING_NAME,
        altered: Alteration::BodyExtended,
    },
    Row {
        case: "bytes taken off the body after signing",
        signing_name: INVOKE_SIGNING_NAME,
        altered: Alteration::BodyTruncated,
    },
    Row {
        case: "a query parameter added after signing",
        signing_name: INVOKE_SIGNING_NAME,
        altered: Alteration::QueryAdded,
    },
    Row {
        case: "the body as signed, but signed for this service's control plane instead",
        signing_name: CONTROL_SIGNING_NAME,
        altered: Alteration::None,
    },
];

/// Send one row to `path`: the request is signed over [`SIGNED_BODY`] and then altered as the
/// row says before it is sent.
async fn sent(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    host: &str,
    case: &str,
    path: &str,
    row: &Row,
) -> Answer {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json")
        .body(SIGNED_BODY.to_vec())
        .expect("a well-formed request");
    ::service_common::in_process_sigv4::sign_callback_request(
        &mut request,
        row.signing_name,
        REGION,
        callback,
    )
    .await
    .unwrap_or_else(|error| panic!("case {case:?}: the invoke must sign: {error}"));
    let signed: Vec<(String, String)> = request
        .headers()
        .iter()
        // The sender carries the `Host` itself, and a field line stated twice is a different
        // canonical request from the one the signature was computed over.
        .filter(|(name, _)| name.as_str() != "host")
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let headers: Vec<(&str, &str)> = signed
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let addressed = if row.altered == Alteration::QueryAdded {
        format!("{path}?altered=1")
    } else {
        path.to_string()
    };
    send_with_body(
        emulator,
        host,
        "POST",
        &addressed,
        &headers,
        row.altered.body(),
    )
    .await
}

/// RULE: an `AWS_IAM` route serves the request as SIGNED and refuses every alteration of it
/// `403` `{"message":"Forbidden"}`, with its integration never performed — while a route open
/// to everyone serves them all, because no credential decides that route.
#[tokio::test]
async fn an_aws_iam_route_refuses_a_request_altered_after_it_was_signed() {
    let (emulator, engine) = verifying_emulator();
    let callback = EmbeddedEmulator::from_router(emulator.clone());
    let function = given_function(&emulator, &engine, &callback, "integrity-reports-body").await;
    let host = deploy(&emulator, &callback, &function).await;

    // The control: this emulator really does verify credentials, so a modelled control-plane
    // call carrying no signature at all is refused by it.
    let unsigned: Answer = send_with_body(
        &emulator,
        &format!("{CONTROL_SIGNING_NAME}.{REGION}.amazonaws.com"),
        "GET",
        "/v2/apis",
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        unsigned.status, FORBIDDEN,
        "case \"the control: request authentication is on\": expected the credential gate's \
         {FORBIDDEN}, got {}",
        unsigned.summary()
    );

    for row in ROWS {
        // The `AWS_IAM` route: only the request as signed for this plane's own signing name is
        // served, and every other row is the route's own refusal.
        let admitted =
            row.altered == Alteration::None && row.signing_name == INVOKE_SIGNING_NAME;
        let case = format!("{} on an AWS_IAM route", row.case);
        let answer = sent(&emulator, &callback, &host, &case, GUARDED_PATH, row).await;
        if admitted {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the function's 200, got {}",
                answer.summary()
            );
            assert_eq!(
                answer.body,
                json!({
                    "served_by": "function",
                    "body": String::from_utf8_lossy(SIGNED_BODY),
                }),
                "case {case:?}: expected the body as signed to reach the function, got {}",
                answer.summary()
            );
        } else {
            assert_eq!(
                answer.status, FORBIDDEN,
                "case {case:?}: expected the route's own {FORBIDDEN}, got {}",
                answer.summary()
            );
            assert_eq!(
                answer.body,
                json!({ "message": FORBIDDEN_MESSAGE }),
                "case {case:?}: expected the gateway's own envelope and nothing the function \
                 produced, got {}",
                answer.summary()
            );
        }

        // The same request to a route open to everyone: what it carries decides nothing, so the
        // function runs on the body that was SENT, altered or not.
        let case = format!("{} on a route open to everyone", row.case);
        let answer = sent(&emulator, &callback, &host, &case, OPEN_PATH, row).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the function's 200, got {}",
            answer.summary()
        );
        let delivered = row.altered.body();
        assert_eq!(
            answer.body,
            json!({
                "served_by": "function",
                "body": String::from_utf8_lossy(&delivered),
            }),
            "case {case:?}: expected the body that was sent to reach the function, got {}",
            answer.summary()
        );
    }
}

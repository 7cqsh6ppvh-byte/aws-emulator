// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SIGNED half of the `execute-api` HTTP data plane: what a
//! deployed HTTP api stage answers a request that carries a SigV4 credential with, on an
//! emulator that verifies request signatures and on one that verifies none.
//!
//! The RULE under test, over a SET of requests rather than one recorded call: every request
//! addressed to a deployed stage is answered by THE STAGE, from the api's own records —
//! the integration's answer, or the status and sentence the route's own records earn it —
//! and never by a credential gate keyed to another signing name. An invoke is signed under
//! the data plane's own signing name (the `execute-api` service AWS publishes the invoke
//! endpoint and the `execute-api:Invoke` action under), which is not the signing name of
//! this service's control plane, so a gate keyed to the control plane's name would refuse
//! every correctly signed invoke before the stage was reached.
//!
//! What a route whose `AuthorizationType` is `AWS_IAM` admits is part of that answer: its
//! caller is admitted only by a credential the emulator serving the request can VERIFY under
//! this plane's signing name, so on an emulator that verifies signatures a credential it
//! cannot verify — an access key id it holds no secret for, a signature over something else
//! — earns that route's own `403` `{"message":"Forbidden"}`, exactly as carrying no
//! credential at all does, while on an emulator that verifies none every presented
//! credential is admitted as it stands. A route "open to everyone" (`NONE`) is reached
//! either way, signed or not.
//!
//! The rows span what the rule generalises over: WHICH credential form the request carries
//! (an `Authorization` header, a session credential with its security token, a presigned
//! URL's query credential, a scope naming another Region, no credential at all), WHICH
//! `AuthorizationType` the route declares (`AWS_IAM` and `NONE`), WHICH path is named (a
//! route of the api and one it holds none for), HOW the request addresses the api (its
//! own endpoint host and the rewritten endpoint a client that resolves that host nowhere
//! uses) — and whether the emulator serving it verifies signatures at all, which every row
//! is sent against both of.
//!
//! Authentication is genuinely ON for the second pass: the control asserts a modelled
//! control-plane operation is refused by the same emulator, which is what makes those rows
//! evidence of anything. That a correctly signed invoke of an `AWS_IAM` route IS admitted by
//! a verifying emulator is pinned, with a real signature, in
//! `core/router/tests/all/apigatewayv2_iam_route_verifies_its_callers_signature.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::{http, EmbeddedEmulator, MultiServiceRouter};

use crate::api_lifecycle::{as_str, call, emulator};
use crate::websocket_handshake_data_plane::{message, send, Answer};

/// The Region the control-plane requests are signed for, and so the Region the api's own
/// endpoint host names. It is [`crate::api_lifecycle::call`]'s own.
const REGION: &str = "eu-west-1";

/// The signing name an invoke of a deployed stage is signed under: the `execute-api`
/// service, which AWS publishes the invoke endpoint and the `execute-api:Invoke` action
/// under. NOT this service's own signing name, which is its control plane's (`apigateway`).
const INVOKE_SIGNING_NAME: &str = "execute-api";

/// The emulator's own endpoint, which a client that resolves the api's endpoint host
/// nowhere sends as the `Host` instead.
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The status and sentence an ADMITTED request earns: its route's integration names a
/// backend this emulator cannot call, so the gateway answers as it does for an integration
/// that produced no response. Asserting it is how a case observes that the request reached
/// the integration at all.
const INTEGRATION_REACHED: u16 = 500;
const INTEGRATION_REACHED_MESSAGE: &str = "Internal Server Error";

/// The status and sentence an `AWS_IAM` route earns a caller it does not admit: one that
/// presented no AWS credential at all, and one whose credential the serving emulator cannot
/// verify.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status and sentence a request matching no route of the api earns.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The code the emulator's own credential gate refuses an unverifiable request with — the
/// answer that must never stand in front of the data plane. It is the gate's, not AWS's:
/// the control below asserts it on a MODELLED operation, which is where it belongs.
const CREDENTIAL_GATE_CODE: &str = "AccessDenied";

/// A value in the shape of a SigV4 signature: 64 lowercase hex characters, as
/// `AWS4-HMAC-SHA256` produces.
const SIGNATURE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A value in the shape of a session token, as temporary credentials carry one.
const SESSION_TOKEN: &str = "FwoGZXIvYXdzEBYaDEVNVUxBVE9SU0VTU0lPTg";

/// The `x-amz-date` a header-signed request carries, and the date part of its scope.
const AMZ_DATE: &str = "20261021T000000Z";
const SCOPE_DATE: &str = "20261021";

/// The `Authorization` header a request signed for `region` under the data plane's own
/// signing name carries.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 \
         Credential=AKIDEXAMPLE/{SCOPE_DATE}/{region}/{INVOKE_SIGNING_NAME}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature={SIGNATURE}"
    )
}

/// The query a presigned URL signed for `region` carries its credential in.
fn presigned_query(region: &str) -> String {
    format!(
        "?X-Amz-Algorithm=AWS4-HMAC-SHA256\
         &X-Amz-Credential=AKIDEXAMPLE%2F{SCOPE_DATE}%2F{region}%2F{INVOKE_SIGNING_NAME}\
         %2Faws4_request\
         &X-Amz-Date={AMZ_DATE}&X-Amz-Expires=300&X-Amz-SignedHeaders=host\
         &X-Amz-Signature={SIGNATURE}"
    )
}

/// What a client needs to address the deployed api.
struct Deployed {
    api_id: String,
    endpoint_host: String,
}

/// Create an HTTP api with a Lambda-backed `AWS_PROXY` integration behind two routes — one
/// `AWS_IAM`, one `NONE` — and an auto-deploying stage.
async fn deploy(emulator: &MultiServiceRouter) -> Deployed {
    let (status, api) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "signed-invoke-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case CreateApi: expected 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let endpoint = as_str(&api, "apiEndpoint");
    let endpoint_host = endpoint
        .split_once("://")
        .map_or(endpoint.as_str(), |(_scheme, host)| host)
        .to_string();

    let (status, integration) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "AWS_PROXY",
            "integrationUri": format!("arn:aws:lambda:{REGION}:000000000000:function:echo"),
            "payloadFormatVersion": "2.0"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case CreateIntegration: expected 201, got {status} {integration}"
    );
    let integration_id = as_str(&integration, "integrationId");

    for (route_key, authorization_type) in [("GET /signed", "AWS_IAM"), ("GET /open", "NONE")] {
        let (status, route) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}"),
                "authorizationType": authorization_type,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case CreateRoute({route_key}): expected 201, got {status} {route}"
        );
    }

    let (status, stage) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case CreateStage: expected 201, got {status} {stage}"
    );
    assert!(
        stage.get("deploymentId").and_then(Value::as_str).is_some(),
        "case CreateStage: an auto-deploying stage must carry a deployment, got {stage}"
    );

    Deployed {
        api_id,
        endpoint_host,
    }
}

/// Assert the emulator really does verify credentials: a modelled control-plane operation
/// carrying the harness's unsigned credential scope is refused by it, with the status and
/// the code the emulator's credential gate answers — not merely with some non-success a
/// routing failure would also produce.
async fn assert_authenticating(emulator: &MultiServiceRouter) {
    let (status, body) = call(emulator, "GET", "/v2/apis", None).await;
    let code = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        (status, code),
        (403, CREDENTIAL_GATE_CODE),
        "case \"the control: request authentication is on\": expected the credential gate's \
         403 {CREDENTIAL_GATE_CODE}, got {status} {body}"
    );
}

/// One invoke of the deployed stage: how it is addressed, what it carries, and the answer
/// the api's own records earn it — on an emulator that verifies no signature, and on one
/// that verifies them.
struct Row<'c> {
    case: &'c str,
    method: &'c str,
    /// The endpoint the request is SENT to: the api's own, or the emulator's own.
    host: String,
    /// The path as a client writes it, with any presigned query.
    path: String,
    headers: &'c [(&'c str, &'c str)],
    /// The status and sentence an emulator that verifies NO signature answers.
    answered: (u16, &'c str),
    /// The status and sentence an emulator that VERIFIES signatures answers, which differs
    /// only where the row presents a credential that emulator cannot verify to a route that
    /// requires one.
    verified: (u16, &'c str),
}

/// Assert one invoke was answered with the status and `{"message": …}` sentence expected.
fn answered(case: &str, answer: &Answer, status: u16, sentence: &str) {
    assert_eq!(
        answer.status, status,
        "case {case:?}: expected {status}, got {}",
        answer.summary()
    );
    assert_eq!(
        message(answer),
        sentence,
        "case {case:?}: expected the sentence {sentence:?}, got {}",
        answer.summary()
    );
}

#[tokio::test]
async fn every_signed_invoke_of_a_deployed_http_stage_is_answered_by_the_stage() {
    let mut emulator = emulator();
    let deployed = deploy(&emulator).await;

    let header = authorization(REGION);
    let other_region = authorization("ap-southeast-2");
    let session: &[(&str, &str)] = &[
        ("authorization", header.as_str()),
        ("x-amz-date", AMZ_DATE),
        ("x-amz-security-token", SESSION_TOKEN),
    ];
    let signed: &[(&str, &str)] = &[("authorization", header.as_str()), ("x-amz-date", AMZ_DATE)];
    let signed_elsewhere: &[(&str, &str)] = &[
        ("authorization", other_region.as_str()),
        ("x-amz-date", AMZ_DATE),
    ];
    let unsigned: &[(&str, &str)] = &[];

    let stage_path = format!("/{STAGE}");
    let rewritten = format!("/_aws/execute-api/{}/{STAGE}", deployed.api_id);
    let rows = vec![
        Row {
            case: "an AWS_IAM route, signed in the Authorization header",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/signed"),
            headers: signed,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "an AWS_IAM route, signed with a temporary credential and its session token",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/signed"),
            headers: session,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "an AWS_IAM route, with a credential scope naming another Region",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/signed"),
            headers: signed_elsewhere,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "an AWS_IAM route, reached as a presigned URL carrying its credential in the \
                   query",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/signed{}", presigned_query(REGION)),
            headers: unsigned,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "an AWS_IAM route, signed and addressed at the rewritten endpoint",
            method: "GET",
            host: OWN_ENDPOINT.to_string(),
            path: format!("{rewritten}/signed"),
            headers: signed,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "a route open to everyone, signed anyway",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/open"),
            headers: signed,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
        },
        Row {
            case: "a route open to everyone, carrying no credential at all",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/open"),
            headers: unsigned,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
            verified: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
        },
        Row {
            case: "an AWS_IAM route reached with no credential at all",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/signed"),
            headers: unsigned,
            answered: (FORBIDDEN, FORBIDDEN_MESSAGE),
            verified: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        Row {
            case: "a signed request to a path the api holds no route for",
            method: "GET",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/absent"),
            headers: signed,
            answered: (NOT_FOUND, NOT_FOUND_MESSAGE),
            verified: (NOT_FOUND, NOT_FOUND_MESSAGE),
        },
        Row {
            case: "a signed request naming a verb no route of the api declares",
            method: "DELETE",
            host: deployed.endpoint_host.clone(),
            path: format!("{stage_path}/open"),
            headers: signed,
            answered: (NOT_FOUND, NOT_FOUND_MESSAGE),
            verified: (NOT_FOUND, NOT_FOUND_MESSAGE),
        },
    ];

    // FIRST PASS: an emulator that verifies no signature at all. Every credential is accepted
    // as presented, so what each row is answered is the api's own records alone.
    for row in &rows {
        let answer = send(&emulator, &row.host, row.method, &row.path, row.headers).await;
        let (status, sentence) = row.answered;
        answered(
            &format!("{} [an emulator verifying no signature]", row.case),
            &answer,
            status,
            sentence,
        );
    }

    // SECOND PASS: the SAME emulator, now verifying request signatures as it does when it is
    // started with request authentication on. Only the rows that present a credential this
    // emulator cannot verify to a route that requires one change.
    emulator.set_request_authentication(true);
    assert_authenticating(&emulator).await;
    for row in &rows {
        let answer = send(&emulator, &row.host, row.method, &row.path, row.headers).await;
        let (status, sentence) = row.verified;
        answered(
            &format!("{} [an emulator verifying signatures]", row.case),
            &answer,
            status,
            sentence,
        );
    }
}

/// RULE: a verifying emulator admits an `AWS_IAM` route's caller on the signature it can
/// VERIFY — the one the credential this emulator published produces over this very request,
/// under the data plane's own signing name — and on nothing else: the same request signed for
/// another signing name, or altered after it was signed, is the route's own `403`
/// `{"message":"Forbidden"}`, and a route open to everyone is reached either way.
#[tokio::test]
async fn an_aws_iam_route_admits_the_caller_whose_signature_this_emulator_verifies() {
    let mut emulator = emulator();
    let deployed = deploy(&emulator).await;

    // From here on the SAME emulator verifies request signatures, as it does when it is
    // started with request authentication on.
    emulator.set_request_authentication(true);
    assert_authenticating(&emulator).await;
    // A handle onto that emulator, which is what carries the credential it accepts: the one
    // identity an in-process caller can sign as, and the one its own verifier resolves.
    let callback = EmbeddedEmulator::from_router(emulator.clone());

    let stage_path = format!("/{STAGE}");
    // The rows span what the rule generalises over: WHICH signing name the signature is
    // computed under (this plane's own, and this service's control plane), whether the request
    // was ALTERED after it was signed (so the signature is one over another request), and
    // which `AuthorizationType` the route it reaches declares.
    let cases = &[
        SignedRow {
            case: "an AWS_IAM route, signed for this plane's own signing name",
            signing_name: INVOKE_SIGNING_NAME,
            route: "signed",
            altered: false,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
        },
        SignedRow {
            case: "an AWS_IAM route, signed for this service's control plane instead",
            signing_name: "apigateway",
            route: "signed",
            altered: false,
            answered: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        SignedRow {
            case: "an AWS_IAM route, correctly signed and then altered",
            signing_name: INVOKE_SIGNING_NAME,
            route: "signed",
            altered: true,
            answered: (FORBIDDEN, FORBIDDEN_MESSAGE),
        },
        SignedRow {
            case: "a route open to everyone, signed for this plane's own signing name",
            signing_name: INVOKE_SIGNING_NAME,
            route: "open",
            altered: false,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
        },
        SignedRow {
            case: "a route open to everyone, correctly signed and then altered",
            signing_name: INVOKE_SIGNING_NAME,
            route: "open",
            altered: true,
            answered: (INTEGRATION_REACHED, INTEGRATION_REACHED_MESSAGE),
        },
    ];

    for row in cases {
        let (case, signing_name, altered) = (row.case, row.signing_name, row.altered);
        let (status, sentence) = row.answered;
        let path = format!("{stage_path}/{}", row.route);
        let mut request = http::Request::builder()
            .method("GET")
            .uri(format!("https://{}{path}", deployed.endpoint_host))
            .header("host", &deployed.endpoint_host)
            .body(Vec::new())
            .expect("a well-formed request");
        // The signature the emulator's own verifier re-computes, made with the credential that
        // emulator vends through the one signer this tree has for an in-process caller.
        ::service_common::in_process_sigv4::sign_callback_request(
            &mut request,
            signing_name,
            REGION,
            &callback,
        )
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request must sign: {error}"));
        let signed: Vec<(String, String)> = request
            .headers()
            .iter()
            // `send` carries the `Host` itself, and a field line stated twice is a different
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
        // Altering the request AFTER it was signed leaves the signature one over a request
        // nobody sent, which is the other half of "verified": a query parameter the signature
        // does not cover.
        let sent = if altered {
            format!("{path}?altered=1")
        } else {
            path.clone()
        };
        let answer = send(&emulator, &deployed.endpoint_host, "GET", &sent, &headers).await;
        answered(case, &answer, status, sentence);
    }
}

/// One row of the signed table: which signing name the signature is computed under, which
/// route it reaches, whether the request is altered after it was signed, and the answer that
/// earns.
struct SignedRow<'c> {
    case: &'c str,
    signing_name: &'c str,
    route: &'c str,
    altered: bool,
    answered: (u16, &'c str),
}

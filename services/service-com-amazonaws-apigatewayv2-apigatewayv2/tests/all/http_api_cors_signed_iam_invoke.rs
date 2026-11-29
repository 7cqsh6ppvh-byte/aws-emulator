// SPDX-License-Identifier: CC0-1.0

//! What an `Origin`-bearing invoke of a deployed HTTP api stage is answered, against an
//! emulator that VERIFIES request signatures and an api whose routes require a credential.
//!
//! The RULE these cases assert, one level above the recorded case:
//!
//! > An HTTP api reads a request's browser-set headers for NOTHING when it decides whether to
//! > serve it. What a route's `AuthorizationType` requires is decided from the request's own
//! > credential and the emulator serving it alone — `AWS_IAM` admits exactly the caller whose
//! > SigV4 credential that emulator can verify under the `execute-api` signing name, `NONE`
//! > admits everyone — so the same request with an `Origin`, with a different `Origin` and with
//! > none at all earns the same status and the same body, and the integration is reached or not
//! > reached alike. The only `Origin`-dependent difference is the api's own `CorsConfiguration`
//! > decoration of whatever was answered: an origin `AllowOrigins` admits gets
//! > `access-control-allow-origin` echoing it plus `access-control-expose-headers` naming
//! > `ExposeHeaders`, and an origin it does not admit gets no `access-control-*` header at all —
//! > on the integration's answer and on the gateway's own `403` `{"message":"Forbidden"}` alike.
//!
//! `smithy_query(query="shape", shape="Cors")` is where the members come from — `AllowOrigins`
//! "a collection of allowed origins", `ExposeHeaders` "a collection of exposed headers" — and
//! `Route$AuthorizationType` is where `AWS_IAM` ("for using AWS IAM permissions") and `NONE`
//! ("for open access") come from. CORS is a user-agent mechanism: nothing in either describes
//! refusing a request because of the site its caller was loaded from.
//!
//! The rows span what the rule generalises over: WHICH origin the request carries (one the
//! configuration admits, one it does not, and none at all), WHETHER that origin was part of the
//! signature or added to the request after it was signed (the form a client that signs and then
//! lets a user agent add the header sends), WHICH credential it presents (the one this emulator
//! vends signed for this plane's own signing name, that credential signed for another signing
//! name, a correctly signed request altered afterwards, and no credential at all), and WHICH
//! route it reaches (an `AWS_IAM` route over a Lambda-backed `AWS_PROXY` integration, an
//! `AWS_IAM` route over an `HTTP_PROXY` upstream, and a route open to everyone).
//!
//! Authentication is genuinely ON for the whole suite — every control-plane call is signed with
//! the credential this emulator vends, and a row presenting a credential it cannot verify is
//! refused — which is what makes the admitted rows evidence of anything.
//!
//! What these cases do not reach: the `200` and a function's own body. An `AWS_PROXY` route's
//! answer is the answer of a function AWS Lambda holds, and this emulator holds only the service
//! under test, so such a route meets the "integration produced no response" class
//! (`http_api_integration_fault_status`); the `HTTP_PROXY` rows are what observe that the
//! matched route's integration was REACHED, since the caller is redirected to the upstream it
//! names.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::{http, EmbeddedEmulator, MultiServiceRouter};

use crate::api_lifecycle::{as_str, REGION};

/// The signing name an invoke of a deployed stage is signed under: the `execute-api` service
/// AWS publishes the invoke endpoint and the `execute-api:Invoke` action under.
const INVOKE_SIGNING_NAME: &str = "execute-api";

/// This service's own signing name, which its CONTROL plane is signed under — and which an
/// invoke of a stage is therefore NOT signed under.
const CONTROL_PLANE_SIGNING_NAME: &str = "apigateway";

/// The stage that serves the api's root, reached with no stage segment in the path at all.
const ROOT_STAGE: &str = "$default";

/// The origin the page under test was loaded from, which the api's `AllowOrigins` names.
const PAGE_ORIGIN: &str = "https://app.example.com";

/// Another site's origin, which that collection does not name.
const OTHER_ORIGIN: &str = "https://other.example.net";

/// The one header the api's `ExposeHeaders` names, which is what an admitted actual request's
/// answer reports back.
const EXPOSED_HEADER: &str = "x-app-marker";

/// The prefix of every response header this suite is about, so an answer can be asserted to
/// carry EXACTLY the decoration the configuration states and nothing else.
const CORS_HEADER_PREFIX: &str = "access-control-";

/// The two headers an admitted ACTUAL request's answer carries.
const ALLOW_ORIGIN_HEADER: &str = "access-control-allow-origin";
const EXPOSE_HEADERS_HEADER: &str = "access-control-expose-headers";

/// The upstream the `HTTP_PROXY` routes front. The caller is redirected to it, which is how a
/// row observes that the matched route's integration was reached.
const UPSTREAM: &str = "https://upstream.example.test/forward";

/// The status and sentence an `AWS_IAM` route earns a caller it does not admit.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status an `HTTP_PROXY` upstream's caller is redirected with.
const REDIRECT: u16 = 307;

/// The status and sentence an admitted request whose `AWS_PROXY` integration produced no
/// response earns, which is the class a Lambda-backed route meets in an emulator holding only
/// this service.
const INTEGRATION_FAULT: u16 = 500;
const INTEGRATION_FAULT_MESSAGE: &str = "Internal Server Error";

/// What an invoke presents as its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Credential {
    /// Signed with the credential this emulator vends, for this plane's own signing name.
    Signed,
    /// The same credential, signed for this service's CONTROL plane instead.
    SignedForTheControlPlane,
    /// Correctly signed and then altered, so the signature is one over a request nobody sent.
    SignedThenAltered,
    /// No credential at all.
    None,
}

impl Credential {
    /// Whether a route that requires a credential admits this caller.
    fn authenticates(self) -> bool {
        self == Self::Signed
    }
}

/// The `Origin` an invoke carries, and whether it was part of the signature.
#[derive(Debug, Clone, Copy)]
struct OriginCase {
    case: &'static str,
    /// The header value, or `None` for a request carrying no `Origin` at all.
    origin: Option<&'static str>,
    /// `true` where the header was present when the request was signed, `false` where it was
    /// added afterwards — the form a client that signs and then lets a user agent add the
    /// header sends.
    signed_in: bool,
}

impl OriginCase {
    /// The decoration the api's configuration states for an ACTUAL request carrying this
    /// origin: the two headers for an origin `AllowOrigins` admits, and nothing at all for any
    /// other.
    fn decoration(&self) -> BTreeMap<String, String> {
        let mut expected = BTreeMap::new();
        if self.origin == Some(PAGE_ORIGIN) {
            expected.insert(ALLOW_ORIGIN_HEADER.to_string(), PAGE_ORIGIN.to_string());
            expected.insert(
                EXPOSE_HEADERS_HEADER.to_string(),
                EXPOSED_HEADER.to_string(),
            );
        }
        expected
    }
}

/// The origins the rows are sent from.
const ORIGIN_CASES: &[OriginCase] = &[
    OriginCase {
        case: "no Origin at all",
        origin: None,
        signed_in: false,
    },
    OriginCase {
        case: "an allowed Origin added after the request was signed",
        origin: Some(PAGE_ORIGIN),
        signed_in: false,
    },
    OriginCase {
        case: "an allowed Origin that was part of the signature",
        origin: Some(PAGE_ORIGIN),
        signed_in: true,
    },
    OriginCase {
        case: "an Origin the configuration does not allow",
        origin: Some(OTHER_ORIGIN),
        signed_in: false,
    },
];

/// One route of the api: the path a client addresses, what its `AuthorizationType` requires,
/// and what an ADMITTED request to it is answered.
struct Route {
    case: &'static str,
    path: &'static str,
    /// Whether the route requires a credential (`AWS_IAM`) or is open to everyone (`NONE`).
    requires_a_credential: bool,
    /// The status and `{"message": …}` sentence an admitted request earns, and the `location`
    /// its answer names.
    admitted: (u16, Option<&'static str>, Option<&'static str>),
}

/// The answer to one invoke: its status, the `message` member of its body, where it redirects,
/// and every `Access-Control-*` header it carries.
struct Answer {
    status: u16,
    message: Option<String>,
    location: Option<String>,
    cors: BTreeMap<String, String>,
}

impl Answer {
    fn summary(&self) -> String {
        format!(
            "{} message={:?} location={:?} with CORS headers {:?}",
            self.status, self.message, self.location, self.cors
        )
    }
}

/// Send one control-plane request SIGNED with the credential this emulator vends, which is what
/// every call below has to carry while request authentication is on.
async fn signed_call(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    case: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let host = format!("{CONTROL_PLANE_SIGNING_NAME}.{REGION}.amazonaws.com");
    let payload = match &body {
        Some(value) => serde_json::to_vec(value).expect("serialize the request body"),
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
        CONTROL_PLANE_SIGNING_NAME,
        REGION,
        callback,
    )
    .await
    .unwrap_or_else(|error| panic!("case {case:?}: the control-plane request must sign: {error}"));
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

/// What a client needs to address the deployed api.
struct Deployed {
    endpoint_host: String,
}

/// Create an HTTP api carrying a `CorsConfiguration`, two integrations and three routes over
/// them, and a deployed root stage — every call signed, as an emulator with request
/// authentication on requires.
async fn deploy(emulator: &MultiServiceRouter, callback: &EmbeddedEmulator) -> Deployed {
    let (status, api) = signed_call(
        emulator,
        callback,
        "CreateApi",
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "cors-signed-iam-api",
            "protocolType": "HTTP",
            "corsConfiguration": {
                "allowOrigins": [PAGE_ORIGIN],
                "allowMethods": ["GET"],
                "allowHeaders": ["authorization", "x-amz-date"],
                "exposeHeaders": [EXPOSED_HEADER],
            },
        })),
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

    let backends = [
        json!({
            "integrationType": "AWS_PROXY",
            "integrationUri":
                format!("arn:aws:lambda:{REGION}:000000000000:function:cors-signed-handler"),
            "payloadFormatVersion": "2.0",
        }),
        json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": UPSTREAM,
            "integrationMethod": "ANY",
            "payloadFormatVersion": "1.0",
        }),
    ];
    let mut integrations = Vec::new();
    for backend in backends {
        let (status, integration) = signed_call(
            emulator,
            callback,
            "CreateIntegration",
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(backend),
        )
        .await;
        assert_eq!(
            status, 201,
            "case CreateIntegration: expected 201, got {status} {integration}"
        );
        integrations.push(as_str(&integration, "integrationId"));
    }

    let routes = [
        ("GET /items", "AWS_IAM", 0),
        ("GET /upstream", "AWS_IAM", 1),
        ("GET /open", "NONE", 1),
    ];
    for (route_key, authorization_type, backend) in routes {
        let (status, route) = signed_call(
            emulator,
            callback,
            route_key,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "authorizationType": authorization_type,
                "target": format!("integrations/{}", integrations[backend]),
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case CreateRoute({route_key}): expected 201, got {status} {route}"
        );
    }

    let (status, stage) = signed_call(
        emulator,
        callback,
        "CreateStage",
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": ROOT_STAGE, "autoDeploy": true })),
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

    Deployed { endpoint_host }
}

/// Send one invoke of the deployed stage: the credential it presents, the `Origin` it carries
/// and whether that header was part of the signature.
async fn invoke(
    emulator: &MultiServiceRouter,
    callback: &EmbeddedEmulator,
    deployed: &Deployed,
    case: &str,
    path: &str,
    origin: &OriginCase,
    credential: Credential,
) -> Answer {
    let host = deployed.endpoint_host.as_str();
    let mut builder = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    if let (Some(value), true) = (origin.origin, origin.signed_in) {
        builder = builder.header("origin", value);
    }
    let mut request = builder
        .body(Vec::new())
        .expect("a well-formed invoke request");
    let signing_name = match credential {
        Credential::Signed | Credential::SignedThenAltered => Some(INVOKE_SIGNING_NAME),
        Credential::SignedForTheControlPlane => Some(CONTROL_PLANE_SIGNING_NAME),
        Credential::None => None,
    };
    if let Some(signing_name) = signing_name {
        ::service_common::in_process_sigv4::sign_callback_request(
            &mut request,
            signing_name,
            REGION,
            callback,
        )
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the invoke must sign: {error}"));
    }
    // Altering the request AFTER it was signed leaves the signature one over a request nobody
    // sent: a query parameter the signature does not cover.
    if credential == Credential::SignedThenAltered {
        *request.uri_mut() = format!("https://{host}{path}?altered=1")
            .parse()
            .expect("a well-formed uri");
    }
    // The header a user agent adds for itself, after the client signed the request.
    if let (Some(value), false) = (origin.origin, origin.signed_in) {
        request
            .headers_mut()
            .insert("origin", value.parse().expect("a well-formed origin"));
    }
    let (parts, payload) = request.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(payload));
    let response = emulator.dispatch(request).await;
    let status = response.status().as_u16();
    let mut cors = BTreeMap::new();
    let mut location = None;
    for (name, value) in response.headers() {
        let name = name.as_str().to_ascii_lowercase();
        let value = String::from_utf8_lossy(value.as_bytes()).to_string();
        if name.starts_with(CORS_HEADER_PREFIX) {
            cors.insert(name, value);
        } else if name == "location" {
            location = Some(value);
        }
    }
    let bytes = response.into_body();
    let message = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|body| {
            body.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    Answer {
        status,
        message,
        location,
        cors,
    }
}

/// RULE: the `Origin` an invoke carries decides nothing about whether the stage serves it —
/// only which `Access-Control-*` headers the api's own configuration puts on the answer. What
/// an `AWS_IAM` route admits is the credential this emulator can verify, and nothing else.
#[tokio::test]
async fn an_origin_decides_nothing_about_whether_a_signed_invoke_is_served() {
    // Request authentication is on from the start, so the handle this service remembers — the
    // one a seam carrying no request of its own verifies a credential against — is a handle
    // onto an emulator that accepts access keys, exactly as a started emulator's is.
    let mut emulator = crate::api_lifecycle::emulator();
    emulator.set_request_authentication(true);
    let callback = EmbeddedEmulator::from_router(emulator.clone());
    let deployed = deploy(&emulator, &callback).await;

    let routes = &[
        Route {
            case: "an AWS_IAM route over a Lambda-backed AWS_PROXY integration",
            path: "/items",
            requires_a_credential: true,
            admitted: (INTEGRATION_FAULT, Some(INTEGRATION_FAULT_MESSAGE), None),
        },
        Route {
            case: "an AWS_IAM route over an HTTP_PROXY upstream",
            path: "/upstream",
            requires_a_credential: true,
            admitted: (REDIRECT, None, Some(UPSTREAM)),
        },
        Route {
            case: "a route open to everyone over an HTTP_PROXY upstream",
            path: "/open",
            requires_a_credential: false,
            admitted: (REDIRECT, None, Some(UPSTREAM)),
        },
    ];
    let credentials = &[
        Credential::Signed,
        Credential::SignedForTheControlPlane,
        Credential::SignedThenAltered,
        Credential::None,
    ];

    for route in routes {
        for credential in credentials {
            // What the route's own records decide about this caller, which is the same decision
            // whichever origin the request names.
            let refused = route.requires_a_credential && !credential.authenticates();
            let (status, message, location) = if refused {
                (FORBIDDEN, Some(FORBIDDEN_MESSAGE), None)
            } else {
                route.admitted
            };
            for origin in ORIGIN_CASES {
                let case = format!(
                    "{} reached with {credential:?} and {}",
                    route.case, origin.case
                );
                let answer = invoke(
                    &emulator,
                    &callback,
                    &deployed,
                    &case,
                    route.path,
                    origin,
                    *credential,
                )
                .await;
                assert_eq!(
                    answer.status, status,
                    "case {case:?}: expected {status}, got {}",
                    answer.summary()
                );
                assert_eq!(
                    answer.message.as_deref(),
                    message,
                    "case {case:?}: expected the sentence {message:?}, got {}",
                    answer.summary()
                );
                assert_eq!(
                    answer.location.as_deref(),
                    location,
                    "case {case:?}: expected the redirect {location:?}, got {}",
                    answer.summary()
                );
                assert_eq!(
                    answer.cors,
                    origin.decoration(),
                    "case {case:?}: expected exactly the decoration {:?}, got {}",
                    origin.decoration(),
                    answer.summary()
                );
            }
        }
    }
}

/// RULE: the api's configuration decorates the gateway's OWN refusal too — an unsigned caller
/// of an `AWS_IAM` route is answered `403` `{"message":"Forbidden"}` carrying the grant headers
/// for an admitted origin, and the integration behind the route is not reached. Asserted apart
/// from the table because what it pins is that the refusal and the served answer carry the SAME
/// decoration, which is what a user agent needs to read either of them.
#[tokio::test]
async fn a_refusal_carries_the_same_cors_decoration_as_a_served_answer() {
    let mut emulator = crate::api_lifecycle::emulator();
    emulator.set_request_authentication(true);
    let callback = EmbeddedEmulator::from_router(emulator.clone());
    let deployed = deploy(&emulator, &callback).await;

    let case = "an unsigned caller of an AWS_IAM route, from an allowed origin";
    let origin = OriginCase {
        case: "an allowed Origin added after the request was signed",
        origin: Some(PAGE_ORIGIN),
        signed_in: false,
    };
    let refused = invoke(
        &emulator,
        &callback,
        &deployed,
        case,
        "/upstream",
        &origin,
        Credential::None,
    )
    .await;
    assert_eq!(
        (refused.status, refused.message.as_deref()),
        (FORBIDDEN, Some(FORBIDDEN_MESSAGE)),
        "case {case:?}: expected the gateway's own refusal, got {}",
        refused.summary()
    );
    assert_eq!(
        refused.location, None,
        "case {case:?}: a refused caller must not be sent to the upstream, got {}",
        refused.summary()
    );

    let case = "the same route, signed, from the same origin";
    let served = invoke(
        &emulator,
        &callback,
        &deployed,
        case,
        "/upstream",
        &origin,
        Credential::Signed,
    )
    .await;
    assert_eq!(
        (served.status, served.location.as_deref()),
        (REDIRECT, Some(UPSTREAM)),
        "case {case:?}: expected the route's integration to be reached, got {}",
        served.summary()
    );
    assert_eq!(
        refused.cors,
        served.cors,
        "case {case:?}: expected the refusal and the served answer to carry the same \
         decoration, got {:?} and {:?}",
        refused.cors,
        served.cors
    );
    assert_eq!(
        served.cors,
        origin.decoration(),
        "case {case:?}: expected exactly the decoration {:?}, got {}",
        origin.decoration(),
        served.summary()
    );
}

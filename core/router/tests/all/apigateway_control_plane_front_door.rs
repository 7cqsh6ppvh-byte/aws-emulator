// SPDX-License-Identifier: CC0-1.0

//! What the assembled front door answers a request addressed to the API Gateway REST
//! CONTROL plane, by what that request presents to authenticate with.
//!
//! The RULE the rows assert, one level above the recorded case:
//!
//! > A request whose URI addresses this control plane's own modelled path space is this
//! > service's to answer however it reached the emulator — including on the address the
//! > emulator serves itself on, whose loopback host names no service, so nothing in such a
//! > request names one for the front door to resolve. What it is then answered with is
//! > decided by the CREDENTIAL it presents and by nothing else: a request presenting no
//! > SigV4 credential in either of SigV4's presentations is refused HTTP 403 with
//! > `Content-Type: application/json`, the `MissingAuthenticationTokenException` class in
//! > `x-amzn-errortype`, and the fixed body `{"message":"Missing Authentication Token"}`,
//! > carrying no member of the operation's output; a request presenting one the emulator
//! > verifies is served the operation's own answer, whichever presentation carried it. A
//! > URI this model binds nothing at is not this service's to refuse, and keeps whatever
//! > the front door answers it.
//!
//! The rows span what that rule generalises over: WHICH path family the request addresses
//! (`/restapis` as a collection, as an instance and as a sub-collection, `/apikeys`,
//! `/account`, a path with a query string), WHICH verb it uses, WHERE it reached the
//! emulator (the address this emulator serves itself on, and this service's own endpoint
//! host), WHAT it presents (nothing at all, an `Authorization` header naming another
//! scheme, a SigV4 `Authorization` header, a presigned query), and paths OUTSIDE this
//! model's space (its V2 peer's, a near miss of one of its own segments, and a deployed
//! stage's invoke path, which the `execute-api` data plane words its own refusals for).
//!
//! Only the assembled router can pin this: the service that claims a request, the layer
//! that authenticates it and the wording of the refusal it earns are all the front door's,
//! and an unsigned call is observable only on an emulator that verifies signatures.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{
    sign, SignableBody, SignableRequest, SignatureLocation, SigningSettings,
};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above the size `boot_serve.rs` uses.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every signed call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The signing name this control plane publishes.
const SIGNING_NAME: &str = "apigateway";

/// The header an SDK reads the error class of a refused request out of.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The class API Gateway names a request that presented no credential at all, and the
/// sentence it words it with: fixed text, with no part taken from the request.
const MISSING_TOKEN_CLASS: &str = "MissingAuthenticationTokenException";
const MISSING_TOKEN_MESSAGE: &str = "Missing Authentication Token";

/// The media type a REST endpoint states its error bodies in.
const JSON: &str = "application/json";

/// One request dispatched through the router, and what came back.
struct Answer {
    status: u16,
    content_type: Option<String>,
    error_type: Option<String>,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    /// The `message` member a refusal carries, or the whole body when it carries none.
    fn message(&self) -> String {
        self.json()
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| self.text.clone(), str::to_owned)
    }

    fn summary(&self) -> String {
        format!(
            "{} content-type={:?} {ERROR_TYPE_HEADER}={:?} {}",
            self.status, self.content_type, self.error_type, self.text
        )
    }
}

/// Dispatch one request through the assembled router.
async fn dispatch(router: &MultiServiceRouter, request: http::Request<Vec<u8>>) -> Answer {
    let (parts, body) = request.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(body));
    let response = router.dispatch(request).await;
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let status = response.status().as_u16();
    let (content_type, error_type) = (header("content-type"), header(ERROR_TYPE_HEADER));
    let text = String::from_utf8_lossy(&response.into_body()).to_string();
    Answer {
        status,
        content_type,
        error_type,
        text,
    }
}

/// The keys this emulator published, which every signed call of this suite signs with.
struct Keys {
    key_id: String,
    secret: String,
}

/// WHERE a request reached this emulator.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// The address the emulator serves itself on, which is the only one a client on this
    /// machine resolves: a loopback host, which names no service at all.
    EmulatorAddress,
    /// This service's own endpoint host, whose first label names the service.
    EndpointHost,
}

impl Reached {
    fn host(self) -> String {
        match self {
            Self::EmulatorAddress => "127.0.0.1:9297".to_string(),
            Self::EndpointHost => format!("{SIGNING_NAME}.{REGION}.amazonaws.com"),
        }
    }
}

/// WHAT a request presents to authenticate with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presents {
    /// Nothing at all: no `Authorization` header and no presigned query.
    Nothing,
    /// An `Authorization` header naming a scheme that is no AWS signature.
    AnotherScheme,
    /// A SigV4 `Authorization` header over the request, with the keys this emulator
    /// published.
    SignedHeader,
    /// The same credential in the query a presigned request carries it in.
    PresignedQuery,
}

/// What the front door owes one row.
enum Expected {
    /// The missing-credential refusal: 403, `application/json`, the class and the sentence
    /// above, and no member of the operation's output.
    MissingToken,
    /// The operation's own answer: this status, carrying this output member.
    Served { status: u16, member: &'static str },
    /// Not this service's refusal at all: a URI this model binds nothing at.
    NotThisServicesRefusal,
}

/// One case: the request, where it reached the emulator, what it presented, and the answer
/// it must earn.
struct Row {
    case: &'static str,
    method: &'static str,
    /// The path, with `{api}` standing for the api this suite created.
    path: &'static str,
    /// The JSON body the request carries, for a verb that sends one.
    body: Option<&'static str>,
    reached: Reached,
    presents: Presents,
    expected: Expected,
}

/// A SigV4 signature over `request` with `keys`, in the place `presents` names.
fn signed(
    request: http::Request<Vec<u8>>,
    keys: &Keys,
    presents: Presents,
) -> http::Request<Vec<u8>> {
    let mut request = request;
    let identity = Credentials::new(&keys.key_id, &keys.secret, None, None, "test").into();
    let mut settings = SigningSettings::default();
    if presents == Presents::PresignedQuery {
        settings.signature_location = SignatureLocation::QueryParams;
        settings.expires_in = Some(Duration::from_secs(300));
    }
    let params = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(SIGNING_NAME)
        .time(SystemTime::now())
        .settings(settings)
        .build()
        .expect("the signing parameters are complete")
        .into();
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        &method,
        &uri,
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(request.body()),
    )
    .expect("the request is signable");
    let (instructions, _) = sign(signable, &params)
        .expect("the request signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    request
}

/// The request a row sends, built then presented as the row says.
fn request_of(row: &Row, api: &str, keys: &Keys) -> http::Request<Vec<u8>> {
    let host = row.reached.host();
    let path = row.path.replace("{api}", api);
    let mut builder = http::Request::builder()
        .method(row.method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host);
    if row.body.is_some() {
        builder = builder.header("content-type", JSON);
    }
    if row.presents == Presents::AnotherScheme {
        builder = builder.header("authorization", "Basic YWxpY2U6c2VjcmV0");
    }
    let built = builder
        .body(
            row.body
                .map(|body| body.as_bytes().to_vec())
                .unwrap_or_default(),
        )
        .expect("the test request is well formed");
    match row.presents {
        Presents::Nothing | Presents::AnotherScheme => built,
        signing => signed(built, keys, signing),
    }
}

/// One signed control-plane call the SETUP makes, which must answer `expected_status`.
async fn setup_call(
    router: &MultiServiceRouter,
    keys: &Keys,
    what: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected_status: u16,
) -> Value {
    let host = Reached::EndpointHost.host();
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host);
    if body.is_some() {
        builder = builder.header("content-type", JSON);
    }
    let built = builder
        .body(
            body.map(|body| body.to_string().into_bytes())
                .unwrap_or_default(),
        )
        .expect("the setup request is well formed");
    let answer = dispatch(router, signed(built, keys, Presents::SignedHeader)).await;
    assert_eq!(
        answer.status,
        expected_status,
        "setup {what}: must answer HTTP {expected_status}, got {}",
        answer.summary()
    );
    answer.json()
}

/// A required string member of a response body.
fn string_member(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {what} must carry a non-empty {member:?}, got {body}"))
}

const ROWS: &[Row] = &[
    // PRESENTING NOTHING, on the address this emulator serves itself on: the request the
    // front door can resolve no service for, across this control plane's path families and
    // verbs.
    Row {
        case: "the issue's own call: an unsigned read of one api",
        method: "GET",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned read of that api's resources",
        method: "GET",
        path: "/restapis/{api}/resources",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned read of a collection carrying a query string",
        method: "GET",
        path: "/apikeys?includeValues=true",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned read of the account singleton",
        method: "GET",
        path: "/account",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned read of another path family",
        method: "GET",
        path: "/usageplans",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned WRITE carrying a body",
        method: "POST",
        path: "/restapis",
        body: Some(r#"{"name":"unsigned-write"}"#),
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    Row {
        case: "an unsigned DELETE of one api",
        method: "DELETE",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    // The same request on this service's own endpoint host, which DOES name the service:
    // the refusal is the same, because what decides it is the credential and not the host.
    Row {
        case: "an unsigned read on this service's own endpoint host",
        method: "GET",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EndpointHost,
        presents: Presents::Nothing,
        expected: Expected::MissingToken,
    },
    // An `Authorization` header that is no AWS signature presents no credential either.
    Row {
        case: "an authorization header naming another scheme",
        method: "GET",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::AnotherScheme,
        expected: Expected::MissingToken,
    },
    // PRESENTING A CREDENTIAL THE EMULATOR VERIFIES, in each of SigV4's two presentations:
    // served the operation's own answer, on either address.
    Row {
        case: "a signed read of one api on the emulator's own address",
        method: "GET",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::SignedHeader,
        expected: Expected::Served {
            status: 200,
            member: "rootResourceId",
        },
    },
    Row {
        case: "a presigned read of one api",
        method: "GET",
        path: "/restapis/{api}",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::PresignedQuery,
        expected: Expected::Served {
            status: 200,
            member: "rootResourceId",
        },
    },
    Row {
        case: "a signed read of that api's resources",
        method: "GET",
        path: "/restapis/{api}/resources",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::SignedHeader,
        expected: Expected::Served {
            status: 200,
            member: "item",
        },
    },
    Row {
        case: "a signed read of the api-key collection",
        method: "GET",
        path: "/apikeys",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::SignedHeader,
        expected: Expected::Served {
            status: 200,
            member: "item",
        },
    },
    // OUTSIDE this model's path space: claimed by this service no more than the route-key
    // rule claims it, so it is not answered this service's refusal.
    Row {
        case: "an unsigned call on the V2 peer's path space",
        method: "POST",
        path: "/v2/apis",
        body: Some(r#"{"Name":"peer","ProtocolType":"HTTP"}"#),
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::NotThisServicesRefusal,
    },
    Row {
        case: "an unsigned call on a near miss of one of this model's segments",
        method: "GET",
        path: "/restapisextra",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::NotThisServicesRefusal,
    },
    Row {
        // A deployed stage's invoke path is the `execute-api` DATA plane's, which words its
        // own refusals from the api's own records: the control plane's missing-credential
        // class is not stated for one.
        case: "an unsigned call shaped like a deployed stage's invoke path",
        method: "GET",
        path: "/live/private",
        body: None,
        reached: Reached::EmulatorAddress,
        presents: Presents::Nothing,
        expected: Expected::NotThisServicesRefusal,
    },
];

/// Every member of the `RestApi` view, which a refusal must carry none of.
const REST_API_MEMBERS: &[&str] = &[
    "id",
    "name",
    "createdDate",
    "apiKeySource",
    "endpointConfiguration",
    "disableExecuteApiEndpoint",
    "rootResourceId",
    "securityPolicy",
    "apiStatus",
    "tags",
];

#[test]
fn the_control_plane_front_door_decides_on_the_credential_a_request_presents() {
    std::thread::Builder::new()
        .name("apigateway-control-plane-front-door".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                // The IO and TIME drivers a service's background work needs.
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);

                // This emulator VERIFIES request signatures from its first call on, as one
                // started with authentication on does: the rule under test is what a
                // request's own credential earns it, which an emulator that verifies none
                // could not observe.
                router.set_request_authentication(true);
                let published = ::emulator_server::SigV4Authenticator::minted_credentials()
                    .expect("turning authentication on publishes this process's keys");
                let keys = Keys {
                    key_id: published.access_key_id.clone(),
                    secret: published.secret_access_key.clone(),
                };

                // SETUP: one api, created by a signed call, so a served read has a record to
                // report and the rows can address an api that exists.
                let created = setup_call(
                    &router,
                    &keys,
                    "CreateRestApi",
                    "POST",
                    "/restapis",
                    Some(json!({ "name": "front-door-admission" })),
                    201,
                )
                .await;
                let api = string_member("CreateRestApi", &created, "id");

                for row in ROWS {
                    let answer = dispatch(&router, request_of(row, &api, &keys)).await;
                    match row.expected {
                        Expected::MissingToken => {
                            assert_eq!(
                                (
                                    answer.status,
                                    answer.content_type.as_deref(),
                                    answer.error_type.as_deref(),
                                    answer.message().as_str(),
                                ),
                                (403, Some(JSON), Some(MISSING_TOKEN_CLASS), MISSING_TOKEN_MESSAGE),
                                "case {:?}: a request presenting no credential must be refused \
                                 403 {MISSING_TOKEN_CLASS} {MISSING_TOKEN_MESSAGE:?} as \
                                 {JSON}, got {}",
                                row.case,
                                answer.summary()
                            );
                            for absent in REST_API_MEMBERS {
                                assert!(
                                    answer.json().get(absent).is_none(),
                                    "case {:?}: a refusal carries no member of the operation's \
                                     output, got {absent:?} in {}",
                                    row.case,
                                    answer.summary()
                                );
                            }
                        }
                        Expected::Served { status, member } => {
                            assert_eq!(
                                answer.status,
                                status,
                                "case {:?}: a request presenting a credential this emulator \
                                 verifies must be served HTTP {status}, got {}",
                                row.case,
                                answer.summary()
                            );
                            assert!(
                                answer.json().get(member).is_some(),
                                "case {:?}: the served answer must carry {member:?}, got {}",
                                row.case,
                                answer.summary()
                            );
                        }
                        Expected::NotThisServicesRefusal => {
                            assert_ne!(
                                answer.error_type.as_deref(),
                                Some(MISSING_TOKEN_CLASS),
                                "case {:?}: a URI this model binds nothing at is not this \
                                 service's to refuse, got {}",
                                row.case,
                                answer.summary()
                            );
                        }
                    }
                }

                // The refused WRITE above changed nothing: the collection a signed read
                // reports still holds the one api the setup created.
                let listed = setup_call(
                    &router,
                    &keys,
                    "GetRestApis",
                    "GET",
                    "/restapis",
                    None,
                    200,
                )
                .await;
                let item = listed
                    .get("item")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let ids: Vec<String> = item
                    .iter()
                    .filter_map(|api| api.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                assert_eq!(
                    ids,
                    vec![api.clone()],
                    "case \"the refused unsigned write\": the apis of this account must be the \
                     one the setup created, got {ids:?}"
                );
            });
        })
        .expect("spawn the front-door thread")
        .join()
        .expect("the front-door suite runs to completion");
}

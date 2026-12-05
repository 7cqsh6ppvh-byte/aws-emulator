// SPDX-License-Identifier: CC0-1.0

//! ONE reading of the endpoint a `@connections` request was addressed at, driven through the
//! whole assembled router.
//!
//! > **RULE: the endpoint a request was addressed at is the authority its absolute-form
//! > request target carries, else the one its `Host` field names, an address that is empty
//! > naming no endpoint at all (RFC 9112 §3.2.2 — an origin server ignores the `Host` field
//! > of a request whose target is in absolute form, and an origin-form target carries no
//! > authority; the reading `service_common::data_plane_addressing` owns for every plane that
//! > resolves its own resource from an addressing). Every layer that asks that question about
//! > one request gets that one answer: the STAGE authority the endpoint resolves — which
//! > decides whether the endpoint serves anything — and the SCOPING of which api's
//! > connections the request addresses.**
//!
//! WHY it matters: those two layers are reached at different points of one request — the
//! stage authority before the request is dispatched, the scoping inside each handler — so two
//! readings of their own could judge the stage of one endpoint while scoping connections to
//! another, for any request whose target authority and `Host` field disagree, or whose `Host`
//! field is blank. A caller would then be told its connection no longer exists at the very
//! endpoint the gate just agreed serves it.
//!
//! Two services have to agree for the cases below to hold, which is why this is a router
//! suite: API Gateway V2 holds the apis, stages and deployments the stage authority resolves
//! the addressed host against, and the API Gateway Management API scopes the connection
//! registry by that same host and words every refusal.
//!
//! The rows differ along what the rule generalises over: which form the request target takes
//! (absolute, with each of two apis' invoke hosts, and origin), what the `Host` field carries
//! (the other api's host, the same api's host, a host with surrounding whitespace, only
//! whitespace, and no field at all), the stage the invoke path names (each api's own, and the
//! other's) and the operation (all three). Each row asserts BOTH layers read the same address:
//! where that address is an api's own endpoint, its own stage serves the connection
//! established there, the other api's connection is `GoneException` there, and the other api's
//! stage — undeployed on the api that was read — is `ForbiddenException`; where it is no api's
//! endpoint, both layers say so — the stage resolving across every api of the emulator and the
//! request addressing the registry as a whole, or, for an address naming an api this emulator
//! holds no record of, every stage refused `ForbiddenException` before the registry is reached.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_apigatewaymanagementapi_apigatewaymanagementapi as mgmt;

use crate::apigateway_iam_authorized_invoke::{as_str, credential_scope, BOOT_STACK_SIZE, REGION};

/// The access key id this emulator publishes: neither registry holds a session for it, so it
/// speaks for the account itself and no authorization decision stands between these calls and
/// the two layers under test.
const ACCOUNT_KEY_ID: &str = "AKIDEXAMPLE";

/// The two apis below, by their position in the pair the cases address.
const FIRST: usize = 0;
const SECOND: usize = 1;

/// The one stage each api deploys. Deliberately different names, so a stage of one api is a
/// stage the OTHER api never deployed — which is what makes which host was read observable.
const STAGE_NAMES: [&str; 2] = ["alpha", "beta"];

/// A registration instant in the past, so an instant a handler writes later is strictly
/// greater.
fn connected_at() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

/// The three operations, by the method each is reached with, the payload each sends and the
/// status each answers a call it serves.
const OPERATIONS: [(&str, &[u8], u16); 3] = [
    ("GET", b"", 200),
    ("POST", b"one addressing", 200),
    ("DELETE", b"", 204),
];

/// What the request's `Host` field carries.
#[derive(Debug, Clone, Copy)]
enum Field {
    /// No `Host` field at all.
    Absent,
    /// Exactly the invoke host of this api.
    Exactly(usize),
    /// That host with surrounding whitespace. No HTTP parser delivers such a field — a field
    /// value's optional whitespace is stripped before a handler sees it — so this row is not
    /// about a wire shape: it pins the INVARIANT that both layers put the field to the shared
    /// reading verbatim, neither of them normalising it for itself, which is exactly what the
    /// two former copies disagreed about.
    Padded(usize),
    /// Present, but only whitespace: a value no record stands for either.
    Blank,
}

/// The address BOTH layers owe a row's request.
#[derive(Debug, Clone, Copy)]
enum Judged {
    /// This api's own invoke endpoint.
    Endpoint(usize),
    /// No address at all, or one that is no `execute-api` endpoint of any api: the stage then
    /// resolves across every api this emulator serves, and the request addresses the
    /// connection registry as a whole.
    NoApisEndpoint,
    /// An address shaped like an `execute-api` endpoint of an api this emulator does NOT hold.
    /// It resolves that api alone, which deployed no stage here, so the endpoint serves
    /// nothing whatever stage the path names and the registry is never consulted.
    NoDeployedStage,
}

/// One row: the two fields a request can carry its endpoint address in, and the endpoint both
/// layers owe that request.
struct Row {
    case: &'static str,
    /// Which api's invoke host the absolute-form request target names, or `None` for an
    /// origin-form target, which carries no authority at all.
    target: Option<usize>,
    field: Field,
    /// The address BOTH layers must read for this request.
    judged: Judged,
}

const ROWS: &[Row] = &[
    Row {
        case: "an absolute-form target naming the first api, a Host field naming the second",
        target: Some(FIRST),
        field: Field::Exactly(SECOND),
        judged: Judged::Endpoint(FIRST),
    },
    Row {
        case: "an absolute-form target naming the second api, a Host field naming the first",
        target: Some(SECOND),
        field: Field::Exactly(FIRST),
        judged: Judged::Endpoint(SECOND),
    },
    Row {
        case: "an absolute-form target with no Host field at all",
        target: Some(FIRST),
        field: Field::Absent,
        judged: Judged::Endpoint(FIRST),
    },
    Row {
        case: "an absolute-form target with a Host field carrying only whitespace",
        target: Some(SECOND),
        field: Field::Blank,
        judged: Judged::Endpoint(SECOND),
    },
    Row {
        case: "both fields naming the same api, as a client sends them",
        target: Some(FIRST),
        field: Field::Exactly(FIRST),
        judged: Judged::Endpoint(FIRST),
    },
    Row {
        case: "an origin-form target, the Host field naming the second api",
        target: None,
        field: Field::Exactly(SECOND),
        judged: Judged::Endpoint(SECOND),
    },
    Row {
        case: "an origin-form target whose Host field is padded with whitespace",
        target: None,
        field: Field::Padded(FIRST),
        judged: Judged::NoDeployedStage,
    },
    Row {
        case: "an origin-form target whose Host field carries only whitespace",
        target: None,
        field: Field::Blank,
        judged: Judged::NoApisEndpoint,
    },
    Row {
        case: "an origin-form target with no Host field at all",
        target: None,
        field: Field::Absent,
        judged: Judged::NoApisEndpoint,
    },
];

/// The answer the rule owes one probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The operation's own success: the endpoint serves this stage and this connection was
    /// established there (or the request names no endpoint, which addresses every connection).
    Served,
    /// The connection was established at ANOTHER endpoint, so the endpoint that was read
    /// holds nothing for its id.
    Gone,
    /// The invoke path names a stage the api that was read never deployed, so the endpoint
    /// serves nothing.
    Forbidden,
}

/// One api of the pair: the `execute-api` host its own invoke endpoint is published on (which
/// carries its api id as its first label), and the one stage it deployed.
struct Api {
    host: String,
    stage: &'static str,
}

/// One answered request.
struct Answered {
    status: u16,
    /// The error SHAPE a restJson1 failure names, read where a client reads it.
    error_code: String,
    text: String,
}

/// The `execute-api` host AWS publishes an api's own invoke endpoint on, which is where the
/// `@connections` operations are reached.
fn invoke_host(api_id: &str) -> String {
    format!("{api_id}.execute-api.{REGION}.amazonaws.com")
}

/// One API Gateway V2 control-plane call, which must answer `expected_status`.
async fn control_plane(
    router: &MultiServiceRouter,
    what: &str,
    path: &str,
    body: &Value,
    expected_status: u16,
) -> Value {
    let host = format!("apigateway.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header(
            "authorization",
            credential_scope(ACCOUNT_KEY_ID, "apigateway"),
        )
        .body(bytes::Bytes::from(body.to_string().into_bytes()))
        .expect("the setup request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(&response.into_body()).to_string();
    assert_eq!(
        status, expected_status,
        "setup: {what} must answer HTTP {expected_status}, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// A WEBSOCKET api with one stage a deployment is released to, as the control plane writes it.
async fn deployed_websocket_api(
    router: &MultiServiceRouter,
    name: &str,
    stage: &'static str,
) -> Api {
    let created = control_plane(
        router,
        "CreateApi",
        "/v2/apis",
        &json!({
            "name": name,
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        }),
        201,
    )
    .await;
    let api_id = as_str("CreateApi", &created, "apiId");
    let integration = control_plane(
        router,
        "CreateIntegration",
        &format!("/v2/apis/{api_id}/integrations"),
        &json!({ "integrationType": "MOCK" }),
        201,
    )
    .await;
    let integration_id = as_str("CreateIntegration", &integration, "integrationId");
    control_plane(
        router,
        "CreateRoute",
        &format!("/v2/apis/{api_id}/routes"),
        &json!({
            "routeKey": "$connect",
            "target": format!("integrations/{integration_id}")
        }),
        201,
    )
    .await;
    let deployment = control_plane(
        router,
        "CreateDeployment",
        &format!("/v2/apis/{api_id}/deployments"),
        &json!({}),
        201,
    )
    .await;
    let deployment_id = as_str("CreateDeployment", &deployment, "deploymentId");
    control_plane(
        router,
        "CreateStage",
        &format!("/v2/apis/{api_id}/stages"),
        &json!({ "stageName": stage, "deploymentId": deployment_id }),
        201,
    )
    .await;
    Api {
        host: invoke_host(&api_id),
        stage,
    }
}

/// `connection_id` as a path SEGMENT carries it: the base64 alphabet's `+` and `/` and the
/// padding `=` are percent-encoded, which is how a client sends a token holding them.
fn as_path_segment(connection_id: &str) -> String {
    connection_id
        .replace('%', "%25")
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

/// Dispatch one `@connections` request, with the request TARGET and the `Host` field set
/// independently — which is what no shared harness can express, since every one of them sets
/// both to the same value.
async fn connections_call(
    router: &MultiServiceRouter,
    target: &str,
    host_field: Option<&str>,
    method: &str,
    payload: &[u8],
) -> Answered {
    let mut request = http::Request::builder()
        .method(method)
        .uri(target)
        .header(
            "authorization",
            credential_scope(ACCOUNT_KEY_ID, "execute-api"),
        );
    if let Some(host) = host_field {
        request = request.header("host", host);
    }
    let request = request
        .body(bytes::Bytes::from(payload.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string())
        .unwrap_or_else(|| "<no x-amzn-errortype>".to_string());
    Answered {
        status,
        error_code,
        text: String::from_utf8_lossy(&response.into_body()).to_string(),
    }
}

#[test]
fn one_addressed_endpoint_is_read_by_the_stage_authority_and_the_connection_scoping() {
    std::thread::Builder::new()
        .name("agwmgmt-addressed-endpoint".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            // `enable_io`: a WEBSOCKET api's data plane is a socket the core opens when the
            // api is created, so the runtime this check builds one on has to bind one.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async { every_addressing_is_read_once().await });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the cases run to completion");
}

async fn every_addressing_is_read_once() {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(Arc::clone(&engine));
    // Signature verification belongs to the emulator, not to this check: what is under test is
    // which ADDRESS each layer reads, not whether the credential signed the request.
    router.set_request_authentication(false);

    let apis = [
        deployed_websocket_api(&router, "addressed-endpoint-first", STAGE_NAMES[FIRST]).await,
        deployed_websocket_api(&router, "addressed-endpoint-second", STAGE_NAMES[SECOND]).await,
    ];
    let registry = mgmt::state::registry(&*engine).expect("setup: the engine carries the registry");
    // Each api's invoke host is a data-plane ENDPOINT of that api, so a request reaching it
    // addresses exactly the connections established there.
    for api in &apis {
        mgmt::state::serve_connections_at(&registry, &api.host);
    }

    for (index, row) in ROWS.iter().enumerate() {
        // (what the probe addresses, the api whose stage the invoke path names, the endpoint
        // the addressed connection was established at, the answer the rule owes)
        let probes: Vec<(&str, usize, usize, Expected)> = match row.judged {
            Judged::Endpoint(judged) => {
                let other = 1 - judged;
                vec![
                    (
                        "the read api's own stage, on the connection established there",
                        judged,
                        judged,
                        Expected::Served,
                    ),
                    (
                        "the read api's own stage, on the other api's connection",
                        judged,
                        other,
                        Expected::Gone,
                    ),
                    (
                        "the other api's stage, which the read api never deployed",
                        other,
                        judged,
                        Expected::Forbidden,
                    ),
                ]
            }
            // An address naming an api this emulator does not hold serves no stage at all, so
            // every stage the path can name is refused and the registry is not reached.
            Judged::NoDeployedStage => vec![
                (
                    "the first api's stage, on its own connection",
                    FIRST,
                    FIRST,
                    Expected::Forbidden,
                ),
                (
                    "the second api's stage, on its own connection",
                    SECOND,
                    SECOND,
                    Expected::Forbidden,
                ),
            ],
            // An address that is no api's endpoint resolves its stage across every api of this
            // emulator and addresses the registry as a whole, so each stage serves either
            // api's connection.
            Judged::NoApisEndpoint => vec![
                (
                    "the first api's stage, on its own connection",
                    FIRST,
                    FIRST,
                    Expected::Served,
                ),
                (
                    "the first api's stage, on the second api's connection",
                    FIRST,
                    SECOND,
                    Expected::Served,
                ),
                (
                    "the second api's stage, on the first api's connection",
                    SECOND,
                    FIRST,
                    Expected::Served,
                ),
                (
                    "the second api's stage, on its own connection",
                    SECOND,
                    SECOND,
                    Expected::Served,
                ),
            ],
        };

        for (probe, staged, established_at, expected) in probes {
            for (method, payload, served_status) in OPERATIONS {
                let case = format!("{method} with {} — {probe}", row.case);

                // A connection of this probe's own at each endpoint, opened the way the data
                // plane that carries the socket opens one. Fresh per probe, so what one probe
                // delivered or deleted cannot decide the next.
                let label = format!("{index}{staged}{established_at}{}", &method[..1]);
                let ids: [String; 2] = [
                    mgmt::state::connection_id_for(format!("f{label}").as_bytes()),
                    mgmt::state::connection_id_for(format!("s{label}").as_bytes()),
                ];
                for (endpoint, connection_id) in apis.iter().zip(ids.iter()) {
                    assert!(
                        mgmt::state::open_connection(
                            &registry,
                            connection_id.clone(),
                            mgmt::state::Identity {
                                source_ip: "192.0.2.51".to_string(),
                                user_agent: Some("addressing/1".to_string()),
                            },
                            connected_at(),
                            Some(endpoint.host.clone()),
                            None,
                        ),
                        "case {case:?}: the connection {connection_id} must open at {}",
                        endpoint.host
                    );
                }

                let connection_id = &ids[established_at];
                let path = format!(
                    "/{}/@connections/{}",
                    apis[staged].stage,
                    as_path_segment(connection_id)
                );
                let target = match row.target {
                    Some(addressed) => format!("https://{}{path}", apis[addressed].host),
                    None => path.clone(),
                };
                let host_field = match row.field {
                    Field::Absent => None,
                    Field::Exactly(addressed) => Some(apis[addressed].host.clone()),
                    Field::Padded(addressed) => Some(format!("  {}  ", apis[addressed].host)),
                    Field::Blank => Some("   ".to_string()),
                };

                let answered = connections_call(
                    &router,
                    &target,
                    host_field.as_deref(),
                    method,
                    payload,
                )
                .await;

                match expected {
                    Expected::Served => assert_eq!(
                        answered.status, served_status,
                        "case {case:?}: both layers must read the address {:?}, which serves \
                         this call, so expected HTTP {served_status}, got {} {}",
                        row.judged,
                        answered.status,
                        answered.text
                    ),
                    Expected::Gone => {
                        assert_eq!(
                            answered.status, 410,
                            "case {case:?}: the connection scoping must read the endpoint the \
                             stage authority served, where this id names nothing, so expected \
                             HTTP 410, got {} {}",
                            answered.status, answered.text
                        );
                        assert_eq!(
                            answered.error_code, "GoneException",
                            "case {case:?}: expected GoneException, got {}",
                            answered.error_code
                        );
                    }
                    Expected::Forbidden => {
                        assert_eq!(
                            answered.status, 403,
                            "case {case:?}: the stage authority must read the same address as \
                             the connection scoping, which deploys no stage named {:?}, so \
                             expected HTTP 403, got {} {}",
                            apis[staged].stage, answered.status, answered.text
                        );
                        assert_eq!(
                            answered.error_code, "ForbiddenException",
                            "case {case:?}: expected ForbiddenException, got {}",
                            answered.error_code
                        );
                    }
                }

                // A refused call leaves both connections open and delivers nothing: a refusal
                // is the two layers disagreeing about nothing, not a connection closing.
                if expected != Expected::Served {
                    for connection_id in &ids {
                        let stored = mgmt::state::connection(&*engine, connection_id)
                            .unwrap_or_else(|| {
                                panic!("case {case:?}: {connection_id} must still be open")
                            });
                        assert_eq!(
                            stored.delivered_count, 0,
                            "case {case:?}: a refused call delivers nothing to {connection_id}, \
                             got {} deliveries",
                            stored.delivered_count
                        );
                    }
                }
            }
        }
    }
}

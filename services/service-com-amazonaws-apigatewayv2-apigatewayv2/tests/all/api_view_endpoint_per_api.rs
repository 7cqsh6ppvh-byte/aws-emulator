// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the endpoint EACH api of one account publishes, through every
//! operation that serialises the `Api` view.
//!
//! The rule, one level above the recorded cases (a `GetApis` page, and the create, read,
//! update and import answers beside it, that all published one host nothing on this machine
//! answers for):
//!
//! > `Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this
//! > URI to form a complete path to a deployed API stage", so it is an absolute URI on an
//! > address this emulator answers THAT api's data plane on, with the scheme the api's
//! > `ProtocolType` is dialled over (`wss` for a WEBSOCKET api, `https` for an HTTP one), and
//! > every operation that serialises the view reports each api's OWN such value: the operation
//! > that minted it (`CreateApi`, `ImportApi`), the readers (`GetApi`, and every element of a
//! > `GetApis` page however the page is cut) and the mutators (`UpdateApi`, `ReimportApi`),
//! > which leave it unchanged.
//!
//! The rows span what the rule generalises over: the api's `ProtocolType` — `HTTP` and
//! `WEBSOCKET` are the whole enum (`smithy_query(query="shape", shape="ProtocolType")`) — the
//! operation that minted the api, two apis of the SAME protocol type in one account (so a
//! value shared between elements of a page is caught), and the endpoint the control-plane
//! client was configured with (a loopback literal with a port, the loopback NAME on another
//! port, and one of AWS's own service hosts, each signed for a different Region). The recorded
//! case — one HTTP api created through a client on the emulator's own endpoint, read back off
//! `CreateApi`, `GetApi`, `GetApis`, `UpdateApi`, `ImportApi` and `ReimportApi` — is ONE row of
//! each.
//!
//! What each published address is then held to: an HTTP api's is DIALLED, and the route it
//! reaches has to be that api's own (each api fronts an upstream of its own, so an address
//! published for one api that served another's route fails the row), and a WEBSOCKET api's is
//! the socket its own data plane was opened on, which has to accept a connection. The
//! handshake that socket then completes is `websocket_transport_data_plane`'s subject, and the
//! endpoint forms a single api publishes are `api_endpoint_announced_address`'s; this suite
//! holds the per-api half: one account, four apis, and no api announcing another's address.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::websocket_handshake_data_plane::send;
use crate::websocket_transport_data_plane::dial_loopback;

/// The two values `ProtocolType` holds (`smithy_query(query="shape", shape="ProtocolType")`).
const HTTP_PROTOCOL: &str = "HTTP";
const WEBSOCKET_PROTOCOL: &str = "WEBSOCKET";

/// The scheme each protocol type is dialled over: a WebSocket api is opened with an RFC 6455
/// handshake, whose secure scheme is `wss`, and an HTTP api is invoked over `https` ("clients
/// can invoke your API with the default https://{api_id}.execute-api.{region}.amazonaws.com
/// endpoint", `Api$DisableExecuteApiEndpoint`).
const HTTPS_SCHEME: &str = "https://";
const WEBSOCKET_SCHEME: &str = "wss://";

/// The status an `HTTP_PROXY` route answers: the upstream is a URI the CALLER can reach, so
/// the caller is sent there — `307`, with the integration's own `IntegrationUri` in
/// `Location`. Reaching it proves the request resolved all the way to the route's integration
/// of the api the address was published for.
const SERVED: u16 = 307;

/// The front door's envelope for a request no service claimed. An address nothing serves is
/// the defect this suite pins, so this is never a legitimate answer here.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The reserved stage "that serves an api's root", reached with no stage segment at all, and
/// the route every HTTP api of the table deploys at its root.
const DEFAULT_STAGE: &str = "$default";
const ROOT_ROUTE_KEY: &str = "GET /";
const ROOT_ROUTE_PATH: &str = "/";

/// The expression AWS documents for a WebSocket api whose messages carry an `action` property.
const ACTION_SELECTION_EXPRESSION: &str = "$request.body.action";

/// How many pages a `maxResults=1` walk of this account may take before the row gives up: one
/// per api plus room for the empty page a token can hand back. A bound on a LOOP, not on the
/// clock — nothing here waits.
const PAGE_WALK_LIMIT: usize = 16;

/// How an api of the table is minted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Minted {
    /// `CreateApi`: `POST /v2/apis`, success `201`.
    ByCreate,
    /// `ImportApi`: `PUT /v2/apis` with an OpenAPI document; the replayed answer is `200`.
    ByImport,
}

/// One api of the account under test.
struct ApiCase {
    case: &'static str,
    /// The api's `Name`, which is also how a client looks its entry up in a `GetApis` page.
    name: &'static str,
    protocol_type: &'static str,
    minted: Minted,
    /// The upstream this api's own route fronts — one per api, so an address published for one
    /// api that reached another api's route is caught by the `Location` it is sent to. A
    /// WEBSOCKET api has none: its data plane is a socket, not a route of this plane.
    upstream: Option<&'static str>,
}

/// The apis one account holds for every row below: both protocol types, both ways of minting
/// one, and two apis of each protocol type, so one value serialised for every element of a
/// page cannot pass.
fn api_cases() -> Vec<ApiCase> {
    vec![
        ApiCase {
            case: "the recorded case: an HTTP api created by CreateApi",
            name: "mixed-account-http-created",
            protocol_type: HTTP_PROTOCOL,
            minted: Minted::ByCreate,
            upstream: Some("https://upstream.example.com/created"),
        },
        ApiCase {
            case: "a second HTTP api, minted by ImportApi from an OpenAPI document",
            name: "mixed-account-http-imported",
            protocol_type: HTTP_PROTOCOL,
            minted: Minted::ByImport,
            upstream: Some("https://upstream.example.com/imported"),
        },
        ApiCase {
            case: "a WEBSOCKET api, whose data plane is a socket of its own",
            name: "mixed-account-websocket-first",
            protocol_type: WEBSOCKET_PROTOCOL,
            minted: Minted::ByCreate,
            upstream: None,
        },
        ApiCase {
            case: "a second WEBSOCKET api of the same account",
            name: "mixed-account-websocket-second",
            protocol_type: WEBSOCKET_PROTOCOL,
            minted: Minted::ByCreate,
            upstream: None,
        },
    ]
}

/// One client: the endpoint its control-plane calls are addressed at, the Region they are
/// signed for, and whether it resolves nothing but the emulator's own endpoint — which is what
/// decides the form an HTTP api is announced on.
struct Client {
    case: &'static str,
    host: &'static str,
    region: &'static str,
    reaches_only_the_emulator: bool,
}

fn clients() -> Vec<Client> {
    vec![
        Client {
            case: "the recorded case: a client configured with the emulator's loopback endpoint",
            host: "127.0.0.1:39277",
            region: "us-west-2",
            reaches_only_the_emulator: true,
        },
        Client {
            case: "the same endpoint named by its loopback NAME on another port",
            host: "localhost:9297",
            region: "ap-south-1",
            reaches_only_the_emulator: true,
        },
        Client {
            case: "a client that resolves AWS's own hosts: this service's own endpoint host",
            host: "apigateway.eu-north-1.amazonaws.com",
            region: "eu-north-1",
            reaches_only_the_emulator: false,
        },
    ]
}

/// What one api published, as the operation that minted it reported it.
struct Published {
    api_id: String,
    announced: String,
}

/// The OpenAPI document an import of `api` PUTs: one operation at the api's root, fronting
/// that api's own upstream, and the api's name in `info.title` — so the imported api is the
/// same resource a `GetApis` page is looked up by name for.
fn definition(api: &ApiCase) -> String {
    json!({
        "openapi": "3.0.1",
        "info": { "title": api.name, "version": "1.0" },
        "paths": {
            ROOT_ROUTE_PATH: {
                "get": {
                    "x-amazon-apigateway-integration": {
                        "type": "http_proxy",
                        "httpMethod": "GET",
                        "uri": api.upstream.unwrap_or_default(),
                        "payloadFormatVersion": "1.0"
                    }
                }
            }
        }
    })
    .to_string()
}

/// The announced endpoint split into the authority a client dials and the path it carries
/// ahead of the stage — empty for an endpoint that is a bare host.
fn announced_parts(announced: &str) -> (String, String) {
    let without_scheme = announced
        .split_once("://")
        .map_or(announced, |(_scheme, rest)| rest);
    match without_scheme.find('/') {
        Some(at) => (
            without_scheme[..at].to_string(),
            without_scheme[at..].to_string(),
        ),
        None => (without_scheme.to_string(), String::new()),
    }
}

/// Assert `announced` is an address this emulator answers `api_id`'s data plane on, in the
/// scheme the api's protocol type is dialled over, and answer the authority and base path a
/// client builds an invoke URL from.
///
/// An HTTP api is answered on the plane the front door serves: the endpoint the client that
/// minted it reached, with the api behind the reserved data-plane path, for a client that
/// resolves nothing else, and the api's own documented `execute-api` host for a client that
/// resolves AWS's own names. A WEBSOCKET api is answered on the socket the core opened for it,
/// which is an address on the interface the core binds.
fn assert_published(
    client: &Client,
    api: &ApiCase,
    reporter: &str,
    api_id: &str,
    announced: &str,
) -> (String, String) {
    let case = format!("{} / {} / {reporter}", client.case, api.case);
    if api.protocol_type == WEBSOCKET_PROTOCOL {
        let authority = announced.strip_prefix(WEBSOCKET_SCHEME).unwrap_or_else(|| {
            panic!(
                "case {case:?}: a WEBSOCKET api must be published on a {WEBSOCKET_SCHEME} \
                 address, got {announced:?}"
            )
        });
        let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
            panic!(
                "case {case:?}: a WEBSOCKET api must be published on the host:port of its own \
                 socket, got {announced:?}"
            )
        });
        let address: std::net::IpAddr = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .unwrap_or_else(|_| {
                panic!(
                    "case {case:?}: a WEBSOCKET api must be published on the address its socket \
                     is bound to, got {announced:?}"
                )
            });
        assert!(
            address.is_loopback(),
            "case {case:?}: the socket is opened on the interface the core binds, got \
             {announced:?}"
        );
        assert!(
            port.parse::<u16>().is_ok_and(|port| port > 0),
            "case {case:?}: the socket's port is the one it landed on, got {announced:?}"
        );
        return (authority.to_string(), String::new());
    }

    let expected = if client.reaches_only_the_emulator {
        format!("{HTTPS_SCHEME}{}/_aws/execute-api/{api_id}", client.host)
    } else {
        format!(
            "{HTTPS_SCHEME}{api_id}.execute-api.{}.amazonaws.com",
            client.region
        )
    };
    assert_eq!(
        announced, expected,
        "case {case:?}: an HTTP api must be published on {expected:?}, got {announced:?}"
    );
    announced_parts(announced)
}

/// Mint `api` through the operation its row names and answer the id and the endpoint that
/// operation published.
async fn mint(emulator: &MultiServiceRouter, client: &Client, api: &ApiCase) -> Published {
    let case = format!("{} / {}", client.case, api.case);
    let (expected_status, operation, (status, body)) = match api.minted {
        Minted::ByCreate => {
            let mut request = json!({ "name": api.name, "protocolType": api.protocol_type });
            if api.protocol_type == WEBSOCKET_PROTOCOL {
                request["routeSelectionExpression"] = json!(ACTION_SELECTION_EXPRESSION);
            }
            (
                201,
                "CreateApi",
                call_at_host(
                    emulator,
                    client.host,
                    client.region,
                    "POST",
                    "/v2/apis",
                    Some(request),
                )
                .await,
            )
        }
        Minted::ByImport => (
            200,
            "ImportApi",
            call_at_host(
                emulator,
                client.host,
                client.region,
                "PUT",
                "/v2/apis",
                Some(json!({ "body": definition(api) })),
            )
            .await,
        ),
    };
    assert_eq!(
        status, expected_status,
        "case {case:?}: {operation} must answer {expected_status}, got {status} {body}"
    );
    assert_eq!(
        as_str(&body, "name"),
        api.name,
        "case {case:?}: {operation} must hold the api's name, got {body}"
    );
    let published = Published {
        api_id: as_str(&body, "apiId"),
        announced: as_str(&body, "apiEndpoint"),
    };
    assert_published(
        client,
        api,
        operation,
        &published.api_id,
        &published.announced,
    );
    published
}

/// Give an HTTP api the route its published address is dialled at: the integration that fronts
/// the api's own upstream (an imported api already carries it from its document), the root
/// route over it, and the auto-deploying `$default` stage that serves it.
async fn deploy(emulator: &MultiServiceRouter, client: &Client, api: &ApiCase, api_id: &str) {
    let case = format!("{} / {}", client.case, api.case);
    if api.minted == Minted::ByCreate {
        let (status, integration) = call_at_host(
            emulator,
            client.host,
            client.region,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "integrationUri": api.upstream.unwrap_or_default(),
                "payloadFormatVersion": "1.0"
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateIntegration must answer 201, got {status} {integration}"
        );
        let integration_id = as_str(&integration, "integrationId");
        let (status, route) = call_at_host(
            emulator,
            client.host,
            client.region,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": ROOT_ROUTE_KEY,
                "target": format!("integrations/{integration_id}")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute must answer 201, got {status} {route}"
        );
    }
    let (status, stage) = call_at_host(
        emulator,
        client.host,
        client.region,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": DEFAULT_STAGE, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {stage}"
    );
}

/// Mint every api of the account for `client`, deploying each HTTP api's root route, and answer
/// what each one published — in the order of [`api_cases`].
async fn mint_account(
    emulator: &MultiServiceRouter,
    client: &Client,
    cases: &[ApiCase],
) -> Vec<Published> {
    let mut published = Vec::new();
    for api in cases {
        let minted = mint(emulator, client, api).await;
        if api.protocol_type == HTTP_PROTOCOL {
            deploy(emulator, client, api, &minted.api_id).await;
        }
        published.push(minted);
    }
    published
}

/// Every operation that serialises the `Api` view reports each api's OWN published endpoint:
/// the account's four apis publish four addresses, and no reader or mutator of the view hands a
/// client another api's.
#[tokio::test]
async fn every_reporter_of_a_mixed_account_publishes_each_api_s_own_endpoint() {
    for client in clients() {
        // One emulator per client, so a `GetApis` page holds exactly the account's own apis.
        let cases = api_cases();
        let emulator = emulator();
        let published = mint_account(&emulator, &client, &cases).await;

        // No two apis of one account are published on one address: the value is the api's, not
        // the account's.
        let distinct: BTreeSet<&str> = published
            .iter()
            .map(|minted| minted.announced.as_str())
            .collect();
        assert_eq!(
            distinct.len(),
            cases.len(),
            "case {:?}: each api must be published on its own address, got {:?}",
            client.case,
            published
                .iter()
                .map(|minted| (minted.api_id.clone(), minted.announced.clone()))
                .collect::<Vec<_>>()
        );

        // GetApi: the api's own reader reports what its minting operation published.
        for (api, minted) in cases.iter().zip(&published) {
            let (status, fetched) = call_at_host(
                &emulator,
                client.host,
                client.region,
                "GET",
                &format!("/v2/apis/{}", minted.api_id),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?} / {}: GetApi must answer 200, got {status} {fetched}",
                client.case, api.case
            );
            let reported = as_str(&fetched, "apiEndpoint");
            assert_eq!(
                reported, minted.announced,
                "case {:?} / {}: GetApi must report the address the api was published on \
                 ({:?}), got {reported:?}",
                client.case, api.case, minted.announced
            );
            assert_published(&client, api, "GetApi", &minted.api_id, &reported);
        }

        // GetApis, one page: every element carries its OWN api's address, found by name and by
        // the id the element itself states.
        let (status, listed) =
            call_at_host(&emulator, client.host, client.region, "GET", "/v2/apis", None).await;
        assert_eq!(
            status, 200,
            "case {:?}: GetApis must answer 200, got {status} {listed}",
            client.case
        );
        let items = listed["items"].as_array().unwrap_or_else(|| {
            panic!("case {:?}: GetApis served no items, got {listed}", client.case)
        });
        assert_eq!(
            items.len(),
            cases.len(),
            "case {:?}: GetApis must list the account's apis, got {listed}",
            client.case
        );
        for (api, minted) in cases.iter().zip(&published) {
            let entry = items
                .iter()
                .find(|item| as_str(item, "name") == api.name)
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?} / {}: GetApis must hold an element named {:?}, got {listed}",
                        client.case, api.case, api.name
                    )
                });
            assert_eq!(
                as_str(entry, "apiId"),
                minted.api_id,
                "case {:?} / {}: the element named {:?} must be that api, got {entry}",
                client.case,
                api.case,
                api.name
            );
            let reported = as_str(entry, "apiEndpoint");
            assert_eq!(
                reported, minted.announced,
                "case {:?} / {}: the element must carry its own api's address ({:?}), got \
                 {reported:?}",
                client.case, api.case, minted.announced
            );
            assert_published(&client, api, "GetApis", &minted.api_id, &reported);
        }

        // The same page cut one element at a time: a token round trip changes which elements a
        // page holds, never the address an element carries.
        let expected: BTreeMap<String, String> = published
            .iter()
            .map(|minted| (minted.api_id.clone(), minted.announced.clone()))
            .collect();
        let mut walked: BTreeMap<String, String> = BTreeMap::new();
        let mut token: Option<String> = None;
        for page_number in 0..PAGE_WALK_LIMIT {
            let uri = match &token {
                Some(carried) => format!("/v2/apis?maxResults=1&nextToken={carried}"),
                None => "/v2/apis?maxResults=1".to_string(),
            };
            let (status, page) =
                call_at_host(&emulator, client.host, client.region, "GET", &uri, None).await;
            assert_eq!(
                status, 200,
                "case {:?}: page {page_number} of GetApis must answer 200, got {status} {page}",
                client.case
            );
            let items = page["items"].as_array().unwrap_or_else(|| {
                panic!(
                    "case {:?}: page {page_number} of GetApis served no items, got {page}",
                    client.case
                )
            });
            assert!(
                items.len() <= 1,
                "case {:?}: page {page_number} must hold at most the one element asked for, got \
                 {page}",
                client.case
            );
            for item in items {
                walked.insert(as_str(item, "apiId"), as_str(item, "apiEndpoint"));
            }
            token = page
                .get("nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            token, None,
            "case {:?}: a page walk of {} apis must end within {PAGE_WALK_LIMIT} pages",
            client.case,
            cases.len()
        );
        assert_eq!(
            walked, expected,
            "case {:?}: every page of GetApis must carry each element's own address",
            client.case
        );

        // The mutators of the view: a patch and a reimport report the api back, and neither may
        // leave a client holding an address other than the one the api is served on.
        for (api, minted) in cases.iter().zip(&published) {
            let (status, updated) = call_at_host(
                &emulator,
                client.host,
                client.region,
                "PATCH",
                &format!("/v2/apis/{}", minted.api_id),
                Some(json!({ "description": "published-endpoint check" })),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {:?} / {}: UpdateApi must answer 201, got {status} {updated}",
                client.case, api.case
            );
            let reported = as_str(&updated, "apiEndpoint");
            assert_eq!(
                reported, minted.announced,
                "case {:?} / {}: UpdateApi must report the api's own address ({:?}), got \
                 {reported:?}",
                client.case, api.case, minted.announced
            );
            assert_published(&client, api, "UpdateApi", &minted.api_id, &reported);

            // ReimportApi PUTs a definition over an api, which only an HTTP api has.
            if api.protocol_type != HTTP_PROTOCOL {
                continue;
            }
            let (status, reimported) = call_at_host(
                &emulator,
                client.host,
                client.region,
                "PUT",
                &format!("/v2/apis/{}", minted.api_id),
                Some(json!({ "body": definition(api) })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?} / {}: ReimportApi must answer 200, got {status} {reimported}",
                client.case, api.case
            );
            let reported = as_str(&reimported, "apiEndpoint");
            assert_eq!(
                reported, minted.announced,
                "case {:?} / {}: ReimportApi must report the api's own address ({:?}), got \
                 {reported:?}",
                client.case, api.case, minted.announced
            );
            assert_published(&client, api, "ReimportApi", &minted.api_id, &reported);
        }
    }
}

/// The address published for each api is one this emulator answers THAT api on: an HTTP api's
/// is dialled and reaches the api's own route, and a WEBSOCKET api's own socket accepts a
/// connection.
#[tokio::test]
async fn the_address_published_for_each_api_is_answered_for_that_api() {
    for client in clients() {
        let cases = api_cases();
        let emulator = emulator();
        let published = mint_account(&emulator, &client, &cases).await;

        for (api, minted) in cases.iter().zip(&published) {
            let case = format!("{} / {}", client.case, api.case);
            let (authority, base_path) = assert_published(
                &client,
                api,
                "the operation that minted it",
                &minted.api_id,
                &minted.announced,
            );
            let Some(upstream) = api.upstream else {
                // A WEBSOCKET api's data plane is its own socket: the address published for it
                // is answered for when a client can connect to it at all.
                let dialled = dial_loopback(&case, &authority).await;
                assert!(
                    dialled.is_ok(),
                    "case {case:?}: the published socket {authority:?} must accept a \
                     connection, got {:?}",
                    dialled.err()
                );
                continue;
            };
            // The api's root, which is what a client that appends nothing to the published
            // endpoint addresses.
            let path = if base_path.is_empty() {
                ROOT_ROUTE_PATH.to_string()
            } else {
                base_path
            };
            let answer = send(&emulator, &authority, "GET", &path, &[]).await;
            assert_ne!(
                answer.error_type.as_deref(),
                Some(UNKNOWN_SERVICE),
                "case {case:?}: the published address must be one this emulator serves, but \
                 {authority}{path} is claimed by no service: {}",
                answer.summary()
            );
            assert_eq!(
                answer.status,
                SERVED,
                "case {case:?}: {authority}{path} must reach the api's own route, got {}",
                answer.summary()
            );
            assert_eq!(
                answer.location.as_deref(),
                Some(upstream),
                "case {case:?}: {authority}{path} must be sent to the upstream THIS api's \
                 integration names, got {}",
                answer.summary()
            );
        }
    }
}

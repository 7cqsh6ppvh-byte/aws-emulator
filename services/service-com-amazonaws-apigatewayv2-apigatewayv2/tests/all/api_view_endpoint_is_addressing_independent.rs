// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for WHOSE addressing decides the endpoint an `Api` view publishes:
//! the client that MINTED the api, never the one being answered.
//!
//! The rule, one level above the recorded cases (a `GetApi`, an `ImportApi`, an `UpdateApi`
//! and a `GetApis` page that each published an `apiEndpoint` on a host nothing on the
//! machine answers for):
//!
//! > `Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this
//! > URI to form a complete path to a deployed API stage", so it is an absolute URI on an
//! > address this emulator answers THAT api's data plane on. The value is settled by the
//! > operation that minted the api and belongs to the api, so every later operation that
//! > serialises the view — the readers (`GetApi`, every element of a `GetApis` page) and the
//! > writers (`UpdateApi`) — reports that same URI unchanged, whichever endpoint the request
//! > being answered addressed this emulator at, and reading it leaves it as it was.
//!
//! The rows span what the rule generalises over: the operation that minted the api
//! (`CreateApi`, `ImportApi`), the endpoint the MINTING client was configured with (a
//! loopback literal with a port, the loopback NAME on another port, a bracketed IPv6
//! literal, and one of AWS's own service hosts), the endpoint the READING client was
//! configured with (each of those, equal to the minting one in the recorded row and
//! different in every other), and the Region each of the two is signed for. The recorded
//! cases — a read, a list and an update answered to the same client that minted the api —
//! are ONE row.
//!
//! Which FORM a minting client is answered is `api_endpoint_announced_address`'s subject and
//! which api of an account gets which address is `api_view_endpoint_per_api`'s; this suite
//! holds the half neither pins: that a later reader or writer re-publishes the minted value
//! rather than re-deriving one from the request it is answering. Every row also DIALS the
//! value a reader handed out, so a URI that no longer leads to the api it names fails the
//! row.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::websocket_handshake_data_plane::send;

/// The scheme an HTTP api is invoked over ("clients can invoke your API with the default
/// https://{api_id}.execute-api.{region}.amazonaws.com endpoint",
/// `Api$DisableExecuteApiEndpoint`).
const HTTPS_SCHEME: &str = "https://";

/// The status an `HTTP_PROXY` route answers: the upstream is a URI the CALLER can reach, so
/// the caller is sent there — `307`, with the integration's own `IntegrationUri` in
/// `Location`. Reaching it proves the request resolved all the way to the route's
/// integration of the api the address names.
const SERVED: u16 = 307;

/// The front door's envelope for a request no service claimed. An address nothing serves is
/// the defect this suite pins, so this is never a legitimate answer here.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The reserved stage "that serves an api's root", reached with no stage segment at all, and
/// the route every api of the table deploys at its root.
const DEFAULT_STAGE: &str = "$default";
const ROOT_ROUTE_KEY: &str = "GET /";
const ROOT_ROUTE_PATH: &str = "/";

/// The upstream every row's `HTTP_PROXY` integration fronts, so the answer a dialled address
/// gives names the api whose integration was reached.
const UPSTREAM: &str = "https://upstream.example.com/items";

/// How an api of a row is minted. Both operations serialise the same `Api` view, and both
/// settle the endpoint it carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Minted {
    /// `CreateApi`: `POST /v2/apis`, success `201`.
    ByCreate,
    /// `ImportApi`: `PUT /v2/apis` with an OpenAPI document; the replayed answer is `200`.
    ByImport,
}

/// One client: the endpoint its calls are addressed at, the Region they are signed for, and
/// whether it resolves nothing but the emulator's own endpoint — which is what decides the
/// form an api MINTED through it is announced on.
struct Client {
    host: &'static str,
    region: &'static str,
    reaches_only_the_emulator: bool,
}

/// A client configured with one local endpoint URL: it resolves the emulator's own address
/// and nothing else.
const fn local(host: &'static str, region: &'static str) -> Client {
    Client {
        host,
        region,
        reaches_only_the_emulator: true,
    }
}

/// A client that resolves AWS's own hosts, addressing this service's own endpoint host.
const fn aws(host: &'static str, region: &'static str) -> Client {
    Client {
        host,
        region,
        reaches_only_the_emulator: false,
    }
}

/// One row: who minted the api, who reads it back afterwards, and through which operation it
/// was minted.
struct Row {
    case: &'static str,
    minted: Minted,
    minted_at: Client,
    read_at: Client,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: minted and read by one client on the emulator's \
                   loopback endpoint",
            minted: Minted::ByCreate,
            minted_at: local("127.0.0.1:40705", "us-west-2"),
            read_at: local("127.0.0.1:40705", "us-west-2"),
        },
        Row {
            case: "minted on a loopback literal, read at the loopback NAME on another port",
            minted: Minted::ByCreate,
            minted_at: local("127.0.0.1:40705", "us-west-2"),
            read_at: local("localhost:9297", "ap-south-1"),
        },
        Row {
            case: "imported on the loopback name, read by a client that resolves AWS's own \
                   hosts",
            minted: Minted::ByImport,
            minted_at: local("localhost:9297", "eu-west-1"),
            read_at: aws("apigateway.eu-north-1.amazonaws.com", "eu-north-1"),
        },
        Row {
            case: "minted on one of AWS's own hosts, read at the emulator's loopback literal",
            minted: Minted::ByCreate,
            minted_at: aws("apigateway.eu-north-1.amazonaws.com", "eu-north-1"),
            read_at: local("127.0.0.1:9297", "us-east-1"),
        },
        Row {
            case: "imported on one of AWS's own hosts, read at another Region's host",
            minted: Minted::ByImport,
            minted_at: aws("apigateway.us-west-2.amazonaws.com", "us-west-2"),
            read_at: aws("apigateway.ap-southeast-2.amazonaws.com", "ap-southeast-2"),
        },
        Row {
            case: "minted on a bracketed IPv6 literal, read at a loopback literal",
            minted: Minted::ByCreate,
            minted_at: local("[::1]:9297", "ap-southeast-2"),
            read_at: local("127.0.0.1:40705", "us-west-2"),
        },
    ]
}

/// The endpoint `api_id` must be published on for an api minted through `client`: the
/// emulator's own endpoint with the api behind the reserved data-plane path for a client that
/// resolves nothing else, and the api's own documented `execute-api` host for a client that
/// resolves AWS's own names.
fn expected_endpoint(client: &Client, api_id: &str) -> String {
    if client.reaches_only_the_emulator {
        format!("{HTTPS_SCHEME}{}/_aws/execute-api/{api_id}", client.host)
    } else {
        format!(
            "{HTTPS_SCHEME}{api_id}.execute-api.{}.amazonaws.com",
            client.region
        )
    }
}

/// The published endpoint split into the authority a client dials and the path it carries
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

/// The OpenAPI document an import PUTs: one operation at the api's root over the row's
/// upstream, so an imported api is dialable at its root exactly as a created one is.
fn definition(name: &str) -> String {
    json!({
        "openapi": "3.0.1",
        "info": { "title": name, "version": "1.0" },
        "paths": {
            ROOT_ROUTE_PATH: {
                "get": {
                    "x-amazon-apigateway-integration": {
                        "type": "http_proxy",
                        "httpMethod": "GET",
                        "uri": UPSTREAM,
                        "payloadFormatVersion": "1.0"
                    }
                }
            }
        }
    })
    .to_string()
}

/// Mint the row's api through the operation it names, deploy the root route its published
/// address is dialled at, and answer `(api_id, the endpoint the minting answer published)`.
async fn mint(emulator: &MultiServiceRouter, row: &Row) -> (String, String) {
    let client = &row.minted_at;
    let name = "addressing-independent-endpoint";
    let (expected_status, operation, (status, body)) = match row.minted {
        Minted::ByCreate => (
            201,
            "CreateApi",
            call_at_host(
                emulator,
                client.host,
                client.region,
                "POST",
                "/v2/apis",
                Some(json!({ "name": name, "protocolType": "HTTP" })),
            )
            .await,
        ),
        Minted::ByImport => (
            200,
            "ImportApi",
            call_at_host(
                emulator,
                client.host,
                client.region,
                "PUT",
                "/v2/apis",
                Some(json!({ "body": definition(name) })),
            )
            .await,
        ),
    };
    assert_eq!(
        status, expected_status,
        "case {:?}: {operation} must answer {expected_status}, got {status} {body}",
        row.case
    );
    let api_id = as_str(&body, "apiId");
    let announced = as_str(&body, "apiEndpoint");
    assert_eq!(
        announced,
        expected_endpoint(client, &api_id),
        "case {:?}: {operation} must publish the api on an address its own client can dial, \
         got {announced:?}",
        row.case
    );

    if row.minted == Minted::ByCreate {
        let (status, integration) = call_at_host(
            emulator,
            client.host,
            client.region,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "integrationUri": UPSTREAM,
                "payloadFormatVersion": "1.0"
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {:?}: CreateIntegration must answer 201, got {status} {integration}",
            row.case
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
            "case {:?}: CreateRoute must answer 201, got {status} {route}",
            row.case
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
        "case {:?}: CreateStage must answer 201, got {status} {stage}",
        row.case
    );
    (api_id, announced)
}

/// Dial `announced` and assert it reaches the route of the api it names.
async fn assert_dialable(emulator: &MultiServiceRouter, case: &str, announced: &str) {
    let (authority, base_path) = announced_parts(announced);
    let path = if base_path.is_empty() {
        ROOT_ROUTE_PATH.to_string()
    } else {
        base_path
    };
    let answer = send(emulator, &authority, "GET", &path, &[]).await;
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
        Some(UPSTREAM),
        "case {case:?}: {authority}{path} must be sent to the upstream this api's integration \
         names, got {}",
        answer.summary()
    );
}

/// Every reader of the `Api` view — `GetApi` and each element of a `GetApis` page — reports
/// the endpoint the api was MINTED on, not one derived from the request being answered, and
/// the value it hands out is still dialled to that api's own route.
#[tokio::test]
async fn a_reader_of_the_api_view_republishes_the_minted_endpoint() {
    for row in rows() {
        // One emulator per row, so the page holds exactly this row's api.
        let emulator = emulator();
        let (api_id, announced) = mint(&emulator, &row).await;

        let (status, fetched) = call_at_host(
            &emulator,
            row.read_at.host,
            row.read_at.region,
            "GET",
            &format!("/v2/apis/{api_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: GetApi must answer 200, got {status} {fetched}",
            row.case
        );
        let reported = as_str(&fetched, "apiEndpoint");
        assert_eq!(
            reported, announced,
            "case {:?}: GetApi must report the endpoint the api was minted on ({announced:?}), \
             got {reported:?}",
            row.case
        );
        assert_dialable(&emulator, row.case, &reported).await;

        let (status, listed) = call_at_host(
            &emulator,
            row.read_at.host,
            row.read_at.region,
            "GET",
            "/v2/apis",
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: GetApis must answer 200, got {status} {listed}",
            row.case
        );
        let items = listed["items"].as_array().cloned().unwrap_or_default();
        let entry = items
            .iter()
            .find(|item| as_str(item, "apiId") == api_id)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: GetApis must hold the api {api_id:?}, got {listed}",
                    row.case
                )
            });
        let listed_endpoint = as_str(entry, "apiEndpoint");
        assert_eq!(
            listed_endpoint, announced,
            "case {:?}: the page element must carry the endpoint the api was minted on \
             ({announced:?}), got {listed_endpoint:?}",
            row.case
        );
        assert_dialable(&emulator, row.case, &listed_endpoint).await;
    }
}

/// A WRITER of the `Api` view reports the same endpoint and leaves it as it was: an
/// `UpdateApi` answered to a client that addressed this emulator somewhere else neither
/// re-derives the value for its own answer nor rewrites what a later read is told.
#[tokio::test]
async fn a_write_of_the_api_view_neither_moves_nor_re_derives_the_endpoint() {
    for row in rows() {
        let emulator = emulator();
        let (api_id, announced) = mint(&emulator, &row).await;

        let (status, updated) = call_at_host(
            &emulator,
            row.read_at.host,
            row.read_at.region,
            "PATCH",
            &format!("/v2/apis/{api_id}"),
            Some(json!({ "description": "published endpoint check" })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {:?}: UpdateApi must answer 201, got {status} {updated}",
            row.case
        );
        let reported = as_str(&updated, "apiEndpoint");
        assert_eq!(
            reported, announced,
            "case {:?}: UpdateApi must report the api's own endpoint ({announced:?}), got \
             {reported:?}",
            row.case
        );
        assert_dialable(&emulator, row.case, &reported).await;

        // And the write left the stored value where it was, for the client that minted it as
        // well as for the one that wrote.
        for reader in [&row.minted_at, &row.read_at] {
            let (status, fetched) = call_at_host(
                &emulator,
                reader.host,
                reader.region,
                "GET",
                &format!("/v2/apis/{api_id}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: GetApi at {:?} must answer 200, got {status} {fetched}",
                row.case, reader.host
            );
            let reported = as_str(&fetched, "apiEndpoint");
            assert_eq!(
                reported, announced,
                "case {:?}: GetApi at {:?} must still report {announced:?} after the update, \
                 got {reported:?}",
                row.case, reader.host
            );
        }
    }
}

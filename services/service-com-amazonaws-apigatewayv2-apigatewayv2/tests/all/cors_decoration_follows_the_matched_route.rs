// SPDX-License-Identifier: CC0-1.0

//! WHICH answers of a deployed HTTP api an `Api$CorsConfiguration` decorates — and which it
//! leaves bare.
//!
//! RULE: **an api's `CorsConfiguration` states which origins may read what a ROUTE of that api
//! serves, so the gateway puts the `Access-Control-*` decoration on the answer a matched route
//! earned — the integration's own response, and equally every refusal the gateway decided for
//! that route — and on the preflight it answers itself where no route matches; a request NO
//! route of the api matched at all carries no `Access-Control-*` header, whatever the
//! configuration holds.**
//!
//! `Api$CorsConfiguration` is `com.amazonaws.apigatewayv2#Cors`
//! (`smithy_query(query="shape", shape="Cors")`), whose members are the decoration itself:
//! `AllowOrigins` "a collection of allowed origins", `AllowMethods` "a collection of allowed
//! HTTP methods", `ExposeHeaders` "a collection of exposed headers" and `MaxAge` "the number of
//! seconds that the browser should cache preflight request results". CORS is a BROWSER
//! mechanism: the configuration decides response headers only, never whether a request is
//! served, and what it describes is the api's own routes — so an address of the api that has
//! nothing at it (a path naming no stage, a stage with no deployment released to it, a method
//! and path nothing matches, a target no decoding pass can read) is the one class the gateway
//! answers with no decoration at all. A route typo therefore reaches a user agent as a CORS
//! failure rather than as a readable `404`.
//!
//! The rows span what the rule generalises over: whether a route matched at all and HOW the
//! match failed (nothing matched the path, the path named no stage, the stage had no deployment,
//! the target could not be decoded), what the matched route's answer is (the integration's own,
//! and the refusal its `AuthorizationType` earned), whether the request is a preflight, and
//! whether the request's own `Origin` is one the configuration admits.
//!
//! What this suite adds over `http_api_cors_data_plane`, which spans WHAT the decoration is for
//! a configured api: that table drives requests a route of the api matches (its apis hold the
//! `$default` route, which catches everything) and asserts the status alone for the one row that
//! matches nothing, so it cannot see which answers the decoration belongs on.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, emulator};

/// The origin the api's configuration admits, and one it does not.
const ADMITTED_ORIGIN: &str = "https://shop.example.test";
const FOREIGN_ORIGIN: &str = "https://other.example.test";

/// The prefix of every response header this suite is about, so a row can assert the EXACT
/// decoration an answer carries and not a subset of it.
const CORS_HEADER_PREFIX: &str = "access-control-";

/// The statuses the rows expect: the redirect an `HTTP_PROXY` upstream's caller is sent with
/// (the answer the matched route earns here), the gateway's own answer to a preflight no route
/// matches, the refusal an `AWS_IAM` route owes an unsigned caller, the answer an address the
/// api has nothing at carries, and the one a target that cannot be decoded carries.
const REDIRECT: u16 = 307;
const PREFLIGHT: u16 = 204;
const FORBIDDEN: u16 = 403;
const NOT_FOUND: u16 = 404;
const BAD_REQUEST: u16 = 400;

/// The stage that serves an api's root, reached with no stage segment at all, and a stage
/// reached by name.
const ROOT_STAGE: &str = "$default";
const NAMED_STAGE: &str = "prod";

/// The configuration every api below carries. `MaxAge` is inside the modelled `range` of
/// `Cors$MaxAge` (-1..86400).
fn cors_configuration() -> Value {
    json!({
        "allowOrigins": [ADMITTED_ORIGIN],
        "allowMethods": ["GET"],
        "exposeHeaders": ["x-trace"],
        "maxAge": 300
    })
}

/// The decoration an ACTUAL request from the admitted origin earns where a route matched it:
/// the origin echoed back, and what a script may read off that response.
fn actual_decoration() -> Vec<(&'static str, &'static str)> {
    vec![
        ("access-control-allow-origin", ADMITTED_ORIGIN),
        ("access-control-expose-headers", "x-trace"),
    ]
}

/// The decoration the gateway's own answer to a PREFLIGHT from that origin carries: the origin,
/// the allowed methods and the configured max age.
fn preflight_decoration() -> Vec<(&'static str, &'static str)> {
    vec![
        ("access-control-allow-origin", ADMITTED_ORIGIN),
        ("access-control-allow-methods", "GET"),
        ("access-control-max-age", "300"),
    ]
}

/// The api layout a row is driven on: each is one way an address of a configured api can fail
/// to reach a route, with the serving address beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// `GET /items` (`AuthorizationType` `NONE`) and `GET /guarded` (`AWS_IAM`), served by the
    /// stage that answers the api's root.
    RootStage,
    /// `GET /items`, served by a stage reached by NAME — so a path whose first segment names no
    /// stage of the api reaches nothing.
    NamedStage,
    /// `GET /items`, with a stage no deployment is released to: "a Deployment must be associated
    /// with a Stage for it to be callable over the internet" (`Deployment`).
    Undeployed,
}

/// One row: the request, and the exact decoration its answer must carry.
struct Row {
    case: &'static str,
    layout: Layout,
    method: &'static str,
    /// The path under the api's published endpoint.
    path: &'static str,
    /// The browser-set fields the request carries.
    headers: &'static [(&'static str, &'static str)],
    expected_status: u16,
    /// Every `Access-Control-*` header the answer must carry, and nothing else.
    expected_decoration: fn() -> Vec<(&'static str, &'static str)>,
}

/// No decoration at all.
fn bare() -> Vec<(&'static str, &'static str)> {
    Vec::new()
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the answer a matched route earned, from the admitted origin",
            layout: Layout::RootStage,
            method: "GET",
            path: "/items",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: REDIRECT,
            expected_decoration: actual_decoration,
        },
        Row {
            case: "the refusal a matched AWS_IAM route owes an unsigned caller",
            layout: Layout::RootStage,
            method: "GET",
            path: "/guarded",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: FORBIDDEN,
            expected_decoration: actual_decoration,
        },
        Row {
            case: "the preflight the gateway answers itself, no route matching it",
            layout: Layout::RootStage,
            method: "OPTIONS",
            path: "/items",
            headers: &[
                ("origin", ADMITTED_ORIGIN),
                ("access-control-request-method", "GET"),
            ],
            expected_status: PREFLIGHT,
            expected_decoration: preflight_decoration,
        },
        Row {
            case: "a path no route of the api matches",
            layout: Layout::RootStage,
            method: "GET",
            path: "/absent",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: NOT_FOUND,
            expected_decoration: bare,
        },
        Row {
            case: "a preflight no route matches, from an origin the configuration does not admit",
            layout: Layout::RootStage,
            method: "OPTIONS",
            path: "/items",
            headers: &[
                ("origin", FOREIGN_ORIGIN),
                ("access-control-request-method", "GET"),
            ],
            expected_status: PREFLIGHT,
            expected_decoration: bare,
        },
        Row {
            case: "a path no route matches, from an origin the configuration does not admit",
            layout: Layout::RootStage,
            method: "GET",
            path: "/absent",
            headers: &[("origin", FOREIGN_ORIGIN)],
            expected_status: NOT_FOUND,
            expected_decoration: bare,
        },
        Row {
            case: "a target carrying an escape no decoding pass can read",
            layout: Layout::RootStage,
            method: "GET",
            path: "/items/a%",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: BAD_REQUEST,
            expected_decoration: bare,
        },
        Row {
            case: "the answer the route of a stage reached by name earned",
            layout: Layout::NamedStage,
            method: "GET",
            path: "/prod/items",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: REDIRECT,
            expected_decoration: actual_decoration,
        },
        Row {
            case: "a path whose first segment names no stage of the api",
            layout: Layout::NamedStage,
            method: "GET",
            path: "/absent-stage/items",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: NOT_FOUND,
            expected_decoration: bare,
        },
        Row {
            case: "a route of a stage no deployment is released to",
            layout: Layout::Undeployed,
            method: "GET",
            path: "/items",
            headers: &[("origin", ADMITTED_ORIGIN)],
            expected_status: NOT_FOUND,
            expected_decoration: bare,
        },
    ]
}

/// RULE: the decoration goes on what a route of the api earned and on the preflight the gateway
/// answers itself, and on nothing the api has no route for.
#[tokio::test]
async fn only_what_a_route_earned_carries_the_apis_cors_decoration() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let endpoint = deployed(&emulator, case, row.layout).await;
        let answered = invoke(&emulator, &endpoint, row.method, row.path, row.headers).await;
        assert_eq!(
            answered.status, row.expected_status,
            "case {case:?}: expected HTTP {}, got {answered:?}",
            row.expected_status
        );
        let expected: BTreeMap<String, String> = (row.expected_decoration)()
            .into_iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        assert_eq!(
            answered.decoration, expected,
            "case {case:?}: expected the decoration {expected:?}, got {answered:?}"
        );
    }
}

/// What one answer of the data plane carries: its status, and every `Access-Control-*` field on
/// it.
#[derive(Debug)]
struct Answered {
    status: u16,
    decoration: BTreeMap<String, String>,
}

/// One request at the api's own published endpoint, carrying the row's browser-set fields and no
/// credential at all — the position a page is in.
async fn invoke(
    emulator: &MultiServiceRouter,
    endpoint: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{endpoint}{path}"))
        .header("host", endpoint);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::new())
        .expect("build the invoke request");
    let response = emulator.dispatch(request).await;
    let status = response.status().as_u16();
    let decoration = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(value.as_bytes()).to_string(),
            )
        })
        .filter(|(name, _value)| name.starts_with(CORS_HEADER_PREFIX))
        .collect();
    Answered { status, decoration }
}

/// Create the api `layout` describes, carrying [`cors_configuration`], and answer the address
/// its own `ApiEndpoint` publishes, with the scheme removed — the authority and base path a
/// client dials.
async fn deployed(emulator: &MultiServiceRouter, case: &str, layout: Layout) -> String {
    let (status, api) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "cors-decoration-scope",
            "protocolType": "HTTP",
            "corsConfiguration": cors_configuration()
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let endpoint = as_str(&api, "apiEndpoint");
    let endpoint = endpoint
        .split_once("://")
        .map_or(endpoint.as_str(), |(_scheme, rest)| rest)
        .to_string();

    // One `HTTP_PROXY` integration: its answer is the redirect that names the upstream the
    // caller is to reach, which needs no backend of this emulator's to be the answer a matched
    // route earned.
    let (status, integration) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": "https://upstream.example.test/forward",
            "integrationMethod": "ANY",
            "payloadFormatVersion": "1.0"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration must answer 201, got {status} {integration}"
    );
    let integration_id = as_str(&integration, "integrationId");

    let mut routes = vec![json!({
        "routeKey": "GET /items",
        "target": format!("integrations/{integration_id}")
    })];
    if layout == Layout::RootStage {
        routes.push(json!({
            "routeKey": "GET /guarded",
            "authorizationType": "AWS_IAM",
            "target": format!("integrations/{integration_id}")
        }));
    }
    for route in routes {
        let (status, created) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(route.clone()),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute {route} must answer 201, got {status} {created}"
        );
    }

    let stage = match layout {
        Layout::RootStage => json!({ "stageName": ROOT_STAGE, "autoDeploy": true }),
        Layout::NamedStage => json!({ "stageName": NAMED_STAGE, "autoDeploy": true }),
        // No `AutoDeploy` and no `CreateDeployment`, so nothing is released to this stage.
        Layout::Undeployed => json!({ "stageName": ROOT_STAGE }),
    };
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(stage),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {created}"
    );
    endpoint
}

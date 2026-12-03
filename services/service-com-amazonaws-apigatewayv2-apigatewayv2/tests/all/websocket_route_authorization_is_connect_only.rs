// SPDX-License-Identifier: CC0-1.0

//! Where a WEBSOCKET api's authorization may sit: the one route that serves the connection
//! request.
//!
//! RULE: a WebSocket api authorizes the CONNECTION — the opening handshake is the only call
//! it serves that carries a request of its own, and the frames that follow travel on a
//! connection that was already admitted — so an `AuthorizationType` other than the open one
//! ("NONE for open access", `Route$AuthorizationType`) is settable on the `$connect` route
//! alone. `CreateRoute` and `UpdateRoute` refuse it on every other route of such an api with
//! HTTP 400 `BadRequestException` carrying the fixed sentence [`CONNECT_ONLY`], and the route
//! keeps the authorization it had. An api of another protocol authorizes each REQUEST, so
//! every route of an HTTP api carries the authorization it was given.
//!
//! The rows span what the rule generalises over: the route key (the connection request's,
//! each other reserved key, a key of the api's own naming), the whole
//! `AUTHORIZATION_TYPE_VALUES` catalog — `NONE | AWS_IAM | CUSTOM | JWT`
//! (`smithy_query(query="shape", shape="AuthorizationType")`) — the parent api's
//! `ProtocolType`, and whether the authorization arrives with the create or with a later
//! patch (of the type alone, and of the route KEY that moves an authorized route off
//! `$connect`).
//!
//! `JWT` is refused on a WEBSOCKET api by a rule of its own — a JWT route's authorizer
//! configuration is "Supported only for HTTP APIs" — which `protocol_type_gating.rs` owns;
//! here it appears only as a row that must not be accepted on a message route either.
//!
//! Error source: `smithy_query(query="operation", operation="CreateRoute,UpdateRoute")` —
//! `BadRequestException`, `errorKind` client, `httpError` 400; `CreateRoute` success 201,
//! `UpdateRoute` success 200.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{call, emulator, error_code};

/// How API Gateway words the refusal of authorization set on any other route.
const CONNECT_ONLY: &str = "Currently, authorization is restricted to the $connect route only";

/// The route that serves the connection request.
const CONNECT: &str = "$connect";

/// The open authorization type, which every route of either protocol may carry.
const NONE: &str = "NONE";

/// The status this service answers an accepted `UpdateRoute` with — the recorded status for a
/// patch of a child of an api, which `mutating_success_status.rs` owns and this suite only
/// reads.
const ROUTE_PATCHED: u16 = 201;

/// Create an api of `protocol` and answer its `ApiId`.
async fn given_api(emulator: &MultiServiceRouter, case: &str, protocol: &str) -> String {
    let body = if protocol == "WEBSOCKET" {
        json!({
            "name": "connect-only-authorization",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })
    } else {
        json!({ "name": "per-request-authorization", "protocolType": "HTTP" })
    };
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {created}"
    );
    created
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `AuthorizationType` a stored route reports.
fn authorization_of(route: &Value) -> String {
    route
        .get("authorizationType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `AuthorizationType` the route `route_id` of `api_id` reports, read back through
/// `GetRoute`.
async fn read_back(emulator: &MultiServiceRouter, api_id: &str, route_id: &str) -> String {
    let (status, route) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/routes/{route_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected 200 from GetRoute, got {status} {route}"
    );
    authorization_of(&route)
}

/// The rows: one per (protocol, route key, authorization type) the class admits, with
/// whether the write must be accepted.
fn rows() -> Vec<(&'static str, &'static str, &'static str, bool)> {
    let mut rows = Vec::new();
    // A WEBSOCKET api: the connection request's route takes any type the model declares,
    // and every other route takes only the open one.
    for authorization_type in ["AWS_IAM", "CUSTOM", "JWT", NONE] {
        rows.push(("WEBSOCKET", CONNECT, authorization_type, true));
    }
    for route_key in ["$disconnect", "$default", "orders", "sendmessage"] {
        rows.push(("WEBSOCKET", route_key, NONE, true));
        for authorization_type in ["AWS_IAM", "CUSTOM", "JWT"] {
            rows.push(("WEBSOCKET", route_key, authorization_type, false));
        }
    }
    // An HTTP api authorizes each request, so this narrowing says nothing about its routes.
    for authorization_type in ["AWS_IAM", NONE] {
        rows.push(("HTTP", "GET /orders", authorization_type, true));
        rows.push(("HTTP", "POST /orders", authorization_type, true));
    }
    rows
}

/// Whether this authorization type is one a rule OTHER than the one under test also
/// weighs: a `CUSTOM` or `JWT` route has to be associated with an authorizer of its own
/// kind, and a `JWT` route is refused on a WEBSOCKET api outright — neither of which this
/// suite owns.
fn needs_more_than_the_connect_rule(authorization_type: &str) -> bool {
    matches!(authorization_type, "CUSTOM" | "JWT")
}

#[tokio::test]
async fn websocket_authorization_is_settable_only_on_the_connect_route_by_a_create() {
    let emulator = emulator();
    for (protocol, route_key, authorization_type, accepted) in rows() {
        let case =
            format!("{protocol} {route_key:?} created with authorizationType {authorization_type:?}");
        let api_id = given_api(&emulator, &case, protocol).await;
        let (status, body) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "authorizationType": authorization_type
            })),
        )
        .await;
        if !accepted {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "BadRequestException"),
                "case {case:?}: expected a 400 BadRequestException, got {status} {body}"
            );
            // A row another rule also refuses is refused by whichever came first; only the
            // rows this suite owns are pinned to its sentence.
            if !needs_more_than_the_connect_rule(authorization_type) {
                let message = body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    message, CONNECT_ONLY,
                    "case {case:?}: expected {CONNECT_ONLY:?}, got {message:?}"
                );
            }
            // A refused create left the api with no route at all.
            let (status, routes) = call(
                &emulator,
                "GET",
                &format!("/v2/apis/{api_id}/routes"),
                None,
            )
            .await;
            assert_eq!(
                (status, routes.get("items").and_then(Value::as_array).map(Vec::len)),
                (200, Some(0)),
                "case {case:?}: a refused CreateRoute must write no route, got {routes}"
            );
            continue;
        }
        if needs_more_than_the_connect_rule(authorization_type) {
            // The create is refused by the rule that pairs a type with its authorizer, not
            // by the one under test: nothing here asserts on that sentence.
            continue;
        }
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateRoute, got {status} {body}"
        );
        assert_eq!(
            authorization_of(&body),
            authorization_type,
            "case {case:?}: expected the authorization the request asked for, got {body}"
        );
        let route_id = body
            .get("routeId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            read_back(&emulator, &api_id, &route_id).await,
            authorization_type,
            "case {case:?}: GetRoute must report the authorization the create stored"
        );
    }
}

#[tokio::test]
async fn websocket_authorization_is_settable_only_on_the_connect_route_by_a_patch() {
    let emulator = emulator();
    // Each row starts as an OPEN route and is patched: the merged record is what the rule is
    // read off, so a patch of the type alone is refused on a message route and accepted on
    // the connection request's.
    for (protocol, route_key, authorization_type, accepted) in rows() {
        if needs_more_than_the_connect_rule(authorization_type) {
            continue;
        }
        let case = format!(
            "{protocol} {route_key:?} patched to authorizationType {authorization_type:?}"
        );
        let api_id = given_api(&emulator, &case, protocol).await;
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({ "routeKey": route_key })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute answered {status} {created}"
        );
        let route_id = created
            .get("routeId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (status, body) = call(
            &emulator,
            "PATCH",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            Some(json!({ "authorizationType": authorization_type })),
        )
        .await;
        if accepted {
            assert_eq!(
                status, ROUTE_PATCHED,
                "case {case:?}: expected {ROUTE_PATCHED} from UpdateRoute, got {status} {body}"
            );
            assert_eq!(
                read_back(&emulator, &api_id, &route_id).await,
                authorization_type,
                "case {case:?}: GetRoute must report the authorization the patch stored"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "BadRequestException"),
            "case {case:?}: expected a 400 BadRequestException, got {status} {body}"
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, CONNECT_ONLY,
            "case {case:?}: expected {CONNECT_ONLY:?}, got {message:?}"
        );
        // The route kept the authorization it had.
        assert_eq!(
            read_back(&emulator, &api_id, &route_id).await,
            NONE,
            "case {case:?}: a refused UpdateRoute must leave the route open"
        );
    }
}

#[tokio::test]
async fn a_patch_cannot_move_an_authorized_websocket_route_off_the_connect_key() {
    // The merged record is what the rule is read off, so renaming an AUTHORIZED `$connect`
    // route onto a message key is refused too — and a patch that only renames an OPEN route
    // is not.
    let emulator = emulator();
    for (case, authorization_type, moved_to, accepted) in [
        (
            "an AWS_IAM $connect route moved onto a message key",
            "AWS_IAM",
            "orders",
            false,
        ),
        (
            "an AWS_IAM $connect route moved onto another reserved key",
            "AWS_IAM",
            "$default",
            false,
        ),
        (
            "an open $connect route moved onto a message key",
            NONE,
            "orders",
            true,
        ),
    ] {
        let api_id = given_api(&emulator, case, "WEBSOCKET").await;
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({ "routeKey": CONNECT, "authorizationType": authorization_type })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute answered {status} {created}"
        );
        let route_id = created
            .get("routeId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (status, body) = call(
            &emulator,
            "PATCH",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            Some(json!({ "routeKey": moved_to })),
        )
        .await;
        if accepted {
            assert_eq!(
                status, ROUTE_PATCHED,
                "case {case:?}: expected {ROUTE_PATCHED} from UpdateRoute, got {status} {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "BadRequestException"),
            "case {case:?}: expected a 400 BadRequestException, got {status} {body}"
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, CONNECT_ONLY,
            "case {case:?}: expected {CONNECT_ONLY:?}, got {message:?}"
        );
        let (status, route) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                route.get("routeKey").and_then(Value::as_str),
                authorization_of(&route).as_str()
            ),
            (200, Some(CONNECT), authorization_type),
            "case {case:?}: a refused UpdateRoute must leave the route where it was, got \
             {route}"
        );
    }
}

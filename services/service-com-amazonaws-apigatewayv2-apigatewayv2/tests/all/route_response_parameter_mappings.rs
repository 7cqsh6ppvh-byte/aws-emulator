// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the PARAMETER MAPPINGS a `RouteResponse` may declare.
//!
//! The rule: a route response's `ResponseParameters` configure a parameter mapping of the
//! message the gateway answers with — the map's values are "validation constraints imposed
//! on parameters of a request (path, query string, headers)"
//! (`smithy_query(query="shape", shape="ParameterConstraints")`) — and API Gateway performs
//! parameter mappings for APIs of the HTTP protocol type alone, so a `CreateRouteResponse`
//! or `UpdateRouteResponse` declaring any on an api of another protocol is refused
//! `BadRequestException` (400, `smithy_query(query="operation",
//! operation="CreateRouteResponse")`) carrying the sentence that names the protocol the
//! feature belongs to, and nothing is written: the route's collection never comes to hold a
//! route response AWS would have refused, so no later read reports one.
//!
//! A route response is itself a WebSocket-only resource, so the gate's effect here is that
//! no route response carries parameter mappings; the REASON is the owning api's protocol,
//! which is what the rows below drive. A map the request sends EMPTY declares no mapping at
//! all, so it configures nothing and is accepted — the row that proves the refusal is about
//! the mappings declared and not about the member being present.
//!
//! The rows span what the rule generalises over: how many entries the map holds (one, two,
//! three), the value of each entry's `Required` flag, the form of the parameter name a
//! caller can write (a response header mapping, a request-side name, a bare word), which
//! writer is driven (the create and the patch), and a map sent empty. The recorded case that
//! filed the issue — a `$default` route response created with `responseParameters` on a
//! WebSocket api, and the `GetRouteResponses` listing that followed it — is one of the rows.

use serde_json::{json, Value};
use service_com_amazonaws_apigatewayv2_apigatewayv2::state::{
    PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE, SUPPORTED_ROUTE_RESPONSE_KEY,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{
    as_str, call, call_reading_headers, carries_nothing, emulator, error_code,
};

/// The parameter maps a request can declare, each a row of the rule: one entry, two entries
/// differing in their `Required` flag, three entries, and parameter names written in each
/// form a caller can spell one in.
fn declared_maps() -> Vec<(&'static str, Value)> {
    vec![
        (
            "one required response header mapping",
            json!({ "route.response.header.x-trace": { "required": true } }),
        ),
        (
            "one optional response header mapping",
            json!({ "route.response.header.x-hint": { "required": false } }),
        ),
        (
            "two mappings differing in their required flag",
            json!({
                "route.response.header.x-trace": { "required": true },
                "route.response.header.x-hint": { "required": false }
            }),
        ),
        (
            "three mappings at once",
            json!({
                "route.response.header.x-a": { "required": false },
                "route.response.header.x-b": { "required": true },
                "route.response.header.x-c": { "required": true }
            }),
        ),
        (
            "a request-side parameter name",
            json!({ "route.request.header.x-trace": { "required": true } }),
        ),
        (
            "a bare parameter name",
            json!({ "token": { "required": true } }),
        ),
        (
            "an entry carrying no constraints at all",
            json!({ "route.response.header.x-plain": {} }),
        ),
    ]
}

/// A WebSocket api, the protocol whose routes carry route responses — and which performs no
/// parameter mapping.
fn websocket_api(name: &str) -> Value {
    json!({
        "name": name,
        "protocolType": "WEBSOCKET",
        "routeSelectionExpression": "$request.body.action"
    })
}

async fn create_api(emulator: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(websocket_api(name))).await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

async fn create_route(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_key: &str,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({ "routeKey": route_key })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateRoute, got {status} {created}"
    );
    as_str(&created, "routeId")
}

/// The route responses a route holds, as `GetRouteResponses` reports them.
async fn list_route_responses(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_id: &str,
) -> Vec<Value> {
    let (status, listed) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetRouteResponses, got {status} {listed}"
    );
    listed["items"].as_array().cloned().unwrap_or_default()
}

/// Assert one answer is the parameter-mapping refusal, in full: the status, the error code
/// on the wire and in the header the protocol carries it in, and the sentence.
fn assert_refusal(case: &str, status: u16, headers: &http::HeaderMap, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 for a declared parameter mapping, got {status} {body}"
    );
    assert_eq!(
        error_code(body),
        "BadRequestException",
        "case {case:?}: expected BadRequestException, got {body}"
    );
    let error_type = headers
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        error_type.contains("BadRequestException"),
        "case {case:?}: expected the error type in the x-amzn-errortype header, got \
         {error_type:?}"
    );
    assert_eq!(
        as_str(body, "message"),
        PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE,
        "case {case:?}: expected the parameter-mapping refusal sentence, got {body}"
    );
}

#[tokio::test]
async fn create_route_response_refuses_the_parameter_mappings_it_is_declared_with() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "route-response-mappings-create").await;

    for (index, (case, parameters)) in declared_maps().into_iter().enumerate() {
        // One route per row, so each row starts from a route holding no route response.
        let route_id = create_route(&emulator, case, &api_id, &format!("row{index}")).await;
        let (status, headers, body) = call_reading_headers(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
            Some(json!({
                "routeResponseKey": SUPPORTED_ROUTE_RESPONSE_KEY,
                "responseParameters": parameters
            })),
        )
        .await;
        assert_refusal(case, status, &headers, &body);

        // The refused create wrote nothing: the listing reports no route response, so no
        // reader of the collection sees a resource AWS would never have created.
        let listed = list_route_responses(&emulator, case, &api_id, &route_id).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused create must store no route response, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn a_parameter_map_sent_empty_declares_nothing_and_is_accepted() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "route-response-mappings-empty").await;
    let route_id = create_route(&emulator, "the owning route", &api_id, "$connect").await;

    let (status, created) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
        Some(json!({
            "routeResponseKey": SUPPORTED_ROUTE_RESPONSE_KEY,
            "responseParameters": {},
            "responseModels": { "$default": "Empty" }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected 201 for a parameter map declaring nothing, got {status} {created}"
    );
    assert!(
        carries_nothing(&created, "responseParameters"),
        "expected the stored record to carry no parameter mappings, got {created}"
    );
    let route_response_id = as_str(&created, "routeResponseId");

    // The record is what a later read reports, parameter mappings and all.
    let (status, fetched) = call(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses/{route_response_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected 200 from GetRouteResponse, got {status} {fetched}"
    );
    assert_eq!(
        fetched, created,
        "expected GetRouteResponse to report the record the create stored, got {fetched}"
    );

    // And a patch carrying the map empty is accepted for the same reason.
    let (status, patched) = call(
        &emulator,
        "PATCH",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses/{route_response_id}"),
        Some(json!({ "responseParameters": {} })),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected 201 for a patch declaring no parameter mapping, got {status} {patched}"
    );
    assert!(
        carries_nothing(&patched, "responseParameters"),
        "expected the patched record to carry no parameter mappings, got {patched}"
    );
}

#[tokio::test]
async fn update_route_response_refuses_a_patch_that_declares_parameter_mappings() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "route-response-mappings-patch").await;
    let route_id = create_route(&emulator, "the owning route", &api_id, "$connect").await;

    let (status, created) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
        Some(json!({
            "routeResponseKey": SUPPORTED_ROUTE_RESPONSE_KEY,
            "modelSelectionExpression": "$request.body.action",
            "responseModels": { "$default": "Empty" }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected 201 from CreateRouteResponse, got {status} {created}"
    );
    let route_response_id = as_str(&created, "routeResponseId");
    let uri = format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses/{route_response_id}");

    for (case, parameters) in declared_maps() {
        let (status, headers, body) = call_reading_headers(
            &emulator,
            "PATCH",
            &uri,
            Some(json!({ "responseParameters": parameters })),
        )
        .await;
        assert_refusal(case, status, &headers, &body);

        // Every refused patch left the stored route response exactly as the create made it.
        let (status, fetched) = call(&emulator, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetRouteResponse, got {status} {fetched}"
        );
        assert_eq!(
            fetched, created,
            "case {case:?}: a refused patch must leave the route response unchanged, got \
             {fetched}"
        );
    }
}

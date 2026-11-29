// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ApiGatewayV2 `DeleteModel`.
//!
//! The rules these cases assert:
//!
//! * **A model no route of its api references is removed**: `DeleteModel` answers 204 with
//!   an empty body, `GetModel` then reports 404, `GetModels` no longer lists it, and a
//!   second delete of the same id is a 404 rather than a second removal. Every other model
//!   of the api, and every route, survives.
//! * **A model a route of the same api still references cannot be removed**: the delete is
//!   refused 409 `ConflictException`, carrying the error type and a measured body, and
//!   persists nothing, so the model is still readable afterwards. A route references a
//!   model by NAME, either through its own `RequestModels` or through the `ResponseModels`
//!   of a route response it carries, so a reference of either kind blocks the delete:
//!   detach it — delete the route response, empty the map, rename the reference — and the
//!   same delete then succeeds, which is the detach-then-delete sequence a teardown runs.
//! * **An identifier that resolves to nothing is a 404**: an api that does not exist, a
//!   model id nothing minted, and a model addressed through another api.
//!
//! The rows vary what the rules generalise over: WHERE the reference lives (the route's own
//! request models, a route response's response models), the selection key it sits under
//! (`$default`, a media type), how many entries the map holds beside it, which of the api's
//! routes holds it (so the route key in the refusal varies), and how the caller detaches it.
//! A model name another API's route references is one row of the removable table, since a
//! model is scoped to the api that owns it. The recorded case that filed the issue — a
//! route response naming the model under `$default`, deleted after the response is gone —
//! is one row of the refusal table plus the sequence test.

use serde_json::{json, Value};

use crate::api_lifecycle::{as_str, call, call_reading_headers, emulator, error_code};
use crate::empty_answer_framing::{content_length, NO_CONTENT_LENGTH};

/// A draft-04 JSON Schema document, the schema language an `application/json` model carries
/// ("For application/json models, this should be JSON schema draft 4 model",
/// `CreateModel$Schema`).
const SCHEMA: &str = r#"{"$schema":"http://json-schema.org/draft-04/schema#","type":"object"}"#;

/// The one `RouteResponseKey` this service serves, which is also the key the recorded
/// fixture's route response carries.
const ROUTE_RESPONSE_KEY: &str = "$default";

/// Create one WebSocket api — the protocol whose routes and route responses reference
/// models — and answer its `ApiId`.
async fn create_api(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": name,
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// Create one model named `name` under `api_id` and answer its `ModelId`.
async fn create_model(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    api_id: &str,
    name: &str,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/models"),
        Some(json!({ "name": name, "contentType": "application/json", "schema": SCHEMA })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateModel, got {status} {created}"
    );
    as_str(&created, "modelId")
}

/// Create one route under `api_id`, with the `RequestModels` map `request_models` when the
/// row carries one, and answer its `RouteId`.
async fn create_route(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_key: &str,
    request_models: Option<Value>,
) -> String {
    let mut request = json!({ "routeKey": route_key });
    if let Some(request_models) = request_models {
        request["requestModels"] = request_models;
    }
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateRoute, got {status} {created}"
    );
    as_str(&created, "routeId")
}

/// Create the one route response a route carries, with the `ResponseModels` map
/// `response_models`, and answer its `RouteResponseId`.
async fn create_route_response(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_id: &str,
    response_models: Value,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
        Some(json!({
            "routeResponseKey": ROUTE_RESPONSE_KEY,
            "responseModels": response_models
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateRouteResponse, got {status} {created}"
    );
    as_str(&created, "routeResponseId")
}

/// `(status, body)` of `GetModel`.
async fn get_model(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
    model_id: &str,
) -> (u16, Value) {
    call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/models/{model_id}"),
        None,
    )
    .await
}

/// `(status, body)` of `DeleteModel`.
async fn delete_model(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
    model_id: &str,
) -> (u16, Value) {
    call(
        emulator,
        "DELETE",
        &format!("/v2/apis/{api_id}/models/{model_id}"),
        None,
    )
    .await
}

/// Every `ModelId` `GetModels` lists for `api_id`.
async fn list_model_ids(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
) -> Vec<String> {
    let (status, body) = call(emulator, "GET", &format!("/v2/apis/{api_id}/models"), None).await;
    assert_eq!(
        status, 200,
        "expected 200 from GetModels for {api_id}, got {status} {body}"
    );
    body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| as_str(item, "modelId"))
        .collect()
}

/// The sentence API Gateway refuses a delete of an in-use model with: fixed text plus the
/// model's name, the referencing route's key and — when a route response holds the
/// reference — that response's key, all read off the service's own state.
fn in_use_message(model_name: &str, route_key: &str, route_response_key: Option<&str>) -> String {
    match route_response_key {
        Some(route_response_key) => format!(
            "Cannot delete model '{model_name}'. It is currently referenced from route with \
             key '{route_key}' (route response key '{route_response_key}')"
        ),
        None => format!(
            "Cannot delete model '{model_name}'. It is currently referenced from route with \
             key '{route_key}'"
        ),
    }
}

/// Where a row puts the reference that blocks the delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    /// The route's own `RequestModels`.
    RequestModels,
    /// The `ResponseModels` of the one route response the route carries.
    ResponseModels,
}

/// One row of the "the delete is refused" table.
struct InUse {
    case: &'static str,
    /// The name of the model the row deletes; also the name its reference carries.
    model_name: &'static str,
    /// The route key of the route that holds the reference. A row keyed on another route
    /// proves the refusal names the holder rather than a fixed route.
    route_key: &'static str,
    /// Which map holds the reference.
    holder: Holder,
    /// The entries that map carries: `(selection key, model name)`. Exactly one of them
    /// names `model_name`; the others name a model the api also holds, or none at all.
    entries: &'static [(&'static str, &'static str)],
}

fn in_use_rows() -> Vec<InUse> {
    vec![
        InUse {
            case: "a route response names the model under $default",
            model_name: "Reply",
            route_key: "$default",
            holder: Holder::ResponseModels,
            entries: &[("$default", "Reply")],
        },
        InUse {
            case: "a route response names the model under a media-type selection key, \
                   beside another model",
            model_name: "Reply",
            route_key: "sendMessage",
            holder: Holder::ResponseModels,
            entries: &[("$default", "Other"), ("application/json", "Reply")],
        },
        InUse {
            case: "the route's own request models name the model",
            model_name: "Order",
            route_key: "$connect",
            holder: Holder::RequestModels,
            entries: &[("$default", "Order")],
        },
        InUse {
            case: "the route's request models name the model beside another model",
            model_name: "Order",
            route_key: "placeOrder",
            holder: Holder::RequestModels,
            entries: &[("application/json", "Order"), ("text/plain", "Other")],
        },
    ]
}

/// The map a row's entries make, as the request member carries it.
fn entry_map(entries: &[(&str, &str)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(key, name)| ((*key).to_string(), json!(name)))
            .collect(),
    )
}

#[tokio::test]
async fn delete_model_is_refused_while_a_route_of_its_api_references_it() {
    let emulator = emulator();

    for row in in_use_rows() {
        let api_id = create_api(&emulator, row.case, "model-in-use-api").await;
        let model_id = create_model(&emulator, row.case, &api_id, row.model_name).await;
        // Every other name a row's map carries is a model of the api too, so the row's
        // reference is the only one that names the model being deleted.
        for (_, name) in row.entries.iter().filter(|(_, name)| *name != row.model_name) {
            create_model(&emulator, row.case, &api_id, name).await;
        }

        let map = entry_map(row.entries);
        let route_id = match row.holder {
            Holder::RequestModels => {
                create_route(
                    &emulator,
                    row.case,
                    &api_id,
                    row.route_key,
                    Some(map.clone()),
                )
                .await
            }
            Holder::ResponseModels => {
                let route_id =
                    create_route(&emulator, row.case, &api_id, row.route_key, None).await;
                create_route_response(&emulator, row.case, &api_id, &route_id, map.clone()).await;
                route_id
            }
        };

        let (status, headers, body) = call_reading_headers(
            &emulator,
            "DELETE",
            &format!("/v2/apis/{api_id}/models/{model_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 409,
            "case {:?}: expected 409 from DeleteModel while the model is referenced, \
             got {status} {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {:?}: expected ConflictException, got {body}",
            row.case
        );
        let expected_message = in_use_message(
            row.model_name,
            row.route_key,
            match row.holder {
                Holder::RequestModels => None,
                Holder::ResponseModels => Some(ROUTE_RESPONSE_KEY),
            },
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected_message.as_str()),
            "case {:?}: expected the in-use message {expected_message:?}, got {body}",
            row.case
        );
        // A refusal a client reads has to carry the error type it branches on ...
        assert_eq!(
            headers
                .get("x-amzn-errortype")
                .and_then(|value| value.to_str().ok())
                .map(|value| value.split(':').next().unwrap_or(value).to_string()),
            Some("ConflictException".to_string()),
            "case {:?}: expected the x-amzn-errortype header, got {headers:?}",
            row.case
        );
        // ... and an envelope the transport can measure: a refusal is content like any
        // other, so it never states the empty answer's length (the reading
        // `empty_answer_framing` owns).
        assert_ne!(
            content_length(&headers).as_deref(),
            Some(NO_CONTENT_LENGTH),
            "case {:?}: a refusal carrying an envelope does not state content-length \
             {NO_CONTENT_LENGTH}, got {body}",
            row.case
        );

        // The refusal persisted nothing: the model is still there to read.
        let (status, fetched) = get_model(&emulator, &api_id, &model_id).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the refused model to survive, got {status} {fetched}",
            row.case
        );
        assert_eq!(
            as_str(&fetched, "name"),
            row.model_name,
            "case {:?}: expected the same model back, got {fetched}",
            row.case
        );

        // What blocks the delete is the REFERENCE: detach it and the very same delete goes
        // through. The route (and its response) stay where they are.
        match row.holder {
            // An empty `RequestModels` map clears the route's references.
            Holder::RequestModels => {
                let (status, patched) = call(
                    &emulator,
                    "PATCH",
                    &format!("/v2/apis/{api_id}/routes/{route_id}"),
                    Some(json!({ "requestModels": {} })),
                )
                .await;
                assert_eq!(
                    status, 201,
                    "case {:?}: expected 201 from UpdateRoute, got {status} {patched}",
                    row.case
                );
            }
            // A patch that re-sends the map without the entry naming the model leaves the
            // response in place and the reference gone.
            Holder::ResponseModels => {
                let kept = entry_map(
                    &row.entries
                        .iter()
                        .filter(|(_, name)| *name != row.model_name)
                        .copied()
                        .collect::<Vec<_>>(),
                );
                let (status, responses) = call(
                    &emulator,
                    "GET",
                    &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses"),
                    None,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: expected 200 from GetRouteResponses, got {status} {responses}",
                    row.case
                );
                let route_response_id = as_str(&responses["items"][0], "routeResponseId");
                let (status, patched) = call(
                    &emulator,
                    "PATCH",
                    &format!(
                        "/v2/apis/{api_id}/routes/{route_id}/routeresponses/{route_response_id}"
                    ),
                    Some(json!({ "responseModels": kept })),
                )
                .await;
                assert_eq!(
                    status, 201,
                    "case {:?}: expected 201 from UpdateRouteResponse, got {status} {patched}",
                    row.case
                );
            }
        }

        let (status, body) = delete_model(&emulator, &api_id, &model_id).await;
        assert_eq!(
            status, 204,
            "case {:?}: expected 204 once nothing references the model, got {status} {body}",
            row.case
        );
        assert_eq!(
            body,
            Value::Null,
            "case {:?}: expected an empty DeleteModel body, got {body}",
            row.case
        );
    }
}

/// The detach-then-delete sequence a teardown runs, as the recorded fixture drives it: the
/// delete is refused while the route response exists, and the SAME delete answers 204 once
/// the route response is gone — the model was never removed by the refusal.
#[tokio::test]
async fn deleting_the_referencing_route_response_unblocks_the_same_delete() {
    let emulator = emulator();
    let case = "the recorded detach-then-delete sequence";

    let api_id = create_api(&emulator, case, "model-detach-api").await;
    let model_id = create_model(&emulator, case, &api_id, "Reply").await;
    let route_id = create_route(&emulator, case, &api_id, "$default", None).await;
    let route_response_id = create_route_response(
        &emulator,
        case,
        &api_id,
        &route_id,
        json!({ "$default": "Reply" }),
    )
    .await;

    let (status, body) = delete_model(&emulator, &api_id, &model_id).await;
    assert_eq!(
        status, 409,
        "case {case:?}: expected 409 while the route response names the model, \
         got {status} {body}"
    );
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some(in_use_message("Reply", "$default", Some(ROUTE_RESPONSE_KEY)).as_str()),
        "case {case:?}: expected the in-use message, got {body}"
    );

    let (status, removed) = call(
        &emulator,
        "DELETE",
        &format!("/v2/apis/{api_id}/routes/{route_id}/routeresponses/{route_response_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected 204 from DeleteRouteResponse, got {status} {removed}"
    );

    let (status, body) = delete_model(&emulator, &api_id, &model_id).await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected 204 from DeleteModel once the reference is gone, \
         got {status} {body}"
    );
    assert_eq!(
        body,
        Value::Null,
        "case {case:?}: expected an empty DeleteModel body, got {body}"
    );

    let (status, body) = get_model(&emulator, &api_id, &model_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404 from GetModel after the delete, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "NotFoundException",
        "case {case:?}: expected NotFoundException, got {body}"
    );
}

/// One row of the "the delete goes through" table: what the api holds beside the model.
struct Removable {
    case: &'static str,
    /// The name of the model the row deletes.
    model_name: &'static str,
    /// A route created beside the model, as `(route key, request models)`.
    route: Option<(&'static str, Value)>,
    /// A route response created on that route, carrying these response models.
    route_response: Option<Value>,
}

fn removable_rows() -> Vec<Removable> {
    vec![
        Removable {
            case: "an api with no routes at all",
            model_name: "Lonely",
            route: None,
            route_response: None,
        },
        Removable {
            case: "a route whose request models name ANOTHER model",
            model_name: "Unused",
            route: Some(("$default", json!({ "$default": "Other" }))),
            route_response: None,
        },
        Removable {
            case: "a route response whose response models name ANOTHER model",
            model_name: "Unused",
            route: Some(("$default", json!({}))),
            route_response: Some(json!({ "$default": "Other" })),
        },
        Removable {
            case: "a route and a route response that reference no model at all",
            model_name: "Unreferenced",
            route: Some(("sendMessage", json!({}))),
            route_response: Some(json!({})),
        },
    ]
}

#[tokio::test]
async fn delete_model_removes_the_record_and_a_later_read_reports_not_found() {
    let emulator = emulator();

    for row in removable_rows() {
        let api_id = create_api(&emulator, row.case, "model-removable-api").await;
        let model_id = create_model(&emulator, row.case, &api_id, row.model_name).await;
        // A sibling model the delete must spare, and the model every row's reference names
        // instead of the one it deletes.
        let sibling_id = create_model(&emulator, row.case, &api_id, "Other").await;

        if let Some((route_key, request_models)) = row.route.clone() {
            let route_id = create_route(
                &emulator,
                row.case,
                &api_id,
                route_key,
                Some(request_models),
            )
            .await;
            if let Some(response_models) = row.route_response.clone() {
                create_route_response(&emulator, row.case, &api_id, &route_id, response_models)
                    .await;
            }
        }

        let (status, body) = delete_model(&emulator, &api_id, &model_id).await;
        assert_eq!(
            status, 204,
            "case {:?}: expected 204 from DeleteModel, got {status} {body}",
            row.case
        );
        assert_eq!(
            body,
            Value::Null,
            "case {:?}: expected an empty DeleteModel body, got {body}",
            row.case
        );

        // Read back through the implemented reader: the record is gone.
        let (status, body) = get_model(&emulator, &api_id, &model_id).await;
        assert_eq!(
            status, 404,
            "case {:?}: expected 404 from GetModel after the delete, got {status} {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "NotFoundException",
            "case {:?}: expected NotFoundException, got {body}",
            row.case
        );

        // Gone from the listing, while the api's other model stays.
        let listed = list_model_ids(&emulator, &api_id).await;
        assert!(
            !listed.contains(&model_id),
            "case {:?}: expected {model_id} to be gone from GetModels, got {listed:?}",
            row.case
        );
        assert!(
            listed.contains(&sibling_id),
            "case {:?}: expected {sibling_id} to survive, got {listed:?}",
            row.case
        );

        // A second delete removes nothing: the id now resolves to nothing.
        let (status, body) = delete_model(&emulator, &api_id, &model_id).await;
        assert_eq!(
            status, 404,
            "case {:?}: expected 404 from the second DeleteModel, got {status} {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "NotFoundException",
            "case {:?}: expected NotFoundException, got {body}",
            row.case
        );
    }
}

/// A `Model` resolves only through the api that owns it, so a route of ANOTHER api naming
/// the same model name references nothing here: only the routes of the model's OWN api can
/// block its delete.
#[tokio::test]
async fn a_route_of_another_api_does_not_block_the_delete() {
    let emulator = emulator();

    let owner = create_api(&emulator, "the owning api", "model-scoped-owner-api").await;
    let model_id = create_model(&emulator, "the owning api's model", &owner, "Shared").await;

    // A DIFFERENT api, whose route response names a model of the SAME name. That api holds
    // a model of its own under the name, which its own delete is refused over.
    let bystander = create_api(&emulator, "the bystander api", "model-scoped-other-api").await;
    let bystander_model =
        create_model(&emulator, "the bystander api's model", &bystander, "Shared").await;
    let bystander_route = create_route(
        &emulator,
        "the bystander api's route",
        &bystander,
        "$default",
        None,
    )
    .await;
    create_route_response(
        &emulator,
        "the bystander api's route response",
        &bystander,
        &bystander_route,
        json!({ "$default": "Shared" }),
    )
    .await;

    let (status, body) = delete_model(&emulator, &owner, &model_id).await;
    assert_eq!(
        status, 204,
        "expected 204: no route of the OWNING api references the model, got {status} {body}"
    );

    // And the bystander's own model, which its route response names, is refused in its turn.
    let (status, body) = delete_model(&emulator, &bystander, &bystander_model).await;
    assert_eq!(
        status, 409,
        "expected 409 for the model the bystander's route response names, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ConflictException",
        "expected ConflictException for the bystander's model, got {body}"
    );
}

#[tokio::test]
async fn delete_model_answers_not_found_for_an_identifier_that_resolves_to_nothing() {
    let emulator = emulator();

    let owner = create_api(&emulator, "the owning api", "model-delete-owner-api").await;
    let other = create_api(&emulator, "another api", "model-delete-other-api").await;
    let model_id = create_model(&emulator, "the owning api's model", &owner, "Owned").await;

    for (case, api_id, target_id) in [
        ("an api that does not exist", "nosuchapi00", &model_id),
        (
            "a model id nothing minted",
            owner.as_str(),
            &"nosuchmdl0".to_string(),
        ),
        (
            "a model addressed through another api",
            other.as_str(),
            &model_id,
        ),
    ] {
        let (status, body) = delete_model(&emulator, api_id, target_id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 from DeleteModel, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "NotFoundException",
            "case {case:?}: expected NotFoundException, got {body}"
        );
    }

    // None of those refusals removed the model they named.
    let (status, body) = get_model(&emulator, &owner, &model_id).await;
    assert_eq!(
        status, 200,
        "expected the model to survive every refused delete, got {status} {body}"
    );
}

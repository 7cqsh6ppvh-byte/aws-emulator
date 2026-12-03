// SPDX-License-Identifier: CC0-1.0

//! Which APIs an `apiStages` entry of an API Gateway usage plan may name.
//!
//! RULE: a usage plan's limits apply to one stage of one API of the account, and not every
//! API of the account is a REST API — an HTTP or WebSocket API is API Gateway v2's record,
//! with its own id and its own stages, and a v2 API's api-key-required routes are metered
//! through a usage plan of the v1 control plane. So `CreateUsagePlan` (and the
//! `UpdateUsagePlan` patch that adds an association) resolves an entry's `apiId` against
//! BOTH surfaces: an entry naming a stage either surface holds is accepted and reported back,
//! an entry whose API resolves but whose stage it does not hold is the association
//! not-found, and an entry naming an id NEITHER surface answers to is the identifier
//! not-found.
//!
//! This suite lives beside the router because the two surfaces are two services: every v2
//! API and stage below is minted by API Gateway v2's OWN operations on the SAME engine that
//! serves the v1 control plane, so every id in an accepted request is one that service handed
//! out rather than one this suite made up, and every refusal is grounded in what that service
//! actually answered.
//!
//! The rows span what the rule generalises over: the v2 API's `ProtocolType` (WEBSOCKET and
//! HTTP, the two values `CreateApi$ProtocolType` publishes), the REST surface as the control,
//! the stage name (a named stage and the one that serves an api's root), a stage the resolved
//! API does not hold, and an id nothing holds.
//!
//! Error source: `smithy_query(query="operation", operation="CreateUsagePlan")` on the
//! apigateway model — `NotFoundException`, `errorKind` client, `httpError` 404; success
//! `code: 201`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The sentence prefix the v1 control plane refuses an unresolvable API identifier with; the
/// account and the identifier follow it, so a row asserts the prefix and the identifier
/// rather than an account literal.
const INVALID_API_IDENTIFIER: &str = "Invalid API identifier specified ";

/// One emulator carrying the two API Gateway surfaces over ONE shared engine, as the
/// production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router
}

/// One request against either API Gateway surface: both sign as `apigateway`, and the PATH is
/// what tells them apart (`/v2/...` is the v2 surface's own).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("the body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://apigateway.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("apigateway.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/apigateway/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, body)
}

/// The `message` of an error envelope, or `""`.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The wire error code (`__type` of the restJson1 error envelope), or `""` on success.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A member of a body, as text.
fn as_str(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One API of the account, as the two surfaces hand out their ids.
struct ApiStage {
    case: &'static str,
    api_id: String,
    /// The stage the API holds.
    stage: String,
}

/// Create a v2 API of `protocol` with one route and the stage `stage`, through API Gateway
/// v2's OWN operations.
async fn given_v2_api(
    router: &MultiServiceRouter,
    case: &'static str,
    protocol: &str,
    stage: &str,
) -> ApiStage {
    let mut body = json!({ "name": format!("metered-{protocol}"), "protocolType": protocol });
    let route_key = if protocol == "WEBSOCKET" {
        body["routeSelectionExpression"] = json!("$request.body.action");
        "$connect"
    } else {
        "GET /orders"
    };
    let (status, api) = call(router, "POST", "/v2/apis", Some(body)).await;
    assert_eq!(
        status, 201,
        "setup {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let (status, route) = call(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({ "routeKey": route_key })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: CreateRoute answered {status} {route}"
    );
    let (status, created) = call(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": stage, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: CreateStage answered {status} {created}"
    );
    ApiStage {
        case,
        api_id,
        stage: stage.to_string(),
    }
}

/// Create a REST API, give it one method with a `MOCK` integration and deploy it into
/// `stage`, through the v1 control plane's OWN operations: the control row, which the same
/// resolution has always accepted. A deployment needs a method ("The REST API doesn't contain
/// any methods"), so the api is given the smallest one that answers without a backend.
async fn given_rest_api(
    router: &MultiServiceRouter,
    case: &'static str,
    stage: &str,
) -> ApiStage {
    let (status, api) = call(
        router,
        "POST",
        "/restapis",
        Some(json!({ "name": "metered-rest" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: CreateRestApi answered {status} {api}"
    );
    let api_id = as_str(&api, "id");
    let (status, resources) = call(
        router,
        "GET",
        &format!("/restapis/{api_id}/resources"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup {case:?}: GetResources answered {status} {resources}"
    );
    let root = resources
        .get("item")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .map(|item| as_str(item, "id"))
        .unwrap_or_default();
    let method = format!("/restapis/{api_id}/resources/{root}/methods/GET");
    let (status, put) = call(
        router,
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: PutMethod answered {status} {put}"
    );
    let (status, put) = call(
        router,
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": r#"{"statusCode": 200}"# }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: PutIntegration answered {status} {put}"
    );
    let (status, deployment) = call(
        router,
        "POST",
        &format!("/restapis/{api_id}/deployments"),
        Some(json!({ "stageName": stage })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: CreateDeployment answered {status} {deployment}"
    );
    ApiStage {
        case,
        api_id,
        stage: stage.to_string(),
    }
}

/// A `CreateUsagePlan` body naming one association.
fn plan_over(name: &str, api_id: &str, stage: &str) -> Value {
    json!({
        "name": name,
        "apiStages": [{ "apiId": api_id, "stage": stage }]
    })
}

#[tokio::test]
async fn a_usage_plan_is_associated_with_a_stage_of_either_api_gateway_surface() {
    let router = emulator();
    let held = [
        given_v2_api(&router, "a WebSocket api's named stage", "WEBSOCKET", "prod").await,
        given_v2_api(
            &router,
            "a WebSocket api's $default stage",
            "WEBSOCKET",
            "$default",
        )
        .await,
        given_v2_api(&router, "an HTTP api's named stage", "HTTP", "live").await,
        given_rest_api(&router, "a REST api's stage", "prod").await,
    ];

    for (index, api) in held.iter().enumerate() {
        let case = api.case;
        let name = format!("plan-{index}");
        let (status, created) = call(
            &router,
            "POST",
            "/usageplans",
            Some(plan_over(&name, &api.api_id, &api.stage)),
        )
        .await;
        assert_eq!(
            (status, error_code(&created).as_str()),
            (201, ""),
            "case {case:?}: expected 201 from CreateUsagePlan, got {status} {created}"
        );
        let expected = json!([{ "apiId": api.api_id, "stage": api.stage }]);
        assert_eq!(
            created.get("apiStages").cloned().unwrap_or(Value::Null),
            expected,
            "case {case:?}: expected the plan to report the association it was created with, \
             got {created}"
        );
        // The round trip: the reader reports the same association.
        let plan_id = as_str(&created, "id");
        let (status, read) = call(&router, "GET", &format!("/usageplans/{plan_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetUsagePlan, got {status} {read}"
        );
        assert_eq!(
            read.get("apiStages").cloned().unwrap_or(Value::Null),
            expected,
            "case {case:?}: GetUsagePlan must report the association the create stored, got \
             {read}"
        );
    }
}

#[tokio::test]
async fn an_entry_naming_no_stage_of_an_api_of_the_account_is_refused() {
    let router = emulator();
    let websocket = given_v2_api(&router, "a WebSocket api", "WEBSOCKET", "prod").await;
    let http = given_v2_api(&router, "an HTTP api", "HTTP", "live").await;
    let rest = given_rest_api(&router, "a REST api", "prod").await;

    // (case, the apiId, the stage, the sentence the refusal must carry)
    let rows: Vec<(String, String, String, String)> = vec![
        (
            "a WebSocket api and a stage it does not hold".to_string(),
            websocket.api_id.clone(),
            "nosuchstage".to_string(),
            format!("API Stage not found: {}:nosuchstage", websocket.api_id),
        ),
        (
            "an HTTP api and a stage it does not hold".to_string(),
            http.api_id.clone(),
            "nosuchstage".to_string(),
            format!("API Stage not found: {}:nosuchstage", http.api_id),
        ),
        (
            "a REST api and a stage it does not hold".to_string(),
            rest.api_id.clone(),
            "nosuchstage".to_string(),
            format!("API Stage not found: {}:nosuchstage", rest.api_id),
        ),
        (
            "an id neither surface answers to".to_string(),
            "nosuchapi0".to_string(),
            "prod".to_string(),
            INVALID_API_IDENTIFIER.to_string(),
        ),
        (
            "the stage name of one api against the id of another".to_string(),
            websocket.api_id.clone(),
            http.stage.clone(),
            format!("API Stage not found: {}:{}", websocket.api_id, http.stage),
        ),
    ];

    for (index, (case, api_id, stage, expected)) in rows.iter().enumerate() {
        let (status, body) = call(
            &router,
            "POST",
            "/usageplans",
            Some(plan_over(&format!("refused-{index}"), api_id, stage)),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "NotFoundException"),
            "case {case:?}: expected a 404 NotFoundException, got {status} {body}"
        );
        let message = message(&body);
        assert!(
            message.starts_with(expected.as_str()),
            "case {case:?}: expected the refusal to begin {expected:?}, got {message:?}"
        );
        if case == "an id neither surface answers to" {
            assert!(
                message.ends_with(&format!(":{api_id}")),
                "case {case:?}: expected the refusal to name the identifier it could not \
                 resolve, got {message:?}"
            );
        }
    }

    // And nothing was stored: the account holds no plan at all after the refusals.
    let (status, plans) = call(&router, "GET", "/usageplans", None).await;
    assert_eq!(
        (
            status,
            plans.get("item").and_then(Value::as_array).map(Vec::len)
        ),
        (200, Some(0)),
        "a refused CreateUsagePlan must store no plan, got {plans}"
    );
}

#[tokio::test]
async fn a_patch_associates_a_plan_with_a_stage_of_either_surface() {
    let router = emulator();
    let websocket = given_v2_api(&router, "a WebSocket api", "WEBSOCKET", "prod").await;
    let rest = given_rest_api(&router, "a REST api", "prod").await;

    // A plan created over no stage at all, then patched to add one of each surface.
    let (status, created) = call(
        &router,
        "POST",
        "/usageplans",
        Some(json!({ "name": "patched-plan" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateUsagePlan answered {status} {created}"
    );
    let plan_id = as_str(&created, "id");

    for (case, api_id, stage, accepted) in [
        (
            "a WebSocket api's stage added by a patch",
            websocket.api_id.clone(),
            websocket.stage.clone(),
            true,
        ),
        (
            "a REST api's stage added by a patch",
            rest.api_id.clone(),
            rest.stage.clone(),
            true,
        ),
        (
            "an id neither surface answers to",
            "nosuchapi0".to_string(),
            "prod".to_string(),
            false,
        ),
        (
            "a WebSocket api and a stage it does not hold",
            websocket.api_id.clone(),
            "nosuchstage".to_string(),
            false,
        ),
    ] {
        let (status, body) = call(
            &router,
            "PATCH",
            &format!("/usageplans/{plan_id}"),
            Some(json!({
                "patchOperations": [
                    { "op": "add", "path": "/apiStages", "value": format!("{api_id}:{stage}") }
                ]
            })),
        )
        .await;
        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdateUsagePlan, got {status} {body}"
            );
            let associations = body
                .get("apiStages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                associations.contains(&json!({ "apiId": api_id, "stage": stage })),
                "case {case:?}: expected the patched plan to report the association, got {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "NotFoundException"),
            "case {case:?}: expected a 404 NotFoundException, got {status} {body}"
        );
    }

    // The two accepted associations are what the reader reports, and the refusals added
    // nothing.
    let (status, read) = call(&router, "GET", &format!("/usageplans/{plan_id}"), None).await;
    assert_eq!(
        (
            status,
            read.get("apiStages").and_then(Value::as_array).map(Vec::len)
        ),
        (200, Some(2)),
        "expected the plan to hold exactly the two associations the patches added, got {read}"
    );
}

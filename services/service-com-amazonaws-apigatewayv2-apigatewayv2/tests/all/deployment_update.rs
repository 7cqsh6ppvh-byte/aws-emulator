// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateDeployment`
//! (`PATCH /v2/apis/{ApiId}/deployments/{DeploymentId}`).
//!
//! RULE: `UpdateDeployment` ("updates a Deployment") changes the DESCRIPTION of the
//! deployment the api already holds, addressed by the id API Gateway v2 minted for it: the
//! one member the call takes is `Description`, so the deployment keeps its identity, its
//! release status, the instant it was created and the api configuration it froze — "an
//! immutable representation of an API" — and a stage pinned to it stays pinned to it. The
//! patch reading is the one every `Update…` of this service applies: a member the request
//! carries replaces the stored one, a member it omits leaves the stored value alone, and one
//! carried EMPTY asks for the stored value to be removed, so no later read reports it. An
//! api or a deployment the store does not hold is a 404 that names the resource that
//! resolved to nothing, and a `Description` outside the window of the shape it targets is a
//! 400 that leaves the deployment exactly as it was.
//!
//! The rows differ along what the rule generalises over: the api's protocol, whether the
//! create described the deployment at all, what the patch carries for the description (text,
//! the empty string, nothing), and the length of that text at each bound of
//! `StringWithLengthBetween0And1024` and one past it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, deployable_target, emulator, error_code};

/// The upper bound of `StringWithLengthBetween0And1024`, the shape
/// `UpdateDeployment$Description` targets.
const MAX_DESCRIPTION_LEN: usize = 1024;

/// One row of the patch table.
struct Row {
    case: &'static str,
    /// The `CreateApi` request the deployment is created under.
    api: Value,
    /// The route keys the api is given before it is deployed.
    routes: &'static [&'static str],
    /// The `Description` the CREATE carried, where it carried one.
    created: Option<String>,
    /// The `UpdateDeployment` body.
    patch: Value,
    /// The `Description` the deployment must report once the patch is applied — `None` for
    /// a deployment that must report none at all.
    expected: Option<String>,
}

fn http_api(name: &str) -> Value {
    json!({ "name": name, "protocolType": "HTTP" })
}

fn websocket_api(name: &str) -> Value {
    json!({
        "name": name,
        "protocolType": "WEBSOCKET",
        "routeSelectionExpression": "$request.body.action"
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a description the create declared, re-valued",
            api: http_api("patched-description-api"),
            routes: &["GET /items"],
            created: Some("before".to_string()),
            patch: json!({ "description": "after" }),
            expected: Some("after".to_string()),
        },
        Row {
            case: "a description the create did not declare at all",
            api: http_api("added-description-api"),
            routes: &["POST /submit"],
            created: None,
            patch: json!({ "description": "described by the patch" }),
            expected: Some("described by the patch".to_string()),
        },
        Row {
            case: "a description carried EMPTY, which asks for the stored one to go",
            api: http_api("emptied-description-api"),
            routes: &["ANY /{proxy+}"],
            created: Some("to be emptied".to_string()),
            patch: json!({ "description": "" }),
            expected: None,
        },
        Row {
            case: "a patch that carries no member at all, which changes nothing",
            api: http_api("untouched-description-api"),
            routes: &["GET /items"],
            created: Some("left alone".to_string()),
            patch: json!({}),
            expected: Some("left alone".to_string()),
        },
        Row {
            case: "a description at the upper bound of its shape: 1024 characters",
            api: http_api("long-description-api"),
            routes: &["GET /items"],
            created: Some("short".to_string()),
            patch: json!({ "description": "d".repeat(MAX_DESCRIPTION_LEN) }),
            expected: Some("d".repeat(MAX_DESCRIPTION_LEN)),
        },
        Row {
            case: "a WebSocket api's deployment, described differently",
            api: websocket_api("socket-patched-api"),
            routes: &["$connect", "$default"],
            created: Some("sockets, before".to_string()),
            patch: json!({ "description": "sockets, after" }),
            expected: Some("sockets, after".to_string()),
        },
    ]
}

/// Create one api and answer its `ApiId`.
async fn create_api(emulator: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(request.clone())).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// Give `api_id` one route per key, each wired to a target where its protocol needs one for
/// the api to be deployable at all.
async fn create_routes(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    route_keys: &[&str],
) {
    let target = deployable_target(emulator, case, api_id).await;
    for route_key in route_keys {
        let mut request = json!({ "routeKey": route_key });
        if let Some(target) = &target {
            request["target"] = json!(target);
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
            "case {case:?}: expected 201 from CreateRoute for {route_key:?}, got {status} \
             {created}"
        );
    }
}

/// Deploy one api, with the description a row's create carried, and answer the deployment the
/// create reported.
async fn deploy(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    description: Option<&String>,
) -> Value {
    let mut request = json!({});
    if let Some(description) = description {
        request["description"] = json!(description);
    }
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/deployments"),
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateDeployment, got {status} {created}"
    );
    created
}

/// The members of a deployment that NO patch of it moves: its identity, the status of the
/// release, whether the service released it by itself and the instant it was created.
fn assert_immutable_members(case: &str, before: &Value, after: &Value) {
    for member in [
        "deploymentId",
        "deploymentStatus",
        "autoDeployed",
        "createdDate",
    ] {
        assert_eq!(
            after.get(member),
            before.get(member),
            "case {case:?}: expected {member} to be left as it was ({:?}), got {after}",
            before.get(member)
        );
    }
}

#[tokio::test]
async fn update_deployment_describes_the_deployment_the_api_already_holds() {
    let emulator = emulator();

    for row in rows() {
        let api_id = create_api(&emulator, row.case, &row.api).await;
        create_routes(&emulator, row.case, &api_id, row.routes).await;
        let created = deploy(&emulator, row.case, &api_id, row.created.as_ref()).await;
        let deployment_id = as_str(&created, "deploymentId");
        let uri = format!("/v2/apis/{api_id}/deployments/{deployment_id}");

        let (status, patched) = call(&emulator, "PATCH", &uri, Some(row.patch.clone())).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from UpdateDeployment, got {status} {patched}",
            row.case
        );
        assert_eq!(
            patched.get("description"),
            row.expected.as_ref().map(|text| json!(text)).as_ref(),
            "case {:?}: expected Description {:?}, got {patched}",
            row.case,
            row.expected
        );
        assert_immutable_members(row.case, &created, &patched);

        // The patch WROTE: the read that follows it reports exactly what it answered, so
        // nothing was echoed back without going through the store.
        let (status, fetched) = call(&emulator, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from GetDeployment, got {status} {fetched}",
            row.case
        );
        assert_eq!(
            fetched, patched,
            "case {:?}: expected GetDeployment to report the patched record, got {fetched}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_patch_of_a_deployment_the_store_does_not_hold_is_refused() {
    let emulator = emulator();
    let case = "a deployment addressed through the wrong api, and ids nothing minted";

    let api_id = create_api(&emulator, case, &http_api("refusing-patch-api")).await;
    let other_api = create_api(&emulator, case, &http_api("other-patch-api")).await;
    create_routes(&emulator, case, &api_id, &["GET /items"]).await;
    let created = deploy(&emulator, case, &api_id, Some(&"the first cut".to_string())).await;
    let deployment_id = as_str(&created, "deploymentId");

    for (refused, uri) in [
        (
            "an api that does not exist",
            format!("/v2/apis/nosuchapi00/deployments/{deployment_id}"),
        ),
        (
            "a deployment id nothing minted",
            format!("/v2/apis/{api_id}/deployments/nosuchdep0"),
        ),
        (
            "a deployment of another api",
            format!("/v2/apis/{other_api}/deployments/{deployment_id}"),
        ),
    ] {
        let (status, body) = call(
            &emulator,
            "PATCH",
            &uri,
            Some(json!({ "description": "never stored" })),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {refused:?}: expected 404 from UpdateDeployment, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "NotFoundException",
            "case {refused:?}: expected NotFoundException, got {body}"
        );
    }

    // One character past the upper bound of `StringWithLengthBetween0And1024` is refused...
    let uri = format!("/v2/apis/{api_id}/deployments/{deployment_id}");
    let (status, body) = call(
        &emulator,
        "PATCH",
        &uri,
        Some(json!({ "description": "d".repeat(MAX_DESCRIPTION_LEN + 1) })),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 for a Description past its bound, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "BadRequestException",
        "case {case:?}: expected BadRequestException, got {body}"
    );

    // ...and a refused patch wrote nothing: the deployment still reports what it was
    // created with.
    let (status, fetched) = call(&emulator, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetDeployment, got {status} {fetched}"
    );
    assert_eq!(
        as_str(&fetched, "description"),
        "the first cut",
        "case {case:?}: expected the refused patch to have stored nothing, got {fetched}"
    );
}

#[tokio::test]
async fn a_stage_pinned_to_a_patched_deployment_stays_pinned_to_it() {
    let emulator = emulator();
    let case = "a stage serving the deployment a patch describes differently";

    let api_id = create_api(&emulator, case, &websocket_api("pinned-stage-api")).await;
    create_routes(&emulator, case, &api_id, &["$default"]).await;
    let created = deploy(&emulator, case, &api_id, Some(&"the pinned cut".to_string())).await;
    let deployment_id = as_str(&created, "deploymentId");

    let (status, stage) = call(
        &emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": "prod", "deploymentId": deployment_id })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateStage, got {status} {stage}"
    );

    let (status, patched) = call(
        &emulator,
        "PATCH",
        &format!("/v2/apis/{api_id}/deployments/{deployment_id}"),
        Some(json!({ "description": "the pinned cut, annotated" })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateDeployment, got {status} {patched}"
    );

    // The deployment is the same resource, so the stage serves the same deployment: a patch
    // of the description releases nothing and re-points nothing.
    let (status, read_stage) = call(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/prod"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetStage, got {status} {read_stage}"
    );
    assert_eq!(
        as_str(&read_stage, "deploymentId"),
        deployment_id,
        "case {case:?}: expected the stage to stay pinned to {deployment_id:?}, got {read_stage}"
    );

    // ...and the api holds exactly the ONE deployment it was given: the patch minted none.
    let (status, listed) = call(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/deployments"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetDeployments, got {status} {listed}"
    );
    let ids: Vec<String> = listed
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| as_str(item, "deploymentId"))
        .collect();
    assert_eq!(
        ids,
        vec![deployment_id.clone()],
        "case {case:?}: expected the api to hold exactly the deployment it was given, got \
         {listed}"
    );
}

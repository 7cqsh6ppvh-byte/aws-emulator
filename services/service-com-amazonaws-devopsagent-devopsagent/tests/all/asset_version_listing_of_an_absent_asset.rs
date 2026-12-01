// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListAssetVersions` addressed to an asset identifier a
//! reachable agent space holds no asset for.
//!
//! The listing reports the revisions the space RETAINS for the identifier it names,
//! so an identifier it retains none for — one a delete took away with every revision
//! of it, or one that never named an asset — is served the empty listing, while the
//! operations that resolve the asset itself keep refusing it.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    asset_not_found_message, MAX_ASSET_VERSIONS_RETAINED,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The file every asset in these cases is created holding.
const HELD_PATH: &str = "SKILL.md";

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(Arc::new(
            engine::InMemoryEngine::new(),
        )),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an empty
/// body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Create an agent space and return its id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {status}: {body}"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// The `GetAsset` / `UpdateAsset` / `DeleteAsset` URI for one asset.
fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

/// The `ListAssetVersions` URI for one asset.
fn versions_uri(space: &str, asset: &str) -> String {
    format!("{}/versions", asset_uri(space, asset))
}

/// The file-plane URI for one file of one asset.
fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("{}/files/{path}", asset_uri(space, asset))
}

/// Create a skill asset holding one file, and return its id (revision 1).
async fn create_asset(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": case},
            "content": {"file": {"path": HELD_PATH, "body": {"text": "revision 1"}}},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {status}: {body}"
    );
    body["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {body}"))
        .to_string()
}

/// Move one asset to its next revision by replacing the content of its file.
async fn mint_a_revision(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    case: &str,
    nonce: usize,
) {
    let (status, body) = call(
        router,
        "PATCH",
        &asset_uri(space, asset),
        Some(json!({
            "content": {"file": {"path": HELD_PATH, "body": {"text": format!("revision {nonce}")}}}
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateAsset, got {status}: {body}"
    );
}

/// List one asset's revisions and return the status with the parsed body.
async fn list_versions(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    query: &str,
) -> (u16, Value) {
    let uri = format!("{}{query}", versions_uri(space, asset));
    call(router, "GET", &uri, None).await
}

/// The `items` of a listing, as a vector.
fn items(case: &str, body: &Value) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no items list in {body}"))
        .clone()
}

/// Assert that one listing request is served the EMPTY listing: HTTP 200, an `items`
/// list present and empty, and no `nextToken`.
async fn assert_empty_listing(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    case: &str,
    query: &str,
) {
    let (status, body) = list_versions(router, space, asset, query).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListAssetVersions{query}, got {status}: {body}"
    );
    let listed = items(case, &body);
    assert!(
        listed.is_empty(),
        "case {case:?}: expected no revisions from ListAssetVersions{query}, got {listed:?}"
    );
    assert!(
        body.get("nextToken").is_none_or(Value::is_null),
        "case {case:?}: an empty history must carry no nextToken, got {body}"
    );
}

/// The page widths every empty listing is asked for, so the empty answer does not
/// depend on the page the caller asked for: the narrowest page `maxResults`
/// (`@range(1..100)`) admits, one in between, and the widest.
const PAGE_WIDTHS: [&str; 4] = ["", "?maxResults=1", "?maxResults=7", "?maxResults=100"];

/// RULE: a version listing reports the revisions the reachable agent space retains for
/// the asset id it names, so an id whose revisions a delete took away is served HTTP
/// 200 with an empty `items` list and no `nextToken`, while the operations that
/// resolve the asset itself keep refusing that id 404 `ResourceNotFoundException`
/// "Asset not found: <assetId>".
#[tokio::test]
async fn a_deleted_assets_history_lists_empty_while_its_reads_stay_refused() {
    // The rows differ along what the rule generalises over: how much history the
    // asset had when it was deleted — one revision, a handful, and more revisions
    // than this service retains behind the one an asset is at.
    let histories: [usize; 5] = [
        1,
        2,
        3,
        MAX_ASSET_VERSIONS_RETAINED + 1,
        MAX_ASSET_VERSIONS_RETAINED + 3,
    ];

    let router = new_router();
    let space = create_space(&router, "asset-version-listing-after-delete").await;
    // A second asset of the same space, never deleted, so a case can show the empty
    // answer is the deleted id's and not the whole space's.
    let kept = create_asset(&router, &space, "the asset that stays").await;

    for revisions in histories {
        let case = format!("{revisions} revisions before the delete");
        let asset = create_asset(&router, &space, &case).await;
        for nonce in 2..=revisions {
            mint_a_revision(&router, &space, &asset, &case, nonce).await;
        }

        // The history is non-empty while the asset is there, so what the delete
        // changes is observable.
        let (status, before) = list_versions(&router, &space, &asset, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssetVersions before the delete, got {status}: {before}"
        );
        let listed = items(&case, &before);
        let expected = revisions.min(MAX_ASSET_VERSIONS_RETAINED + 1);
        assert_eq!(
            listed.len(),
            expected,
            "case {case:?}: expected {expected} revisions before the delete, got {}: {before}",
            listed.len()
        );

        // A token this service issued for THIS listing, so the emptied history can be
        // asked to resume as well as to start.
        let (status, first_page) = list_versions(&router, &space, &asset, "?maxResults=1").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from the first page, got {status}: {first_page}"
        );
        let issued = first_page
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);

        let (status, deleted) = call(&router, "DELETE", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DeleteAsset, got {status}: {deleted}"
        );

        // The history empties rather than becoming unreachable, whatever page the
        // caller asks for and whether it starts or resumes.
        for query in PAGE_WIDTHS {
            assert_empty_listing(&router, &space, &asset, &case, query).await;
        }
        if let Some(token) = &issued {
            assert_empty_listing(
                &router,
                &space,
                &asset,
                &case,
                &format!("?maxResults=1&nextToken={token}"),
            )
            .await;
        }

        // A read of the asset is what resolves the asset, and those keep refusing the
        // id the delete took away.
        for (op, method, uri, body) in [
            ("GetAsset", "GET", asset_uri(&space, &asset), None),
            (
                "GetAssetContent",
                "GET",
                format!("{}/content", asset_uri(&space, &asset)),
                None,
            ),
            (
                "UpdateAssetFile",
                "PATCH",
                asset_file_uri(&space, &asset, HELD_PATH),
                Some(json!({"content": {"text": "after the delete"}})),
            ),
        ] {
            let (status, refused) = call(&router, method, &uri, body).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404 from {op} after the delete, got {status}: {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: {op} answered {:?}: {refused}",
                error_code(&refused)
            );
            assert_eq!(
                error_message(&refused),
                asset_not_found_message(&asset),
                "case {case:?}: {op} said {:?}, not {:?}",
                error_message(&refused),
                asset_not_found_message(&asset)
            );
        }

        // Those refusals, and the listings, changed nothing: the history is still
        // empty and still answered.
        assert_empty_listing(&router, &space, &asset, &case, "").await;

        // The delete was confined to the asset it named: the other asset of the same
        // space still reports its own revision.
        let (status, other) = list_versions(&router, &space, &kept, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 listing the asset that stays, got {status}: {other}"
        );
        assert_eq!(
            items(&case, &other).len(),
            1,
            "case {case:?}: the asset that stays reports {other}"
        );
    }
}

/// Asset identifiers that satisfy `ResourceId` — `@length(1..128)` and
/// `@pattern("^[a-zA-Z0-9_.-]+$")`, the shape `ListAssetVersionsInput$assetId` targets
/// (`smithy_query(query="shape", shape="ResourceId")`) — and name no asset of the
/// space: the shortest the length bound admits, each character class the pattern
/// admits, the prefixed-uuid form this service mints, and the longest the bound
/// admits.
fn absent_asset_ids() -> Vec<String> {
    vec![
        "a".to_string(),
        "A_b.c-9".to_string(),
        "ki-00000000-0000-4000-8000-000000000000".to_string(),
        "0".repeat(128),
    ]
}

/// RULE (the same rule, for an identifier no delete was needed to empty): inside a
/// space the caller reaches, a version listing of an asset id the space holds no asset
/// for is HTTP 200 with an empty `items` list and no `nextToken`; an id past the
/// published identifier bound is refused before any listing happens.
#[tokio::test]
async fn an_asset_id_the_space_never_held_lists_empty() {
    let router = new_router();
    let space = create_space(&router, "asset-version-listing-absent-id").await;
    let held = create_asset(&router, &space, "the asset the space holds").await;

    for id in absent_asset_ids() {
        assert_ne!(id, held, "the table must not name the stored asset");
        let case = format!("an id the space never held: {id:?}");
        for query in PAGE_WIDTHS {
            assert_empty_listing(&router, &space, &id, &case, query).await;
        }

        // The asset itself is still unresolvable, so the empty listing is not a claim
        // that the asset exists.
        let (status, refused) = call(&router, "GET", &asset_uri(&space, &id), None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 from GetAsset, got {status}: {refused}"
        );
        assert_eq!(
            error_message(&refused),
            asset_not_found_message(&id),
            "case {case:?}: GetAsset said {:?}",
            error_message(&refused)
        );
    }

    // One character past the identifier's length bound is outside what the operation
    // accepts at all, so it is refused as a constraint violation rather than listed.
    let too_long = "0".repeat(129);
    let (status, refused) = list_versions(&router, &space, &too_long, "").await;
    assert_eq!(
        status, 400,
        "case \"an id past the length bound\": expected 400, got {status}: {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case \"an id past the length bound\": expected ValidationException, got {:?}: {refused}",
        error_code(&refused)
    );

    // The asset the space holds still reports its own history, so none of the above
    // emptied the store.
    let (status, body) = list_versions(&router, &space, &held, "").await;
    assert_eq!(
        status, 200,
        "case \"the asset the space holds\": expected 200, got {status}: {body}"
    );
    assert_eq!(
        items("the asset the space holds", &body).len(),
        1,
        "case \"the asset the space holds\": expected its one revision, got {body}"
    );
}

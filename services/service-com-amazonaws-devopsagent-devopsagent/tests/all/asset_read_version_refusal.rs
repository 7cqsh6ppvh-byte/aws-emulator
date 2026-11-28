// SPDX-License-Identifier: CC0-1.0

//! What `GetAsset` answers a read that names a revision the asset does not have.
//!
//! One rule: such a read is refused HTTP 404 `ResourceNotFoundException` as the ASSET
//! being missing — the request asked for an asset at that revision and no such asset
//! exists — so the refusal is worded exactly as a read of an absent `assetId` is worded:
//! `Asset not found: <assetId>`, the identifier taken from the request and no version
//! named.
//!
//! That is `GetAsset`'s own wording, not every reader's: `ListAssetFiles` refuses a
//! missing asset with a sentence of its own, so this suite pins the operation it is about
//! and leaves each other reader to the suite that pins its wording
//! (`tests/all/asset_files.rs`, `tests/all/asset_content_export.rs`).
//!
//! The rows differ along the version asked for: the revision above the one the asset is
//! at, a far higher one, and — once the asset has been updated — a revision it HAS BEEN at
//! but is no longer, which is the case a reader could plausibly have answered with a
//! different revision's content.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service's signing name (`aidevops`). Signature
/// verification is switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine),
    );
    router
}

/// Send one request and return the status and the parsed body.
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
    let parsed: Value = if bytes.is_empty() {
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

/// The error code of an answer, from the body's `__type`.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(['#', ':'])
        .find(|part| part.contains("Exception"))
        .unwrap_or_default()
}

/// The `message` of an answer.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(status, 201, "case {name:?}: expected 201, got {status}: {body}");
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

#[tokio::test]
async fn a_read_of_a_revision_the_asset_does_not_have_reports_the_asset_as_missing() {
    let router = new_router();
    let space = create_space(&router, "asset-version-refusal").await;

    let (status, created) = call(
        &router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "runbook",
            "content": {"file": {"path": "docs/present.md", "body": {"text": "step 1"}}},
        })),
    )
    .await;
    assert_eq!(status, 201, "expected 201, got {status}: {created}");
    let asset = created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("no assetId in {created}"))
        .to_string();
    let current = created["asset"]["version"]
        .as_i64()
        .unwrap_or_else(|| panic!("no version in {created}"));

    // The refusal states the asset and nothing else.
    let expected = format!("Asset not found: {asset}");

    // A revision above the one the asset is at, and a far higher one.
    for version in [current + 1, 9999] {
        let (status, refused) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets/{asset}?assetVersion={version}"),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case version {version}: expected 404, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case version {version}: expected ResourceNotFoundException, got {refused}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case version {version}: expected the message {expected:?}, got {:?}",
            message(&refused)
        );
        assert!(
            !message(&refused).contains("version"),
            "case version {version}: the refusal names the asset and no version, got {:?}",
            message(&refused)
        );
    }

    // Update the asset so it has a revision BEHIND the one it is at, and read that one:
    // the asset exists and has been at that revision, and the read is still refused as
    // the asset being missing rather than answered with another revision's content.
    let (status, updated) = call(
        &router,
        "PATCH",
        &format!("/asset/agent-space/{space}/assets/{asset}/files/docs/present.md"),
        Some(json!({"content": {"text": "step 2"}})),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status}: {updated}");

    let (status, refused) = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset}?assetVersion={current}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case the superseded revision {current}: expected 404, got {status}: {refused}"
    );
    assert_eq!(
        message(&refused),
        expected,
        "case the superseded revision {current}: expected the message {expected:?}, got {:?}",
        message(&refused)
    );

    // The revision the asset IS at still reads back, so the rows above are decisions and
    // not a blanket refusal.
    let (status, read) = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status}: {read}");
    let at = read["asset"]["version"]
        .as_i64()
        .unwrap_or_else(|| panic!("no version in {read}"));
    let (status, by_version) = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset}?assetVersion={at}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case version {at}: expected 200, got {status}: {by_version}"
    );
    assert_eq!(
        by_version["asset"], read["asset"],
        "case version {at}: the named revision read back as {:?}",
        by_version["asset"]
    );
}

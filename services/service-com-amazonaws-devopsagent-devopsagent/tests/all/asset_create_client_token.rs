// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `CreateAsset`'s idempotency token: a repeat of the
//! request the token was first presented with replays what that request created, and
//! any other request under that token is refused.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised, and what each
//! create did — or did not — persist is read back through `ListAssets`.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::CLIENT_TOKEN_REUSED_MESSAGE;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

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

fn assets_uri(space: &str) -> String {
    format!("/asset/agent-space/{space}/assets")
}

/// A zip archive carrying `entries`, built with the same crate the handler reads one
/// with.
fn zip_bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for (path, content) in entries {
            writer
                .start_file(*path, zip::write::SimpleFileOptions::default())
                .expect("start zip entry");
            writer.write_all(content).expect("write zip entry");
        }
        writer.finish().expect("finish zip");
    }
    buffer.into_inner()
}

/// How many assets the space holds, read through `ListAssets`.
async fn asset_count(router: &MultiServiceRouter, space: &str, case: &str) -> usize {
    let (status, page) = call(router, "GET", &assets_uri(space), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
    );
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: items is not a list: {page}"))
        .len()
}

/// RULE: an idempotency token identifies the request it was first presented with — a
/// repeat of that same request creates nothing a second time and reports the resource
/// the first call created, while the same token presented with any other request is
/// refused with HTTP 409 `ConflictException` and creates nothing.
#[tokio::test]
async fn a_reused_create_asset_token_replays_its_own_request_and_refuses_any_other() {
    let router = new_router();
    let space = create_space(&router, "create-asset-tokens").await;
    // A space is created holding the service's own built-in skills, which are stored
    // assets of it like any other, so the counts below are stated against what it
    // already holds.
    let seeded = asset_count(&router, &space, "a fresh space").await;
    let token = "44444444-4444-4444-8444-444444444444";
    let first = json!({
        "clientToken": token,
        "assetType": "artifact",
        "metadata": {"title": "idempotent artifact"},
        "content": {"file": {"path": "doc.md", "body": {"text": "first"}}},
    });

    let (status, created) = call(&router, "POST", &assets_uri(&space), Some(first.clone())).await;
    assert_eq!(
        status, 201,
        "case \"the first use of a token\": expected 201, got {status}: {created}"
    );

    // The same request under the same token creates nothing a second time, however
    // often it arrives — and in whichever order its members arrive.
    for (attempt, repeat) in [
        first.clone(),
        first.clone(),
        json!({
            "assetType": "artifact",
            "content": {"file": {"path": "doc.md", "body": {"text": "first"}}},
            "metadata": {"title": "idempotent artifact"},
            "clientToken": token,
        }),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, replayed) = call(&router, "POST", &assets_uri(&space), Some(repeat)).await;
        assert_eq!(
            status, 201,
            "case \"replay {attempt}\": expected 201, got {status}: {replayed}"
        );
        assert_eq!(
            replayed["asset"], created["asset"],
            "case \"replay {attempt}\": answered {:?}, not the asset the first call created: {:?}",
            replayed["asset"], created["asset"]
        );
    }
    assert_eq!(
        asset_count(&router, &space, "replays").await,
        seeded + 1,
        "case \"replays\": a replay created a second asset"
    );

    // The rows differ along which part of the request differs from the one the token
    // stands for: the asset's type, a changed metadata value, an added member, other
    // content under the same path, the same content at another path, and each of the
    // other two content variants.
    let differing: Vec<(&str, Value)> = vec![
        (
            "another asset type",
            json!({
                "clientToken": token,
                "assetType": "attachment",
                "metadata": {"title": "idempotent artifact", "filename": "doc.md"},
                "content": {"file": {"path": "doc.md", "body": {"text": "first"}}},
            }),
        ),
        (
            "a changed metadata value",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "another artifact"},
                "content": {"file": {"path": "doc.md", "body": {"text": "first"}}},
            }),
        ),
        (
            "an added metadata member",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "idempotent artifact", "reviewed": true},
                "content": {"file": {"path": "doc.md", "body": {"text": "first"}}},
            }),
        ),
        (
            "other file content",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "idempotent artifact"},
                "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
            }),
        ),
        (
            "the same content at another path",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "idempotent artifact"},
                "content": {"file": {"path": "elsewhere.md", "body": {"text": "first"}}},
            }),
        ),
        (
            "a bundle instead of one file",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "idempotent artifact"},
                "content": {
                    "zip": {
                        "zipFile": aws_smithy_types::base64::encode(
                            zip_bundle(&[("doc.md", b"first")]),
                        )
                    }
                },
            }),
        ),
        (
            "content imported from a source",
            json!({
                "clientToken": token,
                "assetType": "artifact",
                "metadata": {"title": "idempotent artifact"},
                "content": {"sourceUrl": {"url": "https://example.invalid/doc.md"}},
            }),
        ),
    ];
    for (case, body) in differing {
        let (status, refused) = call(&router, "POST", &assets_uri(&space), Some(body)).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected 409 for a reused token, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {refused}"
        );
        assert_eq!(
            error_message(&refused),
            CLIENT_TOKEN_REUSED_MESSAGE,
            "case {case:?}: the refusal said {:?}",
            error_message(&refused)
        );
        assert_eq!(
            asset_count(&router, &space, case).await,
            seeded + 1,
            "case {case:?}: the refused request created an asset"
        );
    }

    // A different token carrying the same request is a different request, so it
    // creates its own asset: a token bounds nothing but repeats of its own request.
    let mut fresh = first.clone();
    fresh["clientToken"] = json!("55555555-5555-4555-8555-555555555555");
    let (status, other) = call(&router, "POST", &assets_uri(&space), Some(fresh)).await;
    assert_eq!(
        status, 201,
        "case \"a fresh token\": expected 201, got {status}: {other}"
    );
    assert_ne!(
        other["asset"]["assetId"], created["asset"]["assetId"],
        "case \"a fresh token\": replayed asset {:?}",
        other["asset"]["assetId"]
    );
    assert_eq!(
        asset_count(&router, &space, "a fresh token").await,
        seeded + 2,
        "case \"a fresh token\": the space does not hold both assets"
    );

    // An asset lives inside its agent space, so the same token with the same request
    // in another space creates that space's own asset.
    let elsewhere = create_space(&router, "create-asset-tokens-2").await;
    let (status, there) = call(&router, "POST", &assets_uri(&elsewhere), Some(first)).await;
    assert_eq!(
        status, 201,
        "case \"the same token in another space\": expected 201, got {status}: {there}"
    );
    assert_ne!(
        there["asset"]["assetId"], created["asset"]["assetId"],
        "case \"the same token in another space\": answered the first space's asset"
    );
}

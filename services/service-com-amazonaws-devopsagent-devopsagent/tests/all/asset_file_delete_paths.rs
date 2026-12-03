// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests that a DELETE of an asset file resolves the greedy
//! `{path+}` label to the very file the create stored under it.
//!
//! The rule under test: `AssetFilePath` is one shape
//! (`smithy_query(query="shape", shape="AssetFilePath")`: `^[a-zA-Z0-9_./ ()-]+$`,
//! `@length(min: 1, max: 512)`) bound to the same greedy label on
//! `CreateAssetFile`, `GetAssetFile`, `UpdateAssetFile` and `DeleteAssetFile`, and
//! listed by `ListAssetFiles`, so the path a create stored a file under is the path
//! every other operation of the file plane — the delete included — reaches that file
//! by: however long it is, however deep, and whichever characters of the pattern it
//! is spelled with, percent-encoded or not.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which
/// is how the router resolves which service claims a request. Signature
/// verification is switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The published bounds of `AssetFilePath`'s `@length`.
const ASSET_FILE_PATH_MIN_LEN: usize = 1;
const ASSET_FILE_PATH_MAX_LEN: usize = 512;

/// The path of the file the asset of each row already holds beside the row's own
/// file, so the asset holds a SET of files and each of them is addressed by its own
/// path.
const BESIDE_PATH: &str = "dir/beside.md";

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

/// Send one request and return its status and parsed body (`Value::Null` for an
/// empty body).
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

/// Create an agent space and return its minted id.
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

/// Create an asset holding a SET of files — the one at [`BESIDE_PATH`] — and return
/// its id.
async fn create_bundle_asset(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": case},
            "content": {
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(
                        zip_bundle(&[(BESIDE_PATH, b"beside")]),
                    )
                }
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
        .to_string()
}

/// One path the file plane is driven with: what it is called in a URI, and the value
/// the label carries once decoded.
struct PathRow {
    case: &'static str,
    /// The spelling in the request URI.
    wire: String,
    /// The `AssetFilePath` that spelling names.
    named: String,
}

/// Every path form the file plane is driven with.
///
/// The rows differ along the length of the path (both published bounds of
/// `AssetFilePath`, 1 and 512), its depth, and the characters of its pattern it is
/// spelled with — including the two that a URI carries percent-encoded (a space) or
/// as sub-delimiters (parentheses).
fn path_rows() -> Vec<PathRow> {
    let shortest = "a".repeat(ASSET_FILE_PATH_MIN_LEN);
    let longest = "q".repeat(ASSET_FILE_PATH_MAX_LEN);
    let deep = (0..16)
        .map(|n| format!("seg{n}"))
        .collect::<Vec<String>>()
        .join("/");
    vec![
        PathRow {
            case: "a path at the length minimum",
            wire: shortest.clone(),
            named: shortest,
        },
        PathRow {
            case: "a path at the length maximum",
            wire: longest.clone(),
            named: longest,
        },
        PathRow {
            case: "a deeply nested path",
            wire: format!("{deep}/leaf.bin"),
            named: format!("{deep}/leaf.bin"),
        },
        PathRow {
            case: "a path carrying a percent-encoded space",
            wire: "notes/release%20notes.md".to_string(),
            named: "notes/release notes.md".to_string(),
        },
        PathRow {
            case: "a path of the pattern's remaining punctuation",
            wire: "(archive)-v1.0_final/notes.md".to_string(),
            named: "(archive)-v1.0_final/notes.md".to_string(),
        },
    ]
}

/// RULE: every asset-file operation — the delete included — reaches a stored file by
/// the path the create stored it under, whatever form that path takes.
#[tokio::test]
async fn a_delete_resolves_the_greedy_path_label_to_the_file_the_create_stored() {
    let router = new_router();
    let space = create_space(&router, "greedy-path-label").await;

    let rows = path_rows();

    for row in &rows {
        let case = row.case;
        let asset = create_bundle_asset(&router, &space, case).await;
        let file_uri = format!(
            "/asset/agent-space/{space}/assets/{asset}/files/{}",
            row.wire
        );

        // The create stores the file the label names.
        let (status, created) = call(
            &router,
            "POST",
            &file_uri,
            Some(json!({"content": {"text": "created"}})),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
        );
        assert_eq!(
            created["file"]["path"].as_str(),
            Some(row.named.as_str()),
            "case {case:?}: the create stored the file at {:?}",
            created["file"]["path"]
        );

        // The read reaches it by the same label.
        let (status, read) = call(&router, "GET", &file_uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["path"].as_str(),
            Some(row.named.as_str()),
            "case {case:?}: the read reported {:?}",
            read["file"]["path"]
        );

        // So does the listing, which reports the stored path and not the spelling.
        let (status, listed) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets/{asset}/files"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssetFiles, got {status}: {listed}"
        );
        let paths: Vec<&str> = listed["items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no items in {listed}"))
            .iter()
            .filter_map(|item| item["path"].as_str())
            .collect();
        assert!(
            paths.contains(&row.named.as_str()) && paths.contains(&BESIDE_PATH),
            "case {case:?}: the listing reported {paths:?}"
        );

        // And so does the update, which replaces the content of that same file.
        let (status, updated) = call(
            &router,
            "PATCH",
            &file_uri,
            Some(json!({"content": {"text": "updated"}})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
        );
        assert_eq!(
            updated["file"]["content"]["text"].as_str(),
            Some("updated"),
            "case {case:?}: the update reported {:?}",
            updated["file"]["content"]
        );

        // The delete removes that file and leaves the one beside it, so the label it
        // resolved is the one the create stored.
        let (status, deleted) = call(&router, "DELETE", &file_uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DeleteAssetFile, got {status}: {deleted}"
        );
        let (status, gone) = call(&router, "GET", &file_uri, None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: the deleted file is still readable: {status} {gone}"
        );
        let (status, beside) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets/{asset}/files/{BESIDE_PATH}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the file beside it answered {status}: {beside}"
        );
    }
}

/// RULE: the same label resolution holds for an asset whose content IS one file —
/// the file is stored, read, listed and updated at the path the create carried, and
/// a read of any other path within the asset finds nothing. That is the shape the
/// recorded failing step used, so a stored key that disagreed with the label for a
/// long or maximum-length path would fail here.
#[tokio::test]
async fn a_single_file_asset_stores_and_serves_its_file_at_the_path_the_create_carried() {
    let router = new_router();
    let space = create_space(&router, "greedy-path-label-single-file").await;

    for row in &path_rows() {
        let case = row.case;
        let (status, created) = call(
            &router,
            "POST",
            &format!("/asset/agent-space/{space}/assets"),
            Some(json!({
                "assetType": "artifact",
                "metadata": {"title": case},
                "content": {"file": {"path": row.named, "body": {"text": "created"}}},
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let asset = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
            .to_string();
        let file_uri = format!(
            "/asset/agent-space/{space}/assets/{asset}/files/{}",
            row.wire
        );

        // The read reaches the stored file by the label the create carried.
        let (status, read) = call(&router, "GET", &file_uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["path"].as_str(),
            Some(row.named.as_str()),
            "case {case:?}: the read reported {:?}",
            read["file"]["path"]
        );

        // The listing reports that same path, and only it.
        let (status, listed) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets/{asset}/files"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssetFiles, got {status}: {listed}"
        );
        let paths: Vec<&str> = listed["items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no items in {listed}"))
            .iter()
            .filter_map(|item| item["path"].as_str())
            .collect();
        assert_eq!(
            paths,
            vec![row.named.as_str()],
            "case {case:?}: the listing reported {paths:?}"
        );

        // The update replaces the content of that same file.
        let (status, updated) = call(
            &router,
            "PATCH",
            &file_uri,
            Some(json!({"content": {"text": "updated"}})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
        );
        assert_eq!(
            updated["file"]["path"].as_str(),
            Some(row.named.as_str()),
            "case {case:?}: the update reported {:?}",
            updated["file"]["path"]
        );

        // A READ of another path within the asset finds no file there: the label is
        // resolved against the stored key and matches nothing else.
        let (status, elsewhere) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets/{asset}/files/elsewhere.md"),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: reading another path answered {status}: {elsewhere}"
        );
    }
}

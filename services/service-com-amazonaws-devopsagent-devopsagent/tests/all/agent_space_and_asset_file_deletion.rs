// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a DELETE of this service removes, and what the
//! reads of a removed resource answer afterwards.
//!
//! The rules under test:
//!
//! 1. An asset that holds exactly ONE file — its content arrived as a single file
//!    and its asset TYPE's item is a single document — IS that file, so the file
//!    plane of such an asset lands on the file it holds: a write under a path it
//!    holds no file at replaces that file rather than adding a second one (the rule
//!    `UpdateAssetFile` already follows), and `DeleteAssetFile` likewise removes it
//!    and answers HTTP 200 with an empty body, the asset — left with no content —
//!    going with it. An asset holding a SET of files addresses each of them by its
//!    own path, so there only the file at the path named is removed, the asset
//!    survives, and a path it holds no file at names nothing to delete.
//! 2. A read of an asset that is not there is refused HTTP 404
//!    `ResourceNotFoundException`, carried in the `x-amzn-errortype` header as well
//!    as the body: `GetAsset` names the resource and the identifier the request
//!    carried, while `ListAssetFiles` — which reports what one revision of an asset
//!    holds — states its own wholly fixed sentence, naming neither the asset nor a
//!    version.
//! 3. `DeleteAgentSpace` is documented as idempotent, answering 204 No Content on
//!    success, and its output carries no member: the outcome it reports is that the
//!    space is gone, so an identifier that names no space is answered with that same
//!    empty 204 rather than as a missing resource.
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

/// The published bounds of `AssetFilePath`, the shape the greedy `{path+}` label
/// targets (`smithy_query(query="operation", operation="DeleteAssetFile")`:
/// `@length(min: 1, max: 512)`, `@pattern ^[a-zA-Z0-9_./ ()-]+$`).
const ASSET_FILE_PATH_MIN_LEN: usize = 1;
const ASSET_FILE_PATH_MAX_LEN: usize = 512;

/// The published upper bound of `ResourceId`, the shape the `assetId` label targets
/// (`@length(min: 1, max: 128)`, `@pattern ^[a-zA-Z0-9_.-]+$`).
const RESOURCE_ID_MAX_LEN: usize = 128;

/// The length `AgentSpaceId`'s pattern admits at most
/// (`smithy_query(query="operation", operation="DeleteAgentSpace")`:
/// `^[a-zA-Z0-9-]{1,64}$`).
const AGENT_SPACE_ID_MAX_LEN: usize = 64;

/// The wholly fixed sentence a file listing with no asset to list is refused with,
/// written out here rather than read from the service so the test pins the text.
const ASSET_DOES_NOT_EXIST: &str = "Asset does not exist";

/// The path of the one file a single-file asset of these tests is created with.
const HELD_PATH: &str = "dir/held.md";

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

/// One answer as it came off the wire.
struct Answer {
    status: u16,
    /// The error shape the `x-amzn-errortype` header names (restJson1's error code);
    /// empty when the answer carries no such header.
    error_header: String,
    /// The error shape the body's `__type` names; empty on a success.
    error_type: String,
    body: Value,
}

impl Answer {
    /// The `message` of an error answer.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or("<no message>")
    }

    /// Whether the answer carried no body at all, or an empty object.
    fn is_empty(&self) -> bool {
        self.body.is_null() || self.body == json!({})
    }
}

/// The shape name in a `namespace#Shape` or `Shape:extra` error code.
fn shape_of(code: &str) -> String {
    code.split(['#', ':'])
        .find(|part| !part.is_empty() && part.contains("Exception"))
        .unwrap_or_default()
        .to_string()
}

/// Send one request and return what came back.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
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
    let error_header = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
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
    let error_type = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        error_header: shape_of(&error_header),
        error_type: shape_of(&error_type),
        body: parsed,
    }
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        answer.status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {} ({})",
        answer.status, answer.body
    );
    answer.body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {}", answer.body))
        .to_string()
}

fn assets_uri(space: &str) -> String {
    format!("/asset/agent-space/{space}/assets")
}

fn asset_uri(space: &str, asset: &str) -> String {
    format!("{}/{asset}", assets_uri(space))
}

fn asset_files_uri(space: &str, asset: &str) -> String {
    format!("{}/files", asset_uri(space, asset))
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("{}/{path}", asset_files_uri(space, asset))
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

/// Create an asset whose content IS the single file at [`HELD_PATH`], and return its
/// id.
async fn create_single_file_asset(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    create_single_file_asset_of_type(router, space, case, "artifact", json!({"title": case})).await
}

/// Create an asset of `asset_type`, described by `metadata`, whose content IS the
/// single file at [`HELD_PATH`], and return its id.
async fn create_single_file_asset_of_type(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    asset_type: &str,
    metadata: Value,
) -> String {
    let answer = call(
        router,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": asset_type,
            "metadata": metadata,
            "content": {"file": {"path": HELD_PATH, "body": {"text": "held"}}},
        })),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {} ({})",
        answer.status, answer.body
    );
    answer.body["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {}", answer.body))
        .to_string()
}

/// Create an asset whose content is a BUNDLE of `entries`, and return its id.
async fn create_bundle_asset(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    entries: &[(&str, &[u8])],
) -> String {
    let answer = call(
        router,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": case},
            "content": {
                "zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(entries))}
            },
        })),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {} ({})",
        answer.status, answer.body
    );
    answer.body["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {}", answer.body))
        .to_string()
}

/// Assert that `answer` is the modelled 404 refusal carrying `message`, named by the
/// error-type header as well as by the body.
fn assert_not_found(case: &str, message: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected 404, got {} ({})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_header, "ResourceNotFoundException",
        "case {case:?}: expected the error-type header to name the error, got {:?} ({})",
        answer.error_header, answer.body
    );
    assert_eq!(
        answer.error_type, "ResourceNotFoundException",
        "case {case:?}: expected the body to name the error, got {:?} ({})",
        answer.error_type, answer.body
    );
    assert_eq!(
        answer.message(),
        message,
        "case {case:?}: the refusal said {:?}",
        answer.message()
    );
}

/// RULE 1 and 2: an asset that holds exactly one file IS that file, so a delete lands
/// on the file it holds whatever admissible path within the asset the request names —
/// the same resolution `UpdateAssetFile` applies to the same label — answers 200 with
/// an empty body, and takes the asset, which has no content left, with it; afterwards
/// every read of the asset is refused 404, `GetAsset` naming the asset and the
/// identifier the request carried and `ListAssetFiles` stating its own fixed sentence.
/// A value that names no file WITHIN the asset is still read, validated and refused,
/// and leaves the asset as it was
/// ([`a_value_that_names_no_file_within_a_single_file_asset_is_still_refused`]).
#[tokio::test]
async fn deleting_a_file_of_a_single_file_asset_removes_the_asset_whatever_path_it_names() {
    let router = new_router();
    let space = create_space(&router, "single-file-asset-deletion").await;

    // The rows differ along the value the greedy label carries: the path the asset
    // really holds, a sibling of it, one at the asset's own root, a deeper one, one
    // built from the rest of the characters the pattern admits, and one at each
    // published bound of `AssetFilePath`'s length (1 and 512).
    let shortest = "a".repeat(ASSET_FILE_PATH_MIN_LEN);
    let longest = "q".repeat(ASSET_FILE_PATH_MAX_LEN);
    let rows: Vec<(&str, &str)> = vec![
        ("the path the asset holds", HELD_PATH),
        ("a sibling of the held file", "dir/absent.md"),
        ("a path at the asset's root", "absent.md"),
        ("a deeper path", "dir/nested/deeper/absent.bin"),
        ("a path of the pattern's punctuation", "(v1.0)-final_notes.md"),
        ("a path at the length minimum", shortest.as_str()),
        ("a path at the length maximum", longest.as_str()),
    ];

    for (case, path) in &rows {
        let asset = create_single_file_asset(&router, &space, case).await;

        // A READ resolves the label by path alone, so the file is reachable at the
        // path the create stored it under and nowhere else: what the delete below
        // resolves differently is the delete's own rule, not a label that matches
        // anything.
        let before = call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
        if *path == HELD_PATH {
            assert_eq!(
                before.status, 200,
                "case {case:?}: expected 200 reading the stored path, got {} ({})",
                before.status, before.body
            );
            assert_eq!(
                before.body["file"]["path"].as_str(),
                Some(HELD_PATH),
                "case {case:?}: the read reported {:?}",
                before.body["file"]["path"]
            );
        } else {
            assert_not_found(case, &format!("Resource not found: {path}"), &before);
        }

        let deleted = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, path),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: expected 200 from DeleteAssetFile, got {} ({})",
            deleted.status, deleted.body
        );
        assert!(
            deleted.is_empty(),
            "case {case:?}: DeleteAssetFile answered a body: {}",
            deleted.body
        );

        // The asset's content was that one file, so the asset is gone with it.
        let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_not_found(case, &format!("Asset not found: {asset}"), &read);

        // A listing of its files has no asset to list and states so without naming
        // the asset or a version.
        let listed = call(&router, "GET", &asset_files_uri(&space, &asset), None).await;
        assert_not_found(case, ASSET_DOES_NOT_EXIST, &listed);
        assert!(
            !listed.message().contains(asset.as_str()) && !listed.message().contains("version"),
            "case {case:?}: the listing refusal named the asset or a version: {:?}",
            listed.message()
        );

        // The file the asset held is gone too, whichever path the delete named.
        let held = call(
            &router,
            "GET",
            &asset_file_uri(&space, &asset, HELD_PATH),
            None,
        )
        .await;
        assert_not_found(case, &format!("Asset not found: {asset}"), &held);
    }
}

/// RULE 1: the delete READS the `path` it is given — a value the greedy label admits
/// that names no file WITHIN the asset (one starting at a root, or one walking out of
/// it) and a value outside what `AssetFilePath` admits at all are refused 400, and
/// the asset of a single file they named is left exactly as it was.
///
/// A delete that ignored `path` would answer the empty success for every row here.
#[tokio::test]
async fn a_value_that_names_no_file_within_a_single_file_asset_is_still_refused() {
    let router = new_router();
    let space = create_space(&router, "single-file-asset-path-refusals").await;

    // The rows differ along what is wrong with the value: where it starts, where its
    // parent segments sit, a character the pattern does not admit (percent-encoded,
    // so it reaches the label at all), and a length one past the published maximum.
    let too_long = "z".repeat(ASSET_FILE_PATH_MAX_LEN + 1);
    let rows: Vec<(&str, &str)> = vec![
        ("a path that starts at a root", "/escape.md"),
        ("a root path into the asset's own directory", "/dir/held.md"),
        ("a path that walks out of the asset", "../escape.md"),
        ("a path whose interior segment walks out", "dir/../held.md"),
        ("a parent segment alone", ".."),
        ("a path outside the pattern", "notes/bad%40path.md"),
        ("a path one past the length maximum", too_long.as_str()),
    ];

    for (case, path) in &rows {
        let asset = create_single_file_asset(&router, &space, case).await;
        let refused = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, path),
            None,
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: deleting {path:?} answered {} ({})",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type, "ValidationException",
            "case {case:?}: deleting {path:?} answered {:?}",
            refused.error_type
        );

        // Nothing was persisted: the asset is still at the revision it was created
        // at and still holds its one file.
        let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the asset is gone after the refusal: {} ({})",
            read.status, read.body
        );
        assert_eq!(
            read.body["asset"]["version"],
            json!(1),
            "case {case:?}: the asset is at revision {:?} after the refusal",
            read.body["asset"]["version"]
        );
        let held = call(
            &router,
            "GET",
            &asset_file_uri(&space, &asset, HELD_PATH),
            None,
        )
        .await;
        assert_eq!(
            held.status, 200,
            "case {case:?}: the held file answered {} ({}) after the refusal",
            held.status, held.body
        );
    }
}

/// RULE 1: an asset holding a SET of files addresses each of them by its own path,
/// so a delete removes only the file at the path named — the asset and the rest of
/// its files survive — and a path such an asset holds no file at names nothing to
/// delete and is refused as an invalid request.
#[tokio::test]
async fn deleting_a_file_of_a_bundle_asset_removes_only_the_file_the_path_names() {
    let router = new_router();
    let space = create_space(&router, "bundle-asset-deletion").await;

    let entries: [(&str, &[u8]); 3] = [
        (HELD_PATH, b"held"),
        ("dir/beside.md", b"beside"),
        ("top.bin", b"top"),
    ];

    // The rows differ along which of the bundle's files is deleted: a nested one, a
    // sibling of it, and one at the asset's root.
    for (case, deleted_path) in [
        ("a nested file of the bundle", HELD_PATH),
        ("a sibling of the nested file", "dir/beside.md"),
        ("a file at the bundle's root", "top.bin"),
    ] {
        let asset = create_bundle_asset(&router, &space, case, &entries).await;

        let deleted = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, deleted_path),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: expected 200 from DeleteAssetFile, got {} ({})",
            deleted.status, deleted.body
        );

        // The asset survives, at its next revision, holding every other file.
        let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected 200 from GetAsset after the delete, got {} ({})",
            read.status, read.body
        );
        assert_eq!(
            read.body["asset"]["version"],
            json!(2),
            "case {case:?}: the asset is at revision {:?} after the delete",
            read.body["asset"]["version"]
        );
        for (path, _) in &entries {
            let file = call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
            let expected = if *path == deleted_path { 404 } else { 200 };
            assert_eq!(
                file.status, expected,
                "case {case:?}: reading {path:?} answered {} ({}), expected {expected}",
                file.status, file.body
            );
        }

        // A path the asset holds no file at names nothing to delete, so the request
        // is refused and the asset stays at the revision the delete above left it.
        let absent = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, deleted_path),
            None,
        )
        .await;
        assert_eq!(
            absent.status, 400,
            "case {case:?}: deleting {deleted_path:?} again answered {} ({})",
            absent.status, absent.body
        );
        assert_eq!(
            absent.error_type, "ValidationException",
            "case {case:?}: the repeat delete answered {:?}",
            absent.error_type
        );
        let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            read.body["asset"]["version"],
            json!(2),
            "case {case:?}: the refused delete moved the asset to revision {:?}",
            read.body["asset"]["version"]
        );
    }
}

/// RULE 1: how many files an asset holds belongs to its TYPE, so an asset of a type
/// whose item is a BUNDLE addresses each of its files by its own path however its
/// content arrived — a path it holds no file at names nothing to delete, even once
/// only one file is left — and the asset still goes with the last file of a content
/// that was a single file.
#[tokio::test]
async fn a_bundle_type_asset_created_with_one_file_addresses_each_file_by_its_path() {
    let router = new_router();
    let space = create_space(&router, "a-one-file-asset-that-grew").await;
    let case = "an asset of a bundle type created with one file";
    // A BUNDLE type: an asset of it holds a SET of files, so the file plane can add
    // one beside the file the create carried.
    let asset =
        create_single_file_asset_of_type(&router, &space, case, "skill", json!({"name": case}))
            .await;
    let added = "added.md";
    let created = call(
        &router,
        "POST",
        &asset_file_uri(&space, &asset, added),
        Some(json!({"content": {"text": "added"}})),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 from CreateAssetFile, got {} ({})",
        created.status, created.body
    );

    // Two files: a path neither of them sits at names nothing to delete.
    let absent = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &asset, "absent.md"),
        None,
    )
    .await;
    assert_eq!(
        absent.status, 400,
        "case {case:?}: deleting an absent path answered {} ({})",
        absent.status, absent.body
    );
    assert_eq!(
        absent.error_type, "ValidationException",
        "case {case:?}: deleting an absent path answered {:?}",
        absent.error_type
    );

    // The delete of one of them removes that one, and the asset survives.
    let deleted = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &asset, HELD_PATH),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected 200 from DeleteAssetFile, got {} ({})",
        deleted.status, deleted.body
    );
    let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected 200 from GetAsset, got {} ({})",
        read.status, read.body
    );
    let kept = call(&router, "GET", &asset_file_uri(&space, &asset, added), None).await;
    assert_eq!(
        kept.status, 200,
        "case {case:?}: the file beside it answered {} ({})",
        kept.status, kept.body
    );

    // One file is left, and the asset's type still addresses its files by path, so a
    // path it holds no file at is refused.
    let absent = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &asset, "whatever.md"),
        None,
    )
    .await;
    assert_eq!(
        absent.status, 400,
        "case {case:?}: deleting an absent path with one file left answered {} ({})",
        absent.status, absent.body
    );

    // The path of the file it does hold is served, and that file was the whole of a
    // content that arrived as a single file, so the asset goes with it.
    let deleted = call(&router, "DELETE", &asset_file_uri(&space, &asset, added), None).await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected 200 from the last DeleteAssetFile, got {} ({})",
        deleted.status, deleted.body
    );
    let read = call(&router, "GET", &asset_uri(&space, &asset), None).await;
    assert_not_found(case, &format!("Asset not found: {asset}"), &read);
}

/// RULE 2: a file listing reports what one revision of an asset holds, so an
/// `assetId` that names no asset of the space is no asset to list the files of and
/// is refused 404 with that wholly fixed sentence — which names neither the
/// identifier the request carried nor a version.
#[tokio::test]
async fn listing_the_files_of_an_asset_that_is_not_there_states_the_fixed_sentence() {
    let router = new_router();
    let space = create_space(&router, "absent-asset-listing").await;
    // A stored asset, so the refusal is decided from what the space holds rather
    // than from the space being empty.
    let present = create_single_file_asset(&router, &space, "a stored asset").await;

    // The rows differ along the form of the identifier: the shortest one
    // `ResourceId` admits, a digit-only one, one in the form this service mints,
    // each of the pattern's punctuation characters, a mixed-case dotted one, and one
    // at the pattern's maximum length.
    let longest = "z".repeat(RESOURCE_ID_MAX_LEN);
    let absent: Vec<&str> = vec![
        "a",
        "7",
        "asset-00000000-0000-0000-0000-000000000000",
        "_",
        ".",
        "-",
        "Mixed.Case_Asset-42",
        longest.as_str(),
    ];

    for asset in &absent {
        assert_ne!(
            *asset, present,
            "the table must not name the stored asset"
        );
        let listed = call(&router, "GET", &asset_files_uri(&space, asset), None).await;
        assert_not_found(asset, ASSET_DOES_NOT_EXIST, &listed);
        assert!(
            !listed.message().contains(asset) && !listed.message().contains("version"),
            "case {asset:?}: the refusal named the identifier or a version: {:?}",
            listed.message()
        );
    }

    // The asset the space DOES hold is still listed, so the refusals above are a
    // lookup and not a blanket answer.
    let listed = call(&router, "GET", &asset_files_uri(&space, &present), None).await;
    assert_eq!(
        listed.status, 200,
        "the stored asset's listing answered {} ({})",
        listed.status, listed.body
    );
    assert_eq!(
        listed.body["items"][0]["path"].as_str(),
        Some(HELD_PATH),
        "the stored asset's listing reported {:?}",
        listed.body["items"]
    );
}

/// RULE 3: `DeleteAgentSpace` is idempotent and answers 204 No Content with no body,
/// so an `agentSpaceId` that names no space — one never minted, or one already
/// deleted — is answered with that same empty success rather than as a missing
/// resource, while the spaces the store does hold are untouched.
#[tokio::test]
async fn deleting_an_agent_space_answers_the_empty_success_whether_or_not_it_is_there() {
    let router = new_router();
    // A space that stays: nothing below may remove it, so a blanket 204 that deleted
    // the store would fail here.
    let kept = create_space(&router, "a-space-that-stays").await;
    let doomed = create_space(&router, "a-space-to-delete").await;

    // The rows differ along the form of the identifier across the whole of
    // `AgentSpaceId`'s `^[a-zA-Z0-9-]{1,64}$`: the shortest it admits, a digit-only
    // one, a hyphen-only one, a mixed-case hyphenated one, one in the lowercase-UUID
    // form this service mints, one at the pattern's maximum length — and the minted
    // identifier of the space deleted first, so one row carries a value no literal
    // here supplied.
    let longest = "z".repeat(AGENT_SPACE_ID_MAX_LEN);
    let mut rows: Vec<(String, String)> = vec![
        ("the shortest admissible id".to_string(), "a".to_string()),
        ("a digit-only id".to_string(), "7".to_string()),
        ("a hyphen-only id".to_string(), "---".to_string()),
        (
            "a mixed-case hyphenated id".to_string(),
            "Mixed-Case-Agent-Space-42".to_string(),
        ),
        (
            "an id in the minted form".to_string(),
            "00000000-0000-0000-0000-000000000000".to_string(),
        ),
        ("an id at the pattern's bound".to_string(), longest.clone()),
    ];

    // The first delete of a space that IS there, and the repeat of it, answer the
    // same empty success.
    for round in ["the first delete", "the repeat delete"] {
        let answer = call(&router, "DELETE", &format!("/v1/agentspaces/{doomed}"), None).await;
        assert_eq!(
            answer.status, 204,
            "case {round:?}: expected 204 from DeleteAgentSpace, got {} ({})",
            answer.status, answer.body
        );
        assert!(
            answer.is_empty(),
            "case {round:?}: DeleteAgentSpace answered a body: {}",
            answer.body
        );
        // It really is gone: the read of it is refused.
        let read = call(&router, "GET", &format!("/v1/agentspaces/{doomed}"), None).await;
        assert_eq!(
            read.status, 404,
            "case {round:?}: the deleted space is still readable: {} ({})",
            read.status, read.body
        );
    }
    rows.push(("the id of the deleted space".to_string(), doomed.clone()));

    for (case, agent_space_id) in &rows {
        assert_ne!(
            *agent_space_id, kept,
            "the table must not name the space that stays"
        );
        let answer = call(
            &router,
            "DELETE",
            &format!("/v1/agentspaces/{agent_space_id}"),
            None,
        )
        .await;
        assert_eq!(
            answer.status, 204,
            "case {case:?}: expected 204 for {agent_space_id:?}, got {} ({})",
            answer.status, answer.body
        );
        assert!(
            answer.is_empty(),
            "case {case:?}: the delete answered a body: {}",
            answer.body
        );
        assert_eq!(
            answer.error_header, "",
            "case {case:?}: the delete named an error: {:?}",
            answer.error_header
        );
    }

    // One character past what the pattern admits never reaches the store, so it is a
    // validation refusal rather than the empty success.
    let too_long = "z".repeat(AGENT_SPACE_ID_MAX_LEN + 1);
    let refused = call(&router, "DELETE", &format!("/v1/agentspaces/{too_long}"), None).await;
    assert_eq!(
        refused.status, 400,
        "an id past the pattern bound answered {} ({})",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type, "ValidationException",
        "an id past the pattern bound answered {:?}",
        refused.error_type
    );

    // The space that was never named by a delete is still served, so none of the
    // empty successes above touched the store.
    let read = call(&router, "GET", &format!("/v1/agentspaces/{kept}"), None).await;
    assert_eq!(
        read.status, 200,
        "the surviving space answered {} ({})",
        read.status, read.body
    );
}

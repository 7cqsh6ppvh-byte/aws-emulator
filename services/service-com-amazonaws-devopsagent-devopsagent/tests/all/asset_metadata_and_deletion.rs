// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what an asset's `metadata` document carries, how an
//! asset of one file refuses a second one, and what `DeleteAsset` removes.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    ASSET_STATUS_ACTIVE, ASSET_TYPE_RULES, MAX_ASSET_FILE_PATH_LEN,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which
/// is how the router resolves which service claims a request. Signature
/// verification is switched off for these tests, so the signature is a placeholder.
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

fn create_asset_uri(space: &str) -> String {
    format!("/asset/agent-space/{space}/assets")
}

fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files/{path}")
}

/// A zip archive carrying `entries`, built with the same crate the handler reads
/// one with.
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

/// The document `described` with `field` set to `value` where it names none: the
/// expectation the rule under test states, written out independently of the
/// handler's own helper.
fn completed_with(described: Option<&Value>, field: &str, value: &str) -> Value {
    let mut members: Map<String, Value> = match described {
        Some(Value::Object(members)) => members.clone(),
        Some(other) => return other.clone(),
        None => Map::new(),
    };
    members
        .entry(field.to_string())
        .or_insert_with(|| json!(value));
    Value::Object(members)
}

/// The metadata a create of an asset of `asset_type` must describe the item with,
/// each member its type requires set to `value`.
///
/// Source: this service's own asset type table (`ASSET_TYPE_RULES` in
/// `src/state.rs`), whose `required_metadata` names those members.
fn required_metadata_for(asset_type: &str, value: &str) -> Value {
    let members: Map<String, Value> = ASSET_TYPE_RULES
        .iter()
        .find(|rule| rule.asset_type == asset_type)
        .map(|rule| rule.required_metadata)
        .unwrap_or_default()
        .iter()
        .map(|field| ((*field).to_string(), json!(value)))
        .collect();
    Value::Object(members)
}

/// The members of `described` the service STORES for an asset of `asset_type`:
/// the ones the type's own item schema defines, or every member for a type this
/// service models no item schema for.
///
/// Source: this service's own asset type table (`ASSET_TYPE_RULES` in
/// `src/state.rs`), whose `described_metadata` is that schema.
fn stored_for_type(asset_type: &str, described: Option<&Value>) -> Option<Value> {
    let described = described?;
    let Some(rule) = ASSET_TYPE_RULES
        .iter()
        .find(|rule| rule.asset_type == asset_type)
    else {
        return Some(described.clone());
    };
    let Some(members) = described.as_object() else {
        return Some(described.clone());
    };
    Some(Value::Object(
        members
            .iter()
            .filter(|(field, _)| rule.described_metadata.contains(&field.as_str()))
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect(),
    ))
}

/// RULE: the `metadata` document this service serves for an asset carries the
/// members its asset TYPE describes an item by — a member the type's own schema
/// does not define is not stored — completed with the member the SERVICE
/// maintains, the asset's lifecycle state under `status`; for a type this service
/// models no item schema for, every member the caller described is stored and one
/// of them is never replaced.
#[tokio::test]
async fn served_asset_metadata_carries_the_lifecycle_state() {
    // The rows differ along what the rule generalises over: whether a metadata
    // document was described at all, how many members it carries, the types of
    // their values (string, number, boolean, list, nested document), whether the
    // type's own schema defines the members described, and whether the caller
    // described the service's own member themselves.
    let cases: Vec<(&str, &str, Option<Value>)> = vec![
        ("no metadata described", "runbook", None),
        ("an empty set of members", "runbook", Some(json!({}))),
        (
            "one described member",
            "skill",
            Some(json!({"name": "deploy-helper"})),
        ),
        (
            "several members of several types",
            "artifact",
            Some(json!({
                "title": "release notes",
                "revision": 7,
                "draft": false,
                "tags": ["a", "b"],
                "limits": {"retries": 3},
            })),
        ),
        (
            "a member the type's schema does not define",
            "artifact",
            Some(json!({"title": "service owners", "description": "who answers"})),
        ),
        (
            "every member the type's schema defines",
            "skill",
            Some(json!({"name": "deploy", "agent_types": ["GENERIC"]})),
        ),
        (
            "the caller describes the service's own member",
            "artifact",
            Some(json!({"title": "owned", "status": "DRAFT"})),
        ),
        (
            "the service's own member, on a type with no schema",
            "runbook",
            Some(json!({"step": "one", "status": "DRAFT"})),
        ),
    ];

    let router = new_router();
    let space = create_space(&router, "asset-metadata-space").await;

    for (case, asset_type, described) in &cases {
        let mut request = json!({
            "assetType": asset_type,
            "content": {"file": {"path": "doc.md", "body": {"text": "# doc"}}},
        });
        if let Some(described) = described {
            request["metadata"] = described.clone();
        }

        let (status, created) =
            call(&router, "POST", &create_asset_uri(&space), Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let expected = completed_with(
            stored_for_type(asset_type, described.as_ref()).as_ref(),
            "status",
            ASSET_STATUS_ACTIVE,
        );
        assert_eq!(
            created["asset"]["metadata"], expected,
            "case {case:?}: CreateAsset served metadata {:?}, expected {expected:?}",
            created["asset"]["metadata"]
        );

        // READ BACK: the same document comes off a read of the stored asset, so
        // the create and the read cannot disagree about it.
        let asset_id = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"));
        let (status, fetched) = call(&router, "GET", &asset_uri(&space, asset_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {fetched}"
        );
        assert_eq!(
            fetched["asset"]["metadata"], expected,
            "case {case:?}: GetAsset served metadata {:?}, expected {expected:?}",
            fetched["asset"]["metadata"]
        );
    }
}

/// RULE: how many files an asset holds follows from its asset TYPE — an asset
/// whose content IS one file holds exactly that file when its type is one whose
/// item is a single document, so creating another file in it is refused with HTTP
/// 400 `ValidationException` reporting how many files an asset of that TYPE
/// supports and the operation that replaces the one it holds, while a type whose
/// item is a set of files, and a type this service knows no rule for, take the
/// created file.
#[tokio::test]
async fn whether_another_file_can_be_created_follows_the_asset_type() {
    let router = new_router();
    let space = create_space(&router, "one-file-message-space").await;

    // The rows differ along the asset type the refusal is parameterised on —
    // including every type this service enforces a metadata rule for, and one it
    // knows no rule for — and along the path and body of the file the asset holds
    // and of the one the create names. Whether an item of a type is one document
    // or a set of files comes from this service's own asset type table
    // (`ASSET_TYPE_RULES` in `src/state.rs`); a type with no entry there holds no
    // fewer files than the service does.
    let described: Vec<(&str, Value, bool)> = vec![
        ("skill", json!({"name": "a skill"}), false),
        ("artifact", json!({"title": "an artifact"}), true),
        ("attachment", json!({"filename": "an attachment"}), true),
        ("runbook", json!({}), false),
    ];
    // Every type this service enforces a metadata rule for is covered above.
    for rule in ASSET_TYPE_RULES {
        assert!(
            described.iter().any(|(name, ..)| *name == rule.asset_type),
            "asset type {:?} has a rule but no case",
            rule.asset_type
        );
    }

    for (asset_type, metadata, holds_one_file) in &described {
        for (existing, body) in [
            ("only.md", json!({"text": "only"})),
            ("dir/only.bin", json!({"bytes": "AAECAw=="})),
        ] {
            let (status, created) = call(
                &router,
                "POST",
                &create_asset_uri(&space),
                Some(json!({
                    "assetType": asset_type,
                    "metadata": metadata,
                    "content": {"file": {"path": existing, "body": body}},
                })),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {asset_type:?}/{existing:?}: expected 201 from CreateAsset, got {status}: {created}"
            );
            let asset = created["asset"]["assetId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {asset_type:?}: no assetId in {created}"))
                .to_string();

            for added in ["added.md", "dir/added.bin"] {
                let (status, answer) = call(
                    &router,
                    "POST",
                    &asset_file_uri(&space, &asset, added),
                    Some(json!({"content": {"text": "added"}})),
                )
                .await;
                if !holds_one_file {
                    assert_eq!(
                        status, 201,
                        "case {asset_type:?} adding {added:?}: expected 201, got {status}: {answer}"
                    );
                    continue;
                }
                assert_eq!(
                    status, 400,
                    "case {asset_type:?} adding {added:?}: expected 400, got {status}: {answer}"
                );
                assert_eq!(
                    error_code(&answer),
                    "ValidationException",
                    "case {asset_type:?} adding {added:?}: refusal answered {:?}",
                    error_code(&answer)
                );
                assert_eq!(
                    error_message(&answer),
                    format!(
                        "Assets of type '{asset_type}' support only one file. \
                         Use UpdateAssetFile to replace the existing file."
                    ),
                    "case {asset_type:?} adding {added:?}: message was {:?}",
                    error_message(&answer)
                );
            }

            // The file the asset was created with is still readable either way, and
            // the path the create named holds a file only where the create was taken.
            let (status, held) =
                call(&router, "GET", &asset_file_uri(&space, &asset, existing), None).await;
            assert_eq!(
                status, 200,
                "case {asset_type:?}: expected 200 reading {existing:?}, got {status}: {held}"
            );
            let (status, added) =
                call(&router, "GET", &asset_file_uri(&space, &asset, "added.md"), None).await;
            let expected_status = if *holds_one_file { 404 } else { 200 };
            assert_eq!(
                status, expected_status,
                "case {asset_type:?}: reading the added path answered {status}, not {expected_status}: {added}"
            );
        }
    }
}

/// RULE: `DeleteAsset` removes the asset and all its files, so every later read of
/// the asset or of a file of it reports the asset as missing — HTTP 404
/// `ResourceNotFoundException` naming the requested `assetId` — and a delete of an
/// asset that is not there reports the same.
#[tokio::test]
async fn deleted_asset_and_its_files_are_gone() {
    // The rows differ along the content the asset was created from (a single file,
    // a bundle of several entries, an import that materialises none) and so along
    // how many files the delete takes with it.
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "single file",
            json!({"file": {"path": "only.md", "body": {"text": "only"}}}),
            vec!["only.md"],
        ),
        (
            "bundle of several entries",
            json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("one.md", b"one"),
                        ("dir/two.bin", b"two"),
                    ]))
                }
            }),
            vec!["one.md", "dir/two.bin"],
        ),
        (
            "source url import, no files materialised",
            json!({"sourceUrl": {"url": "https://example.com/bundle.zip"}}),
            vec![],
        ),
    ];

    let router = new_router();
    let space = create_space(&router, "asset-deletion-space").await;

    for (case, content, files) in &cases {
        let (status, created) = call(
            &router,
            "POST",
            &create_asset_uri(&space),
            Some(json!({
                "assetType": "artifact",
                "metadata": {"title": case},
                "content": content,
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

        // The asset and each of its files are readable before the delete, so what
        // the delete changes is observable.
        let (status, before) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset before the delete, got {status}: {before}"
        );
        for path in files {
            let (status, file) =
                call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 reading {path:?} before the delete, got {status}: {file}"
            );
        }

        let (status, deleted) = call(&router, "DELETE", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DeleteAsset, got {status}: {deleted}"
        );

        // The asset is gone: the read that served it answers that it is missing,
        // naming the id the request carried.
        let (status, missing) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 from GetAsset after the delete, got {status}: {missing}"
        );
        assert_eq!(
            error_code(&missing),
            "ResourceNotFoundException",
            "case {case:?}: read refusal answered {:?}",
            error_code(&missing)
        );
        assert_eq!(
            error_message(&missing),
            format!("Asset not found: {asset}"),
            "case {case:?}: read refusal said {:?}",
            error_message(&missing)
        );

        // Its files went with it, so a read of one reports the asset as missing
        // rather than the file.
        for path in files {
            let (status, gone) =
                call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404 reading {path:?} after the delete, got {status}: {gone}"
            );
            assert_eq!(
                error_message(&gone),
                format!("Asset not found: {asset}"),
                "case {case:?}: reading {path:?} said {:?}",
                error_message(&gone)
            );
        }

        // A second delete of the same asset finds nothing to delete, and so does a
        // delete of an id that never named one.
        for (what, target) in [
            ("the deleted asset", asset.as_str()),
            ("an unknown id", "asset-ffffffffffffffff"),
        ] {
            let (status, again) = call(&router, "DELETE", &asset_uri(&space, target), None).await;
            assert_eq!(
                status, 404,
                "case {case:?}: deleting {what} answered {status}: {again}"
            );
            assert_eq!(
                error_code(&again),
                "ResourceNotFoundException",
                "case {case:?}: deleting {what} answered {:?}",
                error_code(&again)
            );
            assert_eq!(
                error_message(&again),
                format!("Asset not found: {target}"),
                "case {case:?}: deleting {what} said {:?}",
                error_message(&again)
            );
        }
    }

    // An agent space the caller cannot reach is refused before anything inside it
    // is looked up, so a delete in one reports no asset at all.
    let (status, denied) = call(
        &router,
        "DELETE",
        &asset_uri("agentspace-ffffffffffffffff", "asset-ffffffffffffffff"),
        None,
    )
    .await;
    assert_eq!(
        status, 403,
        "deleting in an unreachable space answered {status}: {denied}"
    );
    assert_eq!(
        error_code(&denied),
        "AccessDeniedException",
        "deleting in an unreachable space answered {:?}",
        error_code(&denied)
    );
}

/// One file deletion: the asset it is made in, the file it removes, and what the
/// asset looks like afterwards.
struct FileDeletion {
    case: &'static str,
    /// The asset's type, which is what settles how many files it holds.
    asset_type: &'static str,
    /// The content the asset is created from.
    content: Value,
    /// The path deleted.
    deleted_path: &'static str,
    /// The paths the asset still holds afterwards.
    kept: Vec<&'static str>,
    /// Whether the asset is still there once that file is gone.
    asset_survives: bool,
}

/// RULE: `DeleteAssetFile` removes one file from an asset's content, which moves
/// the asset to its next revision; an asset of a single-document TYPE holds exactly
/// one file and IS that file, so deleting it takes the asset with it and every
/// later read of the asset reports it as missing, while an asset of a bundle type
/// survives the deletion of any of its files.
#[tokio::test]
async fn deleting_a_file_removes_it_and_takes_a_one_file_asset_with_it() {
    let router = new_router();
    let space = create_space(&router, "file-deletion-space").await;

    // The rows differ along the asset's TYPE — which is what settles how many files
    // an asset holds, and so whether it survives the deletion of the named file —
    // along the member of `AssetContent` its content arrived in
    // (`smithy_query(query="shape", shape="AssetContent")`: a single `file`, a `zip`
    // bundle), and along the path and body of the file deleted.
    let cases: Vec<FileDeletion> = vec![
        FileDeletion {
            case: "the one file an asset of a single-document type holds",
            asset_type: "artifact",
            content: json!({"file": {"path": "only.md", "body": {"text": "only"}}}),
            deleted_path: "only.md",
            kept: vec![],
            asset_survives: false,
        },
        FileDeletion {
            case: "the one binary file of a single-document type, at a nested path",
            asset_type: "attachment",
            content: json!({"file": {"path": "dir/only.bin", "body": {"bytes": "AAECAw=="}}}),
            deleted_path: "dir/only.bin",
            kept: vec![],
            asset_survives: false,
        },
        FileDeletion {
            case: "one file of a bundle of several",
            asset_type: "skill",
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("one.md", b"one"),
                        ("dir/two.bin", b"two"),
                    ]))
                }
            }),
            deleted_path: "one.md",
            kept: vec!["dir/two.bin"],
            asset_survives: true,
        },
        FileDeletion {
            case: "the last file of a bundle of one",
            asset_type: "skill",
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(
                        zip_bundle(&[("single.md", b"single")]),
                    )
                }
            }),
            deleted_path: "single.md",
            kept: vec![],
            asset_survives: true,
        },
    ];

    for row in &cases {
        let (case, asset_type, deleted_path, kept, asset_survives) = (
            row.case,
            row.asset_type,
            row.deleted_path,
            &row.kept,
            row.asset_survives,
        );
        let content = &row.content;
        let (status, created) = call(
            &router,
            "POST",
            &create_asset_uri(&space),
            Some(json!({
                "assetType": asset_type,
                "metadata": required_metadata_for(asset_type, case),
                "content": content,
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

        let (status, deleted) = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, deleted_path),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DeleteAssetFile, got {status}: {deleted}"
        );

        let (status, read_asset) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        if asset_survives {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAsset after the delete, got {status}: {read_asset}"
            );
            // The asset's content changed, so it is at its next revision.
            assert_eq!(
                read_asset["asset"]["version"],
                json!(2),
                "case {case:?}: the asset is at revision {:?} after the delete",
                read_asset["asset"]["version"]
            );
            // The deleted file is gone from the revision the asset is now at, and
            // every other file of it is untouched.
            let (status, gone) = call(
                &router,
                "GET",
                &asset_file_uri(&space, &asset, deleted_path),
                None,
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404 reading {deleted_path:?}, got {status}: {gone}"
            );
            assert_eq!(
                error_message(&gone),
                format!("Resource not found: {deleted_path}"),
                "case {case:?}: read refusal said {:?}",
                error_message(&gone)
            );
            for path in kept {
                let (status, held) =
                    call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200 reading {path:?}, got {status}: {held}"
                );
            }
            // A revision is a snapshot, so the content the previous revision held —
            // the deleted file included — is still readable at that version.
            let (status, before) = call(
                &router,
                "GET",
                &format!(
                    "{}?assetVersion=1",
                    asset_file_uri(&space, &asset, deleted_path)
                ),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 reading revision 1 of {deleted_path:?}, got {status}: {before}"
            );
            // A repeat deletes nothing a second time: the path now names no file of
            // the asset, so it is refused as an invalid request.
            let (status, again) = call(
                &router,
                "DELETE",
                &asset_file_uri(&space, &asset, deleted_path),
                None,
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: deleting {deleted_path:?} again answered {status}: {again}"
            );
            assert_eq!(
                error_code(&again),
                "ValidationException",
                "case {case:?}: the second delete answered {:?}",
                error_code(&again)
            );
        } else {
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404 from GetAsset after the delete, got {status}: {read_asset}"
            );
            assert_eq!(
                error_code(&read_asset),
                "ResourceNotFoundException",
                "case {case:?}: read refusal answered {:?}",
                error_code(&read_asset)
            );
            assert_eq!(
                error_message(&read_asset),
                format!("Asset not found: {asset}"),
                "case {case:?}: read refusal said {:?}",
                error_message(&read_asset)
            );
            // The asset is gone, so a further delete in it reports the asset, not
            // the file.
            let (status, again) = call(
                &router,
                "DELETE",
                &asset_file_uri(&space, &asset, deleted_path),
                None,
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: deleting {deleted_path:?} again answered {status}: {again}"
            );
            assert_eq!(
                error_message(&again),
                format!("Asset not found: {asset}"),
                "case {case:?}: the second delete said {:?}",
                error_message(&again)
            );
        }
    }

    // A path that names no file of the asset is invalid, whatever the asset holds,
    // and an agent space the caller cannot reach is refused before anything inside
    // it is looked up.
    let (status, created) = call(
        &router,
        "POST",
        &create_asset_uri(&space),
        Some(json!({
            "assetType": "artifact",
            "metadata": {"title": "refusals"},
            "content": {
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(
                        zip_bundle(&[("kept.md", b"kept")]),
                    )
                }
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "refusals: expected 201 from CreateAsset, got {status}: {created}"
    );
    let asset = created["asset"]["assetId"]
        .as_str()
        .expect("no assetId from CreateAsset")
        .to_string();

    for (case, path, expected_status, expected_code) in [
        (
            "a path the asset holds no file at",
            "absent.md",
            400,
            "ValidationException",
        ),
        (
            "a path that walks out of the asset",
            "../escape.md",
            400,
            "ValidationException",
        ),
    ] {
        let (status, refused) = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, path),
            None,
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            expected_code,
            "case {case:?}: refusal answered {:?}",
            error_code(&refused)
        );
    }

    let (status, missing_asset) = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, "asset-ffffffffffffffff", "kept.md"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "deleting a file of an asset that is not there answered {status}: {missing_asset}"
    );
    assert_eq!(
        error_message(&missing_asset),
        "Asset not found: asset-ffffffffffffffff",
        "deleting a file of an absent asset said {:?}",
        error_message(&missing_asset)
    );

    let (status, denied) = call(
        &router,
        "DELETE",
        &asset_file_uri("agentspace-ffffffffffffffff", &asset, "kept.md"),
        None,
    )
    .await;
    assert_eq!(
        status, 403,
        "deleting a file in an unreachable space answered {status}: {denied}"
    );
    assert_eq!(
        error_code(&denied),
        "AccessDeniedException",
        "deleting a file in an unreachable space answered {:?}",
        error_code(&denied)
    );

    // The file the refusals named is still there, so nothing they refused was
    // persisted.
    let (status, kept) = call(
        &router,
        "GET",
        &asset_file_uri(&space, &asset, "kept.md"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "refusals: expected 200 reading kept.md, got {status}: {kept}"
    );
}

/// The path of the one file the assets of
/// [`deleting_a_file_refuses_every_path_that_names_no_file_of_the_asset`] hold.
const HELD_FILE_PATH: &str = "dir/held.md";

/// RULE: the file a delete names is named relative to the asset's own root, so a
/// value the greedy `{path+}` label admits that cannot name a file of the asset —
/// one starting at a root, or one walking out of it through a parent segment — is
/// refused as an invalid `path` reporting that member, a path of an admissible form
/// an asset holding a SET of files holds no file at reports no such file, and
/// neither refusal moves the asset to another revision or touches the files it
/// holds. What a delete removes from an asset whose content IS one file, whichever
/// path within the asset it names, is pinned by
/// `agent_space_and_asset_file_deletion`.
#[tokio::test]
async fn deleting_a_file_refuses_every_path_that_names_no_file_of_the_asset() {
    let router = new_router();
    let space = create_space(&router, "file-delete-refusal-space").await;

    // The rows differ along the form of the value the label carries: where it
    // starts, how deep it is, and where its parent segments sit. Each is built only
    // from characters `AssetFilePath` admits (`smithy_query(query="shape",
    // shape="AssetFilePath")`: `^[a-zA-Z0-9_./ ()-]+$`, 1..512), so every row
    // reaches the handler rather than the framework's own member validation.
    let escaping: Vec<(&str, &str)> = vec![
        ("a path that starts at a root", "/escape.md"),
        ("a root path into the asset's own directory", "/dir/held.md"),
        ("a path that walks out of the asset", "../escape.md"),
        (
            "a path that walks out of a subdirectory of the asset",
            "dir/../../escape.md",
        ),
        ("a path whose interior segment walks out", "dir/../held.md"),
        ("a parent segment alone", ".."),
        ("a path whose last segment walks out", "dir/.."),
        (
            "a path that walks out and back into the asset",
            "dir/../dir/held.md",
        ),
    ];

    for (case, path) in &escaping {
        let asset = create_one_file_asset(&router, &space, case).await;
        let (status, refused) = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, path),
            None,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: deleting {path:?} answered {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: deleting {path:?} answered {:?}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            format!("{path} does not name a file of the asset"),
            "case {case:?}: deleting {path:?} said {:?}",
            error_message(&refused)
        );
        // The refusal reports the member it is about.
        assert_eq!(
            refused["fieldList"][0]["path"].as_str(),
            Some("path"),
            "case {case:?}: deleting {path:?} reported fieldList {:?}",
            refused["fieldList"]
        );

        assert_asset_untouched(&router, &space, &asset, case).await;
    }

    // A path of an admissible form that the asset holds no file at names nothing to
    // delete, so the delete refuses the request as invalid — the same refusal class
    // as a path that could name no file of any asset, worded with the fact it
    // states. Each row's asset holds a SET of files, which is what addresses a file
    // of it by its own path. The rows differ along the form of the absent path: a
    // sibling of the held file, a file at the asset's root, a deeper path, one built
    // from the rest of the characters the pattern admits, the held path under another
    // directory, and the held path at the length bound.
    let longest = format!("{}.md", "z".repeat(MAX_ASSET_FILE_PATH_LEN - 3));
    let absent: Vec<(&str, &str)> = vec![
        ("a sibling of the held file", "dir/absent.md"),
        ("a file at the asset's root", "absent.md"),
        ("a deeper path", "dir/nested/deeper/absent.bin"),
        (
            "a path of the pattern's punctuation",
            "(archive)-v1.0_final.md",
        ),
        ("the held file under another directory", "other/held.md"),
        ("a path at the length bound", longest.as_str()),
    ];

    for (case, path) in &absent {
        let asset = create_bundle_asset(&router, &space, case).await;
        let (status, refused) = call(
            &router,
            "DELETE",
            &asset_file_uri(&space, &asset, path),
            None,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: deleting {path:?} answered {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: deleting {path:?} answered {:?}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            format!("Path '{path}' not found in the asset for DELETE"),
            "case {case:?}: deleting {path:?} said {:?}",
            error_message(&refused)
        );

        assert_asset_untouched(&router, &space, &asset, case).await;
    }

    // The same path on an asset whose content IS one file is the other side of the
    // rule, and the contrast is what the rows above are about: such an asset holds
    // exactly one file WITHIN it, so a path within it resolves to that file, the
    // delete serves it, and the asset goes with the content. Pinned in full by
    // `agent_space_and_asset_file_deletion`; kept here so the rows above cannot be
    // read as a refusal that holds whatever the asset's content is.
    let (case, path) = absent[0];
    let one_file = create_one_file_asset(&router, &space, case).await;
    let (status, served) = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &one_file, path),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: deleting {path:?} on an asset of one file answered {status}: {served}"
    );
    let (status, gone) = call(&router, "GET", &asset_uri(&space, &one_file), None).await;
    assert_eq!(
        status, 404,
        "case {case:?}: the asset of one file is still readable: {status} {gone}"
    );

    // The path the asset really holds is served, so what the rows above refuse is
    // the path they name and not the delete itself.
    let asset = create_bundle_asset(&router, &space, "the held path").await;
    let (status, deleted) = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &asset, HELD_FILE_PATH),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "deleting {HELD_FILE_PATH:?} answered {status}: {deleted}"
    );
}

/// Create an asset whose content is the single file at [`HELD_FILE_PATH`] and
/// return its id.
async fn create_one_file_asset(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &create_asset_uri(space),
        Some(json!({
            "assetType": "artifact",
            "metadata": {"title": case},
            "content": {"file": {"path": HELD_FILE_PATH, "body": {"text": "held"}}},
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

/// Create an asset whose content is a BUNDLE holding [`HELD_FILE_PATH`] beside one
/// more file, and return its id.
///
/// Such an asset holds a SET of files, so each of them is addressed by its own
/// path — which is what makes a path it holds no file at name nothing to delete.
async fn create_bundle_asset(router: &MultiServiceRouter, space: &str, case: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &create_asset_uri(space),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": case},
            "content": {
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        (HELD_FILE_PATH, b"held"),
                        ("dir/beside.md", b"beside"),
                    ]))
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

/// Assert that the asset is still at the revision it was created at and still
/// holds its one file: a refused delete persists nothing.
async fn assert_asset_untouched(router: &MultiServiceRouter, space: &str, asset: &str, case: &str) {
    let (status, read) = call(router, "GET", &asset_uri(space, asset), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAsset after the refusal, got {status}: {read}"
    );
    assert_eq!(
        read["asset"]["version"],
        json!(1),
        "case {case:?}: the asset is at revision {:?} after the refusal",
        read["asset"]["version"]
    );
    let (status, held) = call(
        router,
        "GET",
        &asset_file_uri(space, asset, HELD_FILE_PATH),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 reading {HELD_FILE_PATH:?} after the refusal, got {status}: {held}"
    );
    assert_eq!(
        held["file"]["path"].as_str(),
        Some(HELD_FILE_PATH),
        "case {case:?}: the held file reads back as {:?}",
        held["file"]["path"]
    );
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what an asset's TYPE settles about it: how many files
//! an asset of that type holds — and so what a write to a path it holds no file at
//! does — and what a create has to describe when the content itself is a bundle
//! that already describes the item.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    ASSET_TYPE_RULES, SKILL_BUNDLE_ENTRY_POINT,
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

/// The `CreateAsset` URI for one agent space.
fn assets_uri(space: &str) -> String {
    format!("/asset/agent-space/{space}/assets")
}

/// The `GetAsset` URI for one asset.
fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

/// The file-plane URI for one file of one asset, with `wire_path` already in the
/// form the greedy `{path+}` label carries it in.
fn asset_file_uri(space: &str, asset: &str, wire_path: &str) -> String {
    format!("{}/files/{wire_path}", asset_uri(space, asset))
}

/// The `ListAssetFiles` URI for one asset, at the revision `version` names.
fn files_uri(space: &str, asset: &str, version: Option<i64>) -> String {
    match version {
        Some(version) => format!(
            "{}/files?assetVersion={version}",
            asset_uri(space, asset)
        ),
        None => format!("{}/files", asset_uri(space, asset)),
    }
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

/// The `zip` content member of a create carrying `entries`.
fn zip_content(entries: &[(&str, &[u8])]) -> Value {
    json!({"zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(entries))}})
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

/// The paths a listing reports, in the order it served them.
fn listed_paths(case: &str, body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no items list in {body}"))
        .iter()
        .map(|item| {
            item["path"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no path in {item}"))
                .to_string()
        })
        .collect()
}

/// Create an asset of `asset_type` holding one file at `path`, and return its id.
async fn create_one_file_asset(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    asset_type: &str,
    path: &str,
    text: &str,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": asset_type,
            "metadata": required_metadata_for(asset_type, case),
            "content": {"file": {"path": path, "body": {"text": text}}},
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

/// One write of a file under a path the asset holds no file at.
struct Move {
    case: &'static str,
    /// The path the asset is created holding.
    from: &'static str,
    /// The path written, in its WIRE (URI) form.
    to_wire: &'static str,
    /// The same path as the service stores it.
    to_stored: &'static str,
    /// The body the write names, or `None` when it names none at all.
    content: Option<Value>,
    /// The content the file holds afterwards, as the response reports it.
    expected_content: Value,
}

/// RULE: an asset of a single-document TYPE holds exactly one file, so a write
/// under a path it holds no file at REPLACES that file at the asset's next revision
/// — the write answering the file at the path it named — while the revision the
/// asset left keeps the path and content it was read with.
#[tokio::test]
async fn a_write_to_a_new_path_replaces_the_one_file_such_an_asset_holds() {
    let router = new_router();
    let space = create_space(&router, "asset-file-moves").await;

    // The rows differ along what the rule generalises over: the shape of the path
    // written (flat, nested, deeper than the one replaced, percent-encoded space
    // and parens), the body variant the write carries, and whether it names a body
    // at all.
    let rows: Vec<Move> = vec![
        Move {
            case: "a flat path for a flat path",
            from: "original.json",
            to_wire: "renamed.json",
            to_stored: "renamed.json",
            content: Some(json!({"text": "{\"rev\": \"second\"}"})),
            expected_content: json!({"text": "{\"rev\": \"second\"}"}),
        },
        Move {
            case: "a nested path for a flat one",
            from: "original.json",
            to_wire: "archive/renamed.json",
            to_stored: "archive/renamed.json",
            content: Some(json!({"text": "moved under a directory"})),
            expected_content: json!({"text": "moved under a directory"}),
        },
        Move {
            case: "a flat path for a nested one",
            from: "dir/original.md",
            to_wire: "surfaced.md",
            to_stored: "surfaced.md",
            content: Some(json!({"text": "surfaced"})),
            expected_content: json!({"text": "surfaced"}),
        },
        Move {
            case: "bytes content under a percent-encoded path",
            from: "original.bin",
            to_wire: "notes/release%20(2).bin",
            to_stored: "notes/release (2).bin",
            content: Some(json!({"bytes": "AAECAw=="})),
            expected_content: json!({"bytes": "AAECAw=="}),
        },
        Move {
            case: "no content at all, so the content moves with the file",
            from: "original.md",
            to_wire: "moved.md",
            to_stored: "moved.md",
            content: None,
            // The write names no body, so the file carries the one the replaced
            // file held — the text the asset was created with.
            expected_content: json!({"text": "as created"}),
        },
    ];

    // Every type this service models a single-document item for takes every row, so
    // the rule is asserted per type rather than on one of them.
    let one_file_types: Vec<&str> = ASSET_TYPE_RULES
        .iter()
        .filter(|rule| rule.holds_one_file)
        .map(|rule| rule.asset_type)
        .collect();
    assert!(
        !one_file_types.is_empty(),
        "setup: this service models no single-document asset type"
    );

    for asset_type in &one_file_types {
        for row in &rows {
            let case = format!("{} as {asset_type}", row.case);
            let asset = create_one_file_asset(
                &router,
                &space,
                &case,
                asset_type,
                row.from,
                "as created",
            )
            .await;

            let body = match &row.content {
                Some(content) => Some(json!({"content": content})),
                None => Some(json!({})),
            };
            let (status, written) = call(
                &router,
                "PATCH",
                &asset_file_uri(&space, &asset, row.to_wire),
                body,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {written}"
            );
            assert_eq!(
                written["file"]["path"],
                json!(row.to_stored),
                "case {case:?}: the write reports the path {:?}",
                written["file"]["path"]
            );
            assert_eq!(
                written["file"]["content"], row.expected_content,
                "case {case:?}: the write reports the content {:?}",
                written["file"]["content"]
            );
            assert_eq!(
                written["file"]["version"],
                json!(2),
                "case {case:?}: the write reports revision {:?}",
                written["file"]["version"]
            );

            // The asset moved to that revision, and the latest listing holds the
            // path written and nothing else: the one file such an asset holds was
            // REPLACED, not added to.
            let (status, read_asset) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAsset, got {status}: {read_asset}"
            );
            assert_eq!(
                read_asset["asset"]["version"],
                json!(2),
                "case {case:?}: GetAsset reports revision {:?}",
                read_asset["asset"]["version"]
            );
            let latest = call(&router, "GET", &files_uri(&space, &asset, None), None).await;
            assert_eq!(
                latest.0, 200,
                "case {case:?}: expected 200 from ListAssetFiles, got {}: {}",
                latest.0, latest.1
            );
            assert_eq!(
                listed_paths(&case, &latest.1),
                vec![row.to_stored.to_string()],
                "case {case:?}: the latest revision lists {:?}",
                listed_paths(&case, &latest.1)
            );

            // ROUND TRIP: the written file reads back exactly as the write reported
            // it, and the revision the asset left still lists and serves the file
            // at the path it held.
            let (status, read_file) = call(
                &router,
                "GET",
                &asset_file_uri(&space, &asset, row.to_wire),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAssetFile, got {status}: {read_file}"
            );
            assert_eq!(
                read_file["file"], written["file"],
                "case {case:?}: the read reports {:?}, not what the write stored",
                read_file["file"]
            );
            let before = call(&router, "GET", &files_uri(&space, &asset, Some(1)), None).await;
            assert_eq!(
                before.0, 200,
                "case {case:?}: expected 200 listing revision 1, got {}: {}",
                before.0, before.1
            );
            assert_eq!(
                listed_paths(&case, &before.1),
                vec![row.from.to_string()],
                "case {case:?}: revision 1 lists {:?}",
                listed_paths(&case, &before.1)
            );
            let (status, served) = call(
                &router,
                "GET",
                &format!(
                    "{}?assetVersion=1",
                    asset_file_uri(&space, &asset, row.from)
                ),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 reading {:?} at revision 1, got {status}: {served}",
                row.from
            );
            assert_eq!(
                served["file"]["content"],
                json!({"text": "as created"}),
                "case {case:?}: revision 1 serves the content {:?}",
                served["file"]["content"]
            );
        }
    }
}

/// RULE: an asset of a bundle TYPE holds a SET of files, which are written one by
/// one, so a write under a path it holds no file at names nothing to update and is
/// refused HTTP 404 `ResourceNotFoundException` naming the path the request
/// carried, leaving the files it does hold as they are.
#[tokio::test]
async fn a_write_to_a_new_path_is_refused_for_an_asset_that_holds_a_set_of_files() {
    let router = new_router();
    let space = create_space(&router, "bundle-file-writes").await;

    // Every type this service models a bundle item for.
    let bundle_types: Vec<&str> = ASSET_TYPE_RULES
        .iter()
        .filter(|rule| !rule.holds_one_file)
        .map(|rule| rule.asset_type)
        .collect();
    assert!(
        !bundle_types.is_empty(),
        "setup: this service models no bundle asset type"
    );

    // The rows differ along the shape of the path written: flat, nested, and one
    // that only differs from a held path by its directory.
    for asset_type in &bundle_types {
        for absent in ["absent.md", "dir/absent.md", "other/held.md"] {
            let case = format!("{absent} in an asset of type {asset_type}");
            let asset =
                create_one_file_asset(&router, &space, &case, asset_type, "held.md", "as created")
                    .await;

            let (status, refused) = call(
                &router,
                "PATCH",
                &asset_file_uri(&space, &asset, absent),
                Some(json!({"content": {"text": "written"}})),
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404 from UpdateAssetFile, got {status}: {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: refusal answered {:?}",
                error_code(&refused)
            );
            assert_eq!(
                error_message(&refused),
                format!("Resource not found: {absent}"),
                "case {case:?}: refusal message was {:?}",
                error_message(&refused)
            );

            // Nothing moved: the asset is still at its first revision and still
            // lists the file it holds.
            let (status, read_asset) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAsset, got {status}: {read_asset}"
            );
            assert_eq!(
                read_asset["asset"]["version"],
                json!(1),
                "case {case:?}: the refused write minted revision {:?}",
                read_asset["asset"]["version"]
            );
            let listed = call(&router, "GET", &files_uri(&space, &asset, None), None).await;
            assert_eq!(
                listed_paths(&case, &listed.1),
                vec!["held.md".to_string()],
                "case {case:?}: the listing reports {:?}",
                listed_paths(&case, &listed.1)
            );
        }
    }
}

/// One create whose content is a bundle.
struct BundleCreate {
    case: &'static str,
    asset_type: &'static str,
    /// The metadata the request describes, which names none of the members the
    /// type requires.
    metadata: Option<Value>,
    /// The entries the bundle carries.
    entries: Vec<(&'static str, Vec<u8>)>,
    /// Every path the created asset holds.
    holds: Vec<&'static str>,
    /// The name the asset's metadata carries afterwards, when the bundle describes
    /// one.
    expected_name: Option<&'static str>,
}

/// RULE: a bundle IS the item, so a create whose content is one has already
/// described it: none of the metadata members the asset type otherwise requires is
/// demanded of the request, the create is accepted, the asset holds the bundle's
/// own paths, and the name the bundle's entry point describes the item by is the
/// name the asset carries.
#[tokio::test]
async fn a_bundle_create_is_described_by_the_bundle_it_carries() {
    let router = new_router();
    let space = create_space(&router, "bundle-creates").await;

    // The front matter at the head of a bundle's entry point is where the item's
    // own description lives, so the rows differ along whether the entry point
    // carries one, what it names, how many entries the bundle holds and what
    // metadata the request describes beside it.
    let with_front_matter: Vec<u8> =
        b"---\nname: oncall-helper\ndescription: answers pages\n---\n# Oncall helper\n".to_vec();
    let other_front_matter: Vec<u8> = b"---\nname: release-notes\n---\n# Release notes\n".to_vec();
    let rows: Vec<BundleCreate> = vec![
        BundleCreate {
            case: "a bundle whose entry point names the item",
            asset_type: "skill",
            metadata: Some(json!({"agent_types": ["GENERIC"]})),
            entries: vec![
                (SKILL_BUNDLE_ENTRY_POINT, with_front_matter.clone()),
                ("references/first.md", b"first".to_vec()),
                ("references/second.md", b"second".to_vec()),
            ],
            holds: vec![
                SKILL_BUNDLE_ENTRY_POINT,
                "references/first.md",
                "references/second.md",
            ],
            expected_name: Some("oncall-helper"),
        },
        BundleCreate {
            case: "another bundle, another name, and no metadata at all",
            asset_type: "skill",
            metadata: None,
            entries: vec![(SKILL_BUNDLE_ENTRY_POINT, other_front_matter.clone())],
            holds: vec![SKILL_BUNDLE_ENTRY_POINT],
            expected_name: Some("release-notes"),
        },
        BundleCreate {
            case: "a bundle whose entry point carries no front matter",
            asset_type: "skill",
            metadata: Some(json!({"agent_types": ["GENERIC"]})),
            entries: vec![
                (SKILL_BUNDLE_ENTRY_POINT, b"# no front matter\n".to_vec()),
                ("references/only.md", b"only".to_vec()),
            ],
            holds: vec![SKILL_BUNDLE_ENTRY_POINT, "references/only.md"],
            expected_name: None,
        },
        BundleCreate {
            // A front-matter block that refers to itself describes nothing this
            // service reads: it is never expanded, so no small bundle can grow
            // inside the emulator.
            case: "a bundle whose front matter carries an alias",
            asset_type: "skill",
            metadata: None,
            entries: vec![(
                SKILL_BUNDLE_ENTRY_POINT,
                b"---\nname: &a\n  - *a\n---\n# aliased\n".to_vec(),
            )],
            holds: vec![SKILL_BUNDLE_ENTRY_POINT],
            expected_name: None,
        },
        BundleCreate {
            case: "a bundle with no entry point at all",
            asset_type: "skill",
            metadata: None,
            entries: vec![("references/only.md", b"only".to_vec())],
            holds: vec!["references/only.md"],
            expected_name: None,
        },
        BundleCreate {
            case: "a bundle of a single-document type",
            asset_type: "artifact",
            metadata: None,
            entries: vec![("report.md", b"# report".to_vec())],
            holds: vec!["report.md"],
            expected_name: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        let entries: Vec<(&str, &[u8])> = row
            .entries
            .iter()
            .map(|(path, content)| (*path, content.as_slice()))
            .collect();
        let mut request = json!({
            "assetType": row.asset_type,
            "content": zip_content(&entries),
        });
        if let Some(metadata) = &row.metadata {
            request["metadata"] = metadata.clone();
        }

        let (status, created) = call(&router, "POST", &assets_uri(&space), Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let asset = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
            .to_string();
        assert_eq!(
            created["asset"]["metadata"]["name"],
            match row.expected_name {
                Some(name) => json!(name),
                None => Value::Null,
            },
            "case {case:?}: the created asset reports the name {:?}",
            created["asset"]["metadata"]["name"]
        );

        // BACKED: the asset holds the bundle's own paths, and a read of it reports
        // the same metadata the create answered.
        let listed = call(&router, "GET", &files_uri(&space, &asset, None), None).await;
        assert_eq!(
            listed.0, 200,
            "case {case:?}: expected 200 from ListAssetFiles, got {}: {}",
            listed.0, listed.1
        );
        let mut expected: Vec<String> = row.holds.iter().map(|path| (*path).to_string()).collect();
        expected.sort();
        assert_eq!(
            listed_paths(case, &listed.1),
            expected,
            "case {case:?}: the asset holds {:?}, not the bundle's paths {expected:?}",
            listed_paths(case, &listed.1)
        );
        let (status, read_asset) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read_asset}"
        );
        assert_eq!(
            read_asset["asset"]["metadata"], created["asset"]["metadata"],
            "case {case:?}: GetAsset reports the metadata {:?}, not the create's {:?}",
            read_asset["asset"]["metadata"], created["asset"]["metadata"]
        );
    }
}

/// RULE: a create that DESCRIBES the item rather than supplying a bundle of it is
/// held to the metadata its asset type requires, so one that names none of those
/// members is refused HTTP 400 `ValidationException` naming the member that is
/// missing.
#[tokio::test]
async fn a_create_that_is_not_a_bundle_still_needs_the_metadata_its_type_requires() {
    let router = new_router();
    let space = create_space(&router, "described-creates").await;

    // The rows are every type this service requires metadata of, crossed with the
    // content variants that do NOT carry the item itself: a single file, and an
    // import from a source url.
    for rule in ASSET_TYPE_RULES {
        for (variant, content) in [
            (
                "a single file",
                json!({"file": {"path": "doc.md", "body": {"text": "# doc"}}}),
            ),
            (
                "an import from a source url",
                json!({"sourceUrl": {"url": "https://example.test/bundle.zip"}}),
            ),
        ] {
            let asset_type = rule.asset_type;
            let case = format!("{variant} of type {asset_type}");
            let (status, refused) = call(
                &router,
                "POST",
                &assets_uri(&space),
                Some(json!({"assetType": asset_type, "content": content})),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 from CreateAsset, got {status}: {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ValidationException",
                "case {case:?}: refusal answered {:?}",
                error_code(&refused)
            );
            let missing = rule
                .required_metadata
                .first()
                .expect("a type with a metadata rule requires a member");
            assert_eq!(
                error_message(&refused),
                format!("{missing} is required for {} items", rule.display_name),
                "case {case:?}: refusal message was {:?}",
                error_message(&refused)
            );
        }
    }

    // And the same create carrying the members its type requires is accepted and
    // reads back, so the refusal above is about the metadata and nothing else.
    for rule in ASSET_TYPE_RULES {
        let asset_type = rule.asset_type;
        let case = format!("a described create of type {asset_type}");
        let asset =
            create_one_file_asset(&router, &space, &case, asset_type, "doc.md", "# doc").await;
        let (status, read_asset) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read_asset}"
        );
        for field in rule.required_metadata {
            assert_eq!(
                read_asset["asset"]["metadata"][field],
                json!(case.clone()),
                "case {case:?}: the asset carries {field} = {:?}",
                read_asset["asset"]["metadata"][field]
            );
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateAsset`: what an update applies, the revision it
//! mints, the content the previous revision keeps, and what it refuses.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised, and every
//! update is read back through `GetAsset` and `GetAssetContent`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    asset_not_found_message, missing_metadata_field_message, ACCESS_DENIED_MESSAGE,
    ASSET_DOES_NOT_EXIST_MESSAGE,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The fixed sentence a reused idempotency token is refused with.
const CLIENT_TOKEN_REUSED: &str = "A different request was already submitted with this clientToken.";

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

/// The `zip` content member of a request carrying `entries`.
fn zip_content(entries: &[(&str, &[u8])]) -> Value {
    json!({"zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(entries))}})
}

/// The `UpdateAsset` / `GetAsset` URI for one asset.
fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

/// The `GetAssetContent` URI for one asset.
fn content_uri(space: &str, asset: &str) -> String {
    format!("{}/content", asset_uri(space, asset))
}

/// Create an asset of type `artifact` whose content is `content`, with `case` as its
/// title, and return its id.
async fn create_asset(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    content: Value,
) -> String {
    create_asset_of_type(router, space, case, "artifact", content).await
}

/// Create an asset of `asset_type` whose content is `content`, described by `case`
/// as its title, and return its id.
async fn create_asset_of_type(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    asset_type: &str,
    content: Value,
) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": asset_type,
            "metadata": {"title": case},
            "content": content,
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

/// `UpdateAsset` with `body`, returning its status and response.
async fn update_asset(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    body: Value,
) -> (u16, Value) {
    call(router, "PATCH", &asset_uri(space, asset), Some(body)).await
}

/// The asset as `GetAsset` reports it.
async fn get_asset(router: &MultiServiceRouter, space: &str, asset: &str, case: &str) -> Value {
    let (status, body) = call(router, "GET", &asset_uri(space, asset), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAsset, got {status}: {body}"
    );
    body["asset"].clone()
}

/// The revision `GetAsset` reports the asset is at.
async fn asset_version(router: &MultiServiceRouter, space: &str, asset: &str, case: &str) -> i64 {
    let asset = get_asset(router, space, asset, case).await;
    asset["version"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: no version in {asset}"))
}

/// Export one asset's content, asserting a 200, and return the reported version with
/// the entries of the bundle it answered.
async fn export(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    case: &str,
    query: &str,
) -> (i64, BTreeMap<String, Vec<u8>>) {
    let uri = format!("{}{query}", content_uri(space, asset));
    let (status, body) = call(router, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAssetContent {uri}, got {status}: {body}"
    );
    let version = body["version"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: no version in {body}"));
    let encoded = body["content"]["zipFile"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no content.zipFile in {body}"));
    let bundle = aws_smithy_types::base64::decode(encoded)
        .unwrap_or_else(|e| panic!("case {case:?}: content.zipFile is not base64 ({e}): {body}"));
    (version, unzip(case, &bundle))
}

/// The entries of one exported bundle, by the path each is stored at.
fn unzip(case: &str, bundle: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bundle.to_vec()))
        .unwrap_or_else(|e| panic!("case {case:?}: the export is not a zip archive ({e})"));
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .unwrap_or_else(|e| panic!("case {case:?}: entry {index} could not be read ({e})"));
        let path = entry
            .name()
            .unwrap_or_else(|e| panic!("case {case:?}: entry {index} has no readable name ({e})"))
            .to_string();
        let mut content: Vec<u8> = Vec::new();
        entry
            .read_to_end(&mut content)
            .unwrap_or_else(|e| panic!("case {case:?}: entry {path} could not be read ({e})"));
        assert!(
            entries.insert(path.clone(), content).is_none(),
            "case {case:?}: the export carries {path} twice"
        );
    }
    entries
}

/// The exported entries as text, so a case states what it expects in readable form.
fn as_text(entries: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(path, content)| (path.clone(), String::from_utf8_lossy(content).to_string()))
        .collect()
}

/// `expected` as the same shape [`as_text`] answers in.
fn expected_text(expected: &[(&str, String)]) -> BTreeMap<String, String> {
    expected
        .iter()
        .map(|(path, content)| ((*path).to_string(), content.clone()))
        .collect()
}

/// One update case: how the asset's content was created, the update applied to it,
/// and what the asset must hold afterwards.
struct Case {
    name: &'static str,
    /// The `content` the asset was created with.
    initial: Value,
    /// The files that content materialised, which the previous revision must keep.
    initial_files: Vec<(&'static str, String)>,
    /// The `UpdateAsset` request body.
    update: Value,
    /// The files the asset holds once the update is applied.
    expected_files: Vec<(&'static str, String)>,
    /// The metadata members the asset must carry afterwards.
    expected_metadata: Vec<(&'static str, Value)>,
}

/// RULE: an update applies exactly the parts of a stored asset the request names —
/// the metadata fields it carries merged into the asset's own, and the content it
/// carries replacing what the asset holds (one file adds or replaces one file, a zip
/// replaces all files, a source URL re-syncs from a source this emulator fetches
/// nothing from) — and moves the asset to its next revision, where a revision is a
/// snapshot of the content, so what the previous revision was read with stays
/// readable at that version.
#[tokio::test]
async fn an_update_applies_what_it_names_and_keeps_the_previous_revision_readable() {
    let router = new_router();
    let space = create_space(&router, "asset-updates").await;

    // The rows differ along what the rule generalises over: which members the request
    // names (content, metadata, both), the content variant it names (a single file, a
    // bundle, a source URL), whether the file it names is one the asset already holds,
    // the body variant and size of that content, and whether the asset's content was
    // one file or a set of them to begin with.
    let one_file = json!({"file": {"path": "doc.md", "body": {"text": "first"}}});
    let big_text: String = "line\n".repeat(2_000);
    let first_file = || vec![("doc.md", "first".to_string())];
    let bundle_files = || vec![("a.md", "a".to_string()), ("b.md", "b".to_string())];
    let cases: Vec<Case> = vec![
        Case {
            name: "one file replaces the single file an asset holds",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"file": {"path": "doc.md", "body": {"text": "second"}}}}),
            expected_files: vec![("doc.md", "second".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "one file at another path becomes a single-file asset's whole content",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"file": {"path": "other.md", "body": {"text": "moved"}}}}),
            expected_files: vec![("other.md", "moved".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "one file is added to the set of files a bundle materialised",
            initial: zip_content(&[("a.md", b"a"), ("b.md", b"b")]),
            initial_files: bundle_files(),
            update: json!({"content": {"file": {"path": "c.md", "body": {"text": "c"}}}}),
            expected_files: vec![
                ("a.md", "a".to_string()),
                ("b.md", "b".to_string()),
                ("c.md", "c".to_string()),
            ],
            expected_metadata: vec![],
        },
        Case {
            name: "one file replaces one entry of a bundle and leaves the rest",
            initial: zip_content(&[("a.md", b"a"), ("b.md", b"b")]),
            initial_files: bundle_files(),
            update: json!({"content": {"file": {"path": "a.md", "body": {"text": "a again"}}}}),
            expected_files: vec![("a.md", "a again".to_string()), ("b.md", "b".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "bytes content replaces text content at the same path",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"file": {"path": "doc.md", "body": {"bytes": "AAECAw=="}}}}),
            expected_files: vec![("doc.md", "\u{0}\u{1}\u{2}\u{3}".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "content emptied",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"file": {"path": "doc.md", "body": {"text": ""}}}}),
            expected_files: vec![("doc.md", String::new())],
            expected_metadata: vec![],
        },
        Case {
            name: "several KiB of new content",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"file": {"path": "doc.md", "body": {"text": big_text}}}}),
            expected_files: vec![("doc.md", "line\n".repeat(2_000))],
            expected_metadata: vec![],
        },
        Case {
            name: "a zip replaces every file a bundle asset holds",
            initial: zip_content(&[("a.md", b"a"), ("b.md", b"b")]),
            initial_files: bundle_files(),
            update: json!({"content": zip_content(&[("x.md", b"x")])}),
            expected_files: vec![("x.md", "x".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "a zip replaces a single file asset's content with a set of files",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": zip_content(&[("one.md", b"1"), ("two.md", b"2")])}),
            expected_files: vec![("one.md", "1".to_string()), ("two.md", "2".to_string())],
            expected_metadata: vec![],
        },
        Case {
            name: "a source URL re-sync fetches nothing, so the stored files stay",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"content": {"sourceUrl": {"url": "https://example.test/asset.zip"}}}),
            expected_files: first_file(),
            expected_metadata: vec![],
        },
        Case {
            name: "metadata only, content unchanged",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"metadata": {"owner": "team-a"}}),
            expected_files: first_file(),
            expected_metadata: vec![("owner", json!("team-a"))],
        },
        Case {
            name: "a metadata field the asset already carries is replaced",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({"metadata": {"title": "retitled"}}),
            expected_files: first_file(),
            expected_metadata: vec![("title", json!("retitled"))],
        },
        Case {
            name: "metadata of several kinds and content in one request",
            initial: one_file.clone(),
            initial_files: first_file(),
            update: json!({
                "metadata": {"reviewed": true, "revisions": 7, "tags": ["a", "b"]},
                "content": {"file": {"path": "doc.md", "body": {"text": "reviewed"}}},
            }),
            expected_files: vec![("doc.md", "reviewed".to_string())],
            expected_metadata: vec![
                ("reviewed", json!(true)),
                ("revisions", json!(7)),
                ("tags", json!(["a", "b"])),
            ],
        },
    ];

    for case in cases {
        let name = case.name;
        // A `runbook` is a type this service models no item schema for, so every
        // metadata member a request names is stored and the CONTENT is what settles
        // whether the asset holds one file or a set of them: which members an asset
        // of a type the service does model keeps is the subject of
        // `asset_metadata_and_deletion`, and how its type settles its file capacity
        // the subject of `asset_files`.
        let asset = create_asset_of_type(&router, &space, name, "runbook", case.initial).await;

        let (status, updated) = update_asset(&router, &space, &asset, case.update.clone()).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected 200 from UpdateAsset, got {status}: {updated}"
        );
        assert_eq!(
            updated["asset"]["version"].as_i64(),
            Some(2),
            "case {name:?}: expected the update to report revision 2, got {:?}",
            updated["asset"]
        );

        // The response is what was persisted: the asset reads back the same way.
        let stored = get_asset(&router, &space, &asset, name).await;
        assert_eq!(
            stored, updated["asset"],
            "case {name:?}: GetAsset reports {stored}, not what the update answered: {:?}",
            updated["asset"]
        );
        assert_eq!(
            stored["metadata"]["title"].as_str(),
            Some(case
                .update
                .pointer("/metadata/title")
                .and_then(Value::as_str)
                .unwrap_or(name)),
            "case {name:?}: the title the asset carries is {:?}",
            stored["metadata"]["title"]
        );
        for (field, value) in &case.expected_metadata {
            assert_eq!(
                &stored["metadata"][field], value,
                "case {name:?}: expected metadata {field} = {value}, got {:?}",
                stored["metadata"][field]
            );
        }

        // The revision the update minted exports the content the update stored, and
        // the revision it left keeps the content it was read with.
        let (version, files) = export(&router, &space, &asset, name, "").await;
        assert_eq!(
            version, 2,
            "case {name:?}: the export reports version {version}, not the revision the update minted"
        );
        let actual = as_text(&files);
        let expected = expected_text(&case.expected_files);
        assert_eq!(
            actual, expected,
            "case {name:?}: the asset holds {actual:?}, not {expected:?}"
        );

        let (prior_version, prior_files) =
            export(&router, &space, &asset, name, "?assetVersion=1").await;
        assert_eq!(
            prior_version, 1,
            "case {name:?}: the prior export reports version {prior_version}"
        );
        let prior = as_text(&prior_files);
        let expected_prior = expected_text(&case.initial_files);
        assert_eq!(
            prior, expected_prior,
            "case {name:?}: revision 1 holds {prior:?}, not the content it was read with, {expected_prior:?}"
        );

        // A revision the asset never reached is refused as the asset being missing.
        let (status, missing) = call(
            &router,
            "GET",
            &format!("{}?assetVersion=3", content_uri(&space, &asset)),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {name:?}: expected 404 exporting a revision the asset never reached, got {status}: {missing}"
        );
        assert_eq!(
            error_message(&missing),
            asset_not_found_message(&asset),
            "case {name:?}: the refusal said {:?}",
            error_message(&missing)
        );
    }
}

/// RULE: an update that names neither content nor metadata changes nothing, so it
/// mints no revision and reports the asset as it stands.
#[tokio::test]
async fn an_update_that_names_nothing_mints_no_revision() {
    let router = new_router();
    let space = create_space(&router, "asset-update-noop").await;

    // The rows differ along the forms "names nothing" takes on the wire.
    for (case, body) in [
        ("an empty request body", json!({})),
        ("a null metadata document", json!({"metadata": null})),
        (
            "only a client token",
            json!({"clientToken": "11111111-1111-4111-8111-111111111111"}),
        ),
    ] {
        let asset = create_asset(
            &router,
            &space,
            case,
            json!({"file": {"path": "doc.md", "body": {"text": "kept"}}}),
        )
        .await;
        let before = get_asset(&router, &space, &asset, case).await;

        let (status, answered) = update_asset(&router, &space, &asset, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAsset, got {status}: {answered}"
        );
        assert_eq!(
            answered["asset"], before,
            "case {case:?}: the update answered {:?}, not the asset as it stood: {before}",
            answered["asset"]
        );
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            1,
            "case {case:?}: the asset moved off the revision it was at"
        );

        // No second revision exists, so nothing is readable at one.
        let (status, missing) = call(
            &router,
            "GET",
            &format!("{}?assetVersion=2", content_uri(&space, &asset)),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: a revision nothing minted answered {status}: {missing}"
        );
    }
}

/// RULE: an idempotency token identifies the request it was first used with — a
/// repeat of that same request applies nothing a second time and reports the asset as
/// it stands, while the same token presented with any other request is refused with
/// HTTP 409 `ConflictException` and applies nothing.
#[tokio::test]
async fn a_reused_client_token_replays_its_own_request_and_refuses_any_other() {
    let router = new_router();
    let space = create_space(&router, "asset-update-tokens").await;
    let content = json!({"file": {"path": "doc.md", "body": {"text": "first"}}});
    let asset = create_asset(&router, &space, "token subject", content.clone()).await;
    let other = create_asset(&router, &space, "other subject", content).await;
    let token = "22222222-2222-4222-8222-222222222222";
    let first = json!({
        "clientToken": token,
        "metadata": {"owner": "team-a"},
        "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
    });

    let (status, applied) = update_asset(&router, &space, &asset, first.clone()).await;
    assert_eq!(
        status, 200,
        "case the first use of a token: expected 200, got {status}: {applied}"
    );
    assert_eq!(
        applied["asset"]["version"].as_i64(),
        Some(2),
        "case the first use of a token: expected revision 2, got {:?}",
        applied["asset"]
    );

    // The same request under the same token applies nothing a second time, however
    // often it arrives: the asset stays at the revision the first one minted.
    for attempt in 1..=3 {
        let (status, replayed) = update_asset(&router, &space, &asset, first.clone()).await;
        assert_eq!(
            status, 200,
            "case replay {attempt}: expected 200, got {status}: {replayed}"
        );
        assert_eq!(
            replayed["asset"], applied["asset"],
            "case replay {attempt}: answered {:?}, not what the first use stored: {:?}",
            replayed["asset"], applied["asset"]
        );
    }
    assert_eq!(
        asset_version(&router, &space, &asset, "replays").await,
        2,
        "case replays: a replay minted a further revision"
    );

    // The rows differ along which part of the request differs from the one the token
    // stands for: a changed metadata value, an added member, a removed member, other
    // content, another content variant, no content at all, and another asset.
    let differing: Vec<(&str, &str, Value)> = vec![
        (
            "a changed metadata value",
            asset.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-b"},
                "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
            }),
        ),
        (
            "an added metadata member",
            asset.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-a", "reviewed": true},
                "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
            }),
        ),
        (
            "no metadata at all",
            asset.as_str(),
            json!({
                "clientToken": token,
                "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
            }),
        ),
        (
            "other file content",
            asset.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-a"},
                "content": {"file": {"path": "doc.md", "body": {"text": "third"}}},
            }),
        ),
        (
            "the same content at another path",
            asset.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-a"},
                "content": {"file": {"path": "elsewhere.md", "body": {"text": "second"}}},
            }),
        ),
        (
            "another content variant",
            asset.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-a"},
                "content": zip_content(&[("doc.md", b"second")]),
            }),
        ),
        (
            "no content at all",
            asset.as_str(),
            json!({"clientToken": token, "metadata": {"owner": "team-a"}}),
        ),
        (
            "another asset of the same space",
            other.as_str(),
            json!({
                "clientToken": token,
                "metadata": {"owner": "team-a"},
                "content": {"file": {"path": "doc.md", "body": {"text": "second"}}},
            }),
        ),
    ];
    for (case, target, body) in differing {
        let (status, refused) = update_asset(&router, &space, target, body).await;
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
            CLIENT_TOKEN_REUSED,
            "case {case:?}: the refusal said {:?}",
            error_message(&refused)
        );
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            2,
            "case {case:?}: the refused request moved the asset's revision"
        );
        assert_eq!(
            asset_version(&router, &space, &other, case).await,
            1,
            "case {case:?}: the refused request moved the other asset's revision"
        );
    }

    // A different token carrying the same change is a different request, so it
    // applies: a token bounds nothing but repeats of its own request.
    let mut fresh = first;
    fresh["clientToken"] = json!("33333333-3333-4333-8333-333333333333");
    let (status, applied) = update_asset(&router, &space, &asset, fresh).await;
    assert_eq!(
        status, 200,
        "case a fresh token: expected 200, got {status}: {applied}"
    );
    assert_eq!(
        applied["asset"]["version"].as_i64(),
        Some(3),
        "case a fresh token: expected revision 3, got {:?}",
        applied["asset"]
    );
}

/// RULE: a read that names a revision the asset does not have is refused with the
/// `ResourceNotFoundException` the operation answers for an asset that does not
/// exist, and that refusal states no version — the revision is part of what the
/// request asked for, not a resource of its own.
#[tokio::test]
async fn a_read_of_a_revision_the_asset_does_not_have_names_no_version() {
    let router = new_router();
    let space = create_space(&router, "asset-revision-refusals").await;
    let case = "revision refusals";
    let asset = create_asset(
        &router,
        &space,
        case,
        json!({"file": {"path": "doc.md", "body": {"text": "first"}}}),
    )
    .await;
    let (status, applied) = update_asset(
        &router,
        &space,
        &asset,
        json!({"content": {"file": {"path": "doc.md", "body": {"text": "second"}}}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateAsset, got {status}: {applied}"
    );

    // The rows differ along which read is asked, and the version asked for ranges
    // over the revision just past the one the asset is at and ones far beyond it.
    for version in [3, 4, 100] {
        let reads: Vec<(&str, String, String)> = vec![
            (
                "GetAsset",
                format!("{}?assetVersion={version}", asset_uri(&space, &asset)),
                asset_not_found_message(&asset),
            ),
            (
                "GetAssetContent",
                format!("{}?assetVersion={version}", content_uri(&space, &asset)),
                asset_not_found_message(&asset),
            ),
            (
                "GetAssetFile",
                format!(
                    "{}/files/doc.md?assetVersion={version}",
                    asset_uri(&space, &asset)
                ),
                asset_not_found_message(&asset),
            ),
            (
                "ListAssetFiles",
                format!("{}/files?assetVersion={version}", asset_uri(&space, &asset)),
                ASSET_DOES_NOT_EXIST_MESSAGE.to_string(),
            ),
        ];
        for (read, uri, expected) in reads {
            let (status, body) = call(&router, "GET", &uri, None).await;
            assert_eq!(
                status, 404,
                "case {read} at version {version}: expected 404, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {read} at version {version}: got {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, expected,
                "case {read} at version {version}: the refusal said {message:?}"
            );
            assert!(
                !message.contains("version"),
                "case {read} at version {version}: the refusal names a version: {message:?}"
            );
        }
    }
}

/// One refusal case: the request, and the refusal it must answer with.
struct Refusal {
    case: &'static str,
    /// The space to address, when it is not the one the asset lives in.
    space: Option<&'static str>,
    /// The asset to address, when it is not the stored one.
    asset: Option<&'static str>,
    body: Value,
    status: u16,
    code: &'static str,
    message: String,
}

/// RULE: an update refuses, and changes nothing, when the request cannot be applied:
/// a space the caller cannot reach fails closed, an asset the space does not hold is
/// missing, and a request whose metadata names no field, whose content names no file
/// of the asset, whose bundle cannot be read, or which would leave the asset without
/// a field its type requires is a 400 `ValidationException`.
#[tokio::test]
async fn an_update_refuses_what_it_cannot_apply() {
    let router = new_router();
    let space = create_space(&router, "asset-update-refusals").await;
    let asset = create_asset(
        &router,
        &space,
        "refusal subject",
        json!({"file": {"path": "doc.md", "body": {"text": "kept"}}}),
    )
    .await;

    // The rows differ along what cannot be applied: who the caller is, what they
    // addressed, and which member of the request is at fault.
    let refusals: Vec<Refusal> = vec![
        Refusal {
            case: "a space that holds nothing the caller can reach",
            space: Some("space-does-not-exist"),
            asset: None,
            body: json!({"metadata": {"owner": "team-a"}}),
            status: 403,
            code: "AccessDeniedException",
            message: ACCESS_DENIED_MESSAGE.to_string(),
        },
        Refusal {
            case: "an asset the space does not hold",
            space: None,
            asset: Some("asset-does-not-exist"),
            body: json!({"metadata": {"owner": "team-a"}}),
            status: 404,
            code: "ResourceNotFoundException",
            message: asset_not_found_message("asset-does-not-exist"),
        },
        Refusal {
            case: "metadata that is a list rather than a set of members",
            space: None,
            asset: None,
            body: json!({"metadata": ["owner"]}),
            status: 400,
            code: "ValidationException",
            message:
                "metadata must name the fields to update as a set of members, but a list was provided"
                    .to_string(),
        },
        Refusal {
            case: "metadata that is a string rather than a set of members",
            space: None,
            asset: None,
            body: json!({"metadata": "owner"}),
            status: 400,
            code: "ValidationException",
            message:
                "metadata must name the fields to update as a set of members, but a string was provided"
                    .to_string(),
        },
        Refusal {
            case: "a content path that walks out of the asset",
            space: None,
            asset: None,
            body: json!({"content": {"file": {"path": "../escape.md", "body": {"text": "no"}}}}),
            status: 400,
            code: "ValidationException",
            message: "../escape.md does not name a file of the asset".to_string(),
        },
        Refusal {
            case: "a content path at a root",
            space: None,
            asset: None,
            body: json!({"content": {"file": {"path": "/rooted.md", "body": {"text": "no"}}}}),
            status: 400,
            code: "ValidationException",
            message: "/rooted.md does not name a file of the asset".to_string(),
        },
        Refusal {
            case: "metadata that drops the field the asset's type requires",
            space: None,
            asset: None,
            // `title` is what the `artifact` asset type requires, per the service's
            // own asset-type rules (`state::ASSET_TYPE_RULES`).
            body: json!({"metadata": {"title": null}}),
            status: 400,
            code: "ValidationException",
            message: missing_metadata_field_message("title", "Artifact knowledge"),
        },
        Refusal {
            case: "metadata that empties the field the asset's type requires",
            space: None,
            asset: None,
            body: json!({"metadata": {"title": ""}}),
            status: 400,
            code: "ValidationException",
            message: missing_metadata_field_message("title", "Artifact knowledge"),
        },
    ];

    for refusal in refusals {
        let case = refusal.case;
        let addressed_space = refusal.space.unwrap_or(space.as_str());
        let addressed_asset = refusal.asset.unwrap_or(asset.as_str());
        let (status, body) =
            update_asset(&router, addressed_space, addressed_asset, refusal.body).await;
        assert_eq!(
            status, refusal.status,
            "case {case:?}: expected {}, got {status}: {body}",
            refusal.status
        );
        assert_eq!(
            error_code(&body),
            refusal.code,
            "case {case:?}: expected {}, got {body}",
            refusal.code
        );
        assert_eq!(
            error_message(&body),
            refusal.message,
            "case {case:?}: the refusal said {:?}",
            error_message(&body)
        );
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            1,
            "case {case:?}: the refused request moved the asset's revision"
        );
    }

    // A bundle this service cannot read is refused naming the member it arrived in;
    // the reader's own words complete the sentence, so only its opening is pinned.
    let (status, body) = update_asset(
        &router,
        &space,
        &asset,
        json!({"content": {"zip": {"zipFile": aws_smithy_types::base64::encode(b"not a zip")}}}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a bundle that is not an archive: expected 400, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case a bundle that is not an archive: got {body}"
    );
    let message = error_message(&body);
    assert!(
        message.starts_with("content.zip.zipFile is not a zip archive this service can read:"),
        "case a bundle that is not an archive: the refusal said {message:?}"
    );
    assert_eq!(
        asset_version(&router, &space, &asset, "a bundle that is not an archive").await,
        1,
        "case a bundle that is not an archive: the refused request moved the asset's revision"
    );

    // What the asset holds is untouched by every refusal above.
    let (_, files) = export(&router, &space, &asset, "after the refusals", "").await;
    assert_eq!(
        as_text(&files),
        expected_text(&[("doc.md", "kept".to_string())]),
        "case after the refusals: the asset holds {:?}",
        as_text(&files)
    );
}

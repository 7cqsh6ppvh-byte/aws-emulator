// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two values the asset plane DERIVES for an asset's
//! projection: the identifier `CreateAsset` mints, and the media type a stored asset
//! file reports.
//!
//! The rules under test:
//!
//! 1. the asset plane names an asset by its own prefixed opaque identifier
//!    ([`ASSET_ID_PREFIX`] followed by a lowercase canonical UUID), which is a
//!    different form from the identifier of the AgentSpace that holds the asset, and
//!    the same identifier is what every later read of the asset answers to;
//! 2. the media type a stored asset file reports is the one its own NAME identifies — the
//!    path's extension read against the registry of media types, falling back for a name
//!    that identifies none to the FORM the file was stored in (text is the markdown the
//!    plane's assets are authored in, bytes are an opaque stream) — rather than what the
//!    stored bytes happen to parse as, and a media type the caller described for the file
//!    is kept as they wrote it.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    ASSET_ID_LEN, ASSET_ID_PREFIX, MEDIA_TYPE_MARKDOWN, MEDIA_TYPE_OCTET_STREAM,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The published bounds of `ResourceId`, the shape `Asset$assetId` targets:
/// `@length(min: 1, max: 128)` with `@pattern ^[a-zA-Z0-9_.-]+$`, from
/// `smithy_query(query="shape", shape="ResourceId")`.
const RESOURCE_ID_MIN_LEN: usize = 1;
const RESOURCE_ID_MAX_LEN: usize = 128;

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

fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files/{path}")
}

/// A zip archive carrying `entries`, built with the same crate the handlers read one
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

/// Assert `asset_id` carries the asset plane's identifier form: the plane's own fixed
/// prefix, a lowercase canonical UUID body, and nothing else — inside the bounds and
/// charset `ResourceId` publishes.
fn assert_minted_asset_id(case: &str, asset_id: &str) {
    let body = asset_id.strip_prefix(ASSET_ID_PREFIX).unwrap_or_else(|| {
        panic!("case {case:?}: assetId {asset_id:?} does not begin with {ASSET_ID_PREFIX:?}")
    });
    // The hexadecimal digits each hyphen-separated group of the canonical UUID text has.
    let group_lengths = [8_usize, 4, 4, 4, 12];
    let groups: Vec<&str> = body.split('-').collect();
    assert_eq!(
        groups.len(),
        group_lengths.len(),
        "case {case:?}: assetId {asset_id:?} carries {} hyphenated groups behind \
         {ASSET_ID_PREFIX:?}, expected {}",
        groups.len(),
        group_lengths.len()
    );
    for (group, length) in groups.iter().zip(group_lengths) {
        assert!(
            group.len() == length
                && group
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "case {case:?}: assetId {asset_id:?} has the group {group:?} where \
             {length} lowercase hexadecimal digits belong"
        );
    }
    let length = asset_id.chars().count();
    assert_eq!(
        length, ASSET_ID_LEN,
        "case {case:?}: assetId {asset_id:?} is {length} characters, expected {ASSET_ID_LEN}"
    );
    assert!(
        (RESOURCE_ID_MIN_LEN..=RESOURCE_ID_MAX_LEN).contains(&length)
            && asset_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')),
        "case {case:?}: assetId {asset_id:?} does not satisfy ResourceId \
         (^[a-zA-Z0-9_.-]+$, {RESOURCE_ID_MIN_LEN}..={RESOURCE_ID_MAX_LEN})"
    );
}

/// One `CreateAsset` whose minted identifier is asserted.
struct CreateRow {
    case: &'static str,
    asset_type: &'static str,
    /// The `content` union the create carries, and the path a file of it is read at.
    content: Value,
    read_path: &'static str,
}

/// RULE 1: whatever a create carries, `CreateAsset` answers an identifier of the asset
/// plane's own prefixed opaque form — a form the AgentSpace identifier does not share —
/// and that identifier is the handle every later read of the asset answers to.
#[tokio::test]
async fn a_created_asset_carries_the_planes_prefixed_opaque_identifier() {
    // The rows differ along what the rule generalises over: the asset's type, the
    // content variant the create carries (a single file as text, a single file as
    // bytes, a zip bundle of several files, a source URL) and the metadata the type
    // requires.
    let rows = vec![
        CreateRow {
            case: "a skill whose content is one text file",
            asset_type: "skill",
            content: json!({"file": {"path": "SKILL.md", "body": {"text": "# skill"}}}),
            read_path: "SKILL.md",
        },
        CreateRow {
            case: "an artifact whose content is one file of bytes",
            asset_type: "artifact",
            content: json!({"file": {"path": "payload.bin", "body": {"bytes": "AAECAw=="}}}),
            read_path: "payload.bin",
        },
        CreateRow {
            case: "a runbook whose content is a bundle of files",
            asset_type: "runbook",
            content: json!({"zip": {"zipFile": aws_smithy_types::base64::encode(
                zip_bundle(&[("run/a.md", b"# a"), ("run/b.md", b"# b")]),
            )}}),
            read_path: "run/a.md",
        },
        CreateRow {
            case: "an attachment whose content is a source URL",
            asset_type: "attachment",
            content: json!({"sourceUrl": {"url": "https://example.test/pack.zip"}}),
            read_path: "",
        },
    ];

    let router = new_router();
    let space = create_space(&router, "minted-asset-identifiers").await;
    let mut minted: Vec<String> = Vec::new();

    for row in &rows {
        let case = row.case;
        let mut request = json!({"assetType": row.asset_type, "content": row.content.clone()});
        // The types this service enforces a metadata rule for are given the field they
        // require (`crate::state::ASSET_TYPE_RULES`), so each row is a created asset
        // rather than a refusal.
        match row.asset_type {
            "skill" => request["metadata"] = json!({"name": case}),
            "artifact" => request["metadata"] = json!({"title": case}),
            "attachment" => request["metadata"] = json!({"filename": "pack.zip"}),
            _ => {}
        }

        let (status, created) = call(&router, "POST", &assets_uri(&space), Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let asset_id = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
            .to_string();
        assert_minted_asset_id(case, &asset_id);

        // The asset plane's identifier is a form of its own: the AgentSpace holding the
        // asset is named by an identifier that carries no such prefix, so a client can
        // tell one from the other.
        assert!(
            !space.starts_with(ASSET_ID_PREFIX),
            "case {case:?}: the agentSpaceId {space:?} carries the asset plane's prefix \
             {ASSET_ID_PREFIX:?}, so the two identifier forms cannot be told apart"
        );
        assert_ne!(
            asset_id, space,
            "case {case:?}: the asset is named by the identifier of the space holding it"
        );
        assert!(
            !minted.contains(&asset_id),
            "case {case:?}: identifier {asset_id:?} was handed out twice"
        );
        minted.push(asset_id.clone());

        // ROUND TRIP: the identifier the create answered is what a read of the asset,
        // and a read of a file of its content, resolve.
        let (status, read) = call(&router, "GET", &asset_uri(&space, &asset_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset on {asset_id:?}, got {status}: {read}"
        );
        assert_eq!(
            read["asset"]["assetId"],
            json!(asset_id),
            "case {case:?}: GetAsset reported {:?} for the asset created as {asset_id:?}",
            read["asset"]["assetId"]
        );
        if !row.read_path.is_empty() {
            let (status, file) = call(
                &router,
                "GET",
                &asset_file_uri(&space, &asset_id, row.read_path),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAssetFile on {:?} of {asset_id:?}, got \
                 {status}: {file}",
                row.read_path
            );
        }
    }
}

/// A media type a caller may declare for a file of its own, which the registry of media
/// types also names for a `.json` path (IANA `application/json`). Written out here rather
/// than read off the service.
const MEDIA_TYPE_JSON: &str = "application/json";

/// One stored file whose reported media type is asserted: how it was written, and the
/// media type the plane reports for it.
struct MediaRow {
    case: &'static str,
    path: &'static str,
    /// The `AssetFileBody` the file was written through.
    body: Value,
    /// The `metadata` document the caller described the file with, if any.
    described: Option<Value>,
    media_type: &'static str,
}

/// RULE 2: the media type a stored asset file reports is the one its own NAME identifies —
/// the path's extension read against the registry of media types — whatever the stored
/// bytes parse as and whatever form they arrived in; a name whose extension identifies no
/// media type falls back to the FORM the file was stored in (text is the markdown this
/// plane's assets are authored in, bytes are an opaque stream), and a media type the caller
/// described is kept instead.
#[tokio::test]
async fn a_stored_files_media_type_is_not_parsed_out_of_its_content() {
    // The rows differ along what the rule generalises over: the body variant the file
    // was written through, what its content would parse as (a JSON object, a JSON
    // array, a JSON scalar, text that is no JSON at all, empty), what the path's
    // extension identifies, and whether the caller described a media type itself.
    let rows = vec![
        MediaRow {
            case: "text that is a JSON object, at a markdown name",
            path: "settings.md",
            body: json!({"text": "{\"stage\": \"published\"}"}),
            described: None,
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaRow {
            case: "text that is a JSON object, at a JSON name",
            path: "config.json",
            body: json!({"text": "{\"replicas\": 3}"}),
            described: None,
            media_type: MEDIA_TYPE_JSON,
        },
        MediaRow {
            case: "text that is a JSON array",
            path: "rows.json",
            body: json!({"text": "[1, 2, 3]"}),
            described: None,
            media_type: MEDIA_TYPE_JSON,
        },
        MediaRow {
            case: "text that is a bare JSON scalar, at a name with no extension",
            path: "count",
            body: json!({"text": "42"}),
            described: None,
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaRow {
            case: "text that is no JSON at all",
            path: "docs/guide.md",
            body: json!({"text": "# guide"}),
            described: None,
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaRow {
            case: "empty text",
            path: "empty.md",
            body: json!({"text": ""}),
            described: None,
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaRow {
            case: "bytes that would parse as a JSON object, at a JSON name",
            path: "packed/manifest.json",
            body: json!({"bytes": aws_smithy_types::base64::encode(b"{\"packed\": true}")}),
            described: None,
            media_type: MEDIA_TYPE_JSON,
        },
        MediaRow {
            case: "bytes that parse as nothing, at a markdown name",
            path: "binary.md",
            body: json!({"bytes": "AAECAw=="}),
            described: None,
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaRow {
            case: "bytes at a name with no extension",
            path: "packed/manifest",
            body: json!({"bytes": "AAECAw=="}),
            described: None,
            media_type: MEDIA_TYPE_OCTET_STREAM,
        },
        MediaRow {
            case: "text that is a JSON object, described as something else",
            path: "described.json",
            body: json!({"text": "{\"described\": true}"}),
            described: Some(json!({"mimeType": MEDIA_TYPE_JSON, "reviewed": true})),
            media_type: MEDIA_TYPE_JSON,
        },
    ];

    let router = new_router();
    let space = create_space(&router, "stored-file-media-types").await;

    for row in &rows {
        let case = row.case;
        // One asset per row, whose content IS the row's file, so the media type the
        // plane reports is read off the file the create stored.
        let mut file = json!({"path": row.path, "body": row.body.clone()});
        if let Some(described) = &row.described {
            file["metadata"] = described.clone();
        }
        let (status, created) = call(
            &router,
            "POST",
            &assets_uri(&space),
            Some(json!({
                "assetType": "artifact",
                "metadata": {"title": case},
                "content": {"file": file},
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let asset_id = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
            .to_string();

        // The document the plane serves is the one the caller described, completed with
        // the media type of the stored file.
        let mut expected = match &row.described {
            Some(Value::Object(members)) => Value::Object(members.clone()),
            _ => json!({}),
        };
        expected["mimeType"] = json!(row.media_type);

        let (status, file) = call(
            &router,
            "GET",
            &asset_file_uri(&space, &asset_id, row.path),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {file}"
        );
        assert_eq!(
            file["file"]["metadata"], expected,
            "case {case:?}: GetAssetFile reports metadata {:?}, expected {expected:?}",
            file["file"]["metadata"]
        );

        // The listing of the asset's files reports the same media type, so a read of one
        // file and a listing of them cannot disagree.
        let (status, listed) = call(
            &router,
            "GET",
            &format!("{}/files", asset_uri(&space, &asset_id)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssetFiles, got {status}: {listed}"
        );
        let item = listed["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["path"] == json!(row.path))
                    .cloned()
            })
            .unwrap_or_else(|| panic!("case {case:?}: no item for {:?} in {listed}", row.path));
        assert_eq!(
            item["metadata"], expected,
            "case {case:?}: the listing reports metadata {:?}, expected {expected:?}",
            item["metadata"]
        );
    }
}

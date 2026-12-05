// SPDX-License-Identifier: CC0-1.0

//! The media type an asset file's served `metadata` reports, across EVERY operation of the
//! file plane that serves that document.
//!
//! THE RULE: the `mimeType` member this service maintains in an asset file's served
//! `metadata` is a function of the STORED FILE'S PATH alone — the media type its extension
//! identifies in the registry of media types — so `CreateAssetFile`, `GetAssetFile`,
//! `ListAssetFiles` and `UpdateAssetFile` all report the same value for the same stored
//! file, and a write that changes the FORM the content is carried in (text ⇄ bytes) leaves
//! it as the path says. Only a path whose extension identifies no media type falls back to
//! the form the file was stored in, and only a media type the caller wrote into the file's
//! own metadata document replaces the maintained one.
//!
//! The catalog below is written out here rather than read off the service: each row names
//! the media type the IANA media-type registry names for that extension, and the rows span
//! extensions the asset plane's other suites store no file under (`.pdf`, `.svg`, `.css`,
//! `.zip`, `.gif`) beside `.md` and `.json`, so the rule is pinned past the cases that led
//! to it.
//!
//! Every row drives the operations through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    MEDIA_TYPE_MARKDOWN, MEDIA_TYPE_OCTET_STREAM,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is how
/// the router resolves which service claims a request. Signature verification is switched
/// off for these tests, so the signature is a placeholder.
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
        .map(|value| Bytes::from(serde_json::to_vec(value).expect("serialize request body")))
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
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "response body is not JSON ({error}): {}",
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
        "setup {name:?}: expected 201 from CreateAgentSpace, got {status}: {body}"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// A zip archive carrying `entries`, which is the form a bundle asset's content arrives in.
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

/// Create an asset of a type that holds a SET of files, so the file plane can add each
/// row's file to it, and return its id.
async fn create_bundle_asset(router: &MultiServiceRouter, space: &str, name: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": name},
            "content": {"zip": {
                "zipFile": aws_smithy_types::base64::encode(
                    zip_bundle(&[("bundled.md", b"bundled")]),
                )
            }},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: no assetId in {created}"))
        .to_string()
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files/{path}")
}

fn asset_files_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files")
}

/// The `metadata` document `ListAssetFiles` reports for the file stored at `path`.
async fn listed_metadata(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    case: &str,
    path: &str,
) -> Value {
    let (status, listed) = call(router, "GET", &asset_files_uri(space, asset), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListAssetFiles, got {status}: {listed}"
    );
    let items = listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no items in {listed}"));
    items
        .iter()
        .find(|item| item["path"] == json!(path))
        .map(|item| item["metadata"].clone())
        .unwrap_or_else(|| panic!("case {case:?}: no summary for {path:?} in {listed}"))
}

/// One row: the extension a file is stored under, and the media type the registry names
/// for it (`None` where it names none, so the stored form decides instead).
struct ExtensionRow {
    /// The extension, without its dot; the empty string for a path that has none.
    extension: &'static str,
    /// The media type the IANA media-type registry names for that extension.
    identified: Option<&'static str>,
}

/// The extensions this suite pins, each with the media type the IANA media-type registry
/// names for it. The last row has no extension at all, so nothing about the file's name
/// identifies a type.
const EXTENSION_ROWS: &[ExtensionRow] = &[
    ExtensionRow {
        extension: "md",
        identified: Some(MEDIA_TYPE_MARKDOWN),
    },
    ExtensionRow {
        extension: "json",
        identified: Some("application/json"),
    },
    ExtensionRow {
        extension: "pdf",
        identified: Some("application/pdf"),
    },
    ExtensionRow {
        extension: "svg",
        identified: Some("image/svg+xml"),
    },
    ExtensionRow {
        extension: "css",
        identified: Some("text/css"),
    },
    ExtensionRow {
        extension: "zip",
        identified: Some("application/zip"),
    },
    ExtensionRow {
        extension: "gif",
        identified: Some("image/gif"),
    },
    ExtensionRow {
        extension: "",
        identified: None,
    },
];

/// The media type a row's file must report while its content is held as `text` or not:
/// the type the extension identifies, or — where it identifies none — the form the file
/// was stored in.
fn expected_media_type(row: &ExtensionRow, text_body: bool) -> &'static str {
    match (row.identified, text_body) {
        (Some(identified), _) => identified,
        (None, true) => MEDIA_TYPE_MARKDOWN,
        (None, false) => MEDIA_TYPE_OCTET_STREAM,
    }
}

/// The path a row's file is stored at.
fn row_path(row: &ExtensionRow) -> String {
    match row.extension {
        "" => "surface/named-nothing".to_string(),
        extension => format!("surface/file.{extension}"),
    }
}

/// RULE: for the same stored file, every operation that serves its `metadata` reports the
/// media type the file's PATH identifies — the create that stored it, a read of it, the
/// listing it appears in, and the update that rewrote it — and a write that changes the
/// form the content is carried in does not change that value.
#[tokio::test]
async fn every_operation_reports_the_media_type_the_files_path_identifies() {
    let router = new_router();
    let space = create_space(&router, "mime-type-reporting-surface").await;
    let asset = create_bundle_asset(&router, &space, "reporting surface").await;

    for row in EXTENSION_ROWS {
        let path = row_path(row);
        let uri = asset_file_uri(&space, &asset, &path);

        // CREATE: the file arrives as TEXT, so a row whose extension identifies a media
        // type must report that type and not the markdown text falls back to.
        let case = format!("{path} created as text");
        let as_text = expected_media_type(row, true);
        let (status, created) = call(
            &router,
            "POST",
            &uri,
            Some(json!({"content": {"text": "{\"not\": \"typed by its syntax\"}"}})),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
        );
        assert_eq!(
            created["file"]["metadata"],
            json!({"mimeType": as_text}),
            "case {case:?}: CreateAssetFile served {:?}, expected {:?}",
            created["file"]["metadata"],
            json!({"mimeType": as_text})
        );

        // READ: the stored file reports what the create served.
        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"],
            json!({"mimeType": as_text}),
            "case {case:?}: GetAssetFile served {:?}, expected {:?}",
            read["file"]["metadata"],
            json!({"mimeType": as_text})
        );

        // LIST: the summary of the same file carries the same document.
        let listed = listed_metadata(&router, &space, &asset, &case, &path).await;
        assert_eq!(
            listed,
            json!({"mimeType": as_text}),
            "case {case:?}: ListAssetFiles served {listed:?}, expected {:?}",
            json!({"mimeType": as_text})
        );

        // UPDATE: the same file rewritten as BYTES. The path has not changed, so the
        // media type must not either — except where the path identifies none, which is
        // the only case the stored form decides.
        let case = format!("{path} rewritten as bytes");
        let as_bytes = expected_media_type(row, false);
        let (status, updated) = call(
            &router,
            "PATCH",
            &uri,
            Some(json!({"content": {"bytes": "AAECAw=="}})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
        );
        assert_eq!(
            updated["file"]["metadata"],
            json!({"mimeType": as_bytes}),
            "case {case:?}: UpdateAssetFile served {:?}, expected {:?}",
            updated["file"]["metadata"],
            json!({"mimeType": as_bytes})
        );

        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"],
            json!({"mimeType": as_bytes}),
            "case {case:?}: GetAssetFile served {:?}, expected {:?}",
            read["file"]["metadata"],
            json!({"mimeType": as_bytes})
        );

        let listed = listed_metadata(&router, &space, &asset, &case, &path).await;
        assert_eq!(
            listed,
            json!({"mimeType": as_bytes}),
            "case {case:?}: ListAssetFiles served {listed:?}, expected {:?}",
            json!({"mimeType": as_bytes})
        );
    }
}

/// RULE (the precedence the maintained value keeps): a media type the caller wrote into a
/// file's own metadata document is the file's DECLARED type, so every operation of the
/// file plane reports it instead of the one the path identifies — including after a write
/// that changes the form the content is carried in.
#[tokio::test]
async fn a_declared_media_type_is_what_every_operation_reports() {
    let router = new_router();
    let space = create_space(&router, "declared-across-the-surface").await;
    let asset = create_bundle_asset(&router, &space, "declared surface").await;

    // A type the registry names for none of the extensions above, so a response carrying
    // it can only be reporting what the caller declared.
    let declared = "application/vnd.sim2real.declared";
    let described = json!({"mimeType": declared, "reviewed": true});

    for row in EXTENSION_ROWS {
        let path = row_path(row);
        let case = format!("{path} declared as {declared}");
        let uri = asset_file_uri(&space, &asset, &path);

        let (status, created) = call(
            &router,
            "POST",
            &uri,
            Some(json!({
                "content": {"text": "# content"},
                "metadata": described.clone(),
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
        );
        assert_eq!(
            created["file"]["metadata"], described,
            "case {case:?}: CreateAssetFile served {:?}, expected {described:?}",
            created["file"]["metadata"]
        );

        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"], described,
            "case {case:?}: GetAssetFile served {:?}, expected {described:?}",
            read["file"]["metadata"]
        );

        let listed = listed_metadata(&router, &space, &asset, &case, &path).await;
        assert_eq!(
            listed, described,
            "case {case:?}: ListAssetFiles served {listed:?}, expected {described:?}"
        );

        // The content changes form; the declared type is the caller's and stays.
        let (status, updated) = call(
            &router,
            "PATCH",
            &uri,
            Some(json!({"content": {"bytes": "AAECAw=="}})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
        );
        assert_eq!(
            updated["file"]["metadata"], described,
            "case {case:?}: UpdateAssetFile served {:?}, expected {described:?}",
            updated["file"]["metadata"]
        );
    }
}

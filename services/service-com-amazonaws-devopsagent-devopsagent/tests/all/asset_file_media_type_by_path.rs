// SPDX-License-Identifier: CC0-1.0

//! The media type an asset file's served `metadata` reports, as a function of the file's
//! PATH, over a span of extensions and over both body variants.
//!
//! THE RULE: a file is typed by its NAME. The `mimeType` member this service maintains in
//! an asset file's served `metadata` document is the media type the file's path extension
//! identifies in the registry of media types, whichever body variant the content arrived in
//! and whatever the bytes happen to parse as; a path whose extension identifies no media
//! type falls back to the FORM the file was stored in (text is the markdown this plane's
//! assets are authored in, bytes are an opaque stream). A media type the caller wrote into
//! the file's own metadata document is the file's declared type and is reported instead.
//!
//! The expectations are written out here rather than read off the service: each row names
//! the media type the IANA media-type registry names for that extension, and the rows span
//! extensions the asset plane's other suites do not store files under (`.txt`, `.html`,
//! `.csv`, `.png`) beside the two they do (`.md`, `.json`), so the catalog is pinned past
//! the cases that led to it.
//!
//! Every row drives `CreateAssetFile` and the `GetAssetFile` read-back through the same
//! router the emulator serves, so the routes, status codes, protocol envelope and state are
//! all exercised.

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

/// A zip archive of one entry, which is how a bundle asset's content arrives.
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

/// Create a bundle asset the rows can add their files to, and return its id.
async fn create_bundle_asset(router: &MultiServiceRouter, space: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": "media types by path"},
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
        "setup: expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no assetId in {created}"))
        .to_string()
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files/{path}")
}

/// One row: the extension a file is stored under and the media type the registry names for
/// it, or `None` where the registry names none and the stored form decides instead.
struct ExtensionRow {
    /// The path's extension, without its dot; the empty string for a path that has none.
    extension: &'static str,
    /// The media type the IANA media-type registry names for that extension.
    identified: Option<&'static str>,
}

/// The extensions this suite pins, each with the media type the IANA media-type registry
/// names for it. The last three name no media type, so a file stored under one of them
/// falls back to the form it holds.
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
        extension: "txt",
        identified: Some("text/plain"),
    },
    ExtensionRow {
        extension: "html",
        identified: Some("text/html"),
    },
    ExtensionRow {
        extension: "csv",
        identified: Some("text/csv"),
    },
    ExtensionRow {
        extension: "png",
        identified: Some("image/png"),
    },
    ExtensionRow {
        extension: "bin",
        identified: Some(MEDIA_TYPE_OCTET_STREAM),
    },
    ExtensionRow {
        extension: "not-a-media-type",
        identified: None,
    },
    ExtensionRow {
        extension: "",
        identified: None,
    },
];

/// The media type one row must report for a file stored through `body`: the type the
/// extension identifies, or the form the file was stored in.
fn expected_media_type(row: &ExtensionRow, text_body: bool) -> &'static str {
    match (row.identified, text_body) {
        (Some(identified), _) => identified,
        (None, true) => MEDIA_TYPE_MARKDOWN,
        (None, false) => MEDIA_TYPE_OCTET_STREAM,
    }
}

/// RULE: the maintained `mimeType` of a stored file is the media type its PATH identifies,
/// for every extension below and for both body variants; where the extension identifies
/// none, the stored form decides.
#[tokio::test]
async fn a_stored_files_mime_type_is_the_one_its_extension_identifies() {
    let router = new_router();
    let space = create_space(&router, "media-types-by-path").await;
    let asset = create_bundle_asset(&router, &space).await;

    for row in EXTENSION_ROWS {
        // The SAME content under both body variants, so a row that disagrees shows that
        // the transport member still types the file.
        for (variant, body) in [
            ("text", json!({"text": "{\"not\": \"typed by its syntax\"}"})),
            ("bytes", json!({"bytes": "AAECAw=="})),
        ] {
            let path = match row.extension {
                "" => format!("by-path/{variant}-no-extension"),
                extension => format!("by-path/{variant}-file.{extension}"),
            };
            let case = format!("{path} as {variant}");
            let expected = expected_media_type(row, variant == "text");
            let uri = asset_file_uri(&space, &asset, &path);
            let (status, created) =
                call(&router, "POST", &uri, Some(json!({"content": body.clone()}))).await;
            assert_eq!(
                status, 201,
                "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
            );
            assert_eq!(
                created["file"]["metadata"],
                json!({"mimeType": expected}),
                "case {case:?}: expected the metadata {:?}, got {:?}",
                json!({"mimeType": expected}),
                created["file"]["metadata"]
            );

            // READ BACK: the stored file reports the same document the create served.
            let (status, read) = call(&router, "GET", &uri, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
            );
            assert_eq!(
                read["file"]["metadata"],
                json!({"mimeType": expected}),
                "case {case:?}: GetAssetFile reports {:?}, expected {:?}",
                read["file"]["metadata"],
                json!({"mimeType": expected})
            );
        }
    }
}

/// RULE (what the path does NOT decide): a media type the caller declared in the file's own
/// metadata document is reported for every one of these paths, so the maintained value only
/// ever COMPLETES a document.
#[tokio::test]
async fn a_declared_media_type_is_reported_whatever_the_path_identifies() {
    let router = new_router();
    let space = create_space(&router, "declared-beats-the-path").await;
    let asset = create_bundle_asset(&router, &space).await;

    // A type the registry names for none of the extensions below, so a row reporting it
    // can only have come from the caller's own document.
    let declared = "application/vnd.sim2real.probe";
    for row in EXTENSION_ROWS {
        let path = match row.extension {
            "" => "declared/no-extension".to_string(),
            extension => format!("declared/file.{extension}"),
        };
        let case = format!("{path} declared as {declared}");
        let uri = asset_file_uri(&space, &asset, &path);
        let (status, created) = call(
            &router,
            "POST",
            &uri,
            Some(json!({
                "content": {"text": "# content"},
                "metadata": {"mimeType": declared, "reviewed": true},
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
        );
        assert_eq!(
            created["file"]["metadata"],
            json!({"mimeType": declared, "reviewed": true}),
            "case {case:?}: expected the declared document back, got {:?}",
            created["file"]["metadata"]
        );
    }
}

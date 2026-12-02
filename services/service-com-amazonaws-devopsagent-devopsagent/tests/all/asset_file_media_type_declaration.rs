// SPDX-License-Identifier: CC0-1.0

//! What an asset file's served `metadata` says its content IS, across the create and the update
//! that wrote the file.
//!
//! THE RULE: `AssetFile$metadata` is an open `Document`, so the document a file is served with is
//! the one the CALLER wrote for it, completed with the member this service maintains for a file —
//! the media type of its content, under `mimeType` — and never with a member the caller wrote
//! replaced. What the service maintains is the FORM the file was stored in: text is the markdown
//! this plane's assets are authored in, bytes are an opaque stream, because nothing else about
//! them says what they are. The NAME the file is stored under and the syntax its bytes happen to
//! parse as are no part of it: a text file named for a data format, and a text file whose text IS
//! a document of that format, are both still the authored text they were stored as. A caller that
//! declares a media type of its own — on the create, or on a later update of the file's metadata —
//! declares what the file is, and that is what every read of it reports.
//!
//! Every row drives `CreateAssetFile`, `UpdateAssetFile` and the `GetAssetFile` read-back through
//! the same router the emulator serves, so the routes, status codes, protocol envelope and state
//! are all exercised. The rows differ along what the rule generalises over: the body variant the
//! content arrived in, what the content would parse as, what the file's path says about it (an
//! extension naming a data format, one naming text, one naming nothing, none at all), whether the
//! create declared a media type, and whether the update declares one, changes the content's form,
//! or leaves both alone.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    MEDIA_TYPE_MARKDOWN, MEDIA_TYPE_OCTET_STREAM,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is how the
/// router resolves which service claims a request. Signature verification is switched off for
/// these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// A media type a CALLER may declare for a file of its own, which is never one this service
/// maintains for a stored file (IANA `application/json`).
const DECLARED_JSON: &str = "application/json";

/// Another such declared type, for a row that declares one on the create (IANA `text/plain`).
const DECLARED_PLAIN_TEXT: &str = "text/plain";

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

/// Send one request and return its status and parsed body (`Value::Null` for an empty body).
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

/// Create an asset that holds a SET of files, so each row's file can be added to it.
async fn create_bundle_asset(router: &MultiServiceRouter, space: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": "declared media types"},
            "content": {"file": {"path": "docs/guide.md", "body": {"text": "# guide"}}},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .expect("no assetId from CreateAsset")
        .to_string()
}

fn asset_file_uri(space: &str, asset: &str, path: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}/files/{path}")
}

/// The document `described` with `mimeType` set to `media_type` where it names none: the
/// expectation the rule states, written out independently of the service's own helper.
fn completed_with(described: Option<&Value>, media_type: &str) -> Value {
    let mut members: Map<String, Value> = match described {
        Some(Value::Object(members)) => members.clone(),
        _ => Map::new(),
    };
    members
        .entry("mimeType".to_string())
        .or_insert_with(|| json!(media_type));
    Value::Object(members)
}

/// One row: how the file is created, how it is then updated, and the media type each of those
/// leaves the file reporting.
struct Row {
    case: &'static str,
    /// The path the file is stored at.
    path: &'static str,
    /// The `content` union the create carries.
    content: Value,
    /// The `metadata` document the create describes the file with, if any.
    described: Option<Value>,
    /// The media type the created file must report.
    created_media_type: &'static str,
    /// The `content` the update writes, if it writes one.
    updated_content: Option<Value>,
    /// The `metadata` fields the update writes, if it writes any.
    updated_metadata: Option<Value>,
    /// The media type the updated file must report.
    updated_media_type: &'static str,
}

#[tokio::test]
async fn a_files_served_media_type_is_the_form_it_holds_unless_the_caller_declares_one() {
    let rows: Vec<Row> = vec![
        Row {
            case: "a text file at a data-format path, typed by an update",
            path: "data.json",
            // Text that IS a JSON document, stored at a `.json` path: neither types the file.
            content: json!({"text": "{\"stage\": \"published\"}"}),
            described: None,
            created_media_type: MEDIA_TYPE_MARKDOWN,
            updated_content: None,
            updated_metadata: Some(json!({"mimeType": DECLARED_JSON})),
            updated_media_type: DECLARED_JSON,
        },
        Row {
            case: "a text file declared otherwise on the create, re-declared by the update",
            path: "notes.md",
            content: json!({"text": "# notes"}),
            described: Some(json!({"mimeType": DECLARED_PLAIN_TEXT, "reviewed": true})),
            created_media_type: DECLARED_PLAIN_TEXT,
            updated_content: None,
            updated_metadata: Some(json!({"mimeType": DECLARED_JSON})),
            updated_media_type: DECLARED_JSON,
        },
        Row {
            case: "a bytes file at a text path, left undeclared by the update",
            path: "binary.md",
            content: json!({"bytes": "AAECAw=="}),
            described: None,
            created_media_type: MEDIA_TYPE_OCTET_STREAM,
            updated_content: Some(json!({"bytes": "BAUGBw=="})),
            updated_metadata: None,
            updated_media_type: MEDIA_TYPE_OCTET_STREAM,
        },
        Row {
            case: "a text file at a path with no extension, turned into bytes by the update",
            path: "docs/README",
            content: json!({"text": "read me"}),
            described: None,
            created_media_type: MEDIA_TYPE_MARKDOWN,
            // The form the update LEAVES is what the service then maintains for the file.
            updated_content: Some(json!({"bytes": "AAECAw=="})),
            updated_metadata: None,
            updated_media_type: MEDIA_TYPE_OCTET_STREAM,
        },
        Row {
            case: "a text file at a path whose extension names nothing",
            path: "payload.not-an-extension",
            content: json!({"text": "[1, 2, 3]"}),
            described: Some(json!({"owner": "team"})),
            created_media_type: MEDIA_TYPE_MARKDOWN,
            updated_content: Some(json!({"text": "[4]"})),
            updated_metadata: None,
            updated_media_type: MEDIA_TYPE_MARKDOWN,
        },
    ];

    let router = new_router();
    let space = create_space(&router, "declared-media-types").await;
    let asset = create_bundle_asset(&router, &space).await;

    for row in &rows {
        let case = row.case;
        let uri = asset_file_uri(&space, &asset, row.path);

        let mut request = json!({"content": row.content.clone()});
        if let Some(described) = &row.described {
            request["metadata"] = described.clone();
        }
        let (status, created) = call(&router, "POST", &uri, Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAssetFile, got {status}: {created}"
        );
        let expected = completed_with(row.described.as_ref(), row.created_media_type);
        assert_eq!(
            created["file"]["metadata"], expected,
            "case {case:?}: CreateAssetFile served metadata {:?}, expected {expected:?}",
            created["file"]["metadata"]
        );

        // READ BACK: a read of the stored file reports the same document the create served.
        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"], expected,
            "case {case:?}: GetAssetFile served metadata {:?}, expected {expected:?}",
            read["file"]["metadata"]
        );

        // The update, which may write content, metadata, or both.
        let mut update = json!({});
        if let Some(content) = &row.updated_content {
            update["content"] = content.clone();
        }
        if let Some(metadata) = &row.updated_metadata {
            update["metadata"] = metadata.clone();
        }
        let (status, updated) = call(&router, "PATCH", &uri, Some(update)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
        );

        // What the file carries after the update: the members the create described, the members
        // the update wrote, and the maintained media type wherever none of them declared one.
        let mut described_now: Map<String, Value> = match &row.described {
            Some(Value::Object(members)) => members.clone(),
            _ => Map::new(),
        };
        if let Some(Value::Object(members)) = &row.updated_metadata {
            for (field, value) in members {
                described_now.insert(field.clone(), value.clone());
            }
        }
        let described_now = Value::Object(described_now);
        let expected = completed_with(Some(&described_now), row.updated_media_type);
        assert_eq!(
            updated["file"]["metadata"], expected,
            "case {case:?}: UpdateAssetFile served metadata {:?}, expected {expected:?}",
            updated["file"]["metadata"]
        );

        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile after the update, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"], expected,
            "case {case:?}: GetAssetFile served metadata {:?} after the update, expected \
             {expected:?}",
            read["file"]["metadata"]
        );
        // The content the file holds is what the write stored, so the media type reported above
        // is about THAT content.
        let content_now = row
            .updated_content
            .clone()
            .unwrap_or_else(|| row.content.clone());
        assert_eq!(
            read["file"]["content"], content_now,
            "case {case:?}: GetAssetFile served the content {:?}, expected {content_now:?}",
            read["file"]["content"]
        );
    }

    // The listing of the asset's files reports every file the same way a read of it does, so a
    // client cannot be told two media types for one file.
    let (status, listed) = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset}/files"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the listing: expected 200 from ListAssetFiles, got {status}: {listed}"
    );
    let items = listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the listing: no items in {listed}"))
        .clone();
    for row in &rows {
        let case = row.case;
        let item = items
            .iter()
            .find(|item| item["path"] == json!(row.path))
            .unwrap_or_else(|| panic!("case {case:?}: the listing reports no {:?}", row.path));
        let (status, read) = call(
            &router,
            "GET",
            &asset_file_uri(&space, &asset, row.path),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            item["metadata"], read["file"]["metadata"],
            "case {case:?}: the listing reports metadata {:?} where the read reports {:?}",
            item["metadata"], read["file"]["metadata"]
        );
    }
}

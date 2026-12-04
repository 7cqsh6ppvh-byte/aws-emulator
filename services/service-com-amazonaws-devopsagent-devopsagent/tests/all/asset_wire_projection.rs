// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what the asset plane PROJECTS onto the wire: the form every
//! asset, asset file, file summary and revision reports its instants in, the identity an
//! asset is attributed to, the media type a stored file carries, and what an `UpdateAsset`
//! leaves behind for a later read.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    asset_metadata_quota_message, missing_metadata_field_message, MAX_ASSET_METADATA_FIELDS,
    MEDIA_TYPE_MARKDOWN, MEDIA_TYPE_OCTET_STREAM,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is how
/// the router resolves which service claims a request. Signature verification is switched
/// off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// A second caller: the same scope signed with ANOTHER access key, so a case can tell one
/// principal's attribution from another's.
const OTHER_AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDSECONDCALLER/20260101/us-west-2/aidevops/aws4_request, ",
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

/// Send one request signed with `authorization` and return its status and parsed body
/// (`Value::Null` for an empty body).
async fn call_as(
    router: &MultiServiceRouter,
    authorization: &str,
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
        .header("authorization", authorization);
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

/// Send one request as the default caller.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call_as(router, AUTHORIZATION, method, uri, body).await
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

/// A zip archive carrying `entries`, built with the same crate the handlers read one with.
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

/// Create an asset whose content is a BUNDLE of `entries`, as the caller `authorization`
/// names, and return the whole `CreateAsset` response.
async fn create_bundle_asset_as(
    router: &MultiServiceRouter,
    authorization: &str,
    space: &str,
    case: &str,
    title: &str,
    entries: &[(&str, &[u8])],
) -> Value {
    let (status, created) = call_as(
        router,
        authorization,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": "artifact",
            "metadata": {"title": title},
            "content": {
                "zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(entries))}
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created
}

/// Create a bundle asset as the default caller.
async fn create_bundle_asset(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    title: &str,
    entries: &[(&str, &[u8])],
) -> Value {
    create_bundle_asset_as(router, AUTHORIZATION, space, case, title, entries).await
}

/// Create an asset of a BUNDLE type whose content is a bundle of `entries`, and
/// return the whole `CreateAsset` response.
///
/// A `skill` holds a SET of files, so the file plane can create a file in one; the
/// metadata member it is named by comes from this service's own asset type table
/// (`ASSET_TYPE_RULES` in `src/state.rs`).
async fn create_skill_asset(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    name: &str,
    entries: &[(&str, &[u8])],
) -> Value {
    let (status, created) = call(
        router,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": name},
            "content": {
                "zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(entries))}
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created
}

/// The `assetId` of a `CreateAsset` response.
fn minted_asset(case: &str, created: &Value) -> String {
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
        .to_string()
}

/// The media type this service MAINTAINS for a stored file, as the rule states it: the
/// media type the file's own PATH identifies — its extension read against the registry of
/// media types — and, for a path whose extension identifies none, the FORM the file was
/// stored in (text is the markdown this service's assets are authored in, bytes are an
/// opaque stream).
///
/// Written out here from the rule rather than read off the service, so a suite asserting
/// a file's served metadata states the expectation independently; the table carries the
/// extensions these suites store files under, each the media type the IANA registry names
/// for it, and what each content kind falls back to is pinned case by case in
/// [`a_files_media_type_is_the_one_its_path_identifies`]. A media type the caller wrote
/// into the file's own metadata document is the file's DECLARED type and is reported
/// instead of this one.
pub(crate) fn served_media_type(path: &str, content: &Value) -> &'static str {
    let extension = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let identified = match extension.as_deref() {
        Some("md" | "markdown") => Some(MEDIA_TYPE_MARKDOWN),
        Some("json") => Some(MEDIA_TYPE_JSON),
        Some("txt") => Some("text/plain"),
        Some("bin") => Some(MEDIA_TYPE_OCTET_STREAM),
        _ => None,
    };
    if let Some(identified) = identified {
        return identified;
    }
    match (
        content.get("text").and_then(Value::as_str),
        content.get("bytes").and_then(Value::as_str),
    ) {
        (Some(_), _) => MEDIA_TYPE_MARKDOWN,
        (None, Some(_)) => MEDIA_TYPE_OCTET_STREAM,
        (None, None) => panic!("a file's content is text or bytes, got {content}"),
    }
}

/// A media type both the registry of media types and a caller may name for a file
/// (IANA `application/json`).
pub(crate) const MEDIA_TYPE_JSON: &str = "application/json";

/// The whole epoch seconds one reported instant carries, asserted to be a JSON number
/// with no sub-second part.
fn whole_epoch_seconds(case: &str, member: &str, body: &Value, pointer: &str) -> u64 {
    let value = body
        .pointer(pointer)
        .unwrap_or_else(|| panic!("case {case:?}: no {pointer} in {body}"));
    let number = value
        .as_number()
        .unwrap_or_else(|| panic!("case {case:?}: {member} is {value}, not epoch seconds"));
    number.as_u64().unwrap_or_else(|| {
        panic!("case {case:?}: {member} is {value}, not a whole number of epoch seconds")
    })
}

/// One projection under test: the response member a path names, and where its two instants
/// live in that response.
struct InstantRow {
    case: &'static str,
    created_at: &'static str,
    updated_at: &'static str,
}

/// RULE: every instant the asset plane reports — on an asset, on one of its files, on a
/// listed file summary and on a listed revision — crosses the wire in the protocol's
/// default form for a `Timestamp` the model pins no format on: epoch seconds, as a JSON
/// number, at whole-second resolution, and an instant of last change is never before the
/// instant of creation.
#[tokio::test]
async fn every_asset_plane_instant_is_reported_as_whole_epoch_seconds() {
    let router = new_router();
    let space = create_space(&router, "asset-instant-form").await;

    let created = create_skill_asset(
        &router,
        &space,
        "instant form",
        "instant form",
        &[("docs/guide.md", b"# guide")],
    )
    .await;
    let asset = minted_asset("instant form", &created);

    // Every response of the plane that carries an instant, in the order a client reaches
    // them: the create, the read, the file plane's own create, update and read, the
    // listings and the asset update. `ListAssets` is left out while it is still a
    // scaffold stub (its own issue owns that); it projects the same `Asset` the rows
    // below do.
    let (_, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
    let (_, created_file) = call(
        &router,
        "POST",
        &asset_file_uri(&space, &asset, "notes/extra.md"),
        Some(json!({"content": {"text": "extra"}})),
    )
    .await;
    let (_, updated_file) = call(
        &router,
        "PATCH",
        &asset_file_uri(&space, &asset, "notes/extra.md"),
        Some(json!({"content": {"text": "extra, revised"}})),
    )
    .await;
    let (_, read_file) = call(
        &router,
        "GET",
        &asset_file_uri(&space, &asset, "notes/extra.md"),
        None,
    )
    .await;
    let (_, listed_files) = call(
        &router,
        "GET",
        &format!("{}/files", asset_uri(&space, &asset)),
        None,
    )
    .await;
    let (_, listed_versions) = call(
        &router,
        "GET",
        &format!("{}/versions", asset_uri(&space, &asset)),
        None,
    )
    .await;
    let (_, updated) = call(
        &router,
        "PATCH",
        &asset_uri(&space, &asset),
        Some(json!({"metadata": {"title": "instant form, revised"}})),
    )
    .await;

    // Each row: the response, and the two instants it reports.
    let rows: Vec<(&Value, InstantRow)> = vec![
        (
            &created,
            InstantRow {
                case: "CreateAsset",
                created_at: "/asset/createdAt",
                updated_at: "/asset/updatedAt",
            },
        ),
        (
            &read,
            InstantRow {
                case: "GetAsset",
                created_at: "/asset/createdAt",
                updated_at: "/asset/updatedAt",
            },
        ),
        (
            &updated,
            InstantRow {
                case: "UpdateAsset",
                created_at: "/asset/createdAt",
                updated_at: "/asset/updatedAt",
            },
        ),
        (
            &created_file,
            InstantRow {
                case: "CreateAssetFile",
                created_at: "/file/createdAt",
                updated_at: "/file/updatedAt",
            },
        ),
        (
            &updated_file,
            InstantRow {
                case: "UpdateAssetFile",
                created_at: "/file/createdAt",
                updated_at: "/file/updatedAt",
            },
        ),
        (
            &read_file,
            InstantRow {
                case: "GetAssetFile",
                created_at: "/file/createdAt",
                updated_at: "/file/updatedAt",
            },
        ),
        (
            &listed_files,
            InstantRow {
                case: "ListAssetFiles",
                created_at: "/items/0/createdAt",
                updated_at: "/items/0/updatedAt",
            },
        ),
        (
            &listed_versions,
            InstantRow {
                case: "ListAssetVersions",
                created_at: "/items/0/createdAt",
                updated_at: "/items/0/updatedAt",
            },
        ),
    ];

    for (body, row) in &rows {
        let case = row.case;
        let created_at = whole_epoch_seconds(case, "createdAt", body, row.created_at);
        let updated_at = whole_epoch_seconds(case, "updatedAt", body, row.updated_at);
        assert!(
            updated_at >= created_at,
            "case {case:?}: updatedAt {updated_at} is before createdAt {created_at}"
        );
    }
}

/// The attribution object a response carries at `pointer`, asserted to name a principal.
fn attribution(case: &str, body: &Value, pointer: &str) -> Value {
    let identity = body
        .pointer(pointer)
        .unwrap_or_else(|| panic!("case {case:?}: no {pointer} in {body}"));
    let uid = identity["uid"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no uid in {identity}"));
    // The `uid` names the principal: the canonical UUID text, 36 characters in the
    // hyphenated 8-4-4-4-12 groups.
    assert_eq!(
        uid.len(),
        36,
        "case {case:?}: uid {uid:?} is not the 36-character canonical UUID text"
    );
    assert!(
        uid.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase() || c == '-'),
        "case {case:?}: uid {uid:?} is not lowercase hexadecimal in hyphenated groups"
    );
    assert_eq!(
        identity["displayName"],
        json!("IAM role user"),
        // The one kind the recorded responses carry: the recorded `creator`/`editor` of
        // the step this suite's rule comes from names it and no other
        // (`issues/things-that-now-work/20261127T212020Z-devops-agent-asset-and-assetfile-projections-omit-creator.md`).
        "case {case:?}: displayName is {:?}",
        identity["displayName"]
    );
    identity.clone()
}

/// One change to an asset: the request that makes it, and the name a case reports it by.
struct ChangeRow {
    case: &'static str,
    method: &'static str,
    /// The path the change is addressed to, relative to the asset: empty for the asset
    /// itself, otherwise the file it names.
    file: Option<&'static str>,
    body: Option<Value>,
}

/// RULE: an asset is attributed to the identity that created it, reported as `creator` by
/// every read of it, and to the identity that last changed it, reported as `editor` once
/// something has changed it and absent while nothing has; each identity names the
/// principal the request was signed as and the kind of identity it is.
#[tokio::test]
async fn an_asset_carries_the_identity_that_created_it_and_the_one_that_last_changed_it() {
    // The rows differ along what the rule generalises over: WHICH change is made to the
    // asset — its metadata, its content through the asset, a file added, a file replaced,
    // a file removed — because every one of them is a change to the asset.
    let rows = vec![
        ChangeRow {
            case: "the asset's metadata is updated",
            method: "PATCH",
            file: None,
            body: Some(json!({"metadata": {"title": "edited"}})),
        },
        ChangeRow {
            case: "the asset's content is updated",
            method: "PATCH",
            file: None,
            body: Some(
                json!({"content": {"file": {"path": "docs/guide.md", "body": {"text": "new"}}}}),
            ),
        },
        ChangeRow {
            case: "a file is added",
            method: "POST",
            file: Some("docs/added.md"),
            body: Some(json!({"content": {"text": "added"}})),
        },
        ChangeRow {
            case: "a file is replaced",
            method: "PATCH",
            file: Some("docs/guide.md"),
            body: Some(json!({"content": {"text": "replaced"}})),
        },
        ChangeRow {
            case: "a file is removed",
            method: "DELETE",
            file: Some("docs/spare.md"),
            body: None,
        },
    ];

    let router = new_router();
    let space = create_space(&router, "asset-attribution").await;

    for row in &rows {
        let case = row.case;
        // One asset per row, so what each row observes is its own. A `skill` holds a
        // SET of files, so the row that ADDS a file can.
        let created = create_skill_asset(
            &router,
            &space,
            case,
            case,
            &[("docs/guide.md", b"# guide"), ("docs/spare.md", b"# spare")],
        )
        .await;
        let asset = minted_asset(case, &created);

        // The create itself reports the creator, and nothing has edited the asset yet.
        let creator = attribution(case, &created, "/asset/creator");
        assert!(
            created["asset"]["editor"].is_null(),
            "case {case:?}: a freshly created asset reports an editor {:?}",
            created["asset"]["editor"]
        );
        // A READ reports the same creator the create did.
        let (status, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_eq!(
            read["asset"]["creator"], creator,
            "case {case:?}: GetAsset reports creator {:?}, not the create's {creator:?}",
            read["asset"]["creator"]
        );
        assert!(
            read["asset"]["editor"].is_null(),
            "case {case:?}: an asset nothing has changed reports an editor {:?}",
            read["asset"]["editor"]
        );

        // The change is made by the OTHER caller, so the identity it is attributed to is
        // that caller's and not the creator's.
        let uri = match row.file {
            Some(path) => asset_file_uri(&space, &asset, path),
            None => asset_uri(&space, &asset),
        };
        let (status, changed) = call_as(
            &router,
            OTHER_AUTHORIZATION,
            row.method,
            &uri,
            row.body.clone(),
        )
        .await;
        assert!(
            status == 200 || status == 201,
            "case {case:?}: expected a success from {} {uri}, got {status}: {changed}",
            row.method
        );

        let (status, after) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {after}"
        );
        let editor = attribution(case, &after, "/asset/editor");
        assert_eq!(
            after["asset"]["creator"], creator,
            "case {case:?}: a change moved the creator to {:?}",
            after["asset"]["creator"]
        );
        assert_ne!(
            editor, creator,
            "case {case:?}: the change was signed by another principal, so the editor must \
             not be the creator, but both are {editor:?}"
        );
    }
}

/// One update under test: what it names, and what the asset reports afterwards.
struct UpdateRow {
    case: &'static str,
    body: Value,
    /// The metadata members the asset carries after the update, beside the `status` the
    /// service maintains.
    expected_metadata: Value,
    /// Whether the update mints the asset's next revision.
    mints_a_revision: bool,
    /// The file the update leaves at `docs/guide.md`, when it changes it.
    expected_guide: Option<&'static str>,
}

/// RULE: `UpdateAsset` replaces the metadata fields the request names and keeps every
/// other field the asset carries, applies the content update it names (one file adds or
/// replaces that file, a bundle replaces every file, a source URL names content outside
/// this emulator and so leaves the files as they are), mints the asset's next revision
/// whenever it changes what the asset holds or how it is described, and leaves the asset
/// as every later read reports it; a request that names neither metadata nor content
/// changes nothing.
#[tokio::test]
async fn an_update_replaces_the_named_metadata_fields_and_mints_the_next_revision() {
    // The rows differ along what the rule generalises over: which member the update names
    // (metadata, content, both, neither), which content variant it carries (a file, a
    // bundle, a source URL) and whether the field it names is one the asset already
    // carries.
    let rows = vec![
        UpdateRow {
            case: "one metadata field replaced",
            body: json!({"metadata": {"title": "after update"}}),
            expected_metadata: json!({"title": "after update", "owner": "docs"}),
            mints_a_revision: true,
            expected_guide: None,
        },
        UpdateRow {
            case: "a metadata field the asset did not carry",
            body: json!({"metadata": {"stage": "published"}}),
            expected_metadata: json!({
                "title": "before update", "owner": "docs", "stage": "published"
            }),
            mints_a_revision: true,
            expected_guide: None,
        },
        UpdateRow {
            case: "one file of the content replaced",
            body: json!({"content": {"file": {"path": "docs/guide.md", "body": {"text": "v2"}}}}),
            expected_metadata: json!({"title": "before update", "owner": "docs"}),
            mints_a_revision: true,
            expected_guide: Some("v2"),
        },
        UpdateRow {
            case: "metadata and content together",
            body: json!({
                "metadata": {"title": "both"},
                "content": {"file": {"path": "docs/guide.md", "body": {"text": "v3"}}},
            }),
            expected_metadata: json!({"title": "both", "owner": "docs"}),
            mints_a_revision: true,
            expected_guide: Some("v3"),
        },
        UpdateRow {
            case: "a source URL the content re-syncs from",
            body: json!({"content": {"sourceUrl": {"url": "https://example.test/pack.zip"}}}),
            expected_metadata: json!({"title": "before update", "owner": "docs"}),
            // The source the asset imports from is what the update changed, so it is an
            // accepted update and moves the asset to its next revision; nothing is
            // fetched (this emulator makes no outbound connections), so the files the
            // revision holds are the ones it held before.
            mints_a_revision: true,
            expected_guide: Some("# guide"),
        },
        UpdateRow {
            case: "neither metadata nor content",
            body: json!({}),
            expected_metadata: json!({"title": "before update", "owner": "docs"}),
            mints_a_revision: false,
            expected_guide: Some("# guide"),
        },
    ];

    let router = new_router();
    let space = create_space(&router, "asset-update").await;

    for row in &rows {
        let case = row.case;
        // One asset per row, so what each row updates is its own. A `runbook` is a
        // type this service models no item schema for, so every metadata member a
        // request names is stored and the merge itself is what the rows observe;
        // which members an asset of a type the service DOES model keeps is the
        // subject of `asset_metadata_and_deletion`.
        let (status, created) = call(
            &router,
            "POST",
            &assets_uri(&space),
            Some(json!({
                "assetType": "runbook",
                "metadata": {"title": "before update", "owner": "docs"},
                "content": {
                    "zip": {
                        "zipFile": aws_smithy_types::base64::encode(
                            zip_bundle(&[("docs/guide.md", b"# guide")]),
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
        let asset = minted_asset(case, &created);

        let (status, updated) = call(
            &router,
            "PATCH",
            &asset_uri(&space, &asset),
            Some(row.body.clone()),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAsset, got {status}: {updated}"
        );

        // The metadata the asset carries is the merge the rule states, completed with the
        // `status` member the service maintains for every asset.
        let mut expected = row.expected_metadata.clone();
        expected["status"] = json!("ACTIVE");
        let expected_version = if row.mints_a_revision { 2 } else { 1 };
        assert_eq!(
            updated["asset"]["metadata"], expected,
            "case {case:?}: the update reports metadata {:?}, expected {expected:?}",
            updated["asset"]["metadata"]
        );
        assert_eq!(
            updated["asset"]["version"],
            json!(expected_version),
            "case {case:?}: the update reports version {:?}, expected {expected_version}",
            updated["asset"]["version"]
        );

        // ROUND TRIP: a read of the asset reports exactly what the update stored.
        let (status, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_eq!(
            read["asset"], updated["asset"],
            "case {case:?}: GetAsset reports {:?}, not the asset the update stored {:?}",
            read["asset"], updated["asset"]
        );

        // ... and so does a read of the file the content update named.
        if let Some(text) = row.expected_guide {
            let (status, file) = call(
                &router,
                "GET",
                &asset_file_uri(&space, &asset, "docs/guide.md"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetAssetFile, got {status}: {file}"
            );
            let expected_content = if text == "# guide" {
                // The file the bundle materialised is stored as the bytes it held.
                json!({"bytes": aws_smithy_types::base64::encode(text.as_bytes())})
            } else {
                json!({"text": text})
            };
            assert_eq!(
                file["file"]["content"], expected_content,
                "case {case:?}: the file reports content {:?}, expected {expected_content:?}",
                file["file"]["content"]
            );
        }
    }

    // `@idempotencyToken`: the same token applied twice mints ONE revision, and the
    // repeat reports the asset that update left.
    let created = create_bundle_asset(
        &router,
        &space,
        "idempotent update",
        "before update",
        &[("docs/guide.md", b"# guide")],
    )
    .await;
    let asset = minted_asset("idempotent update", &created);
    let request = json!({"metadata": {"title": "after update"}, "clientToken": "token-1"});
    let (status, first) = call(
        &router,
        "PATCH",
        &asset_uri(&space, &asset),
        Some(request.clone()),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the idempotent update: expected 200, got {status}: {first}"
    );
    let (status, replayed) = call(&router, "PATCH", &asset_uri(&space, &asset), Some(request)).await;
    assert_eq!(
        status, 200,
        "case the idempotent replay: expected 200, got {status}: {replayed}"
    );
    assert_eq!(
        replayed["asset"], first["asset"],
        "case the idempotent replay: reports {:?}, not what the update stored {:?}",
        replayed["asset"], first["asset"]
    );
    assert_eq!(
        replayed["asset"]["version"],
        json!(2),
        "case the idempotent replay: the asset moved to revision {:?}, so the token minted \
         a second one",
        replayed["asset"]["version"]
    );

    // BACKED: what an asset holds follows BOTH its type and the content it now holds.
    // An asset of a single-document type created from a SINGLE file holds a SET of
    // files once a bundle replaces its content, so the file plane takes one more file
    // into it instead of refusing every path, and removing one leaves the asset
    // behind. (Which types hold one file is the subject of `asset_files` and
    // `asset_file_additions`.)
    let (status, one_file) = call(
        &router,
        "POST",
        &assets_uri(&space),
        Some(json!({
            "assetType": "artifact",
            "metadata": {"title": "one file, then a bundle"},
            "content": {"file": {"path": "docs/only.md", "body": {"text": "# only"}}},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case the one-file asset: expected 201 from CreateAsset, got {status}: {one_file}"
    );
    let asset = minted_asset("one file, then a bundle", &one_file);
    // While its content IS one file, no second file can be created in it.
    let (status, refused) = call(
        &router,
        "POST",
        &asset_file_uri(&space, &asset, "docs/second.md"),
        Some(json!({"content": {"text": "second"}})),
    )
    .await;
    assert_eq!(
        status, 400,
        "case the one-file asset: expected 400 adding a second file, got {status}: {refused}"
    );
    let (status, replaced) = call(
        &router,
        "PATCH",
        &asset_uri(&space, &asset),
        Some(json!({
            "content": {"zip": {"zipFile": aws_smithy_types::base64::encode(
                zip_bundle(&[("docs/a.md", b"# a"), ("docs/b.md", b"# b")]),
            )}},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the bundle that replaces it: expected 200 from UpdateAsset, got {status}: {replaced}"
    );
    let (status, added) = call(
        &router,
        "POST",
        &asset_file_uri(&space, &asset, "docs/second.md"),
        Some(json!({"content": {"text": "second"}})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case the bundle that replaces it: the asset holds a set of files now, so a file \
         plane create must be taken; got {status}: {added}"
    );
    let (status, deleted) = call(
        &router,
        "DELETE",
        &asset_file_uri(&space, &asset, "docs/second.md"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case the bundle that replaces it: expected 200 from DeleteAssetFile, got {status}: {deleted}"
    );
    let (status, still_there) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
    assert_eq!(
        status, 200,
        "case the bundle that replaces it: removing one file of the set took the asset with \
         it; got {status}: {still_there}"
    );
}

/// RULE: an update is refused, and changes nothing, when what it names is no update this
/// service can apply: metadata that is not a set of members, a metadata field a required
/// one would be left unset by, metadata that would take the asset past the fields one
/// holds, an asset the space holds none of, and a space the caller reaches none of.
#[tokio::test]
async fn an_update_this_service_cannot_apply_is_refused_and_changes_nothing() {
    let router = new_router();
    let space = create_space(&router, "asset-update-refusals").await;
    let created = create_bundle_asset(
        &router,
        &space,
        "refusals",
        "before update",
        &[("docs/guide.md", b"# guide")],
    )
    .await;
    let asset = minted_asset("refusals", &created);

    // One field more than an asset's metadata holds, so the merge the update asks for
    // would take it past the bound the service publishes.
    let past_the_bound: Value = (0..=MAX_ASSET_METADATA_FIELDS)
        .map(|field| (format!("field-{field}"), json!("value")))
        .collect::<serde_json::Map<String, Value>>()
        .into();

    // Each row: the case, the asset the update addresses, the body it carries, and the
    // status and error code the service answers.
    let rows: Vec<(&str, String, Value, u16, &str)> = vec![
        (
            "metadata that is not a set of members",
            asset_uri(&space, &asset),
            json!({"metadata": "a title"}),
            400,
            "ValidationException",
        ),
        (
            "metadata that unsets a field the asset type requires",
            asset_uri(&space, &asset),
            json!({"metadata": {"title": null}}),
            400,
            "ValidationException",
        ),
        (
            "metadata past the fields one asset holds",
            asset_uri(&space, &asset),
            json!({"metadata": past_the_bound}),
            402,
            "ServiceQuotaExceededException",
        ),
        (
            "an asset the space holds none of",
            asset_uri(&space, "absent-asset"),
            json!({"metadata": {"title": "after"}}),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a space the caller reaches none of",
            asset_uri("agentspace-ffffffffffffffff", &asset),
            json!({"metadata": {"title": "after"}}),
            403,
            "AccessDeniedException",
        ),
    ];

    for (case, uri, body, expected_status, expected_code) in &rows {
        let (status, refused) = call(&router, "PATCH", uri, Some(body.clone())).await;
        assert_eq!(
            status, *expected_status,
            "case {case:?}: expected {expected_status} from UpdateAsset, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            *expected_code,
            "case {case:?}: expected {expected_code}, got {refused}"
        );
    }

    // The refusal naming the field the type requires words it the way every other
    // refusal of that requirement does, and so does the one naming the metadata bound.
    let (_, refused) = call(
        &router,
        "PATCH",
        &asset_uri(&space, &asset),
        Some(json!({"metadata": {"title": null}})),
    )
    .await;
    assert_eq!(
        refused["message"],
        json!(missing_metadata_field_message(
            "title",
            "Artifact knowledge"
        )),
        "case the unset required field: message is {:?}",
        refused["message"]
    );
    let (_, refused) = call(
        &router,
        "PATCH",
        &asset_uri(&space, &asset),
        Some(json!({"metadata": (0..=MAX_ASSET_METADATA_FIELDS)
            .map(|field| (format!("field-{field}"), json!("value")))
            .collect::<serde_json::Map<String, Value>>()})),
    )
    .await;
    assert_eq!(
        refused["message"],
        json!(asset_metadata_quota_message()),
        "case the metadata bound: message is {:?}",
        refused["message"]
    );

    // BACKED: none of the refusals changed the asset.
    let (status, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
    assert_eq!(
        status, 200,
        "after the refusals: expected 200 from GetAsset, got {status}: {read}"
    );
    assert_eq!(
        read["asset"], created["asset"],
        "after the refusals: the asset reads back as {:?}, not as it was created {:?}",
        read["asset"], created["asset"]
    );
}

/// One file whose media type is under test: the path it is stored at, the content it
/// holds, and the media type the service reports for that content.
struct MediaTypeRow {
    path: &'static str,
    content: Value,
    media_type: &'static str,
}

/// RULE: the media type this service maintains for a stored file is the one its own PATH
/// identifies — the extension read against the registry of media types — so the syntax its
/// bytes happen to parse as and the transport member they arrived in do not decide it; a
/// path whose extension identifies no media type falls back to the FORM the file was stored
/// in (text is the markdown this service's assets are authored in, bytes are an opaque
/// stream); and a media type the caller declared in the file's own metadata document is
/// kept as they wrote it and reported instead.
#[tokio::test]
async fn a_files_media_type_is_the_one_its_path_identifies() {
    // The rows differ along what the rule generalises over: what the content IS (a JSON
    // object, a JSON array, a JSON document arriving as bytes, markdown text, a bare JSON
    // scalar, empty content, opaque bytes), the body variant it arrived in, and what the
    // file's PATH says about it (an extension naming the content's format, one naming
    // another format, none at all).
    let rows = vec![
        MediaTypeRow {
            path: "docs/guide.md",
            content: json!({"text": "# guide, revised"}),
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaTypeRow {
            // The content reads as a JSON document and the path says markdown: the NAME
            // types the file, so it is markdown.
            path: "settings.md",
            content: json!({"text": "{\"stage\": \"published\", \"replicas\": 2}"}),
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaTypeRow {
            // Markdown text at a path that says JSON: the name types the file, whatever
            // its bytes read as.
            path: "data.json",
            content: json!({"text": "# not json at all"}),
            media_type: MEDIA_TYPE_JSON,
        },
        MediaTypeRow {
            path: "rows.json",
            content: json!({"text": "[1, 2, 3]"}),
            media_type: MEDIA_TYPE_JSON,
        },
        MediaTypeRow {
            // Content that reads as a JSON document, arrived as BYTES, at a path whose
            // extension identifies nothing: the stored form decides.
            path: "packed/manifest",
            content: json!({"bytes": aws_smithy_types::base64::encode(b"{\"packed\": true}")}),
            media_type: MEDIA_TYPE_OCTET_STREAM,
        },
        MediaTypeRow {
            // A bare scalar: valid JSON text, stored as text, at a JSON path.
            path: "count.json",
            content: json!({"text": "42"}),
            media_type: MEDIA_TYPE_JSON,
        },
        MediaTypeRow {
            path: "empty.md",
            content: json!({"text": ""}),
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaTypeRow {
            path: "payload.bin",
            content: json!({"bytes": "AAECAw=="}),
            media_type: MEDIA_TYPE_OCTET_STREAM,
        },
        MediaTypeRow {
            // Opaque bytes at a path that says markdown: the file is what it is named.
            path: "binary.md",
            content: json!({"bytes": "AAECAw=="}),
            media_type: MEDIA_TYPE_MARKDOWN,
        },
        MediaTypeRow {
            path: "docs/README",
            content: json!({"text": "read me"}),
            media_type: MEDIA_TYPE_MARKDOWN,
        },
    ];

    let router = new_router();
    let space = create_space(&router, "asset-media-types").await;
    let created = create_skill_asset(
        &router,
        &space,
        "media types",
        "media types",
        &[("docs/guide.md", b"# guide")],
    )
    .await;
    let asset = minted_asset("media types", &created);

    for row in &rows {
        let case = row.path;
        // The expectation this suite's shared helper states for the same content agrees
        // with the media type pinned on the row.
        assert_eq!(
            served_media_type(row.path, &row.content),
            row.media_type,
            "case {case:?}: the rule's own reading of the file names {:?}",
            served_media_type(row.path, &row.content)
        );

        let uri = asset_file_uri(&space, &asset, row.path);
        // `docs/guide.md` is already a file of the asset, so it is REPLACED rather than
        // created; every other row is a file the asset does not hold yet.
        let (status, served) = if row.path == "docs/guide.md" {
            call(
                &router,
                "PATCH",
                &uri,
                Some(json!({"content": row.content.clone()})),
            )
            .await
        } else {
            call(
                &router,
                "POST",
                &uri,
                Some(json!({"content": row.content.clone()})),
            )
            .await
        };
        assert!(
            status == 200 || status == 201,
            "case {case:?}: expected a success writing the file, got {status}: {served}"
        );
        assert_eq!(
            served["file"]["metadata"],
            json!({"mimeType": row.media_type}),
            "case {case:?}: the write reports metadata {:?}, expected mimeType {:?}",
            served["file"]["metadata"],
            row.media_type
        );

        // READ BACK: the same media type comes off a read of the stored file and off the
        // listing of the asset's files.
        let (status, read) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAssetFile, got {status}: {read}"
        );
        assert_eq!(
            read["file"]["metadata"],
            json!({"mimeType": row.media_type}),
            "case {case:?}: GetAssetFile reports metadata {:?}",
            read["file"]["metadata"]
        );
    }

    // The listing reports every file with the media type of the content it holds.
    let (status, listed) = call(
        &router,
        "GET",
        &format!("{}/files", asset_uri(&space, &asset)),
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
    assert_eq!(
        items.len(),
        rows.len(),
        "the listing: reports {} files, expected {}",
        items.len(),
        rows.len()
    );
    for item in &items {
        let path = item["path"].as_str().unwrap_or_default().to_string();
        let row = rows
            .iter()
            .find(|row| row.path == path)
            .unwrap_or_else(|| panic!("the listing: unexpected file {path:?} in {listed}"));
        assert_eq!(
            item["metadata"],
            json!({"mimeType": row.media_type}),
            "case {path:?}: the listing reports metadata {:?}",
            item["metadata"]
        );
    }

    // A caller that describes the media type itself keeps the value they wrote: what the
    // service maintains completes the document rather than replacing a member of it —
    // through the file plane's own create, and through the content an asset is created
    // with, which carries a metadata document per file too.
    let uri = asset_file_uri(&space, &asset, "described.json");
    let (status, described) = call(
        &router,
        "POST",
        &uri,
        Some(json!({"content": {"text": "{}"}, "metadata": {"mimeType": "text/plain"}})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case the described media type: expected 201, got {status}: {described}"
    );
    assert_eq!(
        described["file"]["metadata"],
        json!({"mimeType": "text/plain"}),
        "case the described media type: served metadata {:?}",
        described["file"]["metadata"]
    );

    let (status, one_file) = call(
        &router,
        "POST",
        &assets_uri(&space),
        Some(json!({
            "assetType": "artifact",
            "metadata": {"title": "declared media type"},
            "content": {"file": {
                "path": "data.json",
                "body": {"text": "{\"declared\": true}"},
                "metadata": {"mimeType": MEDIA_TYPE_JSON},
            }},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case the asset's content declares a media type: expected 201, got {status}: {one_file}"
    );
    let declared_asset = minted_asset("declared media type", &one_file);
    let (status, declared) = call(
        &router,
        "GET",
        &asset_file_uri(&space, &declared_asset, "data.json"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case the asset's content declares a media type: expected 200, got {status}: {declared}"
    );
    assert_eq!(
        declared["file"]["metadata"],
        json!({"mimeType": MEDIA_TYPE_JSON}),
        "case the asset's content declares a media type: served metadata {:?}",
        declared["file"]["metadata"]
    );
}

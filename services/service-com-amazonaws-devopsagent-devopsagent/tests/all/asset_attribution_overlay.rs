// SPDX-License-Identifier: CC0-1.0

//! The attribution members this crate declares from its own overlay model, end to end over
//! HTTP — and the overlay checked against the model snapshot it restates.
//!
//! The rule under test, stated over every projection of an asset rather than over one
//! recorded response: an asset is attributed to the identity that created it, reported as
//! `creator` by EVERY response that projects that asset, and to the identity that last
//! changed it, reported as `editor` once something has changed it and absent while nothing
//! has.
//!
//! Neither member is declared by the model snapshot, so both the `Asset` that carries them
//! (`src/ops/types/wire_schema.rs`) and the `AssetIdentity` they target
//! (`src/ops/types/attribution_wire.rs`) are generated from the overlay
//! `smithy-model/local-additions.json` (see `smithy-model/LOCAL-ADDITIONS.md`). The last
//! test pins that overlay against the snapshot itself: everything it restates must still BE
//! what the snapshot declares, and the only members it may add are those two. A refreshed
//! snapshot that declares them itself, drops a member the overlay restates, or changes a
//! target or constraint fails there rather than silently narrowing what this service
//! reports.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::io::Write;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The model snapshot this crate is generated from, embedded at compile time so the local
/// declaration is checked against the snapshot rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-devopsagent-devopsagent.json"
));

/// The overlay model the local `Asset`/`AssetIdentity` declarations are generated from,
/// embedded for the same reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the overlay restates with the members the snapshot lacks.
const PROJECTION_SHAPE: &str = "com.amazonaws.devopsagent#Asset";

/// The shape the overlay adds for those members, which the snapshot declares nowhere.
const IDENTITY_SHAPE: &str = "com.amazonaws.devopsagent#AssetIdentity";

/// The members this crate declares locally, which the snapshot does not.
const LOCAL_MEMBERS: &[&str] = &["creator", "editor"];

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

/// The attribution object a response carries at `pointer`, asserted to name a principal:
/// the `uid` that identifies it and the `displayName` of the kind of identity it is.
fn attribution(case: &str, body: &Value, pointer: &str) -> Value {
    let identity = body
        .pointer(pointer)
        .unwrap_or_else(|| panic!("case {case:?}: no {pointer} in {body}"));
    let uid = identity["uid"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no uid in {identity}"));
    assert!(
        !uid.is_empty(),
        "case {case:?}: uid is empty in {identity}"
    );
    assert!(
        identity["displayName"].as_str().is_some_and(|k| !k.is_empty()),
        "case {case:?}: displayName is {:?}",
        identity["displayName"]
    );
    identity.clone()
}

/// Assert what one projection of an asset reports: the `creator` it must carry, and the
/// `editor` it must carry (`None` while nothing has changed the asset).
fn assert_attributed(
    case: &str,
    operation: &str,
    projection: &Value,
    creator: &Value,
    editor: Option<&Value>,
) {
    assert_eq!(
        &projection["creator"], creator,
        "case {case:?}: {operation} reports creator {:?}, not the create's {creator:?}",
        projection["creator"]
    );
    match editor {
        Some(editor) => assert_eq!(
            &projection["editor"], editor,
            "case {case:?}: {operation} reports editor {:?}, not the change's {editor:?}",
            projection["editor"]
        ),
        None => assert!(
            projection["editor"].is_null(),
            "case {case:?}: {operation} reports an editor {:?} for an asset nothing has changed",
            projection["editor"]
        ),
    }
}

/// One asset under test: the name a case reports it by, and the content it is created with.
struct AssetRow {
    case: &'static str,
    asset_type: &'static str,
    content: Value,
}

/// RULE: every response that projects an asset reports the identity that created it as
/// `creator`, and the identity that last changed it as `editor` — absent while nothing has
/// changed it.
///
/// The rows differ along what the rule generalises over: the FORM the asset's content took
/// when it was created (one text file, one binary file, a bundle of several files) and its
/// type, because the attribution belongs to the asset however it was made. Every row is
/// checked through all three IMPLEMENTED operations that project an `Asset` (`smithy_query`
/// lists `CreateAsset`, `GetAsset`, `UpdateAsset` and `ListAssets` as the operations whose
/// output targets it; `ListAssets` is still a scaffold stub and owns its own issue), so the
/// members are pinned on each one rather than on the create alone.
#[tokio::test]
async fn every_asset_projection_reports_the_identities_the_asset_is_attributed_to() {
    let rows = vec![
        AssetRow {
            case: "one text file",
            asset_type: "artifact",
            content: json!({"file": {"path": "doc.md", "body": {"text": "# first"}}}),
        },
        AssetRow {
            case: "one binary file",
            asset_type: "artifact",
            content: json!({"file": {"path": "blob.bin", "body": {"bytes": "AAECAw=="}}}),
        },
        AssetRow {
            case: "a bundle of several files",
            asset_type: "skill",
            content: json!({"zip": {"zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                ("SKILL.md", b"---\nname: bundled\n---\n# skill"),
                ("docs/guide.md", b"# guide"),
            ]))}}),
        },
    ];

    let router = new_router();
    let space = create_space(&router, "asset-attribution-overlay").await;

    for row in &rows {
        let case = row.case;
        let (status, created) = call(
            &router,
            "POST",
            &assets_uri(&space),
            Some(json!({
                "assetType": row.asset_type,
                "metadata": {"title": case},
                "content": row.content,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
        );
        let asset = created["asset"]["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no asset.assetId in {created}"))
            .to_string();

        // The create reports the creator, and nothing has changed the asset yet.
        let creator = attribution(case, &created, "/asset/creator");
        assert_attributed(case, "CreateAsset", &created["asset"], &creator, None);

        // A READ of the same asset reports the same creator, and still no editor.
        let (status, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_attributed(case, "GetAsset", &read["asset"], &creator, None);

        // The change is made by the OTHER caller, so the identity it is attributed to is
        // that caller's and not the creator's — on the update's own response and on every
        // later read of the asset.
        let (status, updated) = call_as(
            &router,
            OTHER_AUTHORIZATION,
            "PATCH",
            &asset_uri(&space, &asset),
            Some(json!({"metadata": {"title": "edited"}})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAsset, got {status}: {updated}"
        );
        let editor = attribution(case, &updated, "/asset/editor");
        assert_ne!(
            editor, creator,
            "case {case:?}: the change was signed by another principal, so the editor must \
             not be the creator, but both are {editor:?}"
        );

        let (status, read) = call(&router, "GET", &asset_uri(&space, &asset), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_attributed(
            case,
            "UpdateAsset",
            &updated["asset"],
            &creator,
            Some(&editor),
        );
        assert_attributed(case, "GetAsset", &read["asset"], &creator, Some(&editor));
    }
}

/// The `shapes` object of one model document.
fn model_shapes(model: &str) -> Value {
    let parsed: Value = serde_json::from_str(model).expect("a model document must be JSON");
    Value::Object(
        parsed["shapes"]
            .as_object()
            .expect("a model document must carry a shapes object")
            .clone(),
    )
}

/// `declaration` with every documentation trait dropped, recursively — and with a traits
/// object left empty by that dropped too, so a member the snapshot documents and nothing
/// else compares equal to the same member restated with no traits at all.
///
/// Documentation is prose: the overlay restates what codegen READS — targets, types and
/// constraint traits — so comparing declarations has to ignore the one trait that carries
/// no behaviour.
fn without_docs(declaration: &Value) -> Value {
    match declaration {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(key, _)| key.as_str() != "smithy.api#documentation")
                .map(|(key, value)| (key.clone(), without_docs(value)))
                .filter(|(key, value)| {
                    key.as_str() != "traits" || !value.as_object().is_some_and(Map::is_empty)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_docs).collect()),
        other => other.clone(),
    }
}

/// The local declaration against the snapshot: the overlay restates the snapshot exactly,
/// and the only members it adds are the two the snapshot does not declare.
#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_members_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        if shape_id == IDENTITY_SHAPE {
            assert!(
                snapshot[shape_id].is_null(),
                "the snapshot now declares {shape_id}, so the local declaration should give \
                 way to the modelled shape"
            );
            continue;
        }
        let modelled = &snapshot[shape_id];
        assert!(
            !modelled.is_null(),
            "the overlay restates {shape_id}, which the snapshot no longer declares"
        );

        if shape_id == PROJECTION_SHAPE {
            // The shape that differs on purpose: the snapshot's members, restated as the
            // snapshot declares them, plus the members AWS reports and it does not.
            let declared_members = declared["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the overlay declares {shape_id}'s members"));
            let modelled_members = modelled["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the snapshot declares {shape_id}'s members"));
            for (member, modelled_member) in modelled_members {
                assert_eq!(
                    without_docs(&declared_members[member]),
                    without_docs(modelled_member),
                    "member {member} of {shape_id} must be restated as the snapshot declares \
                     it, got {:?}",
                    declared_members.get(member)
                );
            }
            let added: Vec<&String> = declared_members
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .collect();
            assert_eq!(
                added, LOCAL_MEMBERS,
                "{shape_id} may add {LOCAL_MEMBERS:?} and nothing else, added {added:?}"
            );
            continue;
        }

        assert_eq!(
            without_docs(declared),
            without_docs(modelled),
            "{shape_id} must be restated exactly as the snapshot declares it"
        );
    }

    // Every shape the restated members target is itself restated, unless it is a prelude
    // shape: codegen reads a member's target out of the one model file the declaration is
    // generated from, so a target the overlay neither carries nor inherits from the prelude
    // would not resolve at all.
    for shape_id in [PROJECTION_SHAPE, IDENTITY_SHAPE] {
        let members = overlay[shape_id]["members"]
            .as_object()
            .unwrap_or_else(|| panic!("the overlay declares {shape_id}'s members"))
            .clone();
        for (member, declared) in &members {
            let target = declared["target"]
                .as_str()
                .unwrap_or_else(|| panic!("member {member} of {shape_id} names a target"));
            assert!(
                target.starts_with("smithy.api#") || !overlay[target].is_null(),
                "the overlay must restate {target}, the target of {shape_id}${member}"
            );
        }
    }
}

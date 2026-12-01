// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what `CreateAssetFile` ADDS to an asset: which assets
//! take a further file, and the revision each accepted create mints.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised. The
//! helpers come from `asset_file_listing`, the suite that owns the listing these
//! cases read an asset's content back through.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::asset_file_listing::{
    asset_file_uri, call, create_asset_of_type, create_space, error_code, error_message, list_files,
    new_router, paths, zip_bundle,
};

/// The revision `GetAsset` reports the asset is at.
async fn asset_version(
    router: &MultiServiceRouter,
    space: &str,
    asset: &str,
    case: &str,
) -> i64 {
    let (status, body) = call(
        router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAsset, got {status}: {body}"
    );
    body["asset"]["version"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: no asset version in {body}"))
}

/// One asset a created file is added to: its type, the metadata that type is named
/// by, the content it was created from and the paths that content materialised.
struct Row {
    case: &'static str,
    asset_type: &'static str,
    metadata: Value,
    content: Value,
    created_with: Vec<&'static str>,
}

/// The assets a further file may be created in, differing along what the rule
/// generalises over: the asset TYPE (one whose item is a set of files, and one this
/// service knows no rule for), the `AssetContent` member the asset was created from
/// (a single `file`, a `zip` bundle, a `sourceUrl` import that materialises none —
/// `smithy_query(query="shape", shape="AssetContent")`) and how many files that
/// content left in the asset.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a skill created from one file",
            asset_type: "skill",
            metadata: json!({"name": "a skill"}),
            content: json!({"file": {"path": "SKILL.md", "body": {"text": "draft"}}}),
            created_with: vec!["SKILL.md"],
        },
        Row {
            case: "a skill created from a bundle",
            asset_type: "skill",
            metadata: json!({"name": "a bundled skill"}),
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("SKILL.md", b"bundled"),
                        ("references/first.md", b"first"),
                    ]))
                }
            }),
            created_with: vec!["SKILL.md", "references/first.md"],
        },
        Row {
            case: "a skill created from an import that materialises no file",
            asset_type: "skill",
            metadata: json!({"name": "an imported skill"}),
            content: json!({"sourceUrl": {"url": "https://example.com/skill.zip"}}),
            created_with: vec![],
        },
        Row {
            // An open `AssetType` value this service enforces no rule for: it bounds
            // the files of its assets no further than the service does.
            case: "a type this service knows no rule for",
            asset_type: "runbook",
            metadata: json!({}),
            content: json!({"file": {"path": "notes.md", "body": {"text": "notes"}}}),
            created_with: vec!["notes.md"],
        },
        Row {
            // A single-document TYPE whose content nonetheless arrived as a set of
            // files, so the asset is not the one file it was created with.
            case: "an artifact created from a bundle",
            asset_type: "artifact",
            metadata: json!({"title": "a bundled artifact"}),
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("one.md", b"one"),
                        ("two.md", b"two"),
                    ]))
                }
            }),
            created_with: vec!["one.md", "two.md"],
        },
    ]
}

/// RULE: a file may be created at any path an asset does not already hold a file
/// at, unless the asset's TYPE is one whose item is a single document and the asset
/// IS that one file; every accepted create changes the asset's content, so it mints
/// the asset's next revision, the created file belongs to that revision, and the
/// revision it supersedes keeps the content it was read with.
#[tokio::test]
async fn further_files_are_taken_and_each_create_mints_the_next_revision() {
    let router = new_router();
    let space = create_space(&router, "asset-file-additions").await;

    // The paths each row adds differ in form (flat, nested) and the second one
    // proves the asset takes more than one further file.
    let added: [(&str, &str); 2] = [
        ("references/notes.md", "notes"),
        ("deep/dir/extra.txt", "extra"),
    ];

    for row in rows() {
        let case = row.case;
        let asset = create_asset_of_type(
            &router,
            &space,
            case,
            row.asset_type,
            row.metadata.clone(),
            row.content.clone(),
        )
        .await;
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            1,
            "case {case:?}: a created asset is at its first revision"
        );

        let mut held: Vec<String> = row
            .created_with
            .iter()
            .map(|path| (*path).to_string())
            .collect();
        for (nth, (path, text)) in added.iter().enumerate() {
            let expected_version = 2 + nth as i64;
            let (status, created) = call(
                &router,
                "POST",
                &asset_file_uri(&space, &asset, path),
                Some(json!({"content": {"text": text}})),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?} adding {path:?}: expected 201, got {status}: {created}"
            );
            assert_eq!(
                created["file"]["path"],
                json!(path),
                "case {case:?} adding {path:?}: the created file reported path {:?}",
                created["file"]["path"]
            );
            // `AssetFile$version` is the asset revision the file belongs to, and the
            // asset itself reports the same revision: the one this create minted.
            assert_eq!(
                created["file"]["version"],
                json!(expected_version),
                "case {case:?} adding {path:?}: the created file belongs to revision {:?}",
                created["file"]["version"]
            );
            assert_eq!(
                asset_version(&router, &space, &asset, case).await,
                expected_version,
                "case {case:?} adding {path:?}: the asset is not at revision {expected_version}"
            );

            // ROUND TRIP: a read of the file answers exactly what the create
            // persisted.
            let (status, fetched) =
                call(&router, "GET", &asset_file_uri(&space, &asset, path), None).await;
            assert_eq!(
                status, 200,
                "case {case:?} adding {path:?}: expected 200 from GetAssetFile, got {status}: {fetched}"
            );
            assert_eq!(
                fetched["file"], created["file"],
                "case {case:?} adding {path:?}: the read reported {:?}, not what the create persisted ({:?})",
                fetched["file"], created["file"]
            );

            // The asset now holds every file it was created with and every file
            // added so far; the revision this create superseded holds the files of
            // the previous step and no file at the path this one added.
            let superseded = expected_version - 1;
            let listed_before = list_files(
                &router,
                &space,
                &asset,
                case,
                &format!("?assetVersion={superseded}"),
            )
            .await;
            let mut expected_before = held.clone();
            expected_before.sort();
            assert_eq!(
                paths(case, &listed_before),
                expected_before,
                "case {case:?} adding {path:?}: revision {superseded} holds {:?}",
                paths(case, &listed_before)
            );

            held.push((*path).to_string());
            let listed_now = list_files(&router, &space, &asset, case, "").await;
            let mut expected_now = held.clone();
            expected_now.sort();
            assert_eq!(
                paths(case, &listed_now),
                expected_now,
                "case {case:?} adding {path:?}: the asset holds {:?}",
                paths(case, &listed_now)
            );
        }

        // A path the asset already holds a file at is taken: the create conflicts
        // with the asset's current state and mints no revision.
        let taken = added[0].0;
        let (status, conflict) = call(
            &router,
            "POST",
            &asset_file_uri(&space, &asset, taken),
            Some(json!({"content": {"text": "again"}})),
        )
        .await;
        assert_eq!(
            status, 409,
            "case {case:?} re-creating {taken:?}: expected 409, got {status}: {conflict}"
        );
        assert_eq!(
            error_code(&conflict),
            "ConflictException",
            "case {case:?} re-creating {taken:?}: refusal answered {:?}",
            error_code(&conflict)
        );
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            1 + added.len() as i64,
            "case {case:?} re-creating {taken:?}: the refused create minted a revision"
        );
    }
}

/// RULE: an asset of a TYPE whose item is a single document holds exactly the file
/// its content named, so a create of another file in it is refused with HTTP 400
/// `ValidationException` naming how many files an asset of that type supports —
/// and a refused create persists nothing: the asset stays at its revision, holding
/// what it held.
#[tokio::test]
async fn a_single_document_type_takes_no_further_file() {
    let router = new_router();
    let space = create_space(&router, "single-document-assets").await;

    // The rows differ along the single-document type and the path and body of the
    // one file the asset was created with; the quoted type in the refusal is the
    // asset's own ([`ASSET_TYPE_RULES`] in `src/state.rs` is where a type's rule
    // lives).
    let cases: Vec<(&str, Value, &str, Value)> = vec![
        (
            "artifact",
            json!({"title": "an artifact"}),
            "doc.md",
            json!({"text": "the document"}),
        ),
        (
            "attachment",
            json!({"filename": "held.bin"}),
            "dir/held.bin",
            json!({"bytes": "AAECAw=="}),
        ),
    ];

    for (asset_type, metadata, path, body) in &cases {
        let case = format!("an asset of type {asset_type:?}");
        let asset = create_asset_of_type(
            &router,
            &space,
            &case,
            asset_type,
            metadata.clone(),
            json!({"file": {"path": path, "body": body}}),
        )
        .await;

        let (status, refusal) = call(
            &router,
            "POST",
            &asset_file_uri(&space, &asset, "added.md"),
            Some(json!({"content": {"text": "added"}})),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateAssetFile, got {status}: {refusal}"
        );
        assert_eq!(
            error_code(&refusal),
            "ValidationException",
            "case {case:?}: refusal answered {:?}",
            error_code(&refusal)
        );
        assert_eq!(
            error_message(&refusal),
            format!(
                "Assets of type '{asset_type}' support only one file. \
                 Use UpdateAssetFile to replace the existing file."
            ),
            "case {case:?}: refusal message was {:?}",
            error_message(&refusal)
        );

        // The refusal persisted nothing: the asset is still at its first revision
        // and still holds exactly the file it was created with.
        assert_eq!(
            asset_version(&router, &space, &asset, &case).await,
            1,
            "case {case:?}: the refused create minted a revision"
        );
        let listed = list_files(&router, &space, &asset, &case, "").await;
        assert_eq!(
            paths(&case, &listed),
            vec![(*path).to_string()],
            "case {case:?}: the asset holds {:?}",
            paths(&case, &listed)
        );
    }
}

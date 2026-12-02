// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what `CreateAssetFile` answers when the asset ALREADY
//! holds a file at the path the request names.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised. The
//! helpers come from `asset_file_listing`, the suite that owns them.

use serde_json::{json, Value};

use crate::asset_file_listing::{
    asset_file_uri, asset_version, call, create_asset_of_type, create_space, error_code,
    error_message, new_router, read_file, zip_bundle,
};

/// One asset holding one occupied path: the asset's type and the metadata that type
/// is named by, the content the asset was created from, a path that content left in
/// it, and whether that path is the file an item of the type is ENTERED through.
struct Row {
    case: &'static str,
    asset_type: &'static str,
    metadata: Value,
    content: Value,
    /// The occupied path in the form the greedy `{path+}` label carries it in.
    occupied_wire: &'static str,
    /// The same path as the service STORES it, which is what a refusal names.
    occupied: &'static str,
    /// The item the occupied path is the entry point of, when it is one: the asset's
    /// own `assetType`. `None` for every path that is not an entry point of the
    /// asset's type — the asset type table (`ASSET_TYPE_RULES` in `src/state.rs`) is
    /// where the entry point of a type's item lives.
    entry_point_of: Option<&'static str>,
}

/// The occupied paths a repeated create is refused on, differing along what the rule
/// generalises over: the asset TYPE (a bundle type, two single-document types, and
/// one this service knows no rule for), the `AssetContent` member the asset was
/// created from (a single `file`, a `zip` bundle —
/// `smithy_query(query="shape", shape="AssetContent")`), the form of the occupied
/// path (flat, nested, with a space and parentheses) and whether that path is the
/// entry point of an item of the asset's type.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the entry point of a skill created from one file",
            asset_type: "skill",
            metadata: json!({"name": "a skill"}),
            content: json!({"file": {"path": "SKILL.md", "body": {"text": "# main"}}}),
            occupied_wire: "SKILL.md",
            occupied: "SKILL.md",
            entry_point_of: Some("skill"),
        },
        Row {
            case: "the entry point of a skill created from a bundle",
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
            occupied_wire: "SKILL.md",
            occupied: "SKILL.md",
            entry_point_of: Some("skill"),
        },
        Row {
            case: "a nested reference file of a skill",
            asset_type: "skill",
            metadata: json!({"name": "a skill with references"}),
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("SKILL.md", b"bundled"),
                        ("references/first.md", b"first"),
                    ]))
                }
            }),
            occupied_wire: "references/first.md",
            occupied: "references/first.md",
            entry_point_of: None,
        },
        Row {
            // The entry point belongs to the TYPE, not to the file name: an asset of
            // a type that is entered nowhere in particular holds this path like any
            // other.
            case: "a bundle entry point's name in an asset of another type",
            asset_type: "artifact",
            metadata: json!({"title": "a bundled artifact"}),
            content: json!({
                "zip": {
                    "zipFile": aws_smithy_types::base64::encode(zip_bundle(&[
                        ("SKILL.md", b"one"),
                        ("other.md", b"two"),
                    ]))
                }
            }),
            occupied_wire: "SKILL.md",
            occupied: "SKILL.md",
            entry_point_of: None,
        },
        Row {
            // A single-document type whose asset IS the one file it was created
            // with: the path it already holds is the more specific thing wrong with
            // the request, so it is reported ahead of what the type can hold. The
            // space and parentheses `AssetFilePath` admits reach the greedy path
            // label percent-encoded.
            case: "the one file of a single-document asset",
            asset_type: "attachment",
            metadata: json!({"filename": "held.bin"}),
            content: json!({"file": {"path": "dir/held (1).bin", "body": {"bytes": "AAECAw=="}}}),
            occupied_wire: "dir/held%20(1).bin",
            occupied: "dir/held (1).bin",
            entry_point_of: None,
        },
        Row {
            // An open `AssetType` value this service enforces no rule for: it names
            // no entry point either.
            case: "a type this service knows no rule for",
            asset_type: "runbook",
            metadata: json!({}),
            content: json!({"file": {"path": "notes.md", "body": {"text": "notes"}}}),
            occupied_wire: "notes.md",
            occupied: "notes.md",
            entry_point_of: None,
        },
    ]
}

/// The message a create refused for an occupied path carries: the path in quotes,
/// that it is already there, and the operation that replaces a stored file's
/// contents — naming the item the path is the entry point of, when it is one.
fn expected_message(path: &str, entry_point_of: Option<&str>) -> String {
    match entry_point_of {
        Some(item) => format!(
            "File '{path}' already exists on this {item}. \
             Use UpdateAssetFile to replace its contents."
        ),
        None => format!("File '{path}' already exists. Use UpdateAssetFile to replace its contents."),
    }
}

/// RULE: a create is never a replacement, so a path the asset already holds a file
/// at is a path the request should not have named: HTTP 400 `ValidationException`
/// naming the path and the operation that replaces a stored file's contents — the
/// item variant when that path is the file an item of the asset's type is entered
/// through — and the stored file and its asset are left exactly as they were.
#[tokio::test]
async fn re_creating_an_occupied_path_is_refused_as_invalid() {
    let router = new_router();
    let space = create_space(&router, "occupied-asset-file-paths").await;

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

        let before = read_file(&router, &space, &asset, row.occupied_wire, case).await;
        let version_before = asset_version(&router, &space, &asset, case).await;

        // The repeated create differs from the one that stored the file in both the
        // body variant and the content, so nothing about the refusal depends on the
        // request carrying the same content twice.
        for (variant, content) in [
            ("text", json!({"text": "replacement"})),
            ("bytes", json!({"bytes": "BQYHCA=="})),
        ] {
            let (status, refused) = call(
                &router,
                "POST",
                &asset_file_uri(&space, &asset, row.occupied_wire),
                Some(json!({"content": content})),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?} re-creating {:?} with a {variant} body: expected 400, got {status}: {refused}",
                row.occupied
            );
            assert_eq!(
                error_code(&refused),
                "ValidationException",
                "case {case:?} re-creating {:?} with a {variant} body: refusal answered {:?}",
                row.occupied,
                error_code(&refused)
            );
            let expected = expected_message(row.occupied, row.entry_point_of);
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?} re-creating {:?} with a {variant} body: expected {expected:?}, got {:?}",
                row.occupied,
                error_message(&refused)
            );
            // The refusal states the same thing about the member it names, so a
            // caller reading the field list is pointed at the request's path.
            let fields = refused["fieldList"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                fields.len(),
                1,
                "case {case:?} re-creating {:?}: the refusal's field list is {:?}",
                row.occupied,
                refused["fieldList"]
            );
            assert_eq!(
                fields[0]["message"],
                json!(expected),
                "case {case:?} re-creating {:?}: the named field said {:?}",
                row.occupied,
                fields[0]["message"]
            );
        }

        // The refused creates stored nothing: the file is as it was and the asset is
        // still at the revision it was read at.
        assert_eq!(
            read_file(&router, &space, &asset, row.occupied_wire, case).await,
            before,
            "case {case:?}: a refused create changed the stored file"
        );
        assert_eq!(
            asset_version(&router, &space, &asset, case).await,
            version_before,
            "case {case:?}: a refused create minted a revision"
        );
    }
}

/// RULE: the same refusal covers a path the FILE PLANE itself filled, whatever the
/// form of that path — a create is refused on any path the asset holds a file at,
/// not only on the ones its content materialised.
#[tokio::test]
async fn a_path_created_through_the_file_plane_is_occupied_too() {
    let router = new_router();
    let space = create_space(&router, "file-plane-occupied-paths").await;
    let asset = create_asset_of_type(
        &router,
        &space,
        "a skill taking further files",
        "skill",
        json!({"name": "a skill"}),
        json!({"file": {"path": "SKILL.md", "body": {"text": "# main"}}}),
    )
    .await;

    // The rows differ along the form of the created path: flat, nested, deep, and
    // one carrying the space and parentheses `AssetFilePath`'s modelled pattern
    // admits (`^[a-zA-Z0-9_./ ()-]+$`), which reaches the greedy label
    // percent-encoded. Each row is (the wire path, the path as it is stored).
    for (wire_path, path) in [
        ("notes.md", "notes.md"),
        ("references/notes.md", "references/notes.md"),
        ("deep/dir/extra.txt", "deep/dir/extra.txt"),
        ("dir/notes%20(draft)%201.md", "dir/notes (draft) 1.md"),
    ] {
        let (status, created) = call(
            &router,
            "POST",
            &asset_file_uri(&space, &asset, wire_path),
            Some(json!({"content": {"text": "first notes"}})),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {path:?}: expected 201 from the first create, got {status}: {created}"
        );

        let (status, refused) = call(
            &router,
            "POST",
            &asset_file_uri(&space, &asset, wire_path),
            Some(json!({"content": {"text": "second notes"}})),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {path:?}: expected 400 re-creating it, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {path:?}: refusal answered {:?}",
            error_code(&refused)
        );
        let expected = expected_message(path, None);
        assert_eq!(
            error_message(&refused),
            expected,
            "case {path:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );

        // The file the first create stored is still the one the asset holds: the
        // refused create replaced nothing.
        let stored = read_file(&router, &space, &asset, wire_path, path).await;
        assert_eq!(
            stored["content"]["text"],
            json!("first notes"),
            "case {path:?}: the stored file reports {:?}",
            stored["content"]
        );
    }

    // A fresh path is still created, so the refusal is about the path being occupied
    // and nothing else.
    let (status, created) = call(
        &router,
        "POST",
        &asset_file_uri(&space, &asset, "references/fresh.md"),
        Some(json!({"content": {"text": "fresh"}})),
    )
    .await;
    assert_eq!(
        status, 201,
        "a create on a free path answered {status}: {created}"
    );
}

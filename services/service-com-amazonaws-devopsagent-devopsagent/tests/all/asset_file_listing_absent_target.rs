// SPDX-License-Identifier: CC0-1.0

//! What `ListAssetFiles` answers when it has NO asset to list the files of.
//!
//! One rule: a missing asset is one missing resource, so one operation words it with ONE
//! sentence whichever lookup came up empty — the `assetId` naming no asset of the space
//! the caller reached, or the `assetVersion` naming a revision the asset does not have.
//! `ListAssetFiles` states that in its own wholly fixed sentence, `Asset does not exist`,
//! which names neither the identifier nor the version; the readers addressed to the asset
//! itself (`GetAsset`, `GetAssetContent`, `GetAssetFile`) state their own sentence,
//! `Asset not found: <assetId>`, for BOTH of those lookups.
//!
//! The rows differ along what the rule generalises over: which lookup comes up empty
//! (an absent identifier, a revision above the one the asset is at, a far higher one, and
//! an absent identifier together with a version or with paging parameters), the FORM and
//! size of the absent identifier (the minted form, a bare word, the punctuation
//! `ResourceId` admits, and one at the modelled maximum length), and — in the contrast
//! table — which operation answers.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised. The helpers come
//! from `asset_file_listing`, the suite that owns them.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::asset_file_listing::{
    asset_version, call, create_asset, create_space, error_code, error_message, files_uri,
    list_files, new_router, paths,
};

/// The sentence `ListAssetFiles` refuses a target it cannot resolve with, spelled out
/// here rather than read off the service so a change in the text is a failure here and
/// not a change on both sides of an assertion.
const LISTING_REFUSAL: &str = "Asset does not exist";

/// The sentence a reader addressed to the asset itself refuses the same target with: the
/// fixed text `Asset not found: ` over the identifier the request carried.
fn reader_refusal(asset_id: &str) -> String {
    format!("Asset not found: {asset_id}")
}

/// `ResourceId`, which `assetId` targets: 1..128 characters of `^[a-zA-Z0-9_.-]+$`
/// (`smithy_query(query="shape", shape="ResourceId")`). An identifier at the maximum is
/// admitted by the model, so it reaches the lookup and resolves to nothing there.
const RESOURCE_ID_MAX: usize = 128;

/// Identifiers no create in this suite mints, spanning the forms `ResourceId` admits:
/// the opaque minted form, a bare word, the punctuation of the pattern, and one at the
/// modelled maximum length.
fn absent_asset_ids() -> Vec<String> {
    vec![
        "ki-00000000-0000-4000-8000-000000000000".to_string(),
        "absent".to_string(),
        "an.absent-asset_0".to_string(),
        "z".repeat(RESOURCE_ID_MAX),
    ]
}

/// One listing whose target resolves to nothing: the identifier to address (`None` for
/// the stored asset) and the query the listing carries.
struct Absent {
    case: String,
    asset: Option<String>,
    query: String,
}

/// The store every case here reads: one agent space holding one asset that has been
/// updated once, so it has a revision BEHIND the one it is at as well as revisions above
/// it. Returns the router, the space, the asset and the revision the asset is at.
async fn seeded(name: &str) -> (MultiServiceRouter, String, String, i64) {
    let router = new_router();
    let space = create_space(&router, name).await;
    let asset = create_asset(
        &router,
        &space,
        name,
        json!({"file": {"path": "only.md", "body": {"text": "first"}}}),
    )
    .await;
    // The update moves the asset to its second revision, so the first is one it has been
    // at and still retains.
    let (status, updated) = call(
        &router,
        "PATCH",
        &format!("{}/only.md", files_uri(&space, &asset)),
        Some(json!({"content": {"text": "second"}})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected 200 from UpdateAssetFile, got {status}: {updated}"
    );
    let at = asset_version(&router, &space, &asset, name).await;
    assert!(
        at > 1,
        "case {name:?}: the asset must have a revision behind the one it is at, got {at}"
    );
    (router, space, asset, at)
}

/// RULE (contrast): the wording belongs to the OPERATION, not to the lookup — each reader
/// addressed to the asset itself states `Asset not found: <assetId>` for an absent
/// identifier and for a revision the asset does not have alike, while the listing states
/// its own sentence for both.
#[tokio::test]
async fn each_operation_words_a_missing_asset_one_way() {
    let (router, space, asset, at) = seeded("asset-listing-refusal-wording").await;
    let absent = "ki-00000000-0000-4000-8000-000000000000";
    let past = at + 1;

    // Each row: the case, the URI the read is addressed at, and the sentence it must
    // answer. The rows differ along the operation and along which lookup comes up empty.
    let rows: Vec<(String, String, String)> = vec![
        (
            "ListAssetFiles an absent identifier".to_string(),
            files_uri(&space, absent),
            LISTING_REFUSAL.to_string(),
        ),
        (
            "ListAssetFiles an absent revision".to_string(),
            format!("{}?assetVersion={past}", files_uri(&space, &asset)),
            LISTING_REFUSAL.to_string(),
        ),
        (
            "GetAsset an absent identifier".to_string(),
            format!("/asset/agent-space/{space}/assets/{absent}"),
            reader_refusal(absent),
        ),
        (
            "GetAsset an absent revision".to_string(),
            format!("/asset/agent-space/{space}/assets/{asset}?assetVersion={past}"),
            reader_refusal(&asset),
        ),
        (
            "GetAssetContent an absent identifier".to_string(),
            format!("/asset/agent-space/{space}/assets/{absent}/content"),
            reader_refusal(absent),
        ),
        (
            "GetAssetContent an absent revision".to_string(),
            format!("/asset/agent-space/{space}/assets/{asset}/content?assetVersion={past}"),
            reader_refusal(&asset),
        ),
        (
            "GetAssetFile an absent identifier".to_string(),
            format!("{}/only.md", files_uri(&space, absent)),
            reader_refusal(absent),
        ),
        (
            "GetAssetFile an absent revision".to_string(),
            format!("{}/only.md?assetVersion={past}", files_uri(&space, &asset)),
            reader_refusal(&asset),
        ),
    ];

    for (case, uri, expected) in &rows {
        let (status, body) = call(&router, "GET", uri, None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: refusal answered {:?}: {body}",
            error_code(&body)
        );
        let message = error_message(&body);
        assert_eq!(
            &message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
        // The revision is part of what the request asked for and not a resource of its
        // own, so no refusal states one.
        assert!(
            !message.to_ascii_lowercase().contains("version"),
            "case {case:?}: the refusal names the revision asked for: {message:?}"
        );
    }
}

/// RULE: every way a listing's target resolves to nothing is the same refusal — HTTP 404
/// `ResourceNotFoundException` with this operation's one fixed sentence, which echoes
/// neither the identifier nor the version — and a refused listing reports no items and
/// leaves what a later caller sees unchanged.
#[tokio::test]
async fn every_unresolvable_listing_target_is_one_refusal() {
    let (router, space, asset, at) = seeded("asset-listing-absent-target").await;

    let mut rows: Vec<Absent> = Vec::new();
    for absent in absent_asset_ids() {
        assert_ne!(
            absent, asset,
            "the table must not name the stored asset: {absent:?}"
        );
        // An absent identifier alone, one together with a version the stored asset HAS,
        // and one together with paging parameters: the target is resolved before any of
        // them is read, so each is the same refusal.
        for (label, query) in [
            ("alone", String::new()),
            ("with a version", format!("?assetVersion={at}")),
            ("with paging", "?maxResults=1".to_string()),
        ] {
            rows.push(Absent {
                case: format!("the absent identifier {absent:?} {label}"),
                asset: Some(absent.clone()),
                query,
            });
        }
    }
    // Revisions the asset does not have: the one just above the one it is at, the next,
    // and a far higher one.
    for version in [at + 1, at + 2, 9_999] {
        rows.push(Absent {
            case: format!("the revision {version}, which the asset never reached"),
            asset: None,
            query: format!("?assetVersion={version}"),
        });
    }

    for row in &rows {
        let case = &row.case;
        let uri = format!(
            "{}{}",
            files_uri(&space, row.asset.as_deref().unwrap_or(asset.as_str())),
            row.query
        );
        let (status, body) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 from {uri}, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: refusal answered {:?}: {body}",
            error_code(&body)
        );
        let message = error_message(&body);
        assert_eq!(
            message, LISTING_REFUSAL,
            "case {case:?}: expected the message {LISTING_REFUSAL:?}, got {message:?}"
        );
        if let Some(absent) = &row.asset {
            assert!(
                !message.contains(absent.as_str()),
                "case {case:?}: the refusal echoes the identifier it was given: {message:?}"
            );
        }
        assert!(
            !message.contains("version"),
            "case {case:?}: the refusal names a version: {message:?}"
        );
        assert!(
            body.get("items").is_none(),
            "case {case:?}: a refused listing must report no items: {body}"
        );
    }

    // The rows above are decisions and not a blanket refusal: the asset the space does
    // hold still lists — at the revision it is at, at the one it has been at, and with no
    // version named — so the refused listings changed nothing.
    for (case, query) in [
        ("the revision the asset is at", format!("?assetVersion={at}")),
        ("no version at all", String::new()),
        ("the revision it has been at", "?assetVersion=1".to_string()),
    ] {
        let body = list_files(&router, &space, &asset, case, &query).await;
        assert_eq!(
            paths(case, &body),
            vec!["only.md".to_string()],
            "case {case:?}: the listing reported {:?}",
            paths(case, &body)
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! An EMPTY result is a success, driven over this service's own `rpcv2Cbor` wire
//! protocol through the same `MultiServiceRouter` the production emulator
//! dispatches with.
//!
//! The rule: a `@paginated` list of this service answers `200` with its items
//! member PRESENT and empty when the catalog and filters select nothing, and no
//! `NextToken` — a terminal empty page, never an error and never an omitted
//! member. The items member of `ListMarketplaceRevenueShares` is `@required`, so
//! a client generated from the model cannot deserialize a response that leaves
//! it out at all.
//!
//! The rows differ along what the rule generalises over: which paginated list is
//! called, which catalog it is called in (the two are separate namespaces), and
//! whether the store is empty or holds only resources OUTSIDE the catalog asked
//! about — so an empty page is reached two ways rather than one.

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::prm_calls::Emulator;
use prm::ops::types::{
    CreateMarketplaceRevenueShareInput, CreateMarketplaceRevenueShareOutput,
    CreateRevenueAttributionInput, CreateRevenueAttributionOutput,
    ListMarketplaceRevenueSharesInput, ListMarketplaceRevenueSharesOutput,
    ListRevenueAttributionsInput, ListRevenueAttributionsOutput,
    MarketplaceRevenueShareProductEntry, CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
    CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA, LIST_MARKETPLACE_REVENUE_SHARES_INPUT_SCHEMA,
    LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
};

/// Both catalogs the model declares (`CatalogName`).
const CATALOGS: [&str; 2] = ["AWS", "Sandbox"];

/// Assert both paginated lists answer an empty page in `catalog`.
async fn assert_empty_page(emulator: &Emulator, what: &str, catalog: &str) {
    let case = format!("ListRevenueAttributions in {catalog}, {what}");
    let attributions: ListRevenueAttributionsOutput = emulator
        .call(
            "ListRevenueAttributions",
            LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
            &ListRevenueAttributionsInput {
                catalog: catalog.to_string(),
                ..Default::default()
            },
        )
        .await
        .ok(&case);
    let summaries = attributions.revenue_attribution_summaries.unwrap_or_else(|| {
        panic!("case {case:?}: the items member must be serialized, not omitted")
    });
    assert!(
        summaries.is_empty() && attributions.next_token.is_none(),
        "case {case:?}: expected a terminal empty page, got {} item(s) and next token {:?}",
        summaries.len(),
        attributions.next_token
    );

    let case = format!("ListMarketplaceRevenueShares in {catalog}, {what}");
    let shares: ListMarketplaceRevenueSharesOutput = emulator
        .call(
            "ListMarketplaceRevenueShares",
            LIST_MARKETPLACE_REVENUE_SHARES_INPUT_SCHEMA,
            &ListMarketplaceRevenueSharesInput {
                catalog: catalog.to_string(),
                ..Default::default()
            },
        )
        .await
        .ok(&case);
    assert!(
        shares.marketplace_revenue_share_summaries.is_empty() && shares.next_token.is_none(),
        "case {case:?}: expected a terminal empty page, got {:?} and next token {:?}",
        shares.marketplace_revenue_share_summaries,
        shares.next_token
    );
}

/// RULE: an empty catalog, and a catalog holding nothing of its own, each answer
/// a terminal empty page on both paginated lists.
#[tokio::test]
async fn an_empty_catalog_answers_a_present_empty_page() {
    let emulator = Emulator::new();
    for catalog in CATALOGS {
        assert_empty_page(&emulator, "nothing stored anywhere", catalog).await;
    }

    // Fill ONE catalog, then ask the other: a store that is not empty still
    // answers an empty page for the catalog that holds nothing.
    let filled = "Sandbox";
    let _: CreateRevenueAttributionOutput = emulator
        .call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &CreateRevenueAttributionInput {
                catalog: filled.to_string(),
                client_token: Some("token-attribution".to_string()),
                name: "in the sandbox".to_string(),
                tenancy_model: "SINGLE_TENANT".to_string(),
                ..Default::default()
            },
        )
        .await
        .ok("fill the sandbox catalog");
    let _: CreateMarketplaceRevenueShareOutput = emulator
        .call(
            "CreateMarketplaceRevenueShare",
            CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
            &CreateMarketplaceRevenueShareInput {
                catalog: filled.to_string(),
                client_token: Some("token-share".to_string()),
                products: vec![MarketplaceRevenueShareProductEntry {
                    product_id: "prod-abc1234567890".to_string(),
                    accounts: None,
                }],
                ..Default::default()
            },
        )
        .await
        .ok("fill the sandbox catalog with a share");
    assert_empty_page(&emulator, "the other catalog is filled", "AWS").await;
}

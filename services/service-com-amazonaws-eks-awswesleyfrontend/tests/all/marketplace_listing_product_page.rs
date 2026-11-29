// SPDX-License-Identifier: CC0-1.0

//! WHICH product page a Marketplace add-on's listing reports, read off this service's
//! own wire (`GET /addons/supported-versions`).
//!
//! RULE under test: `marketplaceInformation.productUrl` is the AWS Marketplace product
//! page the add-on CATALOG carries for that listing — the Marketplace product-page
//! address followed by the listing's own key, in whichever of the two forms AWS
//! Marketplace publishes that product under (the `/prodview-<id>` segment of a listing
//! addressed by its product view, or the `?sku=<sku>` query of one addressed by the
//! stock-keeping unit it is sold under) — and a listing whose published page the catalog
//! cannot cite reports NO `productUrl` member at all, rather than an address nobody
//! published.
//!
//! The rows span what the rule generalises over: both published forms, several sellers,
//! a listing whose page the catalog cannot cite, and — because the key is the listing's
//! own catalogue datum and reads nothing like the add-on's name or its product id — two
//! listings of the SAME seller that differ in whether a page is cited for them. The last
//! test reads the whole published Marketplace catalogue rather than the rows above, so a
//! listing nothing names here is held to the same rule.

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    ADDON_OWNER_MARKETPLACE, MARKETPLACE_PRODUCT_PAGE_ADDRESS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, Answer};

/// The Region every row is served from; the catalogue is the same in each.
const REGION: &str = "us-west-2";

/// The member one listing's Marketplace data travels under.
const LISTING_MEMBER: &str = "marketplaceInformation";

/// The published add-on catalogue, narrowed by `query`.
async fn describe_addon_versions(router: &MultiServiceRouter, query: &str) -> Answer {
    let answer = call(
        router,
        REGION,
        "GET",
        &format!("/addons/supported-versions?{query}"),
        "",
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "setup DescribeAddonVersions({query}): expected HTTP 200, got {answer:?}"
    );
    answer
}

/// The `addons` one answer carries.
fn addons(answer: &Answer) -> Vec<serde_json::Value> {
    answer.body["addons"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an addons list, got {:?}", answer.body))
        .clone()
}

/// The `productUrl` the listing of `addon` reports, or `None` where it reports none.
fn product_url(addon: &serde_json::Value) -> Option<String> {
    addon[LISTING_MEMBER]
        .get("productUrl")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

/// The listing's own key `product_url` addresses its page by — the part after the
/// Marketplace product-page address — or `None` for a URL that is not published under
/// that address in either form.
fn published_key(product_url: &str) -> Option<&str> {
    let rest = product_url.strip_prefix(MARKETPLACE_PRODUCT_PAGE_ADDRESS)?;
    rest.strip_prefix("/prodview-")
        .or_else(|| rest.strip_prefix("?sku="))
        .filter(|key| !key.is_empty())
}

/// RULE: each Marketplace listing reports the product page the catalogue carries for it,
/// addressed by that listing's own key, and a listing whose page the catalogue cannot
/// cite reports none.
#[tokio::test]
async fn a_listing_reports_the_product_page_the_catalog_carries_for_it() {
    let router = emulator();

    // (the add-on, the page the catalogue carries for its listing). The rows span both
    // published forms, four sellers, and two listings of ONE seller that differ in
    // whether a page is cited — so no row's form can be inferred from the seller or
    // from the add-on's name.
    let rows: Vec<(&str, Option<&str>)> = vec![
        (
            "chainguard_aws-efs-csi-driver-fips",
            Some("https://aws.amazon.com/marketplace/pp?sku=ev1rr6qr2ftfm4qjeljc5och7"),
        ),
        ("chainguard_coredns-fips", None),
        (
            "accuknox_kubearmor",
            Some("https://aws.amazon.com/marketplace/pp/prodview-5npox4ixz64qk"),
        ),
        (
            "netapp_trident-operator",
            Some("https://aws.amazon.com/marketplace/pp?sku=3anbrahbid63isddiigf6j5qy"),
        ),
        ("kubecost_kubecost", None),
    ];

    for (addon_name, expected) in rows {
        let answer = describe_addon_versions(&router, &format!("addonName={addon_name}")).await;
        let published = addons(&answer);
        assert_eq!(
            published.len(),
            1,
            "case {addon_name:?}: a name the catalogue publishes answers exactly that \
             add-on, got {:?}",
            answer.body["addons"]
        );
        let reported = product_url(&published[0]);
        assert_eq!(
            reported.as_deref(),
            expected,
            "case {addon_name:?}: expected the product page the catalogue carries, \
             {expected:?}, got {reported:?}"
        );
    }
}

/// RULE, over the WHOLE published Marketplace catalogue rather than the rows above: a
/// reported `productUrl` is the Marketplace product-page address followed by a non-empty
/// key, in one of the two published forms — so no listing reports an address nobody
/// published — and at least one listing reports a page, which is what makes the rule
/// observable at all.
#[tokio::test]
async fn every_reported_product_page_is_addressed_in_a_published_marketplace_form() {
    let router = emulator();
    let answer =
        describe_addon_versions(&router, &format!("owners={ADDON_OWNER_MARKETPLACE}")).await;
    let listings = addons(&answer);
    assert!(
        !listings.is_empty(),
        "setup: the catalogue must publish Marketplace add-ons, got {:?}",
        answer.body
    );

    let mut cited = 0usize;
    for addon in &listings {
        let case = addon["addonName"].as_str().unwrap_or_default().to_string();
        assert!(
            addon.get(LISTING_MEMBER).is_some(),
            "case {case:?}: a Marketplace add-on reports its listing, got {addon:?}"
        );
        let Some(url) = product_url(addon) else {
            continue;
        };
        cited += 1;
        assert!(
            published_key(&url).is_some(),
            "case {case:?}: a reported product page is the Marketplace product-page \
             address plus the listing's own key, got {url:?}"
        );
    }
    assert!(
        cited > 0,
        "the catalogue publishes a product page for at least one listing, got {cited} of {}",
        listings.len()
    );
}

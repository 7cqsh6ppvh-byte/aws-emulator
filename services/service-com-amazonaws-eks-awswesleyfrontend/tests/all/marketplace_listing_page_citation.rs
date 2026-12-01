// SPDX-License-Identifier: CC0-1.0

//! WHICH AWS Marketplace product page a published add-on listing reports, read over this
//! service's own wire (`GET /addons/supported-versions`).
//!
//! RULE: `marketplaceInformation.productUrl` is the AWS Marketplace address of THAT
//! listing's own published product page, carried per listing by the add-on catalogue —
//! and a listing the catalogue publishes no page of its own for reports NO `productUrl`
//! member at all, rather than an address published for another listing. An add-on Amazon
//! EKS publishes itself is on no listing and reports no `marketplaceInformation`.
//!
//! The rows span what the rule generalises over: both forms AWS Marketplace publishes a
//! product page under, a seller's own product and a vendor's rebuild of an Amazon
//! EKS-managed add-on, listings of ONE seller that differ in whether a page is published
//! for them, and an add-on that is on no listing at all. The closing suite reads the
//! whole published Marketplace catalogue, so a listing no row above names is held to the
//! same rule.
//!
//! What this suite adds beside `marketplace_listing_product_page.rs` and
//! `marketplace_listing_reference_data.rs`, which read the same member: those hold a
//! reported page to the published FORM; this one holds it to the one listing it belongs
//! to — no two listings report one page, and a listing reports the same page whichever
//! read reaches it — which is what fails when an address published for one row is
//! attributed to another.

use std::collections::BTreeMap;

use service_com_amazonaws_eks_awswesleyfrontend::state::ADDON_OWNER_MARKETPLACE;
use smithy_server_runtime::MultiServiceRouter;

// The one reading of the two published product-page forms every suite in this crate shares.
use crate::marketplace_listing_reference_data::marketplace_product_page;
use crate::wire::{call, emulator, Answer};

/// The Region the catalogue is read from; the publication is the same in each.
const REGION: &str = "us-west-2";

/// The member one listing's AWS Marketplace data travels under.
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

/// The ONE add-on the catalogue publishes under `addon_name`.
async fn published(router: &MultiServiceRouter, addon_name: &str) -> serde_json::Value {
    let answer = describe_addon_versions(router, &format!("addonName={addon_name}")).await;
    let published = addons(&answer);
    assert_eq!(
        published.len(),
        1,
        "case {addon_name:?}: a name the catalogue publishes answers exactly that add-on, \
         got {:?}",
        answer.body["addons"]
    );
    published[0].clone()
}

/// The `productUrl` the listing of `addon` reports, or `None` where it reports none.
fn product_url(addon: &serde_json::Value) -> Option<String> {
    addon[LISTING_MEMBER]
        .get("productUrl")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

/// RULE: a listing reports the product page published for ITSELF, and none at all where
/// the catalogue publishes none for it.
#[tokio::test]
async fn a_listing_reports_only_the_product_page_published_for_itself() {
    let router = emulator();

    // (the add-on, the product page the catalogue publishes for its listing). Source: the
    // AWS Marketplace listings the add-on catalogue carries (`ADDON_MARKETPLACE_LISTINGS`
    // in `src/state/addon_catalog.rs`). The rows span both published address forms, a
    // seller's own product and a vendor's rebuild, and — for two listings of ONE seller —
    // whether a page is published for them at all, so no row's answer can be inferred
    // from the seller, from the add-on's name or from its neighbour.
    let rows: Vec<(&str, Option<&str>)> = vec![
        (
            "accuknox_kubearmor",
            Some("https://aws.amazon.com/marketplace/pp/prodview-5npox4ixz64qk"),
        ),
        (
            "chainguard_aws-efs-csi-driver-fips",
            Some("https://aws.amazon.com/marketplace/pp?sku=ev1rr6qr2ftfm4qjeljc5och7"),
        ),
        ("chainguard_aws-ebs-csi-driver-fips", None),
        ("netapp_trident-operator", None),
        ("upbound_universal-crossplane", None),
    ];

    for (addon_name, expected) in rows {
        let addon = published(&router, addon_name).await;
        assert_eq!(
            addon["owner"].as_str(),
            Some(ADDON_OWNER_MARKETPLACE),
            "case {addon_name:?}: expected a Marketplace-owned add-on, got {:?}",
            addon["owner"]
        );
        assert!(
            addon.get(LISTING_MEMBER).is_some(),
            "case {addon_name:?}: a Marketplace add-on reports its listing, got {addon:?}"
        );
        let reported = product_url(&addon);
        assert_eq!(
            reported.as_deref(),
            expected,
            "case {addon_name:?}: expected the product page published for this listing, \
             {expected:?}, got {reported:?}"
        );
    }

    // An add-on Amazon EKS publishes itself is sold through no listing, so it reports no
    // Marketplace data to carry a page on.
    for addon_name in ["vpc-cni", "aws-efs-csi-driver"] {
        let addon = published(&router, addon_name).await;
        assert_eq!(
            addon.get(LISTING_MEMBER),
            None,
            "case {addon_name:?}: an add-on on no Marketplace listing reports no listing, \
             got {:?}",
            addon[LISTING_MEMBER]
        );
    }
}

/// RULE, over the WHOLE published Marketplace catalogue: a product page belongs to ONE
/// listing — no two listings report one page — and the listing reports that same page
/// whichever read reaches it, which is what makes it the listing's own published datum
/// rather than something the answer composed.
#[tokio::test]
async fn one_product_page_belongs_to_one_listing() {
    let router = emulator();
    let answer =
        describe_addon_versions(&router, &format!("owners={ADDON_OWNER_MARKETPLACE}")).await;
    let listings = addons(&answer);
    assert!(
        listings.len() > 1,
        "setup: the catalogue must publish several Marketplace add-ons, got {:?}",
        answer.body["addons"]
    );

    // The key of every reported page, against the add-on that reported it.
    let mut pages: BTreeMap<String, String> = BTreeMap::new();
    for addon in &listings {
        let case = addon["addonName"].as_str().unwrap_or_default().to_string();
        assert!(
            addon[LISTING_MEMBER]["productId"].as_str().is_some(),
            "case {case:?}: a listing reports its Marketplace product id, got {:?}",
            addon[LISTING_MEMBER]
        );
        let Some(url) = product_url(addon) else {
            continue;
        };
        let key = marketplace_product_page(&url)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a reported page is the Marketplace product-page address \
                     plus the listing's own key, got {url:?}"
                )
            })
            .to_string();
        if let Some(other) = pages.insert(key.clone(), case.clone()) {
            panic!(
                "case {case:?}: the page {key:?} is already published for {other:?}, so one of \
                 them reports an address published for another listing"
            );
        }
        // ...and the same address comes back from a read of that listing alone, so the page
        // is the listing's own datum and not a function of the read that found it.
        let on_its_own = product_url(&published(&router, &case).await);
        assert_eq!(
            on_its_own.as_deref(),
            Some(url.as_str()),
            "case {case:?}: a read of this listing alone must report the same page, got \
             {on_its_own:?}"
        );
    }

    // One listing reporting a page and one reporting none are both in the catalogue, which
    // is what makes the rule observable at all.
    assert!(
        !pages.is_empty() && pages.len() < listings.len(),
        "the catalogue must publish a page for some listings and none for others, got {} of {} \
         listings with a page",
        pages.len(),
        listings.len()
    );
}

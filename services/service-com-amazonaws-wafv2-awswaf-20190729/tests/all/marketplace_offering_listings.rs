// SPDX-License-Identifier: CC0-1.0

//! A seller publishes one managed product per OFFERING, not one per protection.
//!
//! The rule asserted here: the managed-product catalogue carries one descriptor per
//! product its publisher publishes, keyed on that publisher's
//! `(VendorName, ManagedRuleSetName)` pair — "the name of the managed rule group
//! vendor. You use this, along with the rule group name, to identify a rule group"
//! (`VendorName`'s own doc,
//! `smithy_query(query="shape",shape="ManagedProductDescriptor")`) — so a seller that
//! offers one protection under more than one charging model is reported one product
//! per offering, each with its own published identifier, display name and product
//! page, and two listings of a seller that share their published summary word for
//! word are still two products.
//!
//! What the sibling suites assert is the report's shape
//! ([`crate::managed_products`]), the per-vendor view
//! ([`crate::managed_products_by_vendor`], [`crate::marketplace_seller_families`]),
//! that each member is the publisher's own value
//! ([`crate::managed_product_catalog_data`]) and that it is carried whole
//! ([`crate::published_listing_descriptors`]). What this one adds is the KEYING: that
//! the catalogue never folds a seller's offerings together, which is what a client
//! resolving a vendor/rule-set pair before building a `ManagedRuleGroupStatement`
//! depends on.
//!
//! Every call goes through the router's front door with the harness in
//! [`crate::web_acl_lifecycle`], so what these tests observe is what an SDK observes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    MarketplaceManagedProduct, MARKETPLACE_MANAGED_PRODUCT_CATALOGUE,
    MARKETPLACE_PRODUCT_PAGE_ADDRESS,
};

use crate::managed_products::{product_of, reported};
use crate::web_acl_lifecycle::Waf;

/// The two namespaces a request can be made in (`Scope`'s declared values), which
/// every table here crosses: a product is its publisher's publication, so the same
/// descriptors are reported in either.
const SCOPES: [&str; 2] = ["REGIONAL", "CLOUDFRONT"];

/// Every descriptor `DescribeAllManagedProducts` reports in `scope`.
async fn all_products(waf: &Waf, scope: &str) -> Vec<Value> {
    reported(
        &waf.ok("DescribeAllManagedProducts", json!({ "Scope": scope }))
            .await,
    )
}

/// Every descriptor `DescribeManagedProductsByVendor` reports for `vendor` in `scope`.
async fn products_of_vendor(waf: &Waf, scope: &str, vendor: &str) -> Vec<Value> {
    reported(
        &waf.ok(
            "DescribeManagedProductsByVendor",
            json!({ "Scope": scope, "VendorName": vendor }),
        )
        .await,
    )
}

/// The catalogue's listings grouped by the seller that publishes them, in published
/// order within each seller.
fn listings_by_seller() -> BTreeMap<&'static str, Vec<&'static MarketplaceManagedProduct>> {
    let mut by_seller: BTreeMap<&'static str, Vec<&'static MarketplaceManagedProduct>> =
        BTreeMap::new();
    for listing in MARKETPLACE_MANAGED_PRODUCT_CATALOGUE {
        by_seller
            .entry(listing.seller.vendor_name)
            .or_default()
            .push(listing);
    }
    by_seller
}

/// The sellers that publish more than one offering: the rows of the first table.
fn sellers_with_several_offerings() -> BTreeMap<&'static str, Vec<&'static MarketplaceManagedProduct>>
{
    listings_by_seller()
        .into_iter()
        .filter(|(_, listings)| listings.len() > 1)
        .collect()
}

/// A member of a reported descriptor, as text.
fn member<'a>(product: &'a Value, name: &str) -> &'a str {
    product[name].as_str().unwrap_or_default()
}

/// Every offering of a seller that publishes several is reported as its own product,
/// with the identifier, display name, product page and summary its publisher states
/// for THAT offering — by both describes and in both namespaces.
///
/// The rows are every seller the catalogue publishes more than one listing for,
/// crossed with each of that seller's listings and with the two declared scopes, so
/// the table spans sellers that announce their changes on a topic of their own and
/// sellers the catalogue publishes no topic of, offerings published in named versions
/// and offerings published in none, and both forms a published product-page address
/// takes.
#[tokio::test]
async fn every_offering_of_a_seller_is_reported_as_its_own_product() {
    let several = sellers_with_several_offerings();
    assert!(
        several.len() > 1,
        "the catalogue must publish several offerings of more than one seller for \
         this table to span the class, got {:?}",
        several.keys().collect::<Vec<_>>()
    );

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for (vendor, listings) in &several {
            let of_vendor = products_of_vendor(&waf, scope, vendor).await;
            assert_eq!(
                of_vendor.len(),
                listings.len(),
                "case {scope:?}/{vendor:?}: expected one product per published \
                 offering ({}), got {}: {of_vendor:?}",
                listings.len(),
                of_vendor.len()
            );

            for listing in listings {
                let name = listing.managed_rule_set_name;
                let case = format!("{scope}/{vendor}/{name}");
                let Some(product) = product_of(&all, vendor, name) else {
                    panic!("case {case:?}: this offering must be reported, got {all:?}");
                };
                let identifier = listing
                    .product_id
                    .expect("every listing in this table cites its published identifier");
                assert_eq!(
                    member(product, "ProductId"),
                    identifier,
                    "case {case:?}: expected the identifier this offering is published \
                     under, got {product}"
                );
                assert_eq!(
                    member(product, "ProductTitle"),
                    listing.product_title,
                    "case {case:?}: expected this offering's own display name, got \
                     {product}"
                );
                assert_eq!(
                    member(product, "ProductLink"),
                    listing.product_link,
                    "case {case:?}: expected this offering's own product page, got \
                     {product}"
                );
                assert!(
                    member(product, "ProductLink").contains(MARKETPLACE_PRODUCT_PAGE_ADDRESS),
                    "case {case:?}: a seller's offering is reported with its \
                     Marketplace product page, got {product}"
                );
                assert_eq!(
                    member(product, "ProductDescription"),
                    listing.product_description,
                    "case {case:?}: expected the whole summary this offering is \
                     published with, got {product}"
                );
                // One catalogue, two projections of it: the per-vendor report carries
                // the same descriptor for the same pair.
                let Some(by_vendor) = product_of(&of_vendor, vendor, name) else {
                    panic!(
                        "case {case:?}: the per-vendor report must carry this \
                         offering, got {of_vendor:?}"
                    );
                };
                assert_eq!(
                    by_vendor, product,
                    "case {case:?}: both describes report one descriptor per product, \
                     got {by_vendor} against {product}"
                );
            }
        }
    }
}

/// Two offerings of one seller that share their published summary are still two
/// products: the catalogue keys a product on its publisher's
/// `(VendorName, ManagedRuleSetName)` pair, so neither offering stands in for the
/// other and each keeps its own identifier, display name and product page.
///
/// The rows are every pair of listings of ONE seller whose published summaries are
/// equal, crossed with the two declared scopes — the case a catalogue folded by text
/// would collapse.
#[tokio::test]
async fn offerings_that_share_a_summary_are_still_distinct_products() {
    let mut sharing: Vec<(&'static str, Vec<&'static MarketplaceManagedProduct>)> = Vec::new();
    for (vendor, listings) in listings_by_seller() {
        let mut by_summary: BTreeMap<&'static str, Vec<&'static MarketplaceManagedProduct>> =
            BTreeMap::new();
        for listing in listings {
            by_summary
                .entry(listing.product_description)
                .or_default()
                .push(listing);
        }
        for (_, group) in by_summary {
            if group.len() > 1 {
                sharing.push((vendor, group));
            }
        }
    }
    assert!(
        !sharing.is_empty(),
        "the catalogue must publish two offerings of one seller with the same \
         summary for this table to cover the keying rule"
    );

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for (vendor, group) in &sharing {
            let case = format!("{scope}/{vendor}");
            let mut identifiers: BTreeSet<&str> = BTreeSet::new();
            let mut titles: BTreeSet<&str> = BTreeSet::new();
            let mut links: BTreeSet<&str> = BTreeSet::new();
            for listing in group {
                let name = listing.managed_rule_set_name;
                let Some(product) = product_of(&all, vendor, name) else {
                    panic!(
                        "case {case:?}/{name:?}: an offering is reported however \
                         another offering of its seller is summarised, got {all:?}"
                    );
                };
                identifiers.insert(member(product, "ProductId"));
                titles.insert(member(product, "ProductTitle"));
                links.insert(member(product, "ProductLink"));
            }
            assert_eq!(
                identifiers.len(),
                group.len(),
                "case {case:?}: each offering keeps its own identifier, got \
                 {identifiers:?}"
            );
            assert_eq!(
                titles.len(),
                group.len(),
                "case {case:?}: each offering keeps its own display name, got {titles:?}"
            );
            assert_eq!(
                links.len(),
                group.len(),
                "case {case:?}: each offering keeps its own product page, got {links:?}"
            );
        }
    }
}

/// The descriptors the recorded catalogue publishes for the two offerings of one
/// protection a seller charges for two ways, each written out whole as its publisher
/// states it.
///
/// Cited from the recorded catalogue the crate's listings are read from (the trace
/// this suite's rule was filed against,
/// `wafv2-catalog-describe-all-managed-products`), not read back out of the code
/// under test, so a member shortened, dropped or folded into the sibling offering
/// fails here. The pair spans both forms the published product-page address takes
/// (the `http` listing-code form and the `https` product-view one) and the two
/// charging models the same protection is offered under.
fn cited_offerings() -> Vec<Value> {
    vec![
        json!({
            "VendorName": "GeoGuard",
            "ManagedRuleSetName": "GeoGuard_DB_IP_Fraud_Detection",
            "ProductId": "33e47b25-e83f-4b45-98d5-216803abbd1a",
            "ProductLink": "http://aws.amazon.com/marketplace/pp/B081Y3BFDB",
            "ProductTitle": "IP Advanced Protection - Per Web ACL pricing - GeoGuard",
            "ProductDescription": "Geolocation fraud protection against VPNs, smart DNS \
                 proxies, peer-to-peer networks and other methods used to mask IP \
                 address data and spoof IP geolocation.",
            "SnsTopicArn": "n/a",
            "IsVersioningSupported": false,
            "IsAdvancedManagedRuleSet": false,
        }),
        json!({
            "VendorName": "GeoGuard",
            "ManagedRuleSetName": "GeoGuard_Anonymous_IP_Advanced_Detection_and_Protection",
            "ProductId": "cf1ea342-1446-406b-ac2f-767ae7f95d89",
            "ProductLink": "https://aws.amazon.com/marketplace/pp/prodview-j4k2eobt6aaf6",
            "ProductTitle": "IP Advanced Protection - Per request pricing - GeoGuard",
            "ProductDescription": "Geolocation fraud protection against VPNs, smart DNS \
                 proxies, peer-to-peer networks and other methods used to mask IP \
                 address data and spoof IP geolocation.",
            "SnsTopicArn": "n/a",
            "IsVersioningSupported": false,
            "IsAdvancedManagedRuleSet": false,
        }),
    ]
}

/// Each cited offering is reported with the whole descriptor its publisher states,
/// member for member, by both describes and in both namespaces.
#[tokio::test]
async fn each_cited_offering_is_reported_with_its_publishers_whole_descriptor() {
    let cited = cited_offerings();
    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for published in &cited {
            let vendor = member(published, "VendorName");
            let name = member(published, "ManagedRuleSetName");
            let case = format!("{scope}/{vendor}/{name}");
            let Some(product) = product_of(&all, vendor, name) else {
                panic!("case {case:?}: this offering must be reported, got {all:?}");
            };
            assert_eq!(
                product, published,
                "case {case:?}: expected the descriptor this offering is published \
                 with, got {product}"
            );
            let of_vendor = products_of_vendor(&waf, scope, vendor).await;
            let Some(by_vendor) = product_of(&of_vendor, vendor, name) else {
                panic!(
                    "case {case:?}: the per-vendor report must carry this offering, \
                     got {of_vendor:?}"
                );
            };
            assert_eq!(
                by_vendor, published,
                "case {case:?}: the per-vendor report carries the same published \
                 descriptor, got {by_vendor}"
            );
        }
    }
}

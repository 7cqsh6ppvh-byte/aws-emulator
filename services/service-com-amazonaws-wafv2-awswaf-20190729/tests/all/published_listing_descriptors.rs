// SPDX-License-Identifier: CC0-1.0

//! A managed product is reported with its publisher's WHOLE published descriptor.
//!
//! The rule asserted here: every member of a `ManagedProductDescriptor` carries the
//! publishing vendor's published value for that one product, complete — a
//! `ProductDescription` is the vendor's whole published summary and never an
//! abbreviation of it, and a member the catalogue publishes no value of (the topic a
//! seller announces no changes on) carries the value the catalogue publishes in place
//! of one rather than a composed stand-in. It holds per LISTING and per SELLER: a
//! seller the catalogue publishes no notification topic of at all is catalogued and
//! reported like any other, so its listings are published products too.
//!
//! The sibling suites assert the report's shape ([`crate::managed_products`]), the
//! per-seller view ([`crate::marketplace_seller_families`]) and that each member is
//! the publisher's and not rewritten ([`crate::managed_product_catalog_data`]). What
//! this one adds is the published TEXT, whole, written out from the recorded
//! catalogue the crate's listings are cited from (the trace this suite's rule was
//! filed against, `wafv2-catalog-describe-all-managed-products`), and the per-seller
//! half of the no-published-topic rule.
//!
//! Members and their constraints are the model's
//! (`smithy_query(query="shape",shape="ManagedProductDescriptor")`: `ProductTitle` and
//! `ProductDescription` `@length min 1` + `@pattern \S`, `ProductId` `@length 1..128`,
//! `ProductLink` `@length 1..2048`, `SnsTopicArn` `@length 20..2048`,
//! `IsVersioningSupported`/`IsAdvancedManagedRuleSet` `Boolean` defaulting to false).
//!
//! Every call goes through the router's front door with the harness in
//! [`crate::web_acl_lifecycle`], so what these tests observe is what an SDK observes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    MarketplaceSeller, MARKETPLACE_MANAGED_PRODUCT_CATALOGUE, NO_PUBLISHED_NOTIFICATION_TOPIC,
};

use crate::managed_products::{product_of, reported};
use crate::web_acl_lifecycle::Waf;

/// The two namespaces a request can be made in (`Scope`'s declared values), which
/// every table here crosses: a product is a vendor's publication, so the catalogue
/// reports the same descriptors in either.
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

/// Every seller the catalogue publishes a listing for, in published order and without
/// repeats.
fn sellers() -> Vec<&'static MarketplaceSeller> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .filter(|listing| seen.insert(listing.seller.vendor_name))
        .map(|listing| listing.seller)
        .collect()
}

/// The descriptors the recorded catalogue publishes for four of its listings, each
/// written out whole as its publisher states it.
///
/// Cited from the recorded catalogue, not read back out of the code under test, so a
/// member shortened or dropped in the catalogue data fails here. The rows span what
/// the rule generalises over: two sellers; a seller that announces its changes on its
/// own topic and one the catalogue publishes no topic of; a product offered in named
/// versions and one offered in none; both forms the published product-page address
/// takes (the `http` listing-code form and the `https` product-view one); a
/// vendor-assigned identifier shaped as a UUID and one shaped as a Marketplace
/// product code; and summaries of one clause and of several, which is where an
/// abbreviated one shows.
fn cited_descriptors() -> Vec<Value> {
    vec![
        json!({
            "VendorName": "Cyber Security Cloud Inc.",
            "ManagedRuleSetName": "CyberSecurityCloud-HighSecurityOWASPSet-",
            "ProductId": "fa8c6ca7-12c3-4e3f-8524-782177f2f2bd",
            "ProductLink": "http://aws.amazon.com/marketplace/pp/B081TD6XL1",
            "ProductTitle": "Cyber Security Cloud Managed Rules for AWS WAF -HighSecurity OWASP Set-",
            "ProductDescription": "The Cyber Security Cloud OWASP ruleset is designed \
                 to mitigate and minimize vulnerabilities, including all those on OWASP \
                 Top 10 Web Application Threats list.",
            "SnsTopicArn": "arn:aws:sns:us-east-1:343255486711:CyberSecurityCloud-ManagedRule",
            "IsVersioningSupported": true,
            "IsAdvancedManagedRuleSet": false,
        }),
        json!({
            "VendorName": "Cyber Security Cloud Inc.",
            "ManagedRuleSetName": "CyberSecurityCloud-ProtocolEnforcement-",
            "ProductId": "prod-qqlwxtijbjsm2",
            "ProductLink": "https://aws.amazon.com/marketplace/pp/prodview-g2dp6u5k5w5jo",
            "ProductTitle": "Cyber Security Cloud Managed Rules for AWS WAF -Protocol \
                 Enforcement by WafCharm-",
            "ProductDescription": "This ruleset helps protect your website by detecting \
                 requests with HTTP protocol and encoding issues. By using it in \
                 conjunction with the HighSecurity OWASP ruleset, you can expect to \
                 further increase the security of your website.",
            "SnsTopicArn": "arn:aws:sns:us-east-1:343255486711:CyberSecurityCloud-ManagedRule",
            "IsVersioningSupported": true,
            "IsAdvancedManagedRuleSet": false,
        }),
        json!({
            "VendorName": "Fortinet",
            "ManagedRuleSetName": "api_gateway",
            "ProductId": "207187d3-f718-4301-932f-2ff3bf740899",
            "ProductLink": "https://aws.amazon.com/marketplace/pp/prodview-5srxsbffmxeao",
            "ProductTitle": "Fortinet Managed Rules for AWS WAF - API Security",
            "ProductDescription": "Fortinet Managed Rules for AWS WAF - API Security \
                 provides protection against API based attacks, with rules based on \
                 threat intelligence from FortiGuard Labs, Fortinet threat intelligence \
                 and research organization",
            "SnsTopicArn": "n/a",
            "IsVersioningSupported": false,
            "IsAdvancedManagedRuleSet": false,
        }),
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
    ]
}

/// Every cited listing is reported with the whole descriptor its publisher states —
/// every member, complete — by both describes and in both scopes.
///
/// The rows are the cited descriptors crossed with the two scopes and the two
/// operations that report a product.
#[tokio::test]
async fn every_cited_listing_is_reported_with_its_publishers_whole_descriptor() {
    let cited = cited_descriptors();
    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for published in &cited {
            let vendor = published["VendorName"].as_str().unwrap_or_default();
            let name = published["ManagedRuleSetName"].as_str().unwrap_or_default();
            let case = format!("{scope}/{vendor}/{name}");
            let Some(product) = product_of(&all, vendor, name) else {
                panic!("case {case:?}: this listing must be reported, got {all:?}");
            };
            assert_eq!(
                product, published,
                "case {case:?}: expected the descriptor this listing is published \
                 with, got {product}"
            );
            // The same descriptor the per-vendor describe answers: one catalogue, two
            // projections of it.
            let of_vendor = products_of_vendor(&waf, scope, vendor).await;
            let Some(by_vendor) = product_of(&of_vendor, vendor, name) else {
                panic!(
                    "case {case:?}: the per-vendor report must carry this listing, \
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

/// A seller is reported with the topic it announces its changes on where the catalogue
/// publishes one of its, and with the published no-topic value on every listing it
/// announces nothing for — including a seller the catalogue publishes no topic of at
/// all, whose listings are published products like any other's.
///
/// The rows are every seller the catalogue publishes a listing for, crossed with the
/// two scopes; every listing of each seller is walked, so the sellers that announce
/// some of their listings and none of their others are covered too.
#[tokio::test]
async fn a_seller_the_catalogue_publishes_no_topic_of_reports_the_no_topic_value() {
    let announcing = sellers()
        .iter()
        .filter(|seller| seller.notification_topic.is_some())
        .count();
    let silent = sellers()
        .iter()
        .filter(|seller| seller.notification_topic.is_none())
        .count();
    assert!(
        announcing > 0 && silent > 0,
        "the catalogue must publish a seller it states a notification topic of and \
         one it states none of for this table to span the class, got {announcing} \
         and {silent}"
    );

    let waf = Waf::new();
    let mut summaries: BTreeMap<String, String> = BTreeMap::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for listing in MARKETPLACE_MANAGED_PRODUCT_CATALOGUE {
            let vendor = listing.seller.vendor_name;
            let name = listing.managed_rule_set_name;
            let case = format!("{scope}/{vendor}/{name}");
            let Some(product) = product_of(&all, vendor, name) else {
                panic!("case {case:?}: the seller's listing must be reported, got {all:?}");
            };
            let topic = product["SnsTopicArn"].as_str().unwrap_or_default();
            match (listing.seller.notification_topic_arn(), listing.notification_topic) {
                // The catalogue publishes no topic of this seller's at all, so no
                // listing of its announces changes on one.
                (None, published) => {
                    assert!(
                        published.is_none(),
                        "case {case:?}: a seller the catalogue publishes no topic of \
                         announces none of its listings, got {published:?}"
                    );
                    assert_eq!(
                        topic, NO_PUBLISHED_NOTIFICATION_TOPIC,
                        "case {case:?}: expected the published no-topic value, got \
                         {topic:?}"
                    );
                }
                // This seller announces on a topic of its own: the listings it
                // announces carry that topic, the rest the no-topic value.
                (Some(sellers_topic), Some(_)) => assert_eq!(
                    topic, sellers_topic,
                    "case {case:?}: a listing its seller announces carries that \
                     seller's own topic, got {topic:?}"
                ),
                (Some(sellers_topic), None) => {
                    assert_eq!(
                        topic, NO_PUBLISHED_NOTIFICATION_TOPIC,
                        "case {case:?}: a listing its seller announces nothing for \
                         carries the published no-topic value and not {sellers_topic:?}, \
                         got {topic:?}"
                    );
                }
            }
            // And the summary is the publisher's whole published text, the same in
            // either namespace: an abbreviation of it is a different value.
            let summary = product["ProductDescription"].as_str().unwrap_or_default();
            assert_eq!(
                summary, listing.product_description,
                "case {case:?}: expected the whole summary this product is published \
                 with, got {summary:?}"
            );
            if let Some(seen) = summaries.insert(format!("{vendor}/{name}"), summary.to_string()) {
                assert_eq!(
                    seen, summary,
                    "case {case:?}: a product is published with one summary whatever \
                     namespace reports it, got {summary:?}"
                );
            }
        }
    }
}

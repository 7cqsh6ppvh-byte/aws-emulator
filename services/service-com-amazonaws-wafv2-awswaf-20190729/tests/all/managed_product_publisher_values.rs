// SPDX-License-Identifier: CC0-1.0

//! What a managed product's PUBLISHER states about it, as every operation that
//! reports it answers.
//!
//! The rule asserted here: a managed product is published reference data, so every
//! member of its descriptor is the publishing VENDOR's own published value — the
//! same value in every account and region, read out of the service's fixed
//! catalogue. Two of those members are what this suite pins, because neither may be
//! worded or minted locally:
//!
//! * `ProductDescription` ("a short description of the managed rule group",
//!   `@length min 1`, `@pattern \S` —
//!   `smithy_query(query="shape",shape="ManagedProductDescriptor")`) is populated on
//!   EVERY published product of either vendor family, in the publisher's own words:
//!   a product picker renders it beside the title, so an entry that leaves the
//!   member out is a blank row.
//! * `SnsTopicArn` (a `ResourceArn`, `@length 20..2048`, the topic "that's used to
//!   provide notification of changes to the managed rule group") names the topic the
//!   PUBLISHING vendor announces changes to THAT product on, in that vendor's own
//!   account — one topic per vendor, identical whichever product of that vendor it
//!   announces, and never an ARN minted in the account this emulator serves: a
//!   subscriber reaches the publisher's changes only at the address the publisher
//!   states. A product its vendor announces no changes for carries the value the
//!   catalogue publishes for one instead of an ARN.
//!
//! The tables are every published product of both vendor families, crossed with both
//! declared `Scope` values and with each operation that reports these members —
//! `DescribeAllManagedProducts`, `DescribeManagedProductsByVendor` and
//! `DescribeManagedRuleGroup`, which documents the same `SnsTopicArn` — so what one
//! call reports is what the others do. Every expectation is composed FROM the
//! catalogue rather than written as a literal, bar the two rows at the end that
//! quote a published entry.
//!
//! The sibling suites assert the SHAPE of the report ([`crate::managed_products`]),
//! what one descriptor carries ([`crate::managed_product_catalog_data`]) and the
//! per-seller view ([`crate::marketplace_seller_families`]); what this one adds is
//! that these two published members agree across every operation that reports them.
//! Every call goes through the router's front door with the harness in
//! [`crate::web_acl_lifecycle`], so what these tests observe is what an SDK observes.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    vendor_notification_topic_arn, AWS_MANAGED_RULE_GROUP_VENDOR,
    AWS_MANAGED_RULE_NOTIFICATION_ACCOUNT, AWS_MANAGED_RULE_NOTIFICATION_TOPIC,
    MANAGED_RULE_GROUP_CATALOGUE, MARKETPLACE_MANAGED_PRODUCT_CATALOGUE,
    NO_PUBLISHED_NOTIFICATION_TOPIC,
};

use crate::managed_products::{product_of, reported};
use crate::web_acl_lifecycle::Waf;

/// The two namespaces a request can be made in (`Scope`'s declared values): a
/// product is a vendor's publication, so both report the same published values.
const SCOPES: [&str; 2] = ["REGIONAL", "CLOUDFRONT"];

/// Every `(VendorName, ManagedRuleSetName)` pair the catalogue publishes, of either
/// vendor family: the rows of every table here.
fn published_pairs() -> Vec<(&'static str, &'static str)> {
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .map(|listing| (listing.seller.vendor_name, listing.managed_rule_set_name))
        .chain(
            MANAGED_RULE_GROUP_CATALOGUE
                .iter()
                .map(|group| (group.vendor_name, group.name)),
        )
        .collect()
}

/// The one-line summary the catalogue publishes for the product this pair names.
fn published_summary(vendor: &str, name: &str) -> &'static str {
    if let Some(listing) = MARKETPLACE_MANAGED_PRODUCT_CATALOGUE.iter().find(|listing| {
        listing.seller.vendor_name == vendor && listing.managed_rule_set_name == name
    }) {
        return listing.product_description;
    }
    MANAGED_RULE_GROUP_CATALOGUE
        .iter()
        .find(|group| group.vendor_name == vendor && group.name == name)
        .map(|group| group.product_description)
        .unwrap_or_else(|| panic!("{vendor}/{name} is published by this catalogue"))
}

/// The topic the catalogue publishes for the product this pair names — the topic's
/// own name and the account it lives in — and `None` for a product its publishing
/// vendor announces no changes for, which the catalogue publishes
/// [`NO_PUBLISHED_NOTIFICATION_TOPIC`] for.
fn published_topic(vendor: &str, name: &str) -> Option<(&'static str, &'static str)> {
    if let Some(listing) = MARKETPLACE_MANAGED_PRODUCT_CATALOGUE.iter().find(|listing| {
        listing.seller.vendor_name == vendor && listing.managed_rule_set_name == name
    }) {
        return listing
            .notification_topic
            .map(|topic| (topic.name, topic.account));
    }
    assert_eq!(
        vendor, AWS_MANAGED_RULE_GROUP_VENDOR,
        "{vendor}/{name} is published by this catalogue"
    );
    Some((
        AWS_MANAGED_RULE_NOTIFICATION_TOPIC,
        AWS_MANAGED_RULE_NOTIFICATION_ACCOUNT,
    ))
}

/// Every descriptor `DescribeAllManagedProducts` reports in `scope`.
async fn all_products(waf: &Waf, scope: &str) -> Vec<Value> {
    reported(
        &waf.ok("DescribeAllManagedProducts", json!({ "Scope": scope }))
            .await,
    )
}

/// Every descriptor `DescribeManagedProductsByVendor` reports for `vendor` in
/// `scope`.
async fn products_of_vendor(waf: &Waf, scope: &str, vendor: &str) -> Vec<Value> {
    reported(
        &waf.ok(
            "DescribeManagedProductsByVendor",
            json!({ "Scope": scope, "VendorName": vendor }),
        )
        .await,
    )
}

/// Every published product carries its publisher's `ProductDescription`, in both
/// describes and in both scopes: the member is populated on every entry of either
/// vendor family and carries the text the catalogue publishes for that product.
///
/// One row per published product of either family, crossed with the two scopes and
/// the two describes: the rows span the Amazon Web Services Managed Rules family and
/// every Marketplace seller's listings, versioned and unversioned products, advanced
/// and ordinary ones.
#[tokio::test]
async fn every_published_product_reports_its_publishers_summary() {
    let pairs = published_pairs();
    assert!(
        !MARKETPLACE_MANAGED_PRODUCT_CATALOGUE.is_empty()
            && !MANAGED_RULE_GROUP_CATALOGUE.is_empty()
            && pairs.len() > 2,
        "the catalogue must publish products of both families for this table to span \
         the class, got {} rows",
        pairs.len()
    );

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for (vendor, name) in &pairs {
            let case = format!("{scope}/{vendor}/{name}");
            let published = published_summary(vendor, name);
            assert!(
                !published.is_empty() && published.chars().any(|c| !c.is_whitespace()),
                "case {case:?}: the catalogue must publish a non-blank summary, got \
                 {published:?}"
            );

            for (operation, products) in [
                ("DescribeAllManagedProducts", all.clone()),
                (
                    "DescribeManagedProductsByVendor",
                    products_of_vendor(&waf, scope, vendor).await,
                ),
            ] {
                let case = format!("{case}/{operation}");
                let Some(product) = product_of(&products, vendor, name) else {
                    panic!("case {case:?}: the published product must be reported");
                };
                let reported_summary = product["ProductDescription"].as_str();
                assert_eq!(
                    reported_summary,
                    Some(published),
                    "case {case:?}: expected the publisher's own summary \
                     {published:?}, got {reported_summary:?} in {product}"
                );
            }
        }
    }
}

/// Every published product's `SnsTopicArn` is the topic changes to THAT product are
/// announced on, as its publishing vendor publishes it: that vendor's own topic, in
/// that vendor's own account, for a product it announces changes for — one ARN per
/// vendor, the same in both scopes, the same from `DescribeManagedRuleGroup` as from
/// the describes, and never in the account this emulator serves — and the published
/// no-topic value for a product its vendor announces no changes for.
///
/// One row per published product of either family, crossed with the two scopes and
/// the operations that report the member — the Marketplace rows span every seller the
/// catalogue publishes a listing for and both published forms of the member, and the
/// Amazon Web Services Managed Rules rows
/// add `DescribeManagedRuleGroup`, which documents the same topic.
#[tokio::test]
async fn a_notification_topic_is_reported_in_its_publishing_vendors_account() {
    let waf = Waf::new();
    let mut topic_of_vendor: BTreeMap<&str, String> = BTreeMap::new();

    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for (vendor, name) in published_pairs() {
            let case = format!("{scope}/{vendor}/{name}");
            let Some(product) = product_of(&all, vendor, name) else {
                panic!("case {case:?}: the published product must be reported");
            };
            let arn = product["SnsTopicArn"].as_str().unwrap_or_default();
            let Some((topic, published_account)) = published_topic(vendor, name) else {
                // "The topic that's used to provide notification of changes to the
                // managed rule group": a product whose vendor announces no changes
                // for it has no such topic, and the catalogue publishes this value
                // for it rather than an ARN nobody publishes to.
                assert_eq!(
                    arn, NO_PUBLISHED_NOTIFICATION_TOPIC,
                    "case {case:?}: expected the published no-topic value, got {arn:?}"
                );
                continue;
            };
            let expected = vendor_notification_topic_arn(published_account, topic);
            assert_eq!(
                arn, expected,
                "case {case:?}: expected the publishing vendor's own topic \
                 {expected:?}, got {arn:?}"
            );
            let segments: Vec<&str> = arn.split(':').collect();
            assert_eq!(
                (
                    segments.len(),
                    segments.first().copied(),
                    segments.get(2).copied(),
                    segments.get(3).copied(),
                ),
                (6, Some("arn"), Some("sns"), Some("us-east-1")),
                "case {case:?}: expected the SNS topic ARN of the region the vendor \
                 publishes it in, got {arn:?}"
            );
            assert!(
                (20..=2048).contains(&arn.len()),
                "case {case:?}: a ResourceArn is 20..2048 characters, got {arn:?}"
            );

            // The account the PUBLISHER's topic lives in — never the one this
            // emulator serves, where no vendor publishes anything.
            let account = segments.get(4).copied().unwrap_or_default();
            assert_eq!(
                account, published_account,
                "case {case:?}: a notification topic lives in its publishing \
                 vendor's account, got {arn:?}"
            );
            assert_ne!(
                account,
                ::engine::emulator_account_id(),
                "case {case:?}: a published vendor topic is not minted in this \
                 emulator's account, got {arn:?}"
            );

            // One topic per vendor, whichever product of that vendor it announces and
            // whichever scope reported it.
            match topic_of_vendor.get(vendor) {
                Some(known) => assert_eq!(
                    known, arn,
                    "case {case:?}: one vendor announces every change it announces \
                     on ONE topic, expected {known:?}, got {arn:?}"
                ),
                None => {
                    topic_of_vendor.insert(vendor, arn.to_string());
                }
            }
        }

        // `DescribeManagedRuleGroupResponse$SnsTopicArn` documents the same topic, so
        // the two calls agree for every group of the family that answers it.
        for group in MANAGED_RULE_GROUP_CATALOGUE {
            let case = format!("{scope}/{}/{}", group.vendor_name, group.name);
            let described = waf
                .ok(
                    "DescribeManagedRuleGroup",
                    json!({
                        "Scope": scope,
                        "VendorName": group.vendor_name,
                        "Name": group.name,
                    }),
                )
                .await;
            let expected = topic_of_vendor
                .get(group.vendor_name)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                described["SnsTopicArn"],
                json!(expected),
                "case {case:?}: a describe of the group reports the same published \
                 topic as the product catalogue, expected {expected:?}, got \
                 {described}"
            );
        }
    }

    assert!(
        topic_of_vendor.len() > 2,
        "the catalogue must publish under more than two vendors for these rows to \
         span the class, got {topic_of_vendor:?}"
    );
}

/// The published values of two catalogue entries, written out as their publishers
/// state them rather than composed from this crate's constants.
///
/// The rows are the Amazon Web Services Managed Rules notification topic, as the WAF
/// Developer Guide publishes its ARN, and a Marketplace seller's listing — the
/// `CyberSecurityCloud-HighSecurityOWASPSet-` one, which the report this suite's rule
/// was filed against did not quote — with the identifier, the summary and the topic
/// its seller publishes it under. Both are asserted in both scopes, because published
/// data does not vary with the namespace a request is made in.
#[tokio::test]
async fn the_published_entries_are_reported_as_published() {
    // The AWS Managed Rules family announces every change on this one topic, in the
    // publishing vendor's own account (the ARN published in the WAF Developer Guide's
    // AWS Managed Rules rule-group list).
    let aws_managed_rules_topic =
        "arn:aws:sns:us-east-1:248400274283:aws-managed-waf-rule-notifications";
    // One Marketplace listing as its seller publishes it, from the same published
    // catalogue this crate's listings are cited from.
    let listing = json!({
        "VendorName": "Cyber Security Cloud Inc.",
        "ManagedRuleSetName": "CyberSecurityCloud-HighSecurityOWASPSet-",
        "ProductId": "fa8c6ca7-12c3-4e3f-8524-782177f2f2bd",
        "ProductLink": "http://aws.amazon.com/marketplace/pp/B081TD6XL1",
        "ProductTitle": "Cyber Security Cloud Managed Rules for AWS WAF -HighSecurity OWASP Set-",
        "ProductDescription": "The Cyber Security Cloud OWASP ruleset is designed to \
             mitigate and minimize vulnerabilities, including all those on OWASP Top \
             10 Web Application Threats list.",
        "SnsTopicArn": "arn:aws:sns:us-east-1:343255486711:CyberSecurityCloud-ManagedRule",
        "IsVersioningSupported": true,
        "IsAdvancedManagedRuleSet": false,
    });

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;

        let vendor = listing["VendorName"].as_str().unwrap_or_default();
        let name = listing["ManagedRuleSetName"].as_str().unwrap_or_default();
        let case = format!("{scope}/{vendor}/{name}");
        let Some(product) = product_of(&all, vendor, name) else {
            panic!("case {case:?}: this listing must be reported, got {all:?}");
        };
        assert_eq!(
            product, &listing,
            "case {case:?}: expected the descriptor this listing is published with, \
             got {product}"
        );

        for group in MANAGED_RULE_GROUP_CATALOGUE {
            let case = format!("{scope}/{}/{}", group.vendor_name, group.name);
            let Some(product) = product_of(&all, group.vendor_name, group.name) else {
                panic!("case {case:?}: the published rule set must be reported");
            };
            assert_eq!(
                product["SnsTopicArn"],
                json!(aws_managed_rules_topic),
                "case {case:?}: expected the published Amazon Web Services Managed \
                 Rules notification topic {aws_managed_rules_topic:?}, got {product}"
            );
        }
    }
}

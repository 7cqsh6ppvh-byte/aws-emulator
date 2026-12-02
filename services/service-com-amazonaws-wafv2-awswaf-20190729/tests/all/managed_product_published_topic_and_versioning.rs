// SPDX-License-Identifier: CC0-1.0

//! The two managed-product members the publishing vendor states per PRODUCT, end to
//! end over the wire.
//!
//! The rule asserted here: a `ManagedProductDescriptor`'s members are the publishing
//! vendor's published values for that one PRODUCT, so neither of the two that differ
//! between the products of a single vendor may be read off its family or its vendor:
//!
//! * `SnsTopicArn` is the topic "that's used to provide notification of changes to the
//!   managed rule group" (the member's own doc, one managed rule group at a time), so
//!   a product whose vendor announces its changes carries that vendor's own topic, in
//!   that vendor's own account, and a product whose vendor announces none carries the
//!   value the catalogue publishes for one
//!   (`service_…::state::NO_PUBLISHED_NOTIFICATION_TOPIC`) instead of an ARN composed
//!   for a topic nobody publishes to.
//! * `IsVersioningSupported` is whether that product's vendor offers it in named
//!   versions a web ACL can pin (`ManagedRuleGroupSummary$VersioningSupported`
//!   documents the same property per GROUP), so it is published per product too.
//!
//! The table is every Marketplace listing the catalogue publishes, crossed with both
//! declared `Scope` values and with both describes, and it spans both published forms
//! of each member — including a seller that publishes a topic for one of its listings
//! and none for another, which is what makes the rule per product rather than per
//! vendor — with the Amazon Web Services Managed Rules family as the contrast rows.
//!
//! The sibling suites assert the SHAPE of the report ([`crate::managed_products`]),
//! what one descriptor carries ([`crate::managed_product_catalog_data`]), the
//! per-publisher values ([`crate::managed_product_publisher_values`]) and the
//! per-seller view ([`crate::marketplace_seller_families`]); what this one adds is
//! that these two members vary per product, and that a product announced on no topic
//! is published and referenceable all the same. Every call goes through the
//! router's front door with the harness in [`crate::web_acl_lifecycle`], the same
//! door an SDK uses.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    MarketplaceManagedProduct, AWS_MANAGED_RULE_NOTIFICATION_ACCOUNT,
    AWS_MANAGED_RULE_NOTIFICATION_TOPIC, MANAGED_RULE_GROUP_CATALOGUE,
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE, NO_PUBLISHED_NOTIFICATION_TOPIC,
    SUBSCRIPTION_NOT_FOUND_MESSAGE,
};

use crate::managed_products::{product_of, reported};
use crate::managed_rule_groups::managed_statement;
use crate::web_acl_lifecycle::{visibility, Waf};

/// The two namespaces a request can be made in (`Scope`'s declared values): a product
/// is a vendor's publication, so both report the same published values.
const SCOPES: [&str; 2] = ["REGIONAL", "CLOUDFRONT"];

/// The region the published catalogue states a vendor's notification topic in, written
/// out here rather than imported so the expectations below do not restate the code
/// under test (the region of the ARNs the WAF Developer Guide and the Marketplace
/// listings publish).
const PUBLISHED_TOPIC_REGION: &str = "us-east-1";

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

/// What the catalogue publishes as `listing`'s notification topic, composed here from
/// the topic's published name and account rather than from the crate's own builder.
fn expected_topic(listing: &MarketplaceManagedProduct) -> String {
    match listing.notification_topic {
        Some(topic) => format!(
            "arn:aws:sns:{PUBLISHED_TOPIC_REGION}:{}:{}",
            topic.account, topic.name
        ),
        None => NO_PUBLISHED_NOTIFICATION_TOPIC.to_string(),
    }
}

/// The sellers that publish more than one listing AND publish a topic for some of
/// those listings but not for others: the rows that make both members per PRODUCT.
fn sellers_publishing_both_topic_forms() -> BTreeSet<&'static str> {
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .map(|listing| listing.seller.vendor_name)
        .filter(|vendor| {
            let of_vendor = || {
                MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
                    .iter()
                    .filter(move |listing| listing.seller.vendor_name == *vendor)
            };
            of_vendor().any(|listing| listing.notification_topic.is_some())
                && of_vendor().any(|listing| listing.notification_topic.is_none())
        })
        .collect()
}

/// Every published product reports the notification topic and the versioning flag the
/// catalogue publishes for THAT product, in both scopes and from both describes — a
/// vendor's own topic for a product it announces, the published no-topic value for a
/// product it does not, and the per-product versioning flag either way.
///
/// The rows are every Marketplace listing crossed with both scopes and both describes,
/// spanning both published forms of the topic member, both values of the versioning
/// flag, a seller with several listings and a seller with one; the Amazon Web Services
/// Managed Rules rows are the contrast, every one of them announced on that family's
/// single published topic.
#[tokio::test]
async fn a_products_topic_and_versioning_are_published_per_product() {
    // The rows below are only worth crossing if the catalogue really spans both forms
    // of each member, including within ONE seller's inventory.
    let both_forms = sellers_publishing_both_topic_forms();
    assert!(
        !both_forms.is_empty(),
        "the catalogue must publish a seller with both an announced and an \
         unannounced listing for this table to span the class, got {both_forms:?}"
    );
    assert!(
        MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
            .iter()
            .any(|listing| listing.is_versioning_supported)
            && MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
                .iter()
                .any(|listing| !listing.is_versioning_supported),
        "the catalogue must publish Marketplace listings offered in named versions \
         and listings offered in none for this table to span the class"
    );

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for listing in MARKETPLACE_MANAGED_PRODUCT_CATALOGUE {
            let vendor = listing.seller.vendor_name;
            let name = listing.managed_rule_set_name;
            let topic = expected_topic(listing);
            let versioned = listing.is_versioning_supported;

            for (operation, products) in [
                ("DescribeAllManagedProducts", all.clone()),
                (
                    "DescribeManagedProductsByVendor",
                    products_of_vendor(&waf, scope, vendor).await,
                ),
            ] {
                let case = format!("{scope}/{vendor}/{name} through {operation}");
                let Some(product) = product_of(&products, vendor, name) else {
                    panic!("case {case:?}: the seller's listing must be reported");
                };
                assert_eq!(
                    product["SnsTopicArn"],
                    json!(&topic),
                    "case {case:?}: expected the topic published for this product \
                     {topic:?}, got {product}"
                );
                assert_eq!(
                    product["IsVersioningSupported"],
                    json!(versioned),
                    "case {case:?}: expected IsVersioningSupported {versioned}, got \
                     {product}"
                );
            }
        }

        // The contrast: every product of the Amazon Web Services Managed Rules family
        // is announced on that family's one published topic, and carries its own
        // published versioning flag.
        let family_topic = format!(
            "arn:aws:sns:{PUBLISHED_TOPIC_REGION}:{AWS_MANAGED_RULE_NOTIFICATION_ACCOUNT}:\
             {AWS_MANAGED_RULE_NOTIFICATION_TOPIC}"
        );
        for group in MANAGED_RULE_GROUP_CATALOGUE {
            let case = format!("{scope}/{}/{}", group.vendor_name, group.name);
            let Some(product) = product_of(&all, group.vendor_name, group.name) else {
                panic!("case {case:?}: the published rule set must be reported");
            };
            assert_eq!(
                product["SnsTopicArn"],
                json!(&family_topic),
                "case {case:?}: expected the family's published topic \
                 {family_topic:?}, got {product}"
            );
            assert_eq!(
                product["IsVersioningSupported"],
                json!(group.is_versioning_supported),
                "case {case:?}: expected IsVersioningSupported {}, got {product}",
                group.is_versioning_supported
            );
        }
    }
}

/// A product its vendor announces no changes for is published and referenceable all
/// the same: it is reported by both describes, with its product-page link and its
/// publisher's display text, and the pair it is identified by is KNOWN to the
/// service — a rule that runs it is refused as a subscription this account lacks,
/// where a pair its vendor does not publish is refused as nothing to subscribe to.
///
/// The rows are every listing the catalogue states no topic for, crossed with both
/// scopes, plus one unpublished name of the same vendor as the contrast.
#[tokio::test]
async fn a_product_announced_on_no_topic_is_published_and_referenceable() {
    let unannounced: Vec<&MarketplaceManagedProduct> = MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .filter(|listing| listing.notification_topic.is_none())
        .collect();
    assert!(
        !unannounced.is_empty(),
        "the catalogue must publish a listing with no notification topic for these \
         rows to span the class"
    );

    let waf = Waf::new();
    for scope in SCOPES {
        let all = all_products(&waf, scope).await;
        for listing in &unannounced {
            let vendor = listing.seller.vendor_name;
            let name = listing.managed_rule_set_name;
            let case = format!("{scope}/{vendor}/{name}");
            let Some(product) = product_of(&all, vendor, name) else {
                panic!("case {case:?}: the seller's listing must be reported, got {all:?}");
            };
            // A Marketplace listing is published with a link to its product page and
            // its publisher's own display text, whether or not anybody announces its
            // changes.
            assert_eq!(
                product["ProductLink"],
                json!(listing.product_link),
                "case {case:?}: expected the link to this listing's product page, got \
                 {product}"
            );
            for member in ["ProductId", "ProductTitle", "ProductDescription"] {
                let value = product[member].as_str().unwrap_or_default();
                assert!(
                    !value.is_empty() && value.trim() == value,
                    "case {case:?}: expected the published {member}, got {product}"
                );
            }
            assert_eq!(
                products_of_vendor(&waf, scope, vendor)
                    .await
                    .iter()
                    .filter(|reported| reported["ManagedRuleSetName"] == json!(name))
                    .count(),
                1,
                "case {case:?}: the per-vendor report carries this seller's listing too"
            );
        }
    }

    // The pair such a listing is identified by is one the service publishes, so a rule
    // that RUNS it is refused for the subscription this account lacks — and a name the
    // same vendor does not publish is refused as a pair nobody publishes.
    for listing in &unannounced {
        let vendor = listing.seller.vendor_name;
        let name = listing.managed_rule_set_name;
        for (expected_error, statement_name, label) in [
            (
                "WAFSubscriptionNotFoundException",
                name.to_string(),
                "published",
            ),
            (
                "WAFNonexistentItemException",
                format!("{name}_NoSuchRuleSet"),
                "unpublished",
            ),
        ] {
            let case = format!("{vendor}/{statement_name} ({label})");
            let response = waf
                .refused(
                    "CheckCapacity",
                    json!({
                        "Scope": "REGIONAL",
                        "Rules": [{
                            "Name": "managed",
                            "Priority": 0,
                            "Statement": managed_statement(vendor, &statement_name),
                            "OverrideAction": { "None": {} },
                            "VisibilityConfig": visibility("managed"),
                        }],
                    }),
                    expected_error,
                    &case,
                )
                .await;
            if expected_error == "WAFSubscriptionNotFoundException" {
                assert_eq!(
                    response["Message"],
                    json!(SUBSCRIPTION_NOT_FOUND_MESSAGE),
                    "case {case:?}: expected the sentence that exception carries, got \
                     {response}"
                );
            }
        }
    }
}

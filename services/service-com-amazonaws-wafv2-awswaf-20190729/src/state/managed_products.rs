// SPDX-License-Identifier: CC0-1.0

//! The managed PRODUCTS this service publishes: both vendor families of managed
//! rule group — the Amazon Web Services Managed Rules rule sets this service
//! catalogues ([`MANAGED_RULE_GROUP_CATALOGUE`]) and the Amazon Web Services
//! Marketplace sellers' listings — and what one of them is reported as.
//!
//! `ManagedProductDescriptor` is "the properties of a managed product, such as an
//! Amazon Web Services Managed Rules rule group OR an Amazon Web Services
//! Marketplace managed rule group" (the shape's own doc), and
//! `DescribeAllManagedProducts` "provides high-level information for the Amazon Web
//! Services Managed Rules rule groups AND Amazon Web Services Marketplace managed
//! rule groups" (the operation's), so the product catalogue is the UNION of the two
//! families rather than either one alone.
//!
//! The two families differ in what a descriptor carries, which is why a seller's
//! listing is held here rather than as another [`ManagedRuleGroupDescriptor`]:
//!
//! * `ProductLink` is "for Amazon Web Services Marketplace managed rule groups
//!   only, the link to the rule group product page", so only a seller's listing
//!   carries one.
//! * `SnsTopicArn` is the topic "used to provide notification of changes to the
//!   managed rule group", and the vendor that publishes the group owns that topic —
//!   in that vendor's own account, so a seller that announces its changes does so on
//!   its own topic and not the Amazon Web Services Managed Rules one. Published per
//!   PRODUCT: a seller announces changes to some of its listings and none to others,
//!   and a product nobody announces carries
//!   [`NO_PUBLISHED_NOTIFICATION_TOPIC`] instead of an ARN.
//! * A seller's listing is not something this account may RUN:
//!   `ListAvailableManagedRuleGroups` lists "all Amazon Web Services Managed Rules
//!   rule groups and all of the Amazon Web Services Marketplace managed rule groups
//!   that you're SUBSCRIBED to" (its own doc), and nothing here subscribes this
//!   account to a seller — so a listing is reported as a product, is not listed as
//!   available, and a rule that runs one is refused as unsubscribed
//!   ([`unsubscribed_managed_rule_group`]).

use super::*;

/// The address an Amazon Web Services Marketplace listing's product page is
/// published under, without its scheme or its listing segment.
///
/// `ManagedProductDescriptor$ProductLink` is "the link to the rule group product
/// page" of a Marketplace managed rule group, and every such page is published on the
/// Marketplace at this address followed by the identifier the listing is published as.
///
/// What it does NOT state is the whole link: the published catalogue carries a page's
/// own address verbatim, and those addresses differ in their scheme and in the form of
/// the segment they end with (a listing code, a product view), so each listing cites
/// its link rather than this constant composing one
/// ([`MarketplaceManagedProduct::product_link`]). The addresses AS PUBLISHED: a
/// product page is the Marketplace's own page and the link is catalogue reference
/// data, so nothing here normalises one. The URLs this service rewrites are the ones a
/// CALLER fetches from this emulator; a vendor's product page is neither of those.
pub const MARKETPLACE_PRODUCT_PAGE_ADDRESS: &str = "aws.amazon.com/marketplace/pp";

/// What `ManagedProductDescriptor$SnsTopicArn` carries for a published product whose
/// vendor announces that product's changes on no topic of its own.
///
/// The member is the topic "that's used to provide notification of changes to the
/// managed rule group", so a product nobody announces changes for has no such topic —
/// and the published catalogue still carries the member for it, stating this value in
/// place of an ARN rather than leaving it out. Reported as published, like every other
/// member of a listing: composing an ARN here would point a subscriber at a topic the
/// product's vendor does not publish to.
pub const NO_PUBLISHED_NOTIFICATION_TOPIC: &str = "n/a";

/// The topic a vendor announces changes to its managed rule groups on, as the
/// published catalogue states it: the topic's own name and the account it lives in.
///
/// A notification topic is the VENDOR's resource, published by that vendor rather than
/// created by this account, so its ARN names the publishing vendor's account and not
/// the caller's — citing it is what lets a subscriber follow that vendor's changes.
/// Cited, never composed, like the rest of a listing: a topic whose published account
/// no source available here states is absent rather than reported in an account that
/// does not publish it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorNotificationTopic {
    /// The topic's own name, which `SnsTopicArn` reports the ARN of.
    pub name: &'static str,
    /// The account the topic lives in, as the published catalogue states it.
    pub account: &'static str,
}

impl VendorNotificationTopic {
    /// The ARN of this topic: the publishing vendor's own topic, in the publishing
    /// vendor's own account.
    pub fn arn(&self) -> String {
        vendor_notification_topic_arn(self.account, self.name)
    }
}

/// An Amazon Web Services Marketplace SELLER of managed rule groups: the name its
/// groups are published under and the topic it announces changes to them on.
///
/// A vendor is identified by its name (`VendorName` is "the name of the managed
/// rule group vendor. You use this, along with the rule group name, to identify a
/// rule group") and announces the changes it does announce on ONE topic, the
/// way Amazon Web Services Managed Rules do
/// ([`AWS_MANAGED_RULE_NOTIFICATION_TOPIC`]) — so the topic sits beside the seller
/// rather than being repeated on each of its listings. WHICH of its listings that
/// topic is published for is the listing's own fact
/// ([`MarketplaceManagedProduct::notification_topic`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketplaceSeller {
    /// The seller's own name, as its listings publish it (`VendorName`:
    /// `length 1..128`, pattern `\S`).
    pub vendor_name: &'static str,
    /// The topic this seller announces changes to its managed rule groups on, as the
    /// published catalogue states it, and `None` for a seller the catalogue publishes
    /// no topic of at all.
    ///
    /// Announcing changes is something a seller DOES, not something every seller does:
    /// the published catalogue states a topic for some sellers and
    /// [`NO_PUBLISHED_NOTIFICATION_TOPIC`] on every listing of others, so a seller that
    /// announces none is catalogued with none rather than with a topic nobody
    /// publishes.
    pub notification_topic: Option<VendorNotificationTopic>,
}

impl MarketplaceSeller {
    /// The ARN of the topic this seller announces changes to its managed rule
    /// groups on: the seller's own topic, in the seller's own account, and `None`
    /// where the catalogue publishes no topic of this seller's.
    pub fn notification_topic_arn(&self) -> Option<String> {
        self.notification_topic.map(|topic| topic.arn())
    }
}

/// One Amazon Web Services Marketplace managed rule group, as its seller lists it.
///
/// Flat and `Copy` like [`ManagedRuleGroupDescriptor`], and for the same reason: a
/// listing is published data rather than state this account owns — nothing creates,
/// updates or deletes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketplaceManagedProduct {
    /// The seller that publishes this listing.
    pub seller: &'static MarketplaceSeller,
    /// The name of the managed rule group the listing offers
    /// (`ManagedProductDescriptor$ManagedRuleSetName`, an `EntityName`:
    /// `length 1..128`, pattern `^[\w\-]+$`), in the seller's own naming form.
    pub managed_rule_set_name: &'static str,
    /// The identifier the seller publishes this listing's product under
    /// (`ProductId`: `length 1..128`, pattern `\S`), where this catalogue can cite
    /// it; `None` where it cannot, and then the identifier this catalogue publishes
    /// for the identifying pair stands in ([`managed_product_id`]).
    ///
    /// A product's identifier is assigned by the vendor that publishes it, so it is
    /// cited beside the rest of the listing rather than computed from the listing's
    /// name.
    pub product_id: Option<&'static str>,
    /// The listing's display name (`ProductTitle` is "the display name for the
    /// managed rule group"), in the seller's published words.
    ///
    /// Cited, never composed: a seller's listing text is the seller's. A listing
    /// whose own title no source available here states is absent from this catalogue
    /// rather than reported with a text nobody published — the same reading
    /// [`PublishedManagedRule::published_label`] takes of a label.
    pub product_title: &'static str,
    /// The listing's one-line summary (`ProductDescription` is "a short description
    /// of the managed rule group"), in the seller's published words.
    ///
    /// Every published product carries one — it is what a product picker renders
    /// beside the title — so the summary is carried like the title
    /// ([`Self::product_title`]): cited, never composed, and a listing whose own
    /// summary no source available here states is absent from this catalogue rather
    /// than reported with the member left out or with a text nobody published.
    pub product_description: &'static str,
    /// The link to this listing's product page on Amazon Web Services Marketplace
    /// (`ProductLink`), exactly as the catalogue publishes it.
    ///
    /// Cited whole rather than composed from
    /// [`MARKETPLACE_PRODUCT_PAGE_ADDRESS`] and a page segment, because the published
    /// links differ in their scheme and in the form of the segment the page is
    /// addressed by (a listing code, a product view) — both of which are the
    /// Marketplace's own and read nothing like the group's name or its identifier.
    pub product_link: &'static str,
    /// The topic changes to THIS product are announced on, where the published
    /// catalogue states one for it — its seller's own topic
    /// ([`MarketplaceSeller::notification_topic`]) — and `None` where the seller
    /// announces none for it, which the catalogue publishes as
    /// [`NO_PUBLISHED_NOTIFICATION_TOPIC`].
    ///
    /// Carried per PRODUCT, not per vendor: `SnsTopicArn` is the topic "used to
    /// provide notification of changes to the managed rule group", one managed rule
    /// group at a time, and the published catalogue states a seller's topic for some
    /// of that seller's listings and no topic at all for others — so which of a
    /// seller's products it announces is the product's own published fact rather than
    /// something the family can be read to imply.
    pub notification_topic: Option<VendorNotificationTopic>,
    /// Whether the seller offers this group in named versions a web ACL can choose
    /// between (`IsVersioningSupported`), reported as stored like the same property
    /// of an Amazon Web Services Managed Rules group
    /// ([`ManagedRuleGroupDescriptor::is_versioning_supported`]).
    ///
    /// Published per PRODUCT, like the notification topic beside it: a seller offers
    /// some of its groups in named versions a web ACL can pin and keeps others
    /// continuously up to date, so the flag is cited per listing rather than taken
    /// from the family.
    pub is_versioning_supported: bool,
}

impl MarketplaceManagedProduct {
    /// This listing as the managed PRODUCT a describe reports it.
    ///
    /// `IsAdvancedManagedRuleSet` is "whether the rule group provides an advanced
    /// set of protections, such as the Amazon Web Services Managed Rules rule groups
    /// that are used for WAF intelligent threat mitigation" (the member's own doc):
    /// those groups are the advanced ones ([`advanced`]), so a seller's listing
    /// reports `false`.
    /// The ARN of the topic this product's changes are announced on, as the catalogue
    /// publishes it: its seller's own topic where the catalogue states one for this
    /// product, and otherwise [`NO_PUBLISHED_NOTIFICATION_TOPIC`].
    pub fn sns_topic_arn(&self) -> String {
        self.notification_topic
            .map(|topic| topic.arn())
            .unwrap_or_else(|| NO_PUBLISHED_NOTIFICATION_TOPIC.to_string())
    }

    pub fn product(&self) -> ManagedProductDescriptor {
        ManagedProductDescriptor {
            vendor_name: Some(self.seller.vendor_name.to_string()),
            managed_rule_set_name: Some(self.managed_rule_set_name.to_string()),
            // The identifier its publisher states for it, and otherwise the one this
            // catalogue publishes for the pair — what [`managed_product_id`] answers
            // for this product, read off the entry rather than looked up again.
            product_id: Some(self.product_id.map(str::to_string).unwrap_or_else(|| {
                product_id_of_pair(self.seller.vendor_name, self.managed_rule_set_name)
            })),
            product_link: Some(self.product_link.to_string()),
            product_title: Some(self.product_title.to_string()),
            product_description: Some(self.product_description.to_string()),
            sns_topic_arn: Some(self.sns_topic_arn()),
            is_versioning_supported: self.is_versioning_supported,
            is_advanced_managed_rule_set: false,
        }
    }
}

// ---------------------------------------------------------------------------
// The Marketplace sellers, one constant each, and their listings below
// ([`MARKETPLACE_MANAGED_PRODUCT_CATALOGUE`]). A seller publishes the same
// listings whatever `Scope` a caller asks in, so the catalogue is one list rather
// than one per namespace.
// ---------------------------------------------------------------------------

/// The seller of the `CyberSecurityCloud-` managed rule groups, with the topic it
/// announces changes to them on and the account that topic lives in.
const CYBER_SECURITY_CLOUD: MarketplaceSeller = MarketplaceSeller {
    vendor_name: "Cyber Security Cloud Inc.",
    notification_topic: Some(VendorNotificationTopic {
        name: "CyberSecurityCloud-ManagedRule",
        account: "343255486711",
    }),
};

/// The seller of the `Fortinet` managed rule groups, with the topic it announces
/// changes to them on and the account that topic lives in.
///
/// A second seller, so the catalogue's per-VENDOR facts — the vendor name a group is
/// identified by and the one topic that vendor announces its changes on — are carried
/// per seller rather than per listing.
const FORTINET: MarketplaceSeller = MarketplaceSeller {
    vendor_name: "Fortinet",
    notification_topic: Some(VendorNotificationTopic {
        name: "Fortinet_OWASP_Top_10_Notifications",
        account: "040422370703",
    }),
};

/// The seller of the `GeoGuard_` managed rule groups, which the catalogue publishes no
/// notification topic of.
///
/// A third seller, and the one that makes the per-VENDOR topic a seller's own fact
/// rather than every seller's: every listing of this one carries
/// [`NO_PUBLISHED_NOTIFICATION_TOPIC`], so no topic of its is cited here — composing
/// one would point a subscriber at a topic this seller does not publish to.
const GEO_GUARD: MarketplaceSeller = MarketplaceSeller {
    vendor_name: "GeoGuard",
    notification_topic: None,
};

/// The Amazon Web Services Marketplace managed rule groups this catalogue
/// publishes, grouped by seller.
///
/// The second family `DescribeAllManagedProducts` reports: third-party sellers'
/// listings in the Marketplace's web application firewall category, each offering a
/// managed rule group a subscriber may reference by the seller's
/// `(VendorName, Name)` pair.
///
/// A seller's inventory is the SELLER's publication, so every entry here carries the
/// whole descriptor its publisher states: the vendor name, the group name, the
/// identifier and the listing text the seller publishes the product under, the
/// address of its product page, whether the seller offers it in named versions and
/// the topic the seller announces its changes on — the last two per PRODUCT, because
/// the catalogue publishes them per product and not per family (see
/// [`unannounced_listing`]). A listing whose published members no source available
/// here states is absent rather than invented, so adding a seller's listing is a data
/// change in this one list. Listed in the order the service's catalogue publishes
/// them.
pub const MARKETPLACE_MANAGED_PRODUCT_CATALOGUE: &[MarketplaceManagedProduct] = &[
    listing(
        &CYBER_SECURITY_CLOUD,
        "CyberSecurityCloud-APIGatewayServerless-",
        Some("8bbf295b-34b3-40c0-bee7-5ba8f602705f"),
        "Cyber Security Cloud Managed Rules for AWS WAF -API Gateway/Serverless-",
        "The Cyber Security Cloud OWASP ruleset is designed to mitigate and \
         minimize vulnerabilities, including all those on OWASP API \
         Security/Serverless Top 10 Threats.",
        "http://aws.amazon.com/marketplace/pp/B081TKTBQ8",
    ),
    listing(
        &CYBER_SECURITY_CLOUD,
        "CyberSecurityCloud-HighSecurityOWASPSet-",
        Some("fa8c6ca7-12c3-4e3f-8524-782177f2f2bd"),
        "Cyber Security Cloud Managed Rules for AWS WAF -HighSecurity OWASP Set-",
        "The Cyber Security Cloud OWASP ruleset is designed to mitigate and \
         minimize vulnerabilities, including all those on OWASP Top 10 Web \
         Application Threats list.",
        "http://aws.amazon.com/marketplace/pp/B081TD6XL1",
    ),
    listing(
        &CYBER_SECURITY_CLOUD,
        "CyberSecurityCloud-ProtocolEnforcement-",
        Some("prod-qqlwxtijbjsm2"),
        "Cyber Security Cloud Managed Rules for AWS WAF -Protocol Enforcement by \
         WafCharm-",
        "This ruleset helps protect your website by detecting requests with HTTP \
         protocol and encoding issues. By using it in conjunction with the \
         HighSecurity OWASP ruleset, you can expect to further increase the \
         security of your website.",
        "https://aws.amazon.com/marketplace/pp/prodview-g2dp6u5k5w5jo",
    ),
    listing(
        &FORTINET,
        "all_rules",
        Some("cdd10222-b7e0-466d-a710-6a35cbab6f9a"),
        "OWASP Top 10 - The Complete Ruleset",
        "Based on the FortiWeb web application firewall signatures and updated on a \
         regular basis to include the latest threat information from FortiGuard \
         Labs, the ruleset provides a comprehensive package to help address threats \
         as described in OWASP Top 10",
        "http://aws.amazon.com/marketplace/pp/B081SK32C7",
    ),
    // The same seller's API-security listing: a second listing of ONE seller,
    // published with no topic its changes are announced on and in no named versions a
    // web ACL can pin — the pair of Fortinet listings is why the catalogue carries
    // both members per PRODUCT rather than per seller.
    unannounced_listing(
        &FORTINET,
        "api_gateway",
        Some("207187d3-f718-4301-932f-2ff3bf740899"),
        "Fortinet Managed Rules for AWS WAF - API Security",
        "Fortinet Managed Rules for AWS WAF - API Security provides protection \
         against API based attacks, with rules based on threat intelligence from \
         FortiGuard Labs, Fortinet threat intelligence and research organization",
        "https://aws.amazon.com/marketplace/pp/prodview-5srxsbffmxeao",
    ),
    // A third seller's listings, published with no topic their changes are announced
    // on — so the catalogue cites no topic of this seller's at all
    // ([`GEO_GUARD`]) — and in no named versions a web ACL can pin.
    unannounced_listing(
        &GEO_GUARD,
        "GeoGuard_DB_IP_Fraud_Detection",
        Some("33e47b25-e83f-4b45-98d5-216803abbd1a"),
        "IP Advanced Protection - Per Web ACL pricing - GeoGuard",
        "Geolocation fraud protection against VPNs, smart DNS proxies, \
         peer-to-peer networks and other methods used to mask IP address data and \
         spoof IP geolocation.",
        "http://aws.amazon.com/marketplace/pp/B081Y3BFDB",
    ),
    // The same seller's second offering of that protection, published as its own
    // product: one listing per OFFERING, so a seller that offers one protection under
    // two charging models publishes two products — each with its own group name,
    // vendor-assigned identifier, title and product page, and both announced on no
    // topic of this seller's. The two share their published summary word for word,
    // which is what makes them the pair that pins the keying: a product is the
    // `(VendorName, ManagedRuleSetName)` pair its publisher states for it
    // ([`marketplace_managed_product`]) and never its text, so neither listing
    // stands in for the other.
    unannounced_listing(
        &GEO_GUARD,
        "GeoGuard_Anonymous_IP_Advanced_Detection_and_Protection",
        Some("cf1ea342-1446-406b-ac2f-767ae7f95d89"),
        "IP Advanced Protection - Per request pricing - GeoGuard",
        "Geolocation fraud protection against VPNs, smart DNS proxies, \
         peer-to-peer networks and other methods used to mask IP address data and \
         spoof IP geolocation.",
        "https://aws.amazon.com/marketplace/pp/prodview-j4k2eobt6aaf6",
    ),
];

/// One [`MARKETPLACE_MANAGED_PRODUCT_CATALOGUE`] entry: a seller's listing of a
/// managed rule group it offers in named versions and announces the changes to on its
/// own topic.
///
/// A Marketplace seller may publish its rule group as a versioned managed rule set —
/// "vendors, you can use the managed rule set APIs to provide controlled rollout of
/// your VERSIONED managed rule group offerings for your customers"
/// (`ManagedRuleSetSummary`'s own doc, whose vendors "are Amazon Web Services and
/// Amazon Web Services Marketplace sellers") — so a listing built here reports its
/// versioning as supported, which is what tells a subscriber it can pin a version of
/// it, and reports the topic its seller announces on where the catalogue publishes one
/// ([`MarketplaceSeller::notification_topic`]), which is where that subscriber learns
/// of the next version. A listing published as neither is built by
/// [`unannounced_listing`].
const fn listing(
    seller: &'static MarketplaceSeller,
    managed_rule_set_name: &'static str,
    product_id: Option<&'static str>,
    product_title: &'static str,
    product_description: &'static str,
    product_link: &'static str,
) -> MarketplaceManagedProduct {
    MarketplaceManagedProduct {
        seller,
        managed_rule_set_name,
        product_id,
        product_title,
        product_description,
        product_link,
        notification_topic: seller.notification_topic,
        is_versioning_supported: true,
    }
}

/// One [`MARKETPLACE_MANAGED_PRODUCT_CATALOGUE`] entry its seller publishes neither
/// of the other two ways: in no named versions a web ACL can pin, and with no topic
/// its changes are announced on.
///
/// Both members are published per PRODUCT and the catalogue states both for such a
/// listing: `IsVersioningSupported` is `false`, which is what tells a subscriber the
/// group has no version to pin and nothing for
/// `ListAvailableManagedRuleGroupVersions` to list, and `SnsTopicArn` carries
/// [`NO_PUBLISHED_NOTIFICATION_TOPIC`] rather than its seller's topic, which that
/// seller does not announce this product on (see
/// [`MarketplaceManagedProduct::notification_topic`]).
const fn unannounced_listing(
    seller: &'static MarketplaceSeller,
    managed_rule_set_name: &'static str,
    product_id: Option<&'static str>,
    product_title: &'static str,
    product_description: &'static str,
    product_link: &'static str,
) -> MarketplaceManagedProduct {
    MarketplaceManagedProduct {
        seller,
        managed_rule_set_name,
        product_id,
        product_title,
        product_description,
        product_link,
        notification_topic: None,
        is_versioning_supported: false,
    }
}

/// Every managed product this service publishes, in published order: the Amazon Web
/// Services Marketplace sellers' listings, then the Amazon Web Services Managed
/// Rules rule sets.
///
/// `DescribeAllManagedProducts` reports "the Amazon Web Services Managed Rules rule
/// groups and Amazon Web Services Marketplace managed rule groups" (its own doc), so
/// the report is the union of both families — one descriptor per product of either —
/// and a product of one family is reported exactly as that family publishes it (see
/// [`MarketplaceManagedProduct::product`] and
/// [`ManagedRuleGroupDescriptor::product`]).
///
/// The same products whatever `Scope` the request names: a product is a vendor's
/// publication, and a scope is only the namespace a request is made in.
pub fn managed_products() -> Vec<ManagedProductDescriptor> {
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .map(MarketplaceManagedProduct::product)
        .chain(
            MANAGED_RULE_GROUP_CATALOGUE
                .iter()
                .map(ManagedRuleGroupDescriptor::product),
        )
        .collect()
}

/// The managed products `vendor_name` publishes, in the same order and with the same
/// descriptors [`managed_products`] reports them in.
///
/// `DescribeManagedProductsByVendor` "provides high-level information for the managed
/// rule groups owned by a specific vendor" (its own doc), and `VendorName` is matched
/// exactly, like the vendor segment of the pair that identifies a group: a vendor
/// that publishes nothing here is reported an empty list rather than a refusal.
pub fn managed_products_of_vendor(vendor_name: &str) -> Vec<ManagedProductDescriptor> {
    managed_products()
        .into_iter()
        .filter(|product| product.vendor_name.as_deref() == Some(vendor_name))
        .collect()
}

/// The identifier the managed product of `vendor_name`'s group `managed_rule_set_name`
/// is published as: stable per product, distinct per product, and not the group's
/// name.
///
/// `ManagedProductDescriptor$ProductId` is "a unique identifier for the rule group.
/// This ID is returned in the responses to create and list commands. You provide it
/// to operations like update and delete" — the same thing `ManagedRuleSetSummary$Id`
/// is for the vendor that maintains the set, which is an `EntityId`: a UUID
/// (`^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$`). So a product's identifier is
/// its own, separate from the `ManagedRuleSetName` a caller writes in a
/// `ManagedRuleGroupStatement`, and a caller that round-trips one into another call
/// keys on this.
///
/// A vendor assigns that identifier when it publishes the set, so the identifier a
/// product is reported under is the one its PUBLISHER states where this catalogue
/// cites it ([`MarketplaceManagedProduct::product_id`]). Where no source available
/// here states one, the catalogue publishes one instead: the UUID the identifying
/// pair spells, shaped like every other id this service mints ([`new_uuid`]) but
/// DERIVED from the pair rather than from fresh entropy — so the same product is
/// reported under the same identifier on every call and by every operation that
/// reports it, and no two products share one.
pub fn managed_product_id(vendor_name: &str, managed_rule_set_name: &str) -> String {
    if let Some(published) = published_product_id(vendor_name, managed_rule_set_name) {
        return published.to_string();
    }
    product_id_of_pair(vendor_name, managed_rule_set_name)
}

/// The identifier the vendor that publishes the product of this pair states for it,
/// where this catalogue cites it.
///
/// Only a Marketplace seller's listing carries one today: the Amazon Web Services
/// Managed Rules family's catalogue entries state no published identifier, so their
/// products are reported under [`product_id_of_pair`].
fn published_product_id(vendor_name: &str, managed_rule_set_name: &str) -> Option<&'static str> {
    marketplace_managed_product(vendor_name, managed_rule_set_name)
        .and_then(|listing| listing.product_id)
}

/// The identifier this catalogue publishes for a product whose own is not cited: the
/// UUID the identifying pair spells (see [`managed_product_id`]).
fn product_id_of_pair(vendor_name: &str, managed_rule_set_name: &str) -> String {
    use ::sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    // The pair, each part length-prefixed, so no two different pairs hash the same
    // bytes.
    for part in [vendor_name, managed_rule_set_name] {
        // A fixed-width prefix, so the identifier a product is reported under is the
        // same whatever target the emulator was built for.
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid_text(bytes)
}

/// The ARN of the topic a vendor announces changes to its managed rule groups on:
/// the vendor's own topic, in the account and region the published catalogue states
/// for it.
///
/// `ManagedProductDescriptor$SnsTopicArn` is the ARN of the topic "that's used to
/// provide notification of changes to the managed rule group. You can subscribe to
/// the SNS topic to receive notifications when the managed rule group is modified",
/// and the vendor that publishes the group owns that topic — so the ARN is per
/// VENDOR, the same for every group one vendor publishes and different for every
/// vendor.
///
/// A notification topic is not a resource of the calling account, and not one this
/// emulator holds: the vendor that publishes the managed rule group owns it, and a
/// caller subscribes to it to learn of that vendor's changes. So every segment of
/// the ARN is cited from the published catalogue — the partition, the account the
/// topic lives in and the region that vendor publishes it in
/// ([`AWS_MANAGED_RULE_NOTIFICATION_REGION`]) — rather than minted through the
/// emulator's own ARN builder, which would name this emulator's account and point a
/// subscriber at a topic no vendor publishes to.
pub fn vendor_notification_topic_arn(account: &str, topic: &str) -> String {
    format!("arn:aws:sns:{AWS_MANAGED_RULE_NOTIFICATION_REGION}:{account}:{topic}")
}

/// The Marketplace listing the pair `(vendor_name, name)` names, if a seller in
/// this catalogue offers that managed rule group.
///
/// Matched exactly on both members, like [`managed_rule_group`]: a managed rule
/// group is identified by its `(VendorName, Name)` pair and by nothing else.
pub fn marketplace_managed_product(
    vendor_name: &str,
    name: &str,
) -> Option<&'static MarketplaceManagedProduct> {
    MARKETPLACE_MANAGED_PRODUCT_CATALOGUE
        .iter()
        .find(|listing| {
            listing.seller.vendor_name == vendor_name && listing.managed_rule_set_name == name
        })
}

/// The sentence `WAFSubscriptionNotFoundException` carries: the shape's own
/// documented sentence
/// (`smithy_query(query="shape",shape="WAFSubscriptionNotFoundException")`, its
/// wrapping whitespace flattened), which names no particular group — what a caller
/// has to correct is its subscription, not an input.
pub const SUBSCRIPTION_NOT_FOUND_MESSAGE: &str =
    "You tried to use a managed rule group that's available by subscription, but \
     you aren't subscribed to it yet.";

/// `WAFSubscriptionNotFoundException` as WAF returns it: nothing but
/// [`SUBSCRIPTION_NOT_FOUND_MESSAGE`].
pub fn subscription_not_found_exception() -> WAFSubscriptionNotFoundException {
    WAFSubscriptionNotFoundException {
        message: Some(SUBSCRIPTION_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// The refusal a rule list earns by RUNNING a managed rule group that is available
/// by SUBSCRIPTION and that this account is not subscribed to, if one of its rules
/// runs one.
///
/// A Marketplace seller's group is published — a managed-product describe reports it
/// ([`managed_products`]) — but using it takes a subscription to that seller's
/// listing: `ListAvailableManagedRuleGroups` lists "all Amazon Web Services Managed
/// Rules rule groups and all of the Amazon Web Services Marketplace managed rule
/// groups that you're SUBSCRIBED to" (its own doc), and the model gives the save
/// path its own `WAFSubscriptionNotFoundException` — "you tried to use a managed
/// rule group that's available by subscription, but you aren't subscribed to it
/// yet" — for exactly this case. Nothing in this API subscribes an account to a
/// seller, so every listing here is unsubscribed: a rule that runs one is refused
/// as unsubscribed rather than as a group nobody publishes, which is what tells a
/// caller to subscribe rather than to correct the pair. A pair NO vendor publishes
/// stays [`ComAmazonawsWafv2Awswaf20190729State::unresolvable_rule_reference`]'s
/// `WAFNonexistentItemException`.
///
/// Walked with an explicit worklist, like
/// [`expired_managed_rule_group_version`]: the tree is supplied by the request.
pub fn unsubscribed_managed_rule_group(
    rules: &[Rule],
) -> Option<WAFSubscriptionNotFoundException> {
    let mut pending: Vec<&Statement> = rules.iter().map(|rule| &rule.statement).collect();
    while let Some(statement) = pending.pop() {
        if statement
            .managed_rule_group_statement
            .as_ref()
            .is_some_and(|managed| {
                marketplace_managed_product(&managed.vendor_name, &managed.name).is_some()
            })
        {
            return Some(subscription_not_found_exception());
        }
        pending.extend(nested_statements(statement));
    }
    None
}

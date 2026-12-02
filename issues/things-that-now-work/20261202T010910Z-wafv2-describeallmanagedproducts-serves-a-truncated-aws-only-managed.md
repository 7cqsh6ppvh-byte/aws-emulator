Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-catalog-describe-all-managed-products
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-catalog-describe-all-managed-products wafv2-catalog-describe-all-managed-products-cloudfront
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|DescribeAllManagedProducts|2xx->2xx|$.ManagedProducts[*]
Issue-Commit: 310421e35fd06d3ce5009693d75fe53e25b8cae4

# wafv2 DescribeAllManagedProducts serves a truncated AWS-only managed-product catalog

> _Note: this issue was identified against the code base at commit `310421e35fd06d3ce5009693d75fe53e25b8cae4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAllManagedProducts

## Description
Cause 1 of 1: DescribeAllManagedProducts returns only the first few Amazon Web Services Managed Rules entries and drops the entire Amazon Web Services Marketplace part of the managed-product catalog, for both Scope values.

AWS: Smithy: DescribeAllManagedProducts takes a single required member Scope (enum Scope) and returns ManagedProducts: ManagedProductDescriptors; each ManagedProductDescriptor carries VendorName, ManagedRuleSetName, ProductId, ProductLink, ProductTitle, ProductDescription, SnsTopicArn, IsVersioningSupported and IsAdvancedManagedRuleSet, and the shape's own documentation says it describes "a managed product, such as an Amazon Web Services Managed Rules rule group or an Amazon Web Services Marketplace managed rule group" — i.e. the operation is the catalog of BOTH families. ProductLink is documented "For Amazon Web Services Marketplace managed rule groups only, the link to the rule group product page", so a Marketplace descriptor is expected to carry it. The model does not enumerate the catalog's contents, so the catalog itself is recorded behavior only: the recording shows HTTP 200 with a ManagedProducts list of 46 descriptors (indices 0 through 45) whose vendors include AWS plus third-party vendors — e.g. a VendorName "Fortinet" / ManagedRuleSetName "api_gateway" descriptor and a VendorName "GeoGuard" / ManagedRuleSetName "GeoGuard_DB_IP_Fraud_Detection" descriptor, both with a marketplace ProductLink, SnsTopicArn "n/a", IsVersioningSupported false and IsAdvancedManagedRuleSet false. Both Scope values (REGIONAL and CLOUDFRONT) are recorded returning the same full catalog.

Emulator: HTTP 200 with the same shape, but the ManagedProducts list stops after a short run of AWS-vendor descriptors. Every element from index 4 to index 45 diverges: at $.ManagedProducts[4] the expected Fortinet "api_gateway" descriptor is absent and the position instead holds the AWS descriptor VendorName "AWS" / ManagedRuleSetName "AWSManagedRulesCommonRuleSet" / ProductTitle "Core rule set (CRS)"; at $.ManagedProducts[5] the expected GeoGuard descriptor is absent and the position holds VendorName "AWS" / ManagedRuleSetName "AWSManagedRulesAdminProtectionRuleSet" / ProductTitle "Admin protection". No descriptor the emulator returns has a non-AWS VendorName and none carries ProductLink, so the whole Marketplace half of the catalog is missing and the AWS half is also short of the recorded 46 entries. Status and error class are correct; only the catalog contents diverge.

Why: a client that uses this operation to discover a managed rule group before referencing it — resolving a vendor's ProductId, reading ProductLink to reach the Marketplace listing, or checking IsVersioningSupported before calling the managed-rule-set versioning operations — finds no Marketplace vendor at all against the emulator. Code that looks up a third-party rule group by VendorName/ManagedRuleSetName gets an empty result and takes its not-found branch, and code that pages or indexes the catalog by position reads a different descriptor at every index from 4 onward, so a WebACL built from a discovered ManagedRuleGroupStatement references the wrong group or none. Against AWS the same code succeeds.

Fix: the DescribeAllManagedProducts handler's backing catalog data — the static managed-product table the operation reads, in the wafv2 service crate (the same table DescribeManagedProductsByVendor filters). It must hold the full recorded catalog for both scopes, including the Amazon Web Services Marketplace descriptors with their ProductLink and their vendor names, in the recorded order, rather than only the leading AWS Managed Rules rows.

Traces: wafv2-catalog-describe-all-managed-products#task#1 (Scope REGIONAL) and wafv2-catalog-describe-all-managed-products-cloudfront#task#1 (Scope CLOUDFRONT) — both diverge identically, so the shortfall is in the shared catalog and not scope-specific. No existing open wafv2 issue covers this operation; 20261201T103020Z-wafv2-synthesized-api-key-and-captcha-integration-values.md owns the neighbouring CreateAPIKey/ListAPIKeys value divergences and is unrelated.

## Evidence
Fixture wafv2-catalog-describe-all-managed-products, step task#1 (DescribeAllManagedProducts, Scope REGIONAL), verdict mismatch, expected_status 200, actual_status 200.

Diverging keys reported by the replay: $.ManagedProducts[4] through $.ManagedProducts[45] (42 positions).

Expected $.ManagedProducts[4]:
  {"VendorName": "Fortinet", "ManagedRuleSetName": "api_gateway", "ProductId": "207187d3-f718-4301-932f-2ff3bf740899", "ProductTitle": "Fortinet Managed Rules for AWS WAF - API Security", "ProductDescription": "Fortinet Managed Rules for AWS WAF - API Security provides protection against API based attacks, ...", "ProductLink": "https://aws.amazon.com/marketplace/pp/prodview-5srxsbffmxeao", "SnsTopicArn": "n/a", "IsVersioningSupported": false, "IsAdvancedManagedRuleSet": false}
Actual $.ManagedProducts[4]:
  {"VendorName": "AWS", "ManagedRuleSetName": "AWSManagedRulesCommonRuleSet", "ProductId": "be970441-e25f-48c9-a2a2-86b87dea319e", "ProductTitle": "Core rule set (CRS)", "SnsTopicArn": "arn:aws:sns:us-east-1:...:aws-managed-waf-rule-notifications", "IsVersioningSupported": true, "IsAdvancedManagedRuleSet": false}  (no ProductLink)

Expected $.ManagedProducts[5]: VendorName "GeoGuard", ManagedRuleSetName "GeoGuard_DB_IP_Fraud_Detection", ProductLink "http://aws.amazon.com/marketplace/pp/B081Y3BFDB", SnsTopicArn "n/a".
Actual $.ManagedProducts[5]: VendorName "AWS", ManagedRuleSetName "AWSManagedRulesAdminProtectionRuleSet", ProductTitle "Admin protection".

The generated/per-run values above (ProductId strings, account number inside SnsTopicArn) are illustrative of the recorded rows; the requirement is that the catalog contains the Marketplace vendors and their descriptor members at all, for both scopes. The same mismatch is reported for fixture wafv2-catalog-describe-all-managed-products-cloudfront#task#1 (affected_count 2, cluster key service=wafv2|DescribeAllManagedProducts|status=200->200).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture wafv2-catalog-describe-all-managed-products, step task#1: POST to the wafv2 endpoint with X-Amz-Target AWSWAF_20190729.DescribeAllManagedProducts and body {"Scope": "REGIONAL"}.
3. Observe HTTP 200 with a short ManagedProducts list containing only AWS-vendor descriptors; compare index 4 onward against the recorded response, which has 46 descriptors including Fortinet "api_gateway" at index 4 and GeoGuard "GeoGuard_DB_IP_Fraud_Detection" at index 5, each with a ProductLink.
4. Repeat with {"Scope": "CLOUDFRONT"} (fixture wafv2-catalog-describe-all-managed-products-cloudfront, step task#1) and observe the identical shortfall.

## Resolution

FIXED as to the rule, for every listing a source available here states; the catalogue's
MEMBERSHIP stays limited to those listings.

The rule: every member of a `ManagedProductDescriptor` is the publishing vendor's published value
for that one PRODUCT. `SnsTopicArn` is the topic "used to provide notification of changes to the
managed rule group" — one managed rule group at a time — so a product whose vendor announces its
changes carries that vendor's own topic in that vendor's own account, and a product whose vendor
announces none carries the value the catalogue publishes for one. `IsVersioningSupported` is
whether that product's vendor offers it in named versions, the same per-group property
`ManagedRuleGroupSummary$VersioningSupported` reports. Neither may be read off the product's family
or its vendor, so a published product with neither is catalogued and reported like any other.

`src/state/managed_products.rs` carried both off the family: `MarketplaceManagedProduct::product`
built `SnsTopicArn` from the SELLER's one topic for every one of its listings, and the `listing`
constructor hard-coded `is_versioning_supported: true` for the whole Marketplace family — so a
listing its seller announces nothing for, or offers in no named versions, could not be catalogued at
all. A listing now carries the topic its own changes are announced on and its own versioning flag,
and one published with neither reports `NO_PUBLISHED_NOTIFICATION_TOPIC`. One listing is catalogued
on that basis: the Fortinet `api_gateway` one — a second listing of a seller whose other listing IS
announced, which is what makes the rule per product — with the identifier, title, product-page link,
summary and both flags the recorded evidence states for it. It answers
`DescribeManagedProductsByVendor` too, and a rule that runs it is now refused as the subscription
this account lacks rather than as a pair nobody publishes.

The rest of AWS's 46-entry membership is NOT served, for the reason
20261118T173405Z-wafv2-describeallmanagedproducts-serves-a-divergent-managed-product-catalog.md
records for the same cluster key: it is a snapshot of third-party seller inventory — vendor names,
rule-set names, Marketplace listing codes, vendor-assigned product ids and seller-authored listing
text — that no rule of the service produces and no source available here states, so
`$.ManagedProducts[*]` stays red rather than being closed with an invented inventory. A listing one
of whose published members no source states (the recorded GeoGuard entry, whose title, summary and
identifier are stated nowhere here) stays absent rather than reported with text nobody published.
Adding a seller's listing remains a data change in that one list.

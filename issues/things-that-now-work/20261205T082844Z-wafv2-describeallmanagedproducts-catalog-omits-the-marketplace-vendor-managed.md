Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-catalog-describe-all-managed-products
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-catalog-describe-all-managed-products wafv2-catalog-describe-all-managed-products-cloudfront
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|DescribeAllManagedProducts|2xx->2xx|$.ManagedProducts[*]
Issue-Commit: 339525fde50f5f62094ff122ef6e6652afa692c4

# wafv2 DescribeAllManagedProducts catalog omits the Marketplace vendor managed rule groups

> _Note: this issue was identified against the code base at commit `339525fde50f5f62094ff122ef6e6652afa692c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAllManagedProducts

## Description
Cause 1 of 1: the managed-product catalog served by DescribeAllManagedProducts contains only the Amazon Web Services vendor rule groups, so every AWS Marketplace vendor product is absent from ManagedProducts and the tail of the list (entries 6 through 45 in the recorded response) does not line up at all. Fixture wafv2-catalog-describe-all-managed-products step task#1 (Scope=REGIONAL), and identically wafv2-catalog-describe-all-managed-products-cloudfront step task#1 (Scope=CLOUDFRONT).

AWS: Smithy: DescribeAllManagedProducts(Scope required, enum Scope) -> DescribeAllManagedProductsResponse.ManagedProducts : ManagedProductDescriptors, a list of ManagedProductDescriptor whose members are VendorName, ManagedRuleSetName, ProductId, ProductLink, ProductTitle, ProductDescription, SnsTopicArn, IsVersioningSupported, IsAdvancedManagedRuleSet. The shape's own documentation states it describes "a managed product, such as an Amazon Web Services Managed Rules rule group **or an Amazon Web Services Marketplace managed rule group**", and ProductLink is documented as "For Amazon Web Services Marketplace managed rule groups only, the link to the rule group product page" — i.e. the catalog is modelled to carry third-party vendor entries as well as AWS ones. The recording confirms it: the response is a single flat catalog of 46 descriptors in which the AWS-vendor entries are followed by the Marketplace vendor entries, each carrying VendorName set to the vendor (for example a GeoGuard geolocation-fraud product and an Imperva IP-reputation product), a ProductLink pointing at that vendor's Marketplace product page, SnsTopicArn 'n/a' for vendors that publish no notification topic, and IsVersioningSupported / IsAdvancedManagedRuleSet both false. The operation is a read of a static, account-independent catalog; it returns HTTP 200 with no error for a valid Scope.

Emulator: HTTP 200 as expected, but ManagedProducts is a short, AWS-only list. From entry 6 onward every element diverges: where the recording has the first Marketplace entry (VendorName of the third-party vendor, ManagedRuleSetName of that vendor's rule set, a ProductLink, SnsTopicArn 'n/a'), the emulator has an AWS entry (VendorName 'AWS', ManagedRuleSetName AWSManagedRulesCommonRuleSet, ProductTitle 'Core rule set (CRS)') and the replayer reports it as missing/value_mismatch for $.ManagedProducts[6] through $.ManagedProducts[45] — 40 of the 46 positions. The emulator's descriptors also never carry ProductLink at all, which is correct for AWS-vendor rows but means there is nothing in the catalog that could ever carry a Marketplace link. The same wrong catalog is returned for Scope=CLOUDFRONT and Scope=REGIONAL.

Why: a client that enumerates the managed-rule marketplace through this operation sees a catalog with no third-party vendors in it. Code that resolves a vendor/rule-set pair before building a ManagedRuleGroupStatement, that offers the user a vendor picker, or that maps a ProductId back to a vendor and a Marketplace product page, finds no entry and concludes the vendor's rule group does not exist — even though WAF would accept that vendor in a web ACL. Index-based access (ManagedProducts[i]) returns an entirely different product than on AWS, and any assertion on the catalog's length is off by the whole Marketplace section.

Fix: the seed data behind the DescribeAllManagedProducts handler in the wafv2 service crate — the static managed-product catalog it serves. It needs the AWS Marketplace vendor descriptors added alongside the AWS Managed Rules ones, in the catalog order the recording shows (AWS-vendor entries first, then the Marketplace vendors), with ProductLink populated for the Marketplace rows and SnsTopicArn carrying the literal 'n/a' where a vendor publishes no topic. DescribeManagedProductsByVendor reads the same catalog and should be fed from the same table so a vendor filter can return those rows too.

Traces: wafv2-catalog-describe-all-managed-products#task#1 (Scope=REGIONAL) and wafv2-catalog-describe-all-managed-products-cloudfront#task#1 (Scope=CLOUDFRONT).

## Evidence
Replay cluster service=wafv2|DescribeAllManagedProducts|status=200->200, verdict=mismatch, expected_status 200, actual_status 200, affected_count 2.

Diverging keys: $.ManagedProducts[6] .. $.ManagedProducts[45] (40 positions).

$.ManagedProducts[6]: missing — expected {'VendorName': 'GeoGuard', 'ManagedRuleSetName': 'GeoGuard_Anonymous_IP_Advanced_Detection_and_Protection', 'ProductId': 'cf1ea342-1446-406b-ac2f-767ae7f95d89', 'ProductTitle': 'IP Advanced Protection - Per request pricing - GeoGuard', 'ProductDescription': 'Geolocation fraud protection against VPNs, smart DNS proxies, peer-to-peer networks and other methods used to mask IP address data and spoof IP geolocation.', 'ProductLink': 'https://aws.amazon.com/marketplace/pp/prodview-j4k2eobt6aaf6', 'SnsTopicArn': 'n/a', 'IsVersioningSupported': False, 'IsAdvancedManagedRuleSet': False}; got {'VendorName': 'AWS', 'ManagedRuleSetName': 'AWSManagedRulesCommonRuleSet', 'ProductId': 'be970441-e25f-48c9-a2a2-86b87dea319e', 'ProductTitle': 'Core rule set (CRS)', 'SnsTopicArn': 'arn:aws:sns:us-east-1:248400274283:aws-managed-waf-rule-notifications', 'IsVersioningSupported': True, 'IsAdvancedManagedRuleSet': False} (no ProductLink member).

$.ManagedProducts[7]: missing — expected the Imperva 'Managed Rules for IP Reputation on AWS WAF' descriptor (VendorName 'Imperva', ManagedRuleSetName 'Imperva-IP-Reputation', ProductLink 'https://aws.amazon.com/marketplace/pp/B07784QN39', SnsTopicArn 'n/a'); got the AWS 'Admin protection' descriptor (ManagedRuleSetName 'AWSManagedRulesAdminProtectionRuleSet').

The specific vendor names, product ids and links above are the recorded catalog's values, cited as evidence of the shape and ordering of the missing section; the requirement is that Marketplace vendor descriptors are present with ProductLink and 'n/a' SnsTopicArn, not these literal ids. Status (200) and the absence of an error are correct; only the catalog body diverges.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay fixture wafv2-catalog-describe-all-managed-products, step task#1: POST to the wafv2 endpoint with X-Amz-Target AWSWAF_20190729.DescribeAllManagedProducts and body {"Scope":"REGIONAL"}.
3. Compare the returned ManagedProducts list against the recorded one: the response is 200, but from index 6 onward the entries do not match — every AWS Marketplace vendor descriptor (non-'AWS' VendorName, with a ProductLink and SnsTopicArn 'n/a') is absent and the AWS-vendor entries have shifted into those positions.
4. Repeat with fixture wafv2-catalog-describe-all-managed-products-cloudfront, step task#1 ({"Scope":"CLOUDFRONT"}): the same AWS-only catalog is returned and the same 40 positions diverge.

## Resolution

FIXED as to the rule, for every offering a source available here states; the catalogue's
MEMBERSHIP stays limited to those offerings.

The claim that the catalogue carries no Marketplace vendor at all is stale: both vendor families
are published and reported, each seller's listing with its `ProductLink` and with the published
no-topic value where its seller announces nothing for it. What was missing is one OFFERING.

The rule: the managed-product catalogue carries one descriptor per product a publisher publishes,
keyed on that publisher's `(VendorName, ManagedRuleSetName)` pair — `VendorName` is "the name of
the managed rule group vendor. You use this, along with the rule group name, to identify a rule
group" — with every member the publisher's own published value. So a seller that offers one
protection under more than one charging model publishes that many products, and two offerings of
one seller that share their published summary word for word are still two products: neither stands
in for the other.

`MARKETPLACE_MANAGED_PRODUCT_CATALOGUE` in `src/state/managed_products.rs` held only one of the
GeoGuard seller's two offerings, so the pair-keyed catalogue had no entry for the per-request one
and neither describe could report it. It is now catalogued beside the per-Web-ACL one with the
identifier, product page, title, summary and both flags the recorded evidence states for it, and
`DescribeManagedProductsByVendor` reports it from the same table; a rule that runs it is refused as
the subscription this account lacks, like every other seller's listing.

The rest of AWS's 46-entry membership is NOT served, for the reason the earlier issues of this
cluster key record: those positions are a snapshot of third-party seller inventory — vendor names,
rule-set names, Marketplace listing codes, vendor-assigned product ids and seller-authored listing
text — that no rule of the service produces and no source available here states. The Imperva row
cited in the evidence above is one of them: no summary and no identifier of it is stated anywhere
available here, so it stays absent rather than reported with prose nobody published. Adding a
seller's offering remains a data change in that one list.

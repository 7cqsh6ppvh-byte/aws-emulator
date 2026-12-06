Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-catalog-describe-all-managed-products
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-catalog-describe-all-managed-products wafv2-catalog-describe-all-managed-products-cloudfront
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|DescribeAllManagedProducts|2xx->2xx|$.ManagedProducts[*]
Issue-Commit: c5206bcff9d7163b5dcb34def892aac3cb3e468c

# wafv2 DescribeAllManagedProducts catalog is incomplete: AWS Marketplace vendor managed products are missing from ManagedProducts

> _Note: this issue was identified against the code base at commit `c5206bcff9d7163b5dcb34def892aac3cb3e468c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAllManagedProducts

## Description
One cause.

Cause 1 of 1: DescribeAllManagedProducts returns a truncated managed-product catalog — only the Amazon Web Services Managed Rules entries — so every AWS Marketplace (third-party vendor) managed product is absent from the ManagedProducts list, for both scopes (REGIONAL and CLOUDFRONT).

AWS: Smithy: DescribeAllManagedProducts(Scope: Scope, required) -> DescribeAllManagedProductsResponse.ManagedProducts: ManagedProductDescriptors (list of ManagedProductDescriptor); modeled errors WAFInternalErrorException (500), WAFInvalidOperationException (400), WAFInvalidParameterException (400). ManagedProductDescriptor is documented as "The properties of a managed product, such as an Amazon Web Services Managed Rules rule group or an Amazon Web Services Marketplace managed rule group", with members VendorName, ManagedRuleSetName, ProductId, ProductLink ("For Amazon Web Services Marketplace managed rule groups only, the link to the rule group product page"), ProductTitle, ProductDescription, SnsTopicArn, IsVersioningSupported (default false), IsAdvancedManagedRuleSet (default false). The model therefore requires the response to enumerate BOTH families of managed product. Recorded behavior (the fixture's recorded 200 response) shows what AWS actually returns: a catalog of 46 descriptors in which the Amazon-vendor rule groups are followed by Marketplace vendor products — vendors such as Imperva, F5, Fortinet, Cyber Security Cloud, GeoGuard and ThreatSTOP — each of which carries a ProductLink pointing at its Marketplace product page and, where the vendor publishes no notification topic, SnsTopicArn "n/a" and IsVersioningSupported/IsAdvancedManagedRuleSet false. The Amazon-vendor entries instead carry no ProductLink and a real SNS topic ARN in the aws-managed-waf-rule-notifications family. Status is 200 in both the recording and the emulator; this is a response-body fidelity divergence, not a status or error-code one, so no error message is involved.

Emulator: the emulator answers 200 but its ManagedProducts list contains only Amazon-vendor descriptors (VendorName "AWS", ManagedRuleSetName values of the AWSManagedRules* family, e.g. AWSManagedRulesCommonRuleSet / AWSManagedRulesAdminProtectionRuleSet). From index 7 onward every element diverges: the replay reports $.ManagedProducts[7] .. $.ManagedProducts[45] as missing/mismatched, i.e. the emulator's catalog is both shorter than the recorded one and continues with further AWS entries where the recorded catalog has already moved on to Marketplace vendors. No descriptor the emulator emits carries a ProductLink, so the Marketplace-only member is never populated at all.

Why: a client that enumerates available managed rule groups — a console-like picker, a Terraform/CDK validation step, or any tool that resolves a vendor+rule-group name pair before referencing it in a ManagedRuleGroupStatement — concludes that no third-party managed rule group exists in the account's region. It will then reject or silently drop valid configurations that reference, say, VendorName "Imperva" or "F5", and any UI built on ProductLink has no Marketplace link to show. Because the list is also shorter than AWS's, pagination-free consumers that index into the list or assert a catalog size get the wrong answer.

Fix: the DescribeAllManagedProducts handler's managed-product catalog in the wafv2 service crate — the static catalog it reads from must carry the full set of managed products AWS publishes (Amazon Managed Rules plus the AWS Marketplace vendor products), in AWS's order, with ProductLink populated for the Marketplace entries only and SnsTopicArn/IsVersioningSupported/IsAdvancedManagedRuleSet set per entry. DescribeManagedProductsByVendor shares that catalog and must filter the same data by VendorName, so the same source should back both operations. The catalog content is data, not request-derived: no value here may be synthesized per run.

Traces: wafv2-catalog-describe-all-managed-products#task#1 (REGIONAL scope) and wafv2-catalog-describe-all-managed-products-cloudfront#task#1 (CLOUDFRONT scope) — same cluster, both 200 vs 200 with the body diverging from $.ManagedProducts[7] through $.ManagedProducts[45].

Not covered by any open issue: the open wafv2 issues concern the API-key surface (20261205T200642Z-wafv2-api-key-surface-publishes-values-that-do.md), GetSampledRequests TimeWindow clamping, two refusal messages, a GetRevenueStatistics stub and several edge/ALB reachability reopens — none of them touches the managed-product catalog.

## Evidence
Step wafv2-catalog-describe-all-managed-products#task#1, operation DescribeAllManagedProducts, verdict mismatch, expected_status 200, actual_status 200.

Diverging keys: $.ManagedProducts[7] .. $.ManagedProducts[45] (39 elements).

Expected (recorded AWS response) at $.ManagedProducts[7]:
  {"VendorName": "Imperva", "ManagedRuleSetName": "Imperva-IP-Reputation", "ProductId": "fc714dc4-09c5-4a5d-bbf5-122d55785bc0", "ProductLink": "https://aws.amazon.com/marketplace/pp/B07784QN39", "ProductTitle": "Imperva - Managed Rules for IP Reputation on AWS WAF", "ProductDescription": "Imperva's Managed Rules for IP Reputation ...", "SnsTopicArn": "n/a", "IsVersioningSupported": false, "IsAdvancedManagedRuleSet": false}
Expected at $.ManagedProducts[8]:
  {"VendorName": "F5", "ManagedRuleSetName": "API_Managed", "ProductId": "1229839b-ff6a-4a50-9e78-45d5721120c4", "ProductLink": "https://aws.amazon.com/marketplace/pp/B07M948X2H", "ProductTitle": "API Security Rules", "SnsTopicArn": "n/a", ...}

Actual (emulator) at the same indices:
  [7] {"VendorName": "AWS", "ManagedRuleSetName": "AWSManagedRulesCommonRuleSet", "ProductId": "be970441-e25f-48c9-a2a2-86b87dea319e", "ProductTitle": "Core rule set (CRS)", "SnsTopicArn": "arn:aws:sns:us-east-1:...:aws-managed-waf-rule-notifications", "IsVersioningSupported": true, "IsAdvancedManagedRuleSet": false}  — no ProductLink member
  [8] {"VendorName": "AWS", "ManagedRuleSetName": "AWSManagedRulesAdminProtectionRuleSet", "ProductId": "9ff4ae5e-deb0-4faa-ba6c-3a77906937e4", "ProductTitle": "Admin protection", ...}

The identifiers quoted above are the recorded catalog's data values, reproduced here only to show which family of entry is missing; the requirement is that the response carry the full Amazon + Marketplace catalog with ProductLink on the Marketplace entries, not these literal strings from one run. The same divergence appears for Scope=CLOUDFRONT in wafv2-catalog-describe-all-managed-products-cloudfront#task#1.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture wafv2-catalog-describe-all-managed-products, step task#1: POST / with X-Amz-Target AWSWAF_20190729.DescribeAllManagedProducts and body {"Scope":"REGIONAL"}.
3. Compare the returned ManagedProducts list against the recording: the emulator's list contains only VendorName "AWS" descriptors and diverges from element 7 onward; no element carries a ProductLink.
4. Repeat with fixture wafv2-catalog-describe-all-managed-products-cloudfront, step task#1 ({"Scope":"CLOUDFRONT"}) for the same result.
5. Expected: ManagedProducts enumerates the full published catalog — the AWSManagedRules* groups plus the AWS Marketplace vendor managed products (Imperva, F5, Fortinet, Cyber Security Cloud, GeoGuard, ThreatSTOP, ...), the Marketplace ones carrying ProductLink and their own SnsTopicArn value.

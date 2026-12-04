Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-catalog-describe-all-managed-products
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-catalog-describe-all-managed-products wafv2-catalog-describe-all-managed-products-cloudfront
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|DescribeAllManagedProducts|2xx->2xx|$.ManagedProducts[*]
Issue-Commit: b0d9bdb7c5ce4c2092fdd831b6a824a0f18117c0

# wafv2 DescribeAllManagedProducts serves a truncated, mis-ordered managed-product catalog

> _Note: this issue was identified against the code base at commit `b0d9bdb7c5ce4c2092fdd831b6a824a0f18117c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAllManagedProducts

## Description
Cause 1 of 1: DescribeAllManagedProducts returns a managed-product catalog that is both shorter than AWS's and populated in a different order, and the entries it does share carry abbreviated ProductDescription text.

AWS: DescribeAllManagedProducts takes a required Scope (REGIONAL | CLOUDFRONT) and returns ManagedProducts, a list of ManagedProductDescriptor (Smithy: DescribeAllManagedProducts input Scope:Scope required; output ManagedProducts -> ManagedProductDescriptors -> ManagedProductDescriptor with members VendorName, ManagedRuleSetName, ProductId, ProductLink, ProductTitle, ProductDescription, SnsTopicArn, IsVersioningSupported (default false), IsAdvancedManagedRuleSet (default false); errors WAFInternalErrorException, WAFInvalidOperationException, WAFInvalidParameterException). The model constrains only shape and length (ProductDescription @length min 1, pattern \S); the catalog's membership, ordering and per-product prose are not modelled, so this is recorded behavior only: the recording shows a catalog of 46 descriptors (indices 0..45) covering AWS Managed Rules plus the Marketplace vendors (Fortinet, GeoGuard, and the rest), each descriptor carrying the vendor's full marketing description. The recorded descriptor at index 4 is VendorName 'Fortinet' / ManagedRuleSetName 'api_gateway' / ProductId '207187d3-f718-4301-932f-2ff3bf740899', whose ProductDescription is the vendor's complete sentence naming FortiGuard Labs as the threat-intelligence source; index 5 is VendorName 'GeoGuard' / ManagedRuleSetName 'GeoGuard_DB_IP_Fraud_Detection' / ProductId '33e47b25-e83f-4b45-98d5-216803abbd1a'.

Emulator: the response is HTTP 200 with a well-formed ManagedProducts list, but it diverges from index 4 onward across the whole tail of the list — every one of $.ManagedProducts[4] through $.ManagedProducts[45] (42 positions) differs or is absent. Two distinct defects show up: (a) the shared entries are abbreviated — at index 4 the emulator serves the correct Fortinet api_gateway identity (same ProductId, ProductLink, ProductTitle, SnsTopicArn 'n/a', IsVersioningSupported false, IsAdvancedManagedRuleSet false) but a shortened ProductDescription ('Fortinet Managed Rules for AWS WAF - API Security provides protection against API based attacks.') in place of the vendor's full description; (b) the catalog's membership and ordering are wrong — at index 5 the emulator serves the AWS 'AWSManagedRulesCommonRuleSet' / 'Core rule set (CRS)' descriptor (ProductId 'be970441-e25f-48c9-a2a2-86b87dea319e') where AWS serves the GeoGuard IP-fraud-detection product, and the emulator's list runs out before the recorded one does, so the recorded descriptors at the high indices have no counterpart at all. The same divergence appears for both the REGIONAL and the CLOUDFRONT scope, so it is the backing catalog and not a scope filter.

Why: DescribeAllManagedProducts is the discovery call a client uses to decide which managed rule group to reference in a WebACL ManagedRuleGroupStatement. A client that enumerates the catalog to pick a vendor product will not find products AWS does list (the GeoGuard and other Marketplace entries the emulator drops), so a console-style picker renders an incomplete vendor list and an automated 'is this managed rule group available' pre-check fails for products that really do exist. Clients that index into ManagedProducts positionally, or that match a product by its description text, bind to the wrong descriptor because the ordering shifts at index 5. Nothing is reported as an error — the call succeeds — so the client silently proceeds with a wrong view of the catalog.

Fix: the DescribeAllManagedProducts handler's backing catalog (the static managed-product seed data it serializes for both scopes). The catalog needs the full recorded descriptor set, in AWS's order, with each descriptor's complete ProductDescription prose rather than a shortened one; the per-descriptor identity fields the emulator already gets right (ProductId, ProductLink, ProductTitle, SnsTopicArn, IsVersioningSupported, IsAdvancedManagedRuleSet) should be preserved. Note this is a data-completeness defect in the seeded catalog, not a serializer defect: the response shape and status are already correct.

Traces: wafv2-catalog-describe-all-managed-products#task#1 (Scope REGIONAL) and wafv2-catalog-describe-all-managed-products-cloudfront#task#1 (Scope CLOUDFRONT) — both diverge identically. No existing open wafv2 issue covers this catalog; the nearest open issues (20261201T103020Z-wafv2-synthesized-api-key-and-captcha-integration-values.md, which owns the CreateAPIKey/ListAPIKeys synthesized-value divergences in this same replay) concern different operations.

## Evidence
Replay of fixture wafv2-catalog-describe-all-managed-products, step task#1, operation DescribeAllManagedProducts: expected_status 200, actual_status 200 — verdict mismatch on the response body. Divergence key: service=wafv2|DescribeAllManagedProducts|status=200->200|keys=$.ManagedProducts[4]..$.ManagedProducts[45] (42 positions).

$.ManagedProducts[4] — expected {'VendorName': 'Fortinet', 'ManagedRuleSetName': 'api_gateway', 'ProductId': '207187d3-f718-4301-932f-2ff3bf740899', 'ProductLink': 'https://aws.amazon.com/marketplace/pp/prodview-5srxsbffmxeao', 'ProductTitle': 'Fortinet Managed Rules for AWS WAF - API Security', 'ProductDescription': 'Fortinet Managed Rules for AWS WAF - API Security provides protection against API based attacks, with rules based on threat intelligence from FortiGuard Labs, Fortinet threat intelligence and research organization', 'SnsTopicArn': 'n/a', 'IsVersioningSupported': False, 'IsAdvancedManagedRuleSet': False}; actual identical except ProductDescription = 'Fortinet Managed Rules for AWS WAF - API Security provides protection against API based attacks.' (the vendor description is truncated after the first clause).

$.ManagedProducts[5] — expected {'VendorName': 'GeoGuard', 'ManagedRuleSetName': 'GeoGuard_DB_IP_Fraud_Detection', 'ProductId': '33e47b25-e83f-4b45-98d5-216803abbd1a', 'ProductLink': 'http://aws.amazon.com/marketplace/pp/B081Y3BFDB', 'ProductTitle': 'IP Advanced Protection - Per Web ACL pricing - GeoGuard', 'ProductDescription': 'Geolocation fraud protection against VPNs, smart DNS proxies, peer-to-peer networks and other methods used to mask IP address data and spoof IP geolocation.', 'SnsTopicArn': 'n/a', 'IsVersioningSupported': False, 'IsAdvancedManagedRuleSet': False}; actual {'VendorName': 'AWS', 'ManagedRuleSetName': 'AWSManagedRulesCommonRuleSet', 'ProductId': 'be970441-e25f-48c9-a2a2-86b87dea319e', 'ProductTitle': 'Core rule set (CRS)', ...} — a different product entirely, i.e. the list ordering diverges from index 5 on.

The recorded list runs to index 45; positions through [45] are reported as having no emulator counterpart, so the served catalog is strictly shorter than AWS's.

Same cluster, Scope CLOUDFRONT: wafv2-catalog-describe-all-managed-products-cloudfront#task#1, identical divergence.

Smithy consulted (services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model/com-amazonaws-wafv2-awswaf-20190729.json): DescribeAllManagedProducts input {Scope: Scope, required}; output {ManagedProducts: ManagedProductDescriptors}; ManagedProductDescriptor members VendorName (@length 1..128, pattern \S), ManagedRuleSetName (EntityName, @length 1..128, pattern ^[\w\-]+$), ProductId (@length 1..128), ProductLink (@length 1..2048), ProductTitle (@length min 1), ProductDescription (@length min 1, pattern \S), SnsTopicArn (@length 20..2048), IsVersioningSupported (Boolean, default false), IsAdvancedManagedRuleSet (Boolean, default false). The model does not enumerate catalog membership, so the recorded catalog is the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture wafv2-catalog-describe-all-managed-products, step task#1: call wafv2 DescribeAllManagedProducts with Scope=REGIONAL.
3. Observe HTTP 200 and compare the ManagedProducts list against the recorded response: the entry at index 4 (Fortinet 'api_gateway', ProductId 207187d3-f718-4301-932f-2ff3bf740899) carries a ProductDescription shortened to a single clause, the entry at index 5 is the AWS AWSManagedRulesCommonRuleSet descriptor instead of the GeoGuard GeoGuard_DB_IP_Fraud_Detection descriptor, and the served list is shorter than the recorded 46-entry list so positions up to index 45 have no counterpart.
4. Repeat with Scope=CLOUDFRONT (fixture wafv2-catalog-describe-all-managed-products-cloudfront, step task#1) — the same 42 positions diverge, confirming the backing catalog rather than a scope filter is at fault.

## Resolution

FIXED as to the rule, for every listing a source available here states; the catalogue's
MEMBERSHIP stays limited to those listings.

The rule: every member a `ManagedProductDescriptor` carries is the publishing vendor's published
value for that one PRODUCT, WHOLE — a `ProductDescription` is "a short description of the managed
rule group" as that vendor publishes it, so the whole published summary and never an abbreviation
of it — and a member the catalogue publishes no value of carries the value it publishes in place of
one rather than a composed stand-in. The rule holds per listing and per SELLER: announcing changes
is something a seller DOES, not something every seller does, so a seller the catalogue publishes no
notification topic of at all is catalogued and reported like any other.

Two things in `src/state/managed_products.rs` broke it. The Fortinet API-security listing's summary
was stored shortened to its first clause, so the describes reported a text its vendor does not
publish; it now carries the whole published sentence, naming the threat-intelligence source the
rest of the sentence names. And `MarketplaceSeller` required a notification topic of every seller,
so a seller the catalogue publishes no topic of could not be catalogued at all — the seller's topic
is now `Option`, `MarketplaceSeller::notification_topic_arn` answers `None` where the catalogue
publishes none, and one further listing is catalogued on that basis (the GeoGuard IP-fraud-detection
product, with the identifier, product-page link, title, summary and both flags the recorded evidence
states for it). It answers `DescribeManagedProductsByVendor` too, and a rule that runs it is refused
as the subscription this account lacks.

The report now matches the recording through index 9 (the replay's first divergence moved from
`$.ManagedProducts[4]` to `$.ManagedProducts[10]`), so the shortened summary and the ordering shift
at index 5 are gone.

The rest of AWS's 46-entry membership is NOT served, for the reason
20261118T173405Z-wafv2-describeallmanagedproducts-serves-a-divergent-managed-product-catalog.md and
20261202T010910Z-wafv2-describeallmanagedproducts-serves-a-truncated-aws-only-managed.md record for
the same cluster key: those positions are a snapshot of third-party seller inventory — vendor names,
rule-set names, Marketplace listing codes, vendor-assigned product ids and seller-authored listing
text — that no rule of the service produces and no source available here states. A listing one of
whose published members no source states stays absent rather than reported with text nobody
published, so `$.ManagedProducts[*]` stays red rather than being closed with an invented inventory.
Adding a seller's listing remains a data change in that one list.

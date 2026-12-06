Issue-Source: trace-sweep-divergence
Issue-Trace: pricing-ecc-traj-ec2-vocabulary-in-price-filters
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: pricing-ecc-traj-ec2-vocabulary-in-price-filters pricing-ecc-traj-get-products-request-mistakes pricing-ecc-traj-upstream-lookup-page-token-and-os-split
Issue-Shape-Id: com.amazonaws.pricing#AWSPriceListService
Issue-Key: pricing|GetProducts|2xx->2xx|$.NextToken
Issue-Key: pricing|GetProducts|2xx->2xx|$.PriceList[*]
Issue-Commit: 55d8740f9acd891ae7c0466b1ce3506c82bff470

# GetProducts offer documents and page token diverge from the recorded wire

> _Note: this issue was identified against the code base at commit `55d8740f9acd891ae7c0466b1ce3506c82bff470`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetProducts

## Description
Replaying the wire corpus leaves 5 GetProducts steps mismatched (HTTP 200 on both sides) in two clusters: the `aws_v1` offer document the emulator puts in `PriceList[0]` is not the recorded one, and in four of the five steps the `NextToken` the same response carries is not the recorded one either. This issue bundles 2 CAUSES, both in the pricing (Price List Query) service's GetProducts answer. Both must be closed before this is submitted.

Cause 1 of 2 - a reserved term's one-off upfront-fee price dimension is rendered as if it were a usage rate, and with the wrong fee (fixture pricing-ecc-traj-upstream-lookup-page-token-and-os-split, step task#3).
AWS: recorded behavior only - Smithy types the item as `GetProducts.PriceList` -> `PriceListJsonItems`, whose member is `SynthesizedJsonPriceListJsonItem` with `@mediaType("application/json")`, so the model states nothing about the document's contents; the recording is the contract. In the recorded document a product's `terms` block carries two KINDS of price dimension and writes them differently. A USAGE dimension (unit `Hrs`, rate code `<sku>.<offerTermCode>.6YS6EN2CT7`) carries `beginRange` `0`, `endRange` `Inf`, `appliesTo` `[]`, a `description` and a `pricePerUnit` at the published ten-decimal rate scale. The ONE-OFF FEE dimension of a reservation bought with an upfront payment (rate code `<sku>.<offerTermCode>.2TG2D8R56U`) carries only `unit` `Quantity`, `description` `Upfront Fee`, `appliesTo` `[]`, `rateCode` and `pricePerUnit` - NO `beginRange` and NO `endRange` - and states the fee as a plain amount of whole currency units rather than at the ten-decimal rate scale. Fixed text of that dimension: the member names, the unit word `Quantity`, the sentence `Upfront Fee`, the `.2TG2D8R56U` rate-code suffix. Variable parts, from the product and the term: the sku, the offer term code and the fee amount. In the recorded t3.micro document (`sku` CRAJUW7BTXFMT2UJ, 3-year all-upfront standard term `MZU6U2429S`) that amount is the upfront share of the lease's on-demand cost rounded to whole USD; Hypothesis: the share published for that term is 45% (0.0104 USD/h on demand x 3 x 8760 h = 273.312 USD of lease, x 45% = 122.99 -> the recorded `"123"`).
Emulator: every dimension of every term is built by one shared builder that unconditionally writes `beginRange`/`endRange` and formats the amount through the ten-decimal rate formatter, so the upfront-fee dimension comes out carrying two members the published document does not have and an amount written at the usage-rate scale; and the seeded reserved-rate table rates that term at 37% of the on-demand rate, so the fee it computes for the same term is a different number (101.1254400000 for the step's t3.micro) from the recorded one. Every Compute Instance offer document in the catalog carries eight such upfront-paid reserved terms, so every one of them diverges.
Why: the Price List API exists to be read for money. A client that reads `terms.Reserved` to price a reservation computes the wrong upfront cost, and a client that keys on the dimension's member set (a usage rate has a range, a one-off fee does not) misclassifies the fee as a ranged usage rate.
Fix: the GetProducts offer-document construction in the pricing service's state - the shared price-dimension builder, the upfront-fee dimension it is called from, and the reserved-term rate table that feeds it.
Traces: pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#3.

Cause 2 of 2 - the continuation token GetProducts answers a filtered EC2 lookup with is not the recorded one (fixture pricing-ecc-traj-ec2-vocabulary-in-price-filters, step task#4; same cluster: pricing-ecc-traj-get-products-request-mistakes#task#7, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#1 and #task#4).
AWS: Smithy declares GetProducts `@paginated(inputToken: NextToken, outputToken: NextToken, items: PriceList, pageSize: MaxResults)`, and `GetProducts.MaxResults` is `@range(min: 1, max: 100)`; the token's value is opaque, so only the recording states it. These four recorded 200 responses carry a `NextToken` the emulator does not reproduce. The token's ENCODING is not what differs: another paged step of the same fixture (task#3) matched its `NextToken` exactly, so what diverges is whether a token is minted at all and at which boundary of the result set.
Emulator: pagination in the pricing state mints a continuation token for EVERY page it filled - its own comment states it answers a filled page with a token "whether or not the result set has further items behind it" - so a query whose last page happens to be exactly `MaxResults` long is still answered with a token, and the boundary a token names is derived from the matched set, which also diverges here. The same four steps additionally diverge on `PriceList[0]`, which is Cause 1's offer-document fault showing up on these products.
Why: a client that walks a price lookup until `NextToken` is absent sees a different end of walk from AWS's - it either issues a request AWS's answer does not ask for, or stops short of a page AWS would still serve - so a cost sweep over a service's products does not enumerate the same products the real API does.
Fix: the pagination helper in the pricing service's state (the token-minting rule for a filled final page) and the GetProducts handler that calls it with the matched set.
Traces: pricing-ecc-traj-ec2-vocabulary-in-price-filters#task#4, pricing-ecc-traj-get-products-request-mistakes#task#7, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#1, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#4.

No open issue covers either cause: no existing issue mentions GetProducts or the Price List service, and the replay reported no `owned_by` and no `stub_path` for these clusters.

## Evidence
Replay summary: trace_set simparity-wire-aws-v1, emulator_up true, steps_total 40, steps_passed 35, steps_mismatched 5, score_pct 87.5, divergence_count 2.

Cluster A (4 steps) - divergence_key `service=pricing|GetProducts|status=200->200|keys=$.NextToken,$.PriceList[0]`, representative pricing-ecc-traj-ec2-vocabulary-in-price-filters#task#4, also pricing-ecc-traj-get-products-request-mistakes#task#7, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#1, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#4. Expected status 200, actual status 200; both `$.NextToken` and `$.PriceList[0]` mismatch.

Cluster B (1 step) - divergence_key `service=pricing|GetProducts|status=200->200|keys=$.PriceList[0]`, pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#3. Expected status 200, actual status 200; only `$.PriceList[0]` mismatches, i.e. that response's `NextToken` matched the recording exactly.

Expected (recorded) offer document, Cluster B step, abridged - the product block and the OnDemand term agree with what the emulator renders for t3.micro (sku CRAJUW7BTXFMT2UJ, `"description":"$0.0104 per On Demand Linux t3.micro Instance Hour"`, `"pricePerUnit":{"USD":"0.0104000000"}`, `"beginRange":"0"`, `"endRange":"Inf"`), and the reserved term's fee dimension is:
  "CRAJUW7BTXFMT2UJ.MZU6U2429S":{"priceDimensions":{"CRAJUW7BTXFMT2UJ.MZU6U2429S.2TG2D8R56U":{"unit":"Quantity","description":"Upfront Fee","appliesTo":[],"rateCode":"CRAJUW7BTXFMT2UJ.MZU6U2429S.2TG2D8R56U","pricePerUnit":{"USD":"123"}}, ...
No `beginRange`, no `endRange`, and the amount is a plain whole-USD figure.

Emulator side, from the checkout the emulator is built from (citations, not a patch): services/service-com-amazonaws-pricing-awspricelistservice/src/state.rs:1655-1670 `price_dimension` writes `beginRange`/`endRange` on EVERY dimension; :1693-1702 `upfront_fee_dimension` calls it with `rate_text(fee_e10)`; :1285-1287 `rate_text` formats at ten decimal places; :1536-1576 `reserved_terms` computes the fee as `scale(effective_e10 * lease_hours, upfront_percent)`; :1220-1227 rates offer term code `MZU6U2429S` (3yr / standard / All Upfront) at `rate_percent: 37`. For the step's t3.micro (on-demand 104_000_000 e-10 USD/h) that yields 104_000_000 x 37% x 3 x 8760 = 1_011_254_400_000 e-10 -> `"101.1254400000"`, against the recorded `"123"`.

Pagination: services/service-com-amazonaws-pricing-awspricelistservice/src/state.rs:1093-1123 `paginate` - "A page the service FILLED ... is answered WITH a token, whether or not the result set has further items behind it" (:1121 mints the token whenever the page length equals the limit); services/service-com-amazonaws-pricing-awspricelistservice/src/ops/get_products.rs:263-283 is the only caller, and returns its token as `GetProductsOutput.next_token`.

Model references: smithy_query(operation="GetProducts") - output members `FormatVersion`/`PriceList`/`NextToken`, `paginated {inputToken: NextToken, outputToken: NextToken, items: PriceList, pageSize: MaxResults}`, `MaxResults` `@range(1..100)`; smithy_query(shape="PriceListJsonItems") - member `SynthesizedJsonPriceListJsonItem` with `mediaType: application/json`.

## Steps to Reproduce
1. Clone the repo and let the emulator be built from it; it serves pricing (the bootstrap gate reports the Price List service bootstrapped).
2. Replay the wire corpus `simparity-wire-aws-v1` (replay_wire_corpus). 40 steps run, 5 mismatch, all of them pricing GetProducts at HTTP 200.
3. Cause 1: replay fixture `pricing-ecc-traj-upstream-lookup-page-token-and-os-split`, step `task#3` - a GetProducts lookup for AmazonEC2 whose page returns the t3.micro Linux us-east-1 Compute Instance offer. Parse `PriceList[0]` and read `terms.Reserved."<sku>.MZU6U2429S".priceDimensions."<sku>.MZU6U2429S.2TG2D8R56U"`: the emulator's dimension carries `beginRange`/`endRange` the recorded one does not, and its `pricePerUnit.USD` is written at the ten-decimal rate scale with a different amount from the recorded whole-USD fee.
4. Cause 2: replay fixture `pricing-ecc-traj-ec2-vocabulary-in-price-filters`, step `task#4` (and `pricing-ecc-traj-get-products-request-mistakes#task#7`, `pricing-ecc-traj-upstream-lookup-page-token-and-os-split#task#1` / `#task#4`) and compare `$.NextToken` of the 200 response with the recording: the emulator answers these filtered EC2 lookups with a continuation token that is not the recorded one, while `#task#3` of the same fixture matches its token - so the difference is the boundary/presence rule, not the encoding.
5. Both causes are fixed when all 5 steps of those three fixtures replay clean.

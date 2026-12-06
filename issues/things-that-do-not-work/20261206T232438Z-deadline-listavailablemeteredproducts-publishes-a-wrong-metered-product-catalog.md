Issue-Source: trace-sweep-divergence
Issue-Trace: deadline-catalog-list-available-metered-products
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: deadline-catalog-list-available-metered-products
Issue-Shape-Id: com.amazonaws.deadline#Deadline
Issue-Key: deadline|ListAvailableMeteredProducts|2xx->2xx|$.meteredProducts[*]
Issue-Commit: a3dd09ec0855f2f66e7c978c0c6eee7275289bb6

# deadline ListAvailableMeteredProducts publishes a wrong metered-product catalog: family values lack the product- prefix, releases are missing, and the publication order differs

> _Note: this issue was identified against the code base at commit `a3dd09ec0855f2f66e7c978c0c6eee7275289bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAvailableMeteredProducts

## Description
Cause 1 of 1: GET /2023-10-12/metered-products (ListAvailableMeteredProducts) answers 200 with a metered-product catalog whose every row diverges from the catalog AWS publishes. All 37 indices of `$.meteredProducts` mismatch; the divergence is in the catalog DATA, not in the envelope, the status, the member names or the pagination mechanics.

AWS: Smithy model `com.amazonaws.deadline#ListAvailableMeteredProducts` -> GET /2023-10-12/metered-products, 200, output `ListAvailableMeteredProductsResponse` { meteredProducts: MeteredProductSummaryList (required), nextToken: NextToken (@length max 4096) }, @paginated(items: meteredProducts, pageSize: maxResults, inputToken/outputToken: nextToken), @readonly, errors InternalServerErrorException (500) / ThrottlingException (429). `MeteredProductSummary` requires productId (MeteredProductId, @pattern ^[0-9a-z]{1,32}-[.0-9a-z]{1,32}$), family (BoundedString @length 1..64), vendor (BoundedString @length 1..64), port (PortNumber @range 1024..65535). The model constrains the SHAPE of a row but states no row values, so the catalog CONTENT is recorded behavior only. The recording shows AWS publishing 37 rows, and three properties of that published catalog that the emulator does not reproduce:
  (a) `family` is the application name prefixed with `product-` — the recorded rows carry family `product-nuke` for the nuke releases and `product-maya` for the maya releases, not the bare application name.
  (b) The catalog covers more releases per family than the emulator knows: the recording publishes nuke-13, nuke-14, nuke-15, nuke-16 and nuke-17, and maya-2023, maya-2024, maya-2025 and maya-2026, for 37 rows in total.
  (c) The published ORDER is not alphabetical by productId: the recorded first page begins with the nuke family (nuke-13..nuke-17) and continues with the maya family (maya-2023..maya-2026).

Emulator: the handler returns a 14-row compile-time table in alphabetical-by-productId order, with unprefixed family values. Index-by-index, the replay reports expected {productId nuke-13, family product-nuke, vendor foundry, port 6101} but got {productId 3dsmax-2024, family 3dsmax, vendor autodesk, port 2702}; expected nuke-14 got 3dsmax-2025; expected nuke-15 got arnold-7; expected nuke-16 got cinema4d-2024; expected nuke-17 got cinema4d-2025; expected {maya-2023, product-maya, autodesk, 2702} got houdini-19.5; expected maya-2024 got houdini-20; expected maya-2025 got katana-7; expected maya-2026 got {maya-2024, family maya, autodesk, 2702} — note that even where the emulator does know a release (maya-2024) it reports family `maya` where AWS reports `product-maya`. Because the emulator's table holds 14 rows and AWS publishes 37, the tail of the response is absent entirely: indices 0 through 36 are all reported missing/mismatched.

Why: this listing is how a client DISCOVERS what Deadline Cloud can meter, and the discovered productId and family are then fed straight back into the license-endpoint metered-product calls and into usage-based-licensing configuration. A client relying on AWS's behavior gets three wrong answers: a release AWS meters (nuke-13, nuke-17, maya-2023, maya-2026, and the 23 rows past the emulator's table) looks unsupported and the client refuses to configure it; the `family` it groups or renders by is wrong for every row, so any match against a `product-*` family finds nothing; and because the published order is the pagination key order, a client that pages with maxResults/nextToken walks a different sequence than AWS and lands on different rows per page even for the releases both catalogs contain. Nothing in this is per-run: the catalog is the same for every caller, in every region, and is changed by no call, so the whole divergence is deterministic and client-visible.

Fix: the service's state — the published catalog constant that backs the operation, not the handler, which already pages and serializes correctly. The catalog table needs AWS's published rows: the full release set (37 rows), `family` spelled with the `product-` prefix AWS uses, and the rows stored in AWS's publication order (by family, with the families in AWS's own order rather than sorted by productId) so that `available_metered_product_ids()` yields the same key sequence AWS pages over. `available_metered_product()` then resolves the added ids for free. Rows must keep satisfying the modeled constraints (productId @pattern, family/vendor @length 1..64, port @range 1024..65535).

Traces: deadline-catalog-list-available-metered-products#task#1 (single cluster, 37 mismatched response keys $.meteredProducts[0]..$.meteredProducts[36]; expected_status 200, actual_status 200).

## Evidence
Fixture deadline-catalog-list-available-metered-products, step task#1, operation ListAvailableMeteredProducts, verdict mismatch, expected_status 200 / actual_status 200.

Diverging response keys: $.meteredProducts[0] .. $.meteredProducts[36] (37 of 37 rows).

Expected (recorded AWS response) vs actual (emulator), first ten rows:
  [0] expected {productId: nuke-13,  family: product-nuke, vendor: foundry,  port: 6101} -> got {productId: 3dsmax-2024,  family: 3dsmax,   vendor: autodesk, port: 2702}
  [1] expected {productId: nuke-14,  family: product-nuke, vendor: foundry,  port: 6101} -> got {productId: 3dsmax-2025,  family: 3dsmax,   vendor: autodesk, port: 2702}
  [2] expected {productId: nuke-15,  family: product-nuke, vendor: foundry,  port: 6101} -> got {productId: arnold-7,     family: arnold,   vendor: autodesk, port: 5056}
  [3] expected {productId: nuke-16,  family: product-nuke, vendor: foundry,  port: 6101} -> got {productId: cinema4d-2024, family: cinema4d, vendor: maxon,    port: 5057}
  [4] expected {productId: nuke-17,  family: product-nuke, vendor: foundry,  port: 6101} -> got {productId: cinema4d-2025, family: cinema4d, vendor: maxon,    port: 5057}
  [5] expected {productId: maya-2023, family: product-maya, vendor: autodesk, port: 2702} -> got {productId: houdini-19.5, family: houdini, vendor: sidefx,  port: 1715}
  [6] expected {productId: maya-2024, family: product-maya, vendor: autodesk, port: 2702} -> got {productId: houdini-20,   family: houdini, vendor: sidefx,  port: 1715}
  [7] expected {productId: maya-2025, family: product-maya, vendor: autodesk, port: 2702} -> got {productId: katana-7,     family: katana,  vendor: foundry, port: 6101}
  [8] expected {productId: maya-2026, family: product-maya, vendor: autodesk, port: 2702} -> got {productId: maya-2024,    family: maya,    vendor: autodesk, port: 2702}
  [9..36] expected rows have no counterpart at all — the emulator's response ends at index 13.

Source of the emulator's answer: services/service-com-amazonaws-deadline-deadline/src/state/metered_products.rs lines 72-87 define AVAILABLE_METERED_PRODUCTS with exactly 14 rows (3dsmax-2024, 3dsmax-2025, arnold-7, cinema4d-2024, cinema4d-2025, houdini-19.5, houdini-20, katana-7, maya-2024, maya-2025, nuke-15, nuke-16, redshift-3.5, vray-6), each with an unprefixed `family`, ordered alphabetically by productId. services/service-com-amazonaws-deadline-deadline/src/ops/list_available_metered_products.rs lines 164-187 pages that constant verbatim, so the response is exactly that table. The file's own doc comment at lines 68-71 states the invariant this breaks: "Nothing is missing from it either — a row dropped here is a product a client cannot discover, and these rows are what ListAvailableMeteredProducts pages."

No existing open issue covers this operation; the only deadline-adjacent open issue is 20261109T180620Z-cloudformation-deadline-no-aws-deadline-resource-type-is.md, which is about AWS::Deadline::* CloudFormation resource types, not the metered-product catalog.

## Steps to Reproduce
1. Boot the emulator from this checkout and confirm it serves the deadline service (/__admin/health answers 200).
2. Replay fixture deadline-catalog-list-available-metered-products, step task#1 — or issue the equivalent request directly:
     GET /2023-10-12/metered-products
     Host: management.deadline.<region>.amazonaws.com
   with no nextToken and the default maxResults (100), signed for the deadline service.
3. The emulator answers 200 with a `meteredProducts` array of 14 entries, alphabetically ordered by productId, whose `family` members are bare application names (3dsmax, arnold, cinema4d, houdini, katana, maya, nuke, redshift, vray).
4. Compare against the recorded AWS response for the same request: 37 entries, led by the nuke family (nuke-13..nuke-17) then the maya family (maya-2023..maya-2026), with `family` members spelled `product-nuke`, `product-maya`, etc.
5. Every index 0..36 of $.meteredProducts differs, so the step is reported as a mismatch even though the HTTP status (200) matches.

Issue-Source: trace-sweep-divergence
Issue-Trace: outposts-catalog-list-catalog-items
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: outposts-catalog-list-catalog-items outposts-catalog-and-instance-types-browsing
Issue-Shape-Id: com.amazonaws.outposts#OutpostsOlafService
Issue-Key: outposts|ListCatalogItems|2xx->2xx|$.CatalogItems[*]
Issue-Commit: dbc10fce368262c4cb8be7b69144a40ca686a167

# outposts ListCatalogItems serves an emulator-authored hardware catalog with digest-derived SKUs

> _Note: this issue was identified against the code base at commit `dbc10fce368262c4cb8be7b69144a40ca686a167`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCatalogItems

## Description
The AWS Outposts hardware catalog that `ListCatalogItems` (GET /catalog/items, 200) publishes is reference data: no operation creates or mutates it, so every row AWS serves — its `CatalogItemId` (SkuCode), its `EC2Capacities`, `PowerKva`, `WeightLbs`, `SupportedUplinkGbps`/`SupportedUplinkGiB`, `SupportedStorage`, `ItemClass`, `Dimensions`, `RackUnitHeight` and `RackScalingType` — is a published fact about orderable hardware, and the catalog's membership and order are part of the contract a caller pages through. This emulator does not serve that catalog: it serves a locally authored table of configurations (`CATALOG_ITEMS` in the outposts state's catalog module) whose SKUs are DERIVED by hashing each row's own facts (`sku_code(sku_seed())`, a SHA-256 digest rendered into the modelled `^OR-[A-Z0-9]{7}$` shape) rather than being the SKUs AWS publishes. Two causes below, both grounded in that one root: the full catalog read and a narrowed catalog read.

Cause 1 of 2 — the full catalog listing is a different catalog altogether (fixture outposts-catalog-list-catalog-items, step task#1).
AWS: recorded behavior only — the Smithy model (`ListCatalogItems` -> `ListCatalogItemsOutput$CatalogItems: CatalogItemListDefinition`, `GetCatalogItem$CatalogItemId: SkuCode @length(1,10) @pattern(^OR-[A-Z0-9]{7}$)`) models the SHAPE of a catalog item but says nothing about which items exist; the recording is the statement of the catalog's contents. The recorded 200 response holds 37 `CatalogItems` whose ids and attributes are AWS's published configurations, beginning with a RACK item (ItemClass RACK, Dimensions OUTPOST_RACK, RackUnitHeight HEIGHT_42U, RackScalingType MULTI_RACK, a single c5 24xlarge host, PowerKva ~6.39, WeightLbs 1328, SupportedStorage [EBS, S3], SupportedUplinkGbps [10, 40, 100]) followed by further RACK configurations on later Intel generations.
Emulator: HTTP 200, but every one of the 37 positions `$.CatalogItems[0]` .. `$.CatalogItems[36]` carries a different item than the recorded one. At index 0 it serves a locally minted SKU with an i3en 24xlarge x4 host, PowerKva 11.5, WeightLbs 1412; at index 1 a SERVER-class 1U item (c6gd, PowerKva 0.5, WeightLbs 50, SupportedUplinkGbps [1, 10]) where the recording has a RACK configuration. No recorded `CatalogItemId` appears anywhere in the response: the ids are digests of the emulator's own table rows.
Why: a client that reads the catalog to order hardware, or that holds an AWS SKU from documentation or a prior real-account run, finds no item it can resolve — every `CatalogItemId` is emulator-local, so `GetCatalogItem` on a published SKU, and any ordering or capacity-planning flow keyed on a published SKU, cannot be exercised. The published power, weight, uplink and capacity figures a sizing calculation reads are also wrong, and the catalog's order (sorted by the derived SKU digest) makes the pages a caller walks unrelated to AWS's.
Fix: the outposts `ListCatalogItems` state — the seeded hardware-configuration catalog the handler reads (`catalog_item_catalog()` and the `CATALOG_ITEMS` table it expands, plus the digest-derived `sku_code` id rule). The handler's filter/page logic itself is not the defect; the reference data it reads is. The catalog must carry the configurations AWS publishes, under AWS's own SKUs, in AWS's published order.
Traces: outposts-catalog-list-catalog-items#task#1.

Cause 2 of 2 — a narrowed catalog listing reports an item the catalog should not contain (fixture outposts-catalog-and-instance-types-browsing, step task#1).
AWS: recorded behavior only; the model documents the filter rule as "If you specify multiple filters, the results include only the resources that match all of the specified filters" and, within one filter, "items that match any of the values". For this fixture's narrowed read AWS answers 200 with exactly ONE catalog item.
Emulator: HTTP 200 with a SECOND element — `$.CatalogItems[1]` is present (a SERVER-class 1U configuration: ItemClass SERVER, Dimensions OUTPOST_SERVER_1U, RackUnitHeight HEIGHT_1U, a single c6gd 16xlarge host, PowerKva 0.5, WeightLbs 50, SupportedUplinkGbps [1, 10]) where the recorded response ends after the first item (expected None at that position).
Why: the narrowed catalog read returns hardware AWS does not publish for that selection, so a client enumerating what it can order is offered a configuration that does not exist, and any assertion on the number of matching catalog items (a browse UI, a sizing script, a test that pins the result count) disagrees with AWS.
Fix: same component as cause 1 — the seeded catalog's membership (which configurations the table publishes, in particular the SERVER-class rows) in the outposts `ListCatalogItems` state. If the extra row is genuinely published by AWS but not under this selection, the fact the filter selects on for that row is what is wrong; the filter combinator in the handler already implements the modelled all-filters/any-value rule.
Traces: outposts-catalog-and-instance-types-browsing#task#1.

Related but not covering this: the open issue "outposts UpdateSite answers a Site whose Tags map lost the site's tags" (20261129T141812Z) is a different operation and owns a different replay key.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, 114 steps, 3 diverged).

Cause 1 — fixture outposts-catalog-list-catalog-items, step task#1, ListCatalogItems: expected status 200, actual 200; verdict mismatch. Diverging keys: $.CatalogItems[0] .. $.CatalogItems[36] (all 37 elements). Detail (excerpt):
  $.CatalogItems[0]: missing (expected {'CatalogItemId': 'OR-FWTFFXJ', 'CurrentType': 'AC', 'Dimensions': 'OUTPOST_RACK', 'EC2Capacities': [{'Family': 'c5', 'MaxSize': '24xlarge', 'Quantity': '1'}], 'ItemClass': 'RACK', 'ItemStatus': 'AVAILABLE', 'PowerKva': 6.389999866485596, 'RackScalingType': 'MULTI_RACK', 'RackUnitHeight': 'HEIGHT_42U', 'SupportedStorage': ['EBS', 'S3'], 'SupportedUplinkGbps': [10, 40, 100], 'SupportedUplinkGiB': [10, 40, 100], 'WeightLbs': 1328}, got {'CatalogItemId': 'OR-0BTDXPE', ... 'EC2Capacities': [{'Family': 'i3en', 'MaxSize': '24xlarge', 'Quantity': '4'}], 'PowerKva': 11.5, 'WeightLbs': 1412, ...})
  $.CatalogItems[1]: missing (expected {'CatalogItemId': 'OR-G4Q39QN', ... 'EC2Capacities': [{'Family': 'm7i', 'MaxSize': '48xlarge', 'Quantity': 2}, {'Family': 'r7i', 'MaxSize': '48xlarge', 'Quantity': 5}], 'ItemClass': 'RACK', ...}, got {'CatalogItemId': 'OR-1E73E93', 'ItemClass': 'SERVER', 'Dimensions': 'OUTPOST_SERVER_1U', 'PowerKva': 0.5, 'WeightLbs': 50, ...})
  $.CatalogItems[2]: missing (expected {'CatalogItemId': 'OR-H2X6KJ3', ... 'EC2Capacities': [{'Family': 'c7i', 'MaxSize': '48xlarge', 'Quantity': 5}]}, ...)
The ids are specific to each environment only because the emulator derives them: services/service-com-amazonaws-outposts-outpostsolafservice/src/state/catalog.rs lines 632-647 (`sku_code` = SHA-256 of the row's facts rendered into the SkuCode pattern), line 770 (`CATALOG_ITEMS`, the locally authored configuration table), lines 1547-1553 (`catalog_item_catalog()` ordered by the derived SKU). Handler: services/service-com-amazonaws-outposts-outpostsolafservice/src/ops/list_catalog_items.rs lines 186-204 (filter + page over `store.catalog_items`). The REQUIREMENT is that the published configurations and their SKUs match AWS's catalog, not that any one recorded id string appears.

Cause 2 — fixture outposts-catalog-and-instance-types-browsing, step task#1, ListCatalogItems: expected status 200, actual 200; verdict mismatch. Detail:
  $.CatalogItems[1]: value_mismatch (expected None, got {'CatalogItemId': 'OR-1E73E93', 'ItemStatus': 'AVAILABLE', 'EC2Capacities': [{'Family': 'c6gd', 'MaxSize': '16xlarge', 'Quantity': '1'}], 'PowerKva': 0.5, 'WeightLbs': 50, 'SupportedUplinkGbps': [1, 10], 'SupportedStorage': ['EBS'], 'ItemClass': 'SERVER', 'CurrentType': 'AC', 'Dimensions': 'OUTPOST_SERVER_1U', 'RackUnitHeight': 'HEIGHT_1U', 'SupportedUplinkGiB': [1, 10]})
Index 0 of that response matched; the recorded response has no element at index 1. SERVER rows of the local table: services/service-com-amazonaws-outposts-outpostsolafservice/src/state/catalog.rs lines 1305-1330.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture outposts-catalog-list-catalog-items, step task#1 — GET /catalog/items (ListCatalogItems) with no filters. Compare every element of `$.CatalogItems` against the recorded response: all 37 positions carry a different configuration, and no recorded `CatalogItemId` appears in the answer.
3. Cause 2: replay fixture outposts-catalog-and-instance-types-browsing, step task#1 — the narrowed GET /catalog/items of that fixture. The emulator answers 200 with two catalog items where the recording has one; `$.CatalogItems[1]` is a SERVER-class OUTPOST_SERVER_1U configuration the recorded response does not contain.
4. Both steps return HTTP 200, so the divergence is in the response body only; neither step mutates state, so the reads can be repeated in any order.

Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 69dd9b567d169424411945da3fc6e9f75178c915

# maxResults=0 is served as a false empty page by ListDataLakeDatasets and ListDataIntegrationFlows, although the crate states the published minimum page size is one for every listing

_Filed: 2026-12-04T23:43:27Z_
_Operation: ListDataLakeDatasets | Class: pagination_

> _Note: this issue was identified against the code base at commit `69dd9b567d169424411945da3fc6e9f75178c915`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::service::validation` states as a crate-wide rule that the published minimum page size of this service is ONE for every listing, and names the three page-size shapes whose modelled `@range` understates it as zero — `InstanceMaxResults`, `DataLakeDatasetMaxResults`, `DataIntegrationFlowMaxResults`. Only `ListInstances` enforces it (`MIN_MAX_RESULTS = 1`, refused with that module's own wording, pinned by a test). `ListDataLakeDatasets` and `ListDataIntegrationFlows`, the other two members of exactly that group, set `MIN_PAGE_SIZE = 0` and accept `maxResults=0`: the paging loop then takes the `datasets.len() >= page_size` branch on the first record, skips the token because `page_size > 0` is false, and returns `{"datasets": []}` (resp. `{"flows": []}`) with NO `nextToken`. A client is therefore told the namespace holds no dataset — and handed no token to continue with — while the store holds datasets. One crate thus answers the same input three ways: a 400 from one listing and a false "nothing here" from the other two.

## Evidence

The rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/validation.rs:57-71:
```
/// The member paths whose PUBLISHED minimum value differs from the one their model shape
/// declares ...
/// One row: a listing's `maxResults`. Every page-size shape of this service carries
/// `@range(max: 20)`, and the ones whose `@range` states a minimum at all state ONE
/// (`DataIntegrationEventMaxResults`, `DataLakeNamespaceMaxResults`,
/// `DataIntegrationFlowExecutionMaxResults`), while the rest state zero
/// (`InstanceMaxResults`, `DataLakeDatasetMaxResults`, `DataIntegrationFlowMaxResults`);
/// the recorded refusal of a listing asking for fewer than one names ONE as the minimum
/// even for a member of the second group. So the published minimum page size is one for
/// every listing of this service ...
const PUBLISHED_MINIMUM_VALUES: &[(&str, &str)] = &[("maxResults", "1")];
```

The one handler that enforces it, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_instances.rs:92 (`pub const MIN_MAX_RESULTS: i32 = 1;`) applied at list_instances.rs:203-215.

The handlers that do not, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_datasets.rs:292-295:
```
/// The published bounds of `DataLakeDatasetMaxResults` (`@range(min: 0, max: 20)`), which is
/// what one page of this listing holds.
const MIN_PAGE_SIZE: usize = 0;
```
and the loop it feeds, list_data_lake_datasets.rs:268-280:
```
if datasets.len() >= page_size {
    // ... A page that holds nothing gets NO token ...
    if page_size > 0 {
        next_token = Some(encode_page_token(...));
    }
    break;
}
```
The same pair in services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_integration_flows.rs:268-271 (`const MIN_PAGE_SIZE: usize = 0;`) and list_data_integration_flows.rs:246-255.

The behaviour the crate pins for the sibling, tests/all/instance_lifecycle.rs:627-643:
```
// `maxResults` is modelled `@range(0..20)`, but the service's published minimum page
// size is ONE: a listing asking for zero is refused rather than answered with an empty
// page, with the service's own constraint wording.
let (status, body) = emulator.send("GET", "/api/instance?maxResults=0", None).await;
assert_eq!(status, 400, ...);
```
No test exercises `maxResults=0` against either dataset or flow listing (grep for `maxResults=0` in tests/ finds only the instance rows above).

## Steps to Reproduce

1. CreateInstance and poll GetInstance until it reports `Active`.
2. PUT /api/datalake/instance/{instanceId}/namespaces/sales — then PUT .../namespaces/sales/datasets/lines with a valid `schema`.
3. GET /api/datalake/instance/{instanceId}/namespaces/sales/datasets?maxResults=0 — observe 200 with {"datasets": []} and no `nextToken`, so a paging client stops believing the namespace is empty.
4. GET /api/instance?maxResults=0 — observe 400 ValidationException "... Member must have value greater than or equal to 1", the rule src/service/validation.rs:57-71 states for every listing.
5. Repeat step 3 against GET /api/data-integration/instance/{instanceId}/data-integration-flows?maxResults=0 after creating a flow: the same false empty page.

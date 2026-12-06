Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 67fea2859e658676740c3f0218d62f66699a85d0

# A flow's DATASET end resolves against every instance's data lake, so a flow of one instance starts a run over another instance's dataset

_Filed: 2026-12-05T02:29:24Z_
_Operation: CreateDataIntegrationFlow | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `67fea2859e658676740c3f0218d62f66699a85d0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateDataIntegrationFlow` (and `UpdateDataIntegrationFlow`) finish by calling `store.start_due_flow_runs(instance_id, name, now)`, which decides which sources are due a run through `flow_source_run_info`. That helper parses the source's `datasetIdentifier` ARN into a `DatasetKey` and looks it up in the global `datasets` map; the instance segment comes from the ARN, and the flow's own `instanceId` is never compared against it. The same is true of `dataset_id`, which the flow read projection uses.

So a flow created under instance A with a dataset source ARN pointing at instance B's dataset gets a real flow execution whose `sourceInfo.datasetSource.datasetIdentifier` is instance B's dataset ARN, and `GetDataIntegrationFlow` reports instance B's dataset's `datasetId` on that end. The helper's own documentation says a DATASET source names a dataset of THIS instance's data lake, and that an identifier naming no dataset of the store names no run: an identifier outside the addressed instance should therefore be treated exactly like one the lake does not hold — no `datasetId` reported and no run started — not resolved across the instance boundary. Every other per-instance lookup in this crate keys on the addressed `instanceId`, and the store drops a flow's runs when its instance is removed, so a run now exists that reports reading data belonging to an instance whose deletion does not touch it.

## Evidence

The resolution, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1890-1923 — the doc states the instance scoping the code does not apply:
```
/// A DATASET source names a dataset of this instance's data lake, whose data the service
/// already holds, so a run over it reports that dataset by the ARN the DATASET itself
/// carries ... An identifier naming no
/// dataset of this store names no data to read, and so no run.
pub fn flow_source_run_info(
    &self,
    source: &DataIntegrationFlowSource,
) -> Option<DataIntegrationFlowExecutionSourceInfo> {
    if source.source_type != FLOW_ENDPOINT_TYPE_DATASET {
        return None;
    }
    let identifier = &source.dataset_source.as_ref()?.dataset_identifier;
    let key = match tagged_resource(identifier)? {
        TaggedResource::Dataset(key) => key,
        _ => return None,
    };
    let dataset = self.datasets.get(&key)?;
```
The key carries the ARN's instance id, not the flow's, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1354-1356:
```
[instance_id, "namespaces", namespace, "datasets", name] => Some(TaggedResource::Dataset(
    dataset_key(instance_id, namespace, name),
)),
```
The call site that materialises the run, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_integration_flow.rs:272:
```
store.start_due_flow_runs(&output.instance_id, &output.name, now);
```
and `start_due_flow_runs` passes each source straight through without the instance, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1977-1981:
```
let sources: Vec<DataIntegrationFlowExecutionSourceInfo> = flow
    .sources
    .iter()
    .filter_map(|source| self.flow_source_run_info(source))
    .collect();
```
The read projection has the same unscoped resolution, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1745 and 1792-1803:
```
dataset_id: self.dataset_id(&configuration.dataset_identifier),
...
/// The id the dataset `dataset_identifier` names owns
/// ([`DataLakeDatasetRecord::dataset_id`]), or `None` when this instance's data lake
/// holds no such dataset
```
Test coverage: tests/all/data_integration_flows.rs:1636-1748 pins this projection over rows differing by namespace and by "whether the lake holds the dataset the end names", all built with `dataset_identifier(&instance_id, ...)` for the addressed instance only — no row names another instance's dataset, so nothing pins the cross-instance behaviour.

## Steps to Reproduce

1. CreateInstance twice, giving instance A and instance B.
2. CreateDataLakeDataset on instance B: PUT /api/datalake/instance/{B}/namespaces/default/datasets/product with a minimal schema; note the returned `arn`.
3. PUT /api/data-integration/instance/{A}/data-integration-flows/foreign-source with sources = [{sourceType: DATASET, sourceName: "product", datasetSource: {datasetIdentifier: <instance B's dataset ARN>}}], transformation {transformationType: NONE}, target an S3 target.
4. GET /api/data-integration/instance/{A}/data-integration-flows/foreign-source/executions.
5. Expected (state.rs:1890-1896: a DATASET source names a dataset of THIS instance's data lake, and an identifier naming no dataset of it names no run): an empty page, and the flow read reporting no `datasetId` on that end.
6. Actual: one execution whose sourceInfo.datasetSource.datasetIdentifier is instance B's dataset ARN, and GET of the flow reports instance B's dataset's `datasetId` on the source end.

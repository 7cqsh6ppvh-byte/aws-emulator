Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 312e9ee6321d4f008b7555174cae40350fa5e21b

# UpdateDataIntegrationFlow moves lastModifiedTime for a request that carries none of the three ends, contradicting apply_update's documented rule

_Filed: 2026-12-04T20:33:23Z_
_Operation: UpdateDataIntegrationFlow | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `312e9ee6321d4f008b7555174cae40350fa5e21b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DataIntegrationFlowRecord::apply_update` documents that a request carrying no configuration "wrote nothing and leaves the record, timestamp included, exactly as it was", and implements that with a `written` flag so `last_modified_time` only moves when a member was actually supplied. The handler defeats it: it substitutes the STORED value for every absent member and then passes all three as `Some(...)`, so `written` is always true and `lastModifiedTime` always moves — even for a PATCH with an empty body, which the handler's own comment calls a request that "asks nothing about" the pipeline. The `written == false` branch of `apply_update` is therefore unreachable from any request. Sibling update handlers in this crate do it the other way: `UpdateDataLakeDataset` and `UpdateDataLakeNamespace` call `touch(now)` only when the stored value actually changes, and that behaviour is pinned by a test for datasets.

## Evidence

The rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1118-1146:
```
/// Apply one flow UPDATE to this record: each configuration the request CARRIED replaces
/// the stored one... A request that carried a configuration wrote the flow, so `lastModifiedTime`
/// moves then... a request that carried none wrote nothing and leaves
/// the record, timestamp included, exactly as it was.
pub fn apply_update(&mut self, sources: Option<...>, transformation: Option<...>, target: Option<...>, now: SystemTime) {
    let mut written = false; ... if written { self.last_modified_time = now; }
```

The handler, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/update_data_integration_flow.rs:210-235:
```
// Each end of the pipeline is optional on this request and required on the create,
// so one the request omits is one it asks nothing about: the stored configuration stands...
let sources = sources.unwrap_or_else(|| record.sources.clone());
let transformation = transformation.unwrap_or_else(|| record.transformation.clone());
let target = target.unwrap_or_else(|| record.target.clone());
...
record.apply_update(Some(sources), Some(transformation), Some(target), now);
```

The sibling rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/update_data_lake_dataset.rs:199-206 — "// Absent member = leave the stored value alone; present member = replace it. Only a write that actually moves the stored description moves `lastModifiedTime`." with `if record.description.as_deref() != Some(description.as_str()) { ...; record.touch(now); }`; pinned by tests/all/data_lake_datasets.rs:1150-1158 — "an update that changes nothing must not move lastModifiedTime".

The flow test that exercises the empty body, tests/all/data_integration_flows.rs:2029-2033 (`case: "no end at all, which asks for no change"`, `update: json!({})`), asserts only `lastModifiedTime >= createdTime` (line 2094-2097), so the current behaviour is not pinned.

## Steps to Reproduce

1. CreateInstance, wait until `Active`, then PUT a flow `orders-flow` with sources/transformation/target.
2. GET /api/data-integration/instance/{instanceId}/data-integration-flows/orders-flow and record `lastModifiedTime`.
3. Wait for the clock to advance, then PATCH the same URI with an empty body `{}` (every member of `UpdateDataIntegrationFlowRequest` beside the labels is optional).
4. Observe that the returned flow's `lastModifiedTime` has moved, although nothing was written — while `apply_update`'s documented rule and the sibling `UpdateDataLakeDataset` leave the stamp alone for a write that changes nothing.

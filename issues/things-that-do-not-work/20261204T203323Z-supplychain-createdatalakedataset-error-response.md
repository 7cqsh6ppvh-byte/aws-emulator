Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 312e9ee6321d4f008b7555174cae40350fa5e21b

# CreateDataLakeDataset words the unknown-namespace refusal itself instead of using the crate's single namespace-not-found sentence

_Filed: 2026-12-04T20:33:23Z_
_Operation: CreateDataLakeDataset | Class: error-response_

> _Note: this issue was identified against the code base at commit `312e9ee6321d4f008b7555174cae40350fa5e21b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

When the addressed namespace does not exist, `CreateDataLakeDataset` builds its own sentence inline — `"namespace {} does not exist in instance {}"` — which echoes the `instanceId`. The crate states that refusal in exactly one place, `crate::state::namespace_not_found_message`, whose doc fixes the text as "Namespace <name> not exist" and says the `instanceId` "is NOT part of the sentence" and that it is "Stated once, here, so the namespace operations cannot drift into several sentences for one refusal". The sibling dataset operation `ListDataLakeDatasets` refuses the identical condition (a namespace the instance's data lake does not hold, under a known instance) through that helper, so one crate answers two different bodies for one refusal, and the create's body carries an identifier the family deliberately keeps out.

## Evidence

The helper and its rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:335-348:
```
/// How a namespace operation refuses a name this instance's data lake does not hold
/// (`ResourceNotFoundException`, HTTP 404)... the FIXED text is "Namespace " and " not exist"...
/// The `instanceId`, though part of the resource identity, is NOT
/// part of the sentence. Stated once, here, so the namespace operations cannot drift into
/// several sentences for one refusal.
pub fn namespace_not_found_message(name: &str) -> String { format!("Namespace {name} not exist") }
```

The sibling using it for the same condition, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_datasets.rs:224-234:
```
if !crate::state::is_predefined_namespace(&input.namespace) && store.namespace(&input.instance_id, &input.namespace).is_none() {
    return Err(ListDataLakeDatasetsErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(crate::state::namespace_not_found_message(&input.namespace)),
```

The divergent copy, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:228-242:
```
if !crate::state::is_predefined_namespace(&input.namespace) && store.namespace(&input.instance_id, &input.namespace).is_none() {
    return Err(CreateDataLakeDatasetErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(format!("namespace {} does not exist in instance {}", input.namespace, input.instance_id)),
```

The crate also tests that a dataset-surface refusal must not echo the instanceId (tests/all/data_lake_datasets.rs:1229-1232 — "the sentence must not carry the instanceId"), and tests/all/data_lake_datasets.rs:747-774 asserts only the 404 status and `__type` for the create's unknown-namespace rows, so the message text is not pinned.

## Steps to Reproduce

1. CreateInstance and wait until `Active`.
2. PUT /api/datalake/instance/{instanceId}/namespaces/never_created/datasets/probe with a valid `schema`.
3. Observe 404 with message "namespace never_created does not exist in instance {instanceId}".
4. GET /api/datalake/instance/{instanceId}/namespaces/never_created/datasets (ListDataLakeDatasets) and observe 404 with the crate's single sentence "Namespace never_created not exist" — two bodies for one refusal, the create's echoing the instanceId the family excludes.

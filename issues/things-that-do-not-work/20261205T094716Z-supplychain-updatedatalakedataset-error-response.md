Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 3eb28c53e20f71475357edd413e20cc3ec7639de

# UpdateDataLakeDataset never consults the instance store, so an unknown instanceId is answered as the dataset's not-found instead of the instance's

_Filed: 2026-12-05T09:47:16Z_
_Operation: UpdateDataLakeDataset | Class: error-response_

> _Note: this issue was identified against the code base at commit `3eb28c53e20f71475357edd413e20cc3ec7639de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every instance-scoped handler of this crate decides the addressed instance before it looks the addressed resource up: the flow, namespace, event and listing handlers ask `crate::service::instance_authorization::instance_refusal`, and the sibling dataset WRITE `CreateDataLakeDataset` asks `store.instances.contains_key(..)` and answers `crate::state::INSTANCE_NOT_FOUND_MESSAGE`. The crate states that the dataset writes behave that way — the table driving the every-route authorization test excludes them with the explicit reason "nor are the dataset write operations, which answer the instance's not-found". `UpdateDataLakeDataset` consults neither: it goes straight to `store.datasets.get_mut(&key)` and, when the lookup misses, reports `dataset_not_found_message(&input.name, &input.namespace)`. So a PATCH naming an `instanceId` that no instance exists under (never created, or already removed when its deletion settled) is told "Dataset <name> not exist in namespace <namespace>" — a sentence about a dataset of an instance that does not exist — rather than the instance refusal the crate says this operation answers. Nothing in the crate justifies the divergence and no test pins it.

## Evidence

The crate's stated rule for the dataset writes, services/service-com-amazonaws-supplychain-galaxypublicapigateway/tests/all/constraint_refusal_wording.rs:853-857:
```
/// executions, the data-integration events and the data-lake namespaces and dataset
/// listings. The instance operations themselves are not here (the instance IS their
/// resource, so an unknown one is their own not-found), nor are the dataset write
/// operations, which answer the instance's not-found, nor the tagging operations, which
/// address a resource by ARN.
```

The sibling write that does it, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:213-223:
```
        // A dataset belongs to an instance and to one of that instance's namespaces, so
        // either of them not existing is a not-found rather than a dataset created under
        // nothing.
        if !store.instances.contains_key(&input.instance_id) {
            return Err(CreateDataLakeDatasetErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::INSTANCE_NOT_FOUND_MESSAGE.to_string()),
                },
```

The handler that does not, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/update_data_lake_dataset.rs:186-197 (no `instances` read and no `instance_refusal` call anywhere in the file):
```
        let key = crate::state::dataset_key(&input.instance_id, &input.namespace, &input.name);
        let Some(record) = store.datasets.get_mut(&key) else {
            return Err(UpdateDataLakeDatasetErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::dataset_not_found_message(
                        &input.name,
                        &input.namespace,
                    )),
```

Test coverage: tests/all/data_lake_datasets.rs:709-783 (`an_unknown_instance_or_namespace_is_not_found`) pins only "a create or read" for the unknown-instance row; no test exercises `UpdateDataLakeDataset` with an `instanceId` the store holds no instance for.

## Steps to Reproduce

1. CreateInstance and wait until it reports `Active`.
2. PATCH /api/datalake/instance/00000000-0000-0000-0000-000000000000/namespaces/default/datasets/probe with body {"description":"x"} (a well-formed `instanceId` that names no instance).
3. Observe 404 `ResourceNotFoundException` with message "Dataset probe not exist in namespace default".
4. PUT the same path (CreateDataLakeDataset) with a valid `schema` and observe 404 with "Instance not found." — the sentence the crate says the dataset write operations answer.

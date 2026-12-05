Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 3eb28c53e20f71475357edd413e20cc3ec7639de

# DeleteDataLakeDataset never consults the instance store, so an unknown instanceId is answered as the dataset's not-found instead of the instance's

_Filed: 2026-12-05T09:47:16Z_
_Operation: DeleteDataLakeDataset | Class: error-response_

> _Note: this issue was identified against the code base at commit `3eb28c53e20f71475357edd413e20cc3ec7639de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteDataLakeDataset` resolves the `(instanceId, namespace, name)` triple against `store.datasets` and nothing else: it neither asks `crate::service::instance_authorization::instance_refusal` (as every flow, namespace, event and listing handler of this crate does) nor reads `store.instances` (as the sibling dataset write `CreateDataLakeDataset` does). The crate states that the dataset writes answer the INSTANCE's not-found — the every-route authorization test excludes them from the gateway table for exactly that reason — so a DELETE naming an `instanceId` no instance exists under should report the instance refusal; instead it reports `dataset_not_found_message`, a sentence asserting that a dataset is missing from a namespace of an instance that does not exist. No comment, test or doc in the crate justifies the divergence.

## Evidence

The crate's stated rule for the dataset writes, services/service-com-amazonaws-supplychain-galaxypublicapigateway/tests/all/constraint_refusal_wording.rs:855-857:
```
/// resource, so an unknown one is their own not-found), nor are the dataset write
/// operations, which answer the instance's not-found, nor the tagging operations, which
/// address a resource by ARN.
```

The sibling write that does it, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:216-223:
```
        if !store.instances.contains_key(&input.instance_id) {
            return Err(CreateDataLakeDatasetErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::INSTANCE_NOT_FOUND_MESSAGE.to_string()),
                },
```

The handler that does not, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/delete_data_lake_dataset.rs:188-199 (no `instances` read and no `instance_refusal` call anywhere in the file):
```
        let key = crate::state::dataset_key(&input.instance_id, &input.namespace, &input.name);
        if store.datasets.remove(&key).is_none() {
            return Err(DeleteDataLakeDatasetErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::dataset_not_found_message(
                        &input.name,
                        &input.namespace,
                    )),
```

Test coverage: tests/all/data_lake_dataset_refusal_wording.rs:313-392 exercises the delete only under instances the emulator created; tests/all/data_lake_datasets.rs:709-783 pins the unknown-instance row for "a create or read" only.

## Steps to Reproduce

1. CreateInstance and wait until it reports `Active`.
2. DELETE /api/datalake/instance/00000000-0000-0000-0000-000000000000/namespaces/default/datasets/probe (a well-formed `instanceId` that names no instance).
3. Observe 404 `ResourceNotFoundException` with message "Dataset probe not exist in namespace default".
4. PUT the same path (CreateDataLakeDataset) with a valid `schema` and observe 404 with "Instance not found." — two refusals for one missing instance, and the delete's names a dataset instead.

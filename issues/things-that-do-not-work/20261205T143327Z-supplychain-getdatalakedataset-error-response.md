Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 753fbcf9f4cb709f90022f1e87501ddd33a93e42

# GetDataLakeDataset never consults the instance store, so an unknown instanceId is answered as the dataset's not-found instead of the instance's

_Filed: 2026-12-05T14:33:27Z_
_Operation: GetDataLakeDataset | Class: error-response_

> _Note: this issue was identified against the code base at commit `753fbcf9f4cb709f90022f1e87501ddd33a93e42`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetDataLakeDataset` resolves the `(instanceId, namespace, name)` triple against `store.datasets` and nothing else. It neither asks `crate::service::instance_authorization::instance_refusal` — which that module calls "the predicate every instance-scoped handler asks" and which every flow, event, namespace and listing read of this crate does ask, including the sibling read of the same resource family, `ListDataLakeDatasets` — nor reads `store.instances`, as the sibling dataset write `CreateDataLakeDataset` does.

The consequence is a refusal that asserts something the store cannot know: a GET naming a well-formed `instanceId` that no instance exists under is answered 404 with "Dataset probe not exist in namespace default", a sentence about a dataset missing from a namespace of an instance that does not exist. The crate's own source note for that sentence says it was recorded for "a read of a dataset that was deleted" — i.e. a missing dataset under a LIVE instance — not for a missing instance. The two instance-scoped reads next to it answer the instance instead: `GetDataLakeNamespace` answers the gateway's 403, and `ListDataLakeDatasets` — the same URI prefix, one segment shorter — answers the gateway's 403 too. No comment, test or doc in the crate justifies this handler being the one instance-scoped read that reports neither.

This is the same divergence already filed for `UpdateDataLakeDataset` and `DeleteDataLakeDataset`; `GetDataLakeDataset` is the third handler in the same file family and is not covered by either of those issues.

## Evidence

The rule the module states for the whole surface, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/instance_authorization.rs:31-35:
```
//! WHAT LIVES HERE is step 2 for the whole instance-scoped surface — the predicate every
//! instance-scoped handler asks, [`instance_refusal`], which decides whether the addressed
//! instance is one of this account's and states the one sentence the refusal carries — and
//! step 3 for this service's flow-execution surface
```

The sibling read of the same resource that does ask it, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_datasets.rs:205-217:
```
        // Same gateway rule as every instance-scoped call, asked through the module that
        // states it: an `instanceId` naming no instance of this account is refused by the
        // authorization step, before the addressed resources are looked up at all.
        if let Some(message) =
            crate::service::instance_authorization::instance_refusal(&store, &input.instance_id)
        {
            return Err(ListDataLakeDatasetsErrorModeled::AccessDeniedException(
```

The sibling write that at least reports the INSTANCE, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:213-223:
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

The handler that does neither, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/get_data_lake_dataset.rs:167-187 (no `instances` read and no `instance_refusal` call anywhere in the file; a grep for `instance_refusal|instances.contains_key` across `src/ops/` does not list this file):
```
        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();
        store.materialize_due_transitions(now);

        let key = crate::state::dataset_key(&input.instance_id, &input.namespace, &input.name);
        match store.datasets.get(&key) {
            Some(record) => Ok(GetDataLakeDatasetOutput { dataset: record.to_wire() }),
            None => Err(GetDataLakeDatasetErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(crate::state::dataset_not_found_message(
                        &input.name,
                        &input.namespace,
                    )),
```

What that sentence was recorded for, services/service-com-amazonaws-supplychain-galaxypublicapigateway/tests/all/data_lake_datasets.rs:250-257:
```
/// The sentence a dataset operation refuses a triple the data lake does not hold with ...
/// Its SOURCE is the recorded wire
/// response of a read of a dataset that was deleted: the fixed text is "Dataset " and
/// " not exist in namespace " ...
fn dataset_not_found_sentence(name: &str, namespace: &str) -> String {
```

Test coverage: tests/all/data_lake_datasets.rs:709-783 (`an_unknown_instance_or_namespace_is_not_found`) drives the unknown-instance row through the read, but asserts only the STATUS for it — `let (status, body) = emulator.get_dataset(&instance, namespace, "probe").await; assert_eq!(status, expected, ...)` at lines 778-782 — and asserts `__type` only for the CREATE. The message text of the read's refusal is pinned nowhere, so answering the instance's not-found (still 404, still `ResourceNotFoundException`) leaves that test green.

## Steps to Reproduce

1. CreateInstance and poll GetInstance until it reports `Active`.
2. GET /api/datalake/instance/00000000-0000-0000-0000-000000000000/namespaces/default/datasets/probe (a well-formed `instanceId` that names no instance).
3. Observe 404 `ResourceNotFoundException` with message "Dataset probe not exist in namespace default" — a statement about a dataset inside an instance that does not exist.
4. GET /api/datalake/instance/00000000-0000-0000-0000-000000000000/namespaces/default/datasets (ListDataLakeDatasets, the same path one segment shorter) and observe 403 `AccessDeniedException` with "Authorization Failed (Public). The instanceId ... does not exist, or does not belong to the account ...".
5. PUT the path from step 2 with a valid `schema` (CreateDataLakeDataset) and observe 404 with "Instance not found." — three answers from one crate for one missing instance, and the read's names a dataset.

Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 69dd9b567d169424411945da3fc6e9f75178c915

# CreateDataLakeDataset demands `schema` for every namespace, although the member doc it quotes requires it only for `default` and custom namespaces

_Filed: 2026-12-04T23:43:27Z_
_Operation: CreateDataLakeDataset | Class: validation_

> _Note: this issue was identified against the code base at commit `69dd9b567d169424411945da3fc6e9f75178c915`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateDataLakeDataset` refuses any create that carries no `schema` with `ValidationException` (400), whatever namespace the dataset is addressed to. The `schema` member is optional in the model and its documentation states exactly where it is required: "required for dataset in default and custom namespaces" — i.e. NOT for the pre-defined `asc` namespace, whose datasets are the service's own supported data entities. The crate quotes that very sentence as the SOURCE of its refusal and then applies the refusal to `asc` as well, so a create of an `asc` dataset without a schema — which the model admits — is rejected. The crate already holds the predicate that draws the distinction (`crate::state::is_predefined_namespace` / `SERVICE_DATASET_NAMESPACE`) and uses it two checks earlier in this same handler, but not for this one.

## Evidence

Smithy, `CreateDataLakeDatasetRequest$schema` (smithy_query query="doc"): "The custom schema of the data lake dataset and required for dataset in <b>default</b> and custom namespaces." (`schema` is optional on the request — see OPERATIONS.md:148, which lists it without `required`.)

The crate quoting that sentence as its source, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:141-148:
```
/// The sentence `ValidationException` (HTTP 400) carries for a create that named no `schema`.
///
/// Its SOURCE is the `schema` member's own documentation — "The custom schema of the data
/// lake dataset and required for dataset in default and custom namespaces" — stated as
/// one fixed sentence because nothing in it comes from the request.
pub const SCHEMA_REQUIRED_MESSAGE: &str = "Schema is required to create a dataset.";
```

The unconditional refusal, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/create_data_lake_dataset.rs:197-206:
```
// A dataset's schema is what gives its records a shape and it is a required
// member of the stored resource, so a create that carries none is a bad request.
let Some(schema) = input.schema else {
    return Err(CreateDataLakeDatasetErrorModeled::ValidationException(
        ValidationException { message: Some(SCHEMA_REQUIRED_MESSAGE.to_string()) },
```
— reached before the namespace is looked at, and with no `is_predefined_namespace` / `SERVICE_DATASET_NAMESPACE` test, although the same handler uses that predicate 30 lines later (create_data_lake_dataset.rs:228).

The crate's own name for the distinction, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:530-539: "The namespace AWS Supply Chain keeps its OWN datasets in — the pre-defined `asc` namespace ... Every other namespace holds datasets a customer defined".

Test coverage: tests/all/data_lake_datasets.rs:786-796 pins the current behaviour with a DIFFERENT reason — "RULE: a dataset's schema is part of the stored resource and the pre-defined schemas of the `asc` namespace are not part of this service's model, so a create naming no `schema` is refused `ValidationException` (400) and persists nothing." — looping `for namespace in PREDEFINED_NAMESPACES`. The member documentation quoted above contradicts that reason: it names `default` and custom namespaces as the ones that require a schema and leaves `asc` out.

## Steps to Reproduce

1. CreateInstance and poll GetInstance until it reports `Active`.
2. PUT /api/datalake/instance/{instanceId}/namespaces/asc/datasets/inbound_order with body {} (no `schema`).
3. Observe 400 ValidationException "Schema is required to create a dataset.", although `CreateDataLakeDatasetRequest$schema` is documented as "required for dataset in default and custom namespaces" — not for `asc`.
4. Repeat with namespace `default` and the same empty body: the same refusal is correct there, so the handler cannot tell the two cases apart.

Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 69dd9b567d169424411945da3fc6e9f75178c915

# GetDataLakeNamespace answers 404 for the pre-defined namespaces asc and default, which the model says the caller may specify

_Filed: 2026-12-04T23:43:27Z_
_Operation: GetDataLakeNamespace | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `69dd9b567d169424411945da3fc6e9f75178c915`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetDataLakeNamespace` resolves the addressed namespace only through `store.namespace(..)`, i.e. the `namespaces` map, and that map — by the crate's own statement — never holds the data lake's pre-defined namespaces. So `GET /api/datalake/instance/{instanceId}/namespaces/asc` and `.../namespaces/default` answer `ResourceNotFoundException` (404) "Namespace asc not exist" for namespaces the model documents as readable through this very member, and which the rest of this crate treats as existing: `CreateDataLakeDataset` and `ListDataLakeDatasets` accept a dataset addressed to `asc`/`default` because `is_predefined_namespace` says the namespace is there, and `DeleteDataLakeNamespace` refuses to delete one with a 400 precisely because (its own comment) "the namespace exists, it is just not a caller's to remove". One crate therefore answers both "this namespace exists" and "this namespace does not exist" for the same name.

## Evidence

Smithy, `GetDataLakeNamespaceRequest$name` (smithy_query query="doc"): "The name of the namespace. Besides the namespaces user created, you can also specify the pre-defined namespaces: asc - Pre-defined namespace containing Amazon Web Services Supply Chain supported datasets ... default - Pre-defined namespace containing datasets with custom user-defined schemas."

(The model draws the distinction deliberately: `ListDataLakeNamespaces` documentation says "Note that this API only return custom namespaces, instance pre-defined namespaces are not included" — a restriction stated for the LISTING and not for the read.)

The handler, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/get_data_lake_namespace.rs:184-194:
```
match store.namespace(&input.instance_id, &input.name) {
    Some(record) => Ok(GetDataLakeNamespaceOutput { namespace: record.to_wire() }),
    None => Err(GetDataLakeNamespaceErrorModeled::ResourceNotFoundException(
        ResourceNotFoundException { message: Some(crate::state::namespace_not_found_message(&input.name)) },
```
and the store it reads, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1579-1584: "it holds only namespaces a caller created — the data lake's pre-defined namespaces ([`PREDEFINED_NAMESPACES`]) are never stored".

The crate's own statement that these two namespaces exist and that this very member describes them, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:378-384:
```
/// SOURCE: the `name` member of `CreateDataLakeNamespaceRequest` ... `asc` and `default` are the data lake's own pre-defined namespaces
/// (the `name` member of `GetDataLakeNamespaceRequest` describes both), and the rest are
/// the vendor prefixes the service reserves.
```
and services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:551-554: "which is why such a delete is a bad request rather than a not-found: the namespace exists, it is just not a caller's to remove" (applied at src/ops/delete_data_lake_namespace.rs:195-204).

The siblings that treat them as existing: src/ops/list_data_lake_datasets.rs:224-235 and src/ops/create_data_lake_dataset.rs:228-242, both gated on `!crate::state::is_predefined_namespace(&input.namespace)`.

Test coverage: the 404 is incidentally asserted by tests/all/data_lake_namespaces.rs:569-574, whose stated reason is about a REFUSED CREATE, not about reading a pre-defined namespace — "// Nothing came into existence, so the read reports nothing either." / `assert_eq!(status, 404, "case {name:?}: a refused create must persist nothing, ...")`. No test pins `GetDataLakeNamespace` on `asc`/`default` as a not-found on its own terms.

## Steps to Reproduce

1. CreateInstance and poll GetInstance until it reports `Active`.
2. GET /api/datalake/instance/{instanceId}/namespaces/asc — observe 404 ResourceNotFoundException "Namespace asc not exist".
3. GET /api/datalake/instance/{instanceId}/namespaces/default — observe the same 404.
4. PUT /api/datalake/instance/{instanceId}/namespaces/default/datasets/probe with a valid `schema` — observe 200, i.e. the same crate accepts `default` as an existing namespace.
5. DELETE /api/datalake/instance/{instanceId}/namespaces/default — observe 400 ValidationException "Cannot delete pre-defined namespace default", i.e. the crate states the namespace exists while the read says it does not.

Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 056ebafdb97f0cc7c2e8b38acc9b8adeb109281c

# The data-lake DATASET routes still judge their namespace/name labels at the boundary, excused by a claim about their refusal that the crate no longer implements — so an unknown instance plus a malformed label answers 400 about the label instead of the gateway's 403

_Filed: 2026-12-06T08:55:51Z_
_Operation: ListDataLakeDatasets | Class: error-response_

> _Note: this issue was identified against the code base at commit `056ebafdb97f0cc7c2e8b38acc9b8adeb109281c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/instance_authorization.rs` states this service's answering ORDER once for the whole instance-scoped surface: identifier labels at the boundary, then the addressed INSTANCE is authorized (403 `AccessDeniedException`), and "only INSIDE an authorized instance is a resource NAME held to its own constraint". Because the framework's constraint walk runs BEFORE any handler, implementing step 3 after step 2 requires keeping the name label off that walk, which the crate does with `skip_validation` plus `resource_name_refusal` — wired on the four flow routes, the two flow-execution routes and the four data-lake NAMESPACE routes.

The five data-lake DATASET routes (`CreateDataLakeDataset`, `GetDataLakeDataset`, `UpdateDataLakeDataset`, `DeleteDataLakeDataset`, `ListDataLakeDatasets`) are excluded, and the module states WHY: they "answer an instance this account does not hold with their own not-found rather than this authorization refusal, so step 2 is not what precedes their labels". That premise is false in the current code: every one of those five handlers asks `instance_authorization::instance_refusal` and answers 403 `AccessDeniedException` for an unknown `instanceId`, and the dataset test module and the every-route authorization table both now state that they do. With the premise gone, the exclusion leaves the dataset routes contradicting the order the crate states for the whole surface.

Observable consequence: a dataset route whose `instanceId` names no instance of this account AND whose `namespace` or `name` label is outside its modelled shape is refused 400 `ValidationException` naming that label, before `instance_refusal` ever runs — while the sibling namespace route, whose `name` label targets the SAME shape (`DataLakeNamespaceName`), answers the gateway's 403 and never mentions the label. One request shape therefore gets two different refusals from two routes of one surface. This is exactly the divergence already removed for the flow routes (fixed issue 20261205T165127Z), left standing for the dataset routes. The gap is the ORDER, not the wording: a refused label must still carry the same clause at the same member path (`namespace` / `name`), which `validation::one_violation_message` and `resource_name_refusal` already take a path argument for.

## Evidence

The stale exclusion in the module that OWNS the rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/instance_authorization.rs:48-55:
```
//! The routes this covers are the ones that ask step 2 and address a resource of the
//! authorized instance BY NAME: the four data-integration flow routes and the two
//! flow-execution routes (`DataIntegrationFlowName`), and the four data-lake namespace
//! routes (`DataLakeNamespaceName`). A route whose only labels are identifiers the service
//! mints (an `instanceId`, an `executionId`, an `eventId`) has no name to hold back, and the
//! data-lake DATASET routes answer an instance this account does not hold with their own
//! not-found rather than this authorization refusal, so step 2 is not what precedes their
//! labels.
```
and the order it states, instance_authorization.rs:14-22:
```
//! 2. the addressed INSTANCE is authorized, and an `instanceId` that names no instance of
//!    the calling account is `AccessDeniedException` (HTTP 403) ...
//! 3. only INSIDE an authorized instance is a resource NAME held to its own constraint.
```

What the dataset routes actually answer — src/ops/get_data_lake_dataset.rs:175-189:
```
        // Same gateway rule as every instance-scoped call, asked through the module that
        // states it: an `instanceId` naming no instance of this account is refused by the
        // authorization step, before the addressed dataset is looked up at all ...
        if let Some(message) =
            crate::service::instance_authorization::instance_refusal(&store, &input.instance_id)
        {
            return Err(GetDataLakeDatasetErrorModeled::AccessDeniedException(
```
the same call in src/ops/list_data_lake_datasets.rs:208-217, src/ops/create_data_lake_dataset.rs:217-226, src/ops/update_data_lake_dataset.rs:186-195 and src/ops/delete_data_lake_dataset.rs:192-201.

The crate's own statement that this is the dataset routes' refusal — tests/all/data_lake_dataset_refusal_wording.rs:12-16:
```
//! and a call whose `instanceId` names no
//! instance of this account never reaches those answers at all — the gateway's
//! authorization step refuses it `AccessDeniedException` (403) with its own sentence,
//! before the addressed namespace and dataset are looked up.
```
and tests/all/constraint_refusal_wording.rs:869-872, which puts the dataset routes in the gateway table:
```
/// and that model `AccessDeniedException` for it — the data-integration flows, their
/// executions, the data-integration events and the data-lake namespaces and datasets, reads
/// and writes alike.
```

The labels that are nevertheless left on the boundary walk — src/ops/types/get_data_lake_dataset_types.rs:14-20 (no `skip_validation`, so `namespace`'s and `name`'s modelled `@length`/`@pattern` stay on the schema):
```
#[smithy_macros::smithy(shape = "com.amazonaws.supplychain#GetDataLakeDatasetRequest")]
#[derive(Debug, Clone, Default)]
pub struct GetDataLakeDatasetInput {
    pub instance_id: String,
    pub namespace: String,
    pub name: String,
}
```
versus the sibling that holds the SAME shape's label back — src/ops/types/get_data_lake_namespace_types.rs:24-27:
```
#[smithy_macros::smithy(
    shape = "com.amazonaws.supplychain#GetDataLakeNamespaceRequest",
    skip_validation = ["name"]
)]
```
(`grep -r skip_validation src/ops/types` lists the four flow routes, the two flow-execution routes and the four namespace routes — and no dataset route.)

The same stale justification is repeated in the name-label test table, tests/all/constraint_refusal_wording.rs:1347-1349:
```
/// The data-lake DATASET routes are NOT here: they answer an `instanceId` this account does
/// not hold with their own not-found rather than the gateway's authorization refusal, so
/// that refusal is not what precedes their labels.
```
Test coverage: the name-label ordering rule is pinned only for the routes that implement it (constraint_refusal_wording.rs:1420 `every_name_bearing_route_authorizes_the_instance_before_it_judges_the_name`, driven by `flow_name_routes` and `namespace_name_routes`); the dataset routes' own authorization rows (tests/all/data_lake_dataset_listing.rs:670-690, tests/all/data_lake_datasets.rs:930-945) always send well-formed labels, so nothing pins the current 400.

## Steps to Reproduce

1. Start the emulator with this service mounted and create no instance (any well-formed UUID the store does not hold works, e.g. 11111111-2222-3333-4444-555555555555).
2. GET /api/datalake/instance/11111111-2222-3333-4444-555555555555/namespaces/Orders/datasets?maxResults=10 — the uppercase puts the namespace label outside the modelled ^[a-z0-9_]+$ of DataLakeNamespaceName.
3. Observe 400 ValidationException "1 validation error detected: Value at 'namespace' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z0-9_]+" — a refusal about a label inside an instance the gateway could not have authorized.
4. Issue the same shape of call on the sibling NAMESPACE route, whose label targets the same shape: GET /api/datalake/instance/11111111-2222-3333-4444-555555555555/namespaces/Orders — observe 403 AccessDeniedException carrying the gateway's authorization sentence, with the label never mentioned.
5. Repeat step 2 against the single-dataset routes, e.g. GET /api/datalake/instance/11111111-2222-3333-4444-555555555555/namespaces/Orders/datasets/Lines and DELETE of the same path — observe the same 400 about the label rather than the 403 the handlers' own instance_refusal call would have produced.

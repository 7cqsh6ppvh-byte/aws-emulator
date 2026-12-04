Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 312e9ee6321d4f008b7555174cae40350fa5e21b

# The gateway instance-authorization check is re-implemented in ten handlers instead of in the module that documents the rule

_Filed: 2026-12-04T20:33:23Z_
_Operation: GetDataIntegrationFlow | Class: maintainability_

> _Note: this issue was identified against the code base at commit `312e9ee6321d4f008b7555174cae40350fa5e21b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule "an `instanceId` that names no instance of the calling account is `AccessDeniedException` (HTTP 403) carrying the one sentence this service states for that refusal" has a home module, `src/service/instance_authorization.rs`, which documents it and today holds only the flow-name half of the ordering. The check itself is copy-pasted verbatim — same `store.instances.contains_key(&input.instance_id)` test, same comment, same message helper — into ten handlers (get/update/delete/create data-integration flow, get/list flow executions, get/list data-integration events, send event, create/get/update/delete namespace, list namespaces, list datasets, list flows). Each copy can drift from the documented rule independently; only the per-operation error enum differs between them, so one shared predicate returning the refusal message (the error variant staying in each handler) would collapse them with no change to any response body or status. Existing coverage that pins the behaviour: tests/all/data_lake_namespace_listing.rs:688-712, tests/all/data_integration_flows.rs:88, tests/all/data_integration_events.rs:330, tests/all/flow_executions.rs:356-361, tests/all/constraint_refusal_wording.rs:246-256, tests/all/data_lake_dataset_listing.rs:253, tests/all/data_integration_event_send.rs:727-747, tests/all/data_lake_namespace_deletion.rs:622-644.

## Evidence

The module that owns the rule, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/instance_authorization.rs:14-17 and 31-33:
```
//! 2. the addressed INSTANCE is authorized, and an `instanceId` that names no instance of
//!    the calling account is `AccessDeniedException` (HTTP 403) carrying the one sentence
//!    this service states for that refusal
//!    ([`crate::state::instance_authorization_failure_message`]);
...
//! WHAT LIVES HERE is step 3 for this service's flow-execution surface
```

Copy 1, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/get_data_integration_flow.rs:164-176:
```
// Same gateway rule as every instance-scoped call: an `instanceId` naming no
// instance of this account is refused by the authorization step, before the
// addressed flow is looked up at all.
if !store.instances.contains_key(&input.instance_id) {
    return Err(GetDataIntegrationFlowErrorModeled::AccessDeniedException(AccessDeniedException {
        message: Some(crate::state::instance_authorization_failure_message(input.instance_id.as_str())),
```

Copy 2, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_lake_namespaces.rs:190-203 — the same test, comment and helper call with `ListDataLakeNamespacesErrorModeled::AccessDeniedException`. Eight further copies: create_data_integration_flow.rs:183-192, update_data_integration_flow.rs:177-186, delete_data_integration_flow.rs:170-179, get_data_integration_flow_execution.rs:179-190, list_data_integration_flow_executions.rs:205-216, get_data_integration_event.rs:175-184, list_data_integration_events.rs:202-211, send_data_integration_event.rs:213-222, create/get/update/delete_data_lake_namespace.rs and list_data_lake_datasets.rs:208-217.

## Steps to Reproduce

1. grep -n "instance_authorization_failure_message" services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops — ten handlers each hold their own copy of the same check and comment.
2. Read services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/instance_authorization.rs:14-41 — the module states the rule and explicitly holds only step 3 (the flow-name constraint), leaving step 2 duplicated per handler.
3. Note that the copies differ only in the operation's error enum, so a shared predicate returning `Option<String>` (the refusal sentence) leaves every response byte-identical.

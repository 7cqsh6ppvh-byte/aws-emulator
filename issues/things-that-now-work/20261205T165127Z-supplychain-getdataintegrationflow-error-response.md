Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 1c4e9dc0fd67fb1433c15ca0d8d2cf126fdaf9d5

# The flow routes judge the flow name at the boundary, so an unknown instance plus a malformed name answers 400 about the name instead of the gateway's 403 — the order the crate states for the whole surface

_Filed: 2026-12-05T16:51:27Z_
_Operation: GetDataIntegrationFlow | Class: error-response_

> _Note: this issue was identified against the code base at commit `1c4e9dc0fd67fb1433c15ca0d8d2cf126fdaf9d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states the gateway's answering ORDER once, in `src/service/instance_authorization.rs`: the identifier labels are held to their modelled constraints, then the addressed INSTANCE is authorized (`AccessDeniedException`, 403), and "only INSIDE an authorized instance is a resource NAME held to its own constraint" — and the module says that order "holds for the whole surface rather than for one route". Because the framework's constraint walk "runs BEFORE any handler", implementing step 3 after step 2 requires keeping the name label off that walk, which the crate does with `skip_validation` plus the handler-side helper `flow_name_refusal`.

That machinery is wired on TWO routes only — `GetDataIntegrationFlowExecution` and `ListDataIntegrationFlowExecutions`. The four flow routes that carry a `name` label (`GetDataIntegrationFlow`, `UpdateDataIntegrationFlow`, `DeleteDataIntegrationFlow`, `CreateDataIntegrationFlow`) leave the label on the boundary walk, so a call whose `instanceId` names no instance of this account AND whose flow name is outside `^[A-Za-z0-9-]+$` (or past 256 characters) is refused 400 `ValidationException` naming that member, before the handler's `instance_refusal` ever runs. One request shape therefore gets two different refusals from two routes of one surface: the execution route answers 403 and never mentions the name, the flow route answers 400 about the name. `DeleteDataIntegrationFlow` makes it starker: that operation's modelled error set is `AccessDeniedException`, `InternalServerException`, `ResourceNotFoundException`, `ThrottlingException` — it declares no `ValidationException` at all, yet that is the shape it answers for such a call.

The gap is the ORDER, not the wording: the clause a refused name carries must still name the member as the request spells it (`name` here), which `crate::service::validation::one_violation_message` already takes a path argument for.

## Evidence

The rule, stated once for the whole surface — services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/service/instance_authorization.rs:14-29:
```
//! 2. the addressed INSTANCE is authorized, and an `instanceId` that names no instance of
//!    the calling account is `AccessDeniedException` (HTTP 403) carrying the one sentence
//!    this service states for that refusal
//! 3. only INSIDE an authorized instance is a resource NAME held to its own constraint. A
//!    name addresses a resource WITHIN the instance, so it is only meaningful once the
//!    instance is — which is why a caller naming no instance of its account is told that,
//!    and not told to correct a flow name in a request that could not have been served
//!    either way.
//! ... so the order holds for the whole surface rather than for one route.
```
and lines 31-44, which name the mechanism and why it is needed:
```
//! WHAT LIVES HERE is step 2 for the whole instance-scoped surface — the predicate every
//! instance-scoped handler asks, [`instance_refusal`] ... The boundary walk runs BEFORE any handler
//! (`vendor/smithy-server-runtime/src/operation.rs`: deserialize -> validate -> handle), so
//! a member it validates can never be refused after the store is read; the label is
//! therefore kept off that walk (`skip_validation` on
//! [`crate::ops::types::GetDataIntegrationFlowExecutionInput`] and on
//! [`crate::ops::types::ListDataIntegrationFlowExecutionsInput`]) and held to the same
//! constraint here instead.
```

The route that implements it — src/ops/types/get_data_integration_flow_execution_types.rs:24-27:
```
#[smithy_macros::smithy(
    shape = "com.amazonaws.supplychain#GetDataIntegrationFlowExecutionRequest",
    skip_validation = ["flowName"]
)]
```

The sibling that does not — src/ops/types/get_data_integration_flow_types.rs:14-19 (no `skip_validation`, so the member's modelled `@length(1..256)`/`@pattern ^[A-Za-z0-9-]+$` stay on the walk):
```
#[smithy_macros::smithy(shape = "com.amazonaws.supplychain#GetDataIntegrationFlowRequest")]
#[derive(Debug, Clone, Default)]
pub struct GetDataIntegrationFlowInput {
    pub instance_id: String,
    pub name: String,
}
```
and its handler asks the authorization predicate only inside `handle`, i.e. after that walk — src/ops/get_data_integration_flow.rs:164-176:
```
        // Same gateway rule as every instance-scoped call ...
        if let Some(message) =
            crate::service::instance_authorization::instance_refusal(&store, &input.instance_id)
```
`grep -r skip_validation src/ops/types` returns only the two flow-EXECUTION input types, so the other four flow routes are all in this position.

`DeleteDataIntegrationFlow` declares no `ValidationException` — services/service-com-amazonaws-supplychain-galaxypublicapigateway/OPERATIONS.md:134: "**Errors:** `AccessDeniedException (HTTP 403)`, `InternalServerException (HTTP 500)`, `ResourceNotFoundException (HTTP 404)`, `ThrottlingException (HTTP 429)`".

Test coverage: the rule is pinned for the execution routes only — tests/all/flow_executions.rs:1071-1075 ("the gateway authorizes an instance-scoped call against the INSTANCE before it judges the request's remaining resource labels ... never a refusal about the flow NAME, whatever that name is spelled like") with the row at line 1124 ("a name carrying an underscore", "orders_flow"). The flow routes' own authorization test, tests/all/data_integration_flows.rs:1063-1101, varies only the `instanceId` and always sends the well-formed name "probe", so nothing pins the current 400 for a malformed name under an unknown instance.

## Steps to Reproduce

1. Start the emulator with this service mounted and create no instance (any well-formed UUID the store does not hold works, e.g. 11111111-2222-3333-4444-555555555555).
2. GET /api/data-integration/instance/11111111-2222-3333-4444-555555555555/data-integration-flows/orders_flow — the underscore puts the name outside the modelled `^[A-Za-z0-9-]+$`.
3. Observe 400 ValidationException: "1 validation error detected: Value at 'name' failed to satisfy constraint: Member must satisfy regular expression pattern: [A-Za-z0-9-]+" — a refusal about the flow name for a request the gateway could not have served either way.
4. Issue the same shape of call on the flow-EXECUTION route: GET /api/data-integration/instance/11111111-2222-3333-4444-555555555555/data-integration-flows/orders_flow/executions — observe 403 AccessDeniedException carrying the gateway's authorization sentence, with the flow name never mentioned.
5. Repeat step 2 against DELETE /api/data-integration/instance/11111111-2222-3333-4444-555555555555/data-integration-flows/orders_flow — observe the same 400 ValidationException, a shape DeleteDataIntegrationFlow's modelled error set does not declare.

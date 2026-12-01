Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 2a3d9e8ae47e3485f5922bd068c749a47c465559

# The routing-control write pipeline (existence check -> safety-rule gate -> set_state -> audit record) is implemented twice, once per update handler

_Filed: 2026-12-01T13:15:00Z_
_Operation: UpdateRoutingControlState | Class: maintainability_

> _Note: this issue was identified against the code base at commit `2a3d9e8ae47e3485f5922bd068c749a47c465559`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate deliberately single-homes the pieces of a state update: the safety-rule evaluation lives once on `DataPlane::safety_rule_violation`, the switch write once on `DataPlane::set_state`, and every refusal more than one handler answers once in `crate::service::handler_refusal`. What is NOT single-homed is the SEQUENCE those pieces are driven in, which is the actual rule of this API's write path: resolve the control against the registry (else the not-found refusal), evaluate the deployed safety rules over the post-transaction state (else the validation refusal), commit through `set_state`, then emit the audit record. `UpdateRoutingControlState` writes that sequence out for one control and `UpdateRoutingControlStates` writes the identical sequence out again for a batch - the single update is exactly the one-entry case of the batch, and its copy carries a verbatim duplicate of the safety-rule gate and a verbatim duplicate of the `tracing::info!` audit record (same five fields, same message, only the `operation` literal differs).

Because there are two copies, they can drift silently: changing the order of the existence check and the safety gate, the fields of the audit record, or which refusal a failed gate answers in one handler leaves the other answering the old way, and no test compares the two paths against each other. State the sequence once (a helper over `DataPlane` that takes the already-resolved `(arn, state)` transaction and answers either the refusal or the committed transitions, each handler lifting that refusal into its own generated error enum exactly as `not_found` already does) and both handlers keep their current responses and their current tests.

## Evidence

The crate's own single-homing convention, `src/service/handler_refusal.rs:3-19`:
```
//! The modelled refusals this API's HANDLERS construct, each shaped and worded in ONE place.
//!
//! A refusal that more than one handler answers is one refusal of this API, so its modelled
//! class, its `Reason`, which members it reports in `Fields` and the words it carries are
//! decided here and nowhere else
```
and `src/state.rs:28-30`, which single-homes the gate itself: "[`DataPlane::safety_rule_violation`] evaluates them for a proposed transaction, which is what the two update operations ask before they write anything."

Copy 1 - `src/ops/update_routing_control_state.rs:247-284`:
```
        let mut plane = stores.lock();
        // An ARN the control plane minted nothing for addresses no resource at all, which
        // is answered before any rule is consulted.
        if plane.cluster_of(&input.routing_control_arn).is_none() {
            return Err(not_found(&input.routing_control_arn));
        }
        let proposed = [(input.routing_control_arn.clone(), new_state)];
        if let Some(violation) = plane.safety_rule_violation(
            &proposed,
            input.safety_rules_to_override.as_deref(),
        ) {
            return Err(
                UpdateRoutingControlStateErrorModeled::ValidationException(
                    crate::service::handler_refusal::safety_rule_violation(violation),
                )
                .into(),
            );
        }
        let Some(previous_state) = plane.set_state(&input.routing_control_arn, new_state) else {
            return Err(not_found(&input.routing_control_arn));
        };
        tracing::info!(
            operation = "UpdateRoutingControlState",
            caller_akid = %caller_akid,
            routing_control_arn = %input.routing_control_arn,
            previous_state = previous_state.as_wire(),
            new_state = new_state.as_wire(),
            "routing control state updated"
        );
```
Copy 2 - the same four steps again in `src/ops/update_routing_control_states.rs:265-365`:
```
        let mut plane = stores.lock();
...
            let Some(cluster) = plane.cluster_of(&entry.routing_control_arn) else {
                return Err(
                    UpdateRoutingControlStatesErrorModeled::ResourceNotFoundException(
                        crate::service::handler_refusal::routing_control_not_found(
                            &entry.routing_control_arn,
                        ),
                    )
                    .into(),
                );
            };
...
        if let Some(violation) =
            plane.safety_rule_violation(&resolved, input.safety_rules_to_override.as_deref())
        {
            return Err(
                UpdateRoutingControlStatesErrorModeled::ValidationException(
                    crate::service::handler_refusal::safety_rule_violation(violation),
                )
                .into(),
            );
        }
...
        for (arn, new_state) in resolved {
            if let Some(previous_state) = plane.set_state(&arn, new_state) {
                tracing::info!(
                    operation = "UpdateRoutingControlStates",
                    caller_akid = %caller_akid,
                    routing_control_arn = %arn,
                    previous_state = previous_state.as_wire(),
                    new_state = new_state.as_wire(),
                    "routing control state updated"
                );
            }
        }
```
Contrast the pattern the crate already uses when one answer is shared - `src/ops/update_routing_control_state.rs:295-299` wraps the central constructor and nothing else:
```
fn not_found(routing_control_arn: &str) -> UpdateRoutingControlStateError {
    UpdateRoutingControlStateErrorModeled::ResourceNotFoundException(
        crate::service::handler_refusal::routing_control_not_found(routing_control_arn),
    )
```
Test coverage that pins both copies and must stay unchanged: `tests/all/routing_control_toggle.rs:46` `update_then_get_reports_the_state_that_was_written` and `:715` `a_batch_update_applies_every_entry_or_none`; `tests/all/safety_rule_enforcement.rs:154` `a_deployed_safety_rule_gates_the_updates_it_guards`, `:474` `an_overridden_safety_rule_is_not_evaluated_for_that_call` and `:573` `a_batch_update_is_gated_as_one_transaction`; `tests/all/control_plane_registry.rs:208` `an_arn_no_create_minted_is_not_found_with_the_services_own_wording` (which asserts the not-found wording through both the single update and a one-entry batch).

## Steps to Reproduce

1. Read src/ops/update_routing_control_state.rs:247-284: lock the stores, resolve the ARN with plane.cluster_of (else not_found), gate on plane.safety_rule_violation (else the shared validation refusal), commit with plane.set_state, emit the tracing::info! audit record.
2. Read src/ops/update_routing_control_states.rs:265-365: the identical four steps again - plane.cluster_of per entry with the same handler_refusal::routing_control_not_found, the same handler_refusal::safety_rule_violation wrap, the same plane.set_state commit, and a tracing::info! with the same five fields and the same "routing control state updated" message.
3. Note that the single update is the one-entry case of the batch (its `proposed` array has exactly the shape of the batch's `resolved` vector), so the sequence is one rule of this API written out twice.
4. Change any part of the sequence in one handler - reorder the existence check and the safety gate, or add a field to the audit record - and observe that nothing in the crate forces the other handler to agree.

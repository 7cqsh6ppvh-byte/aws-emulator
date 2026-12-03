Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: de9509fe4d65fcd3b714ce1c2e255443f3265f75

# DeleteEntitlement's connector gate states it is "the same reading ListVmEntitlements takes", but the two resolve a connectorId one state apart

_Filed: 2026-12-03T09:30:34Z_
_Operation: DeleteEntitlement | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `de9509fe4d65fcd3b714ce1c2e255443f3265f75`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

DeleteEntitlement resolves the required `connectorId` through `crate::state::live_connector` and justifies that choice by claiming parity with ListVmEntitlements. ListVmEntitlements resolves the SAME member through `crate::state::reportable_connector`, and both that handler and the state module say in so many words that the two helpers draw the line one `ConnectorState` apart: `reportable_connector` resolves a record that is still `DELETING`, `live_connector` does not. So the reason written under DeleteEntitlement's gate is false, and the two operations answer differently for the same (environmentId, connectorId): with an environment whose deletion has been accepted (its connectors are moved to `DELETING` by `StoredEnvironment::start_dependent_deletions`, state.rs:1952-1966, while its entitlements are stopped in place and KEPT), ListVmEntitlements resolves that connector and reports the stopped records, while DeleteEntitlement answers `ResourceNotFoundException` naming the connector. One of the two readings is wrong for a `DELETING` connector, and nothing in the crate decides which: the sentence that was supposed to decide it asserts a parity the crate explicitly denies. No test pins the DELETING-connector case for DeleteEntitlement (tests/all/delete_entitlement.rs:528-614 covers a never-minted id, another environment's id and a DELETED environment only), while the ListVmEntitlements side IS pinned with a stated reason (tests/all/list_vm_entitlements_connector.rs:501-514, 565).

## Evidence

src/ops/delete_entitlement.rs:239-248 — "// `connectorId` is a required handle on a resource of that environment: an id the / // environment holds no live connector for resolves to nothing, so the request is / // refused rather than answered as a delete that removed nothing — the same / // reading `ListVmEntitlements` takes of the same member. / if crate::state::live_connector(environment, &input.connector_id).is_none() {"

src/ops/list_vm_entitlements.rs:247-258 — "// resource this service still reports, so it resolves here and the records it / // tracked are reported — including the ones an accepted environment deletion / // stopped in place and kept. A connector that has reached DELETED resolves to / // nothing (\"it may have a `state` of `DELETED`\", `ResourceNotFoundException` / // doc), which is where [`crate::state::reportable_connector`] draws the line; the / // operations that ACT through a connector draw it one state earlier / // ([`crate::state::live_connector`]). … / if crate::state::reportable_connector(environment, &input.connector_id).is_none() {"

src/state.rs:4036-4038 — "/// [`live_connector`] draws the line one state earlier, on purpose: a request that ACTS / /// through a connector may not act through one whose teardown this service has already / /// accepted, while a read of what that connector tracked is not acting through it at all."

src/state.rs:1952-1975 — `start_dependent_deletions` sets every live connector `DELETING` and stops the entitlements in place, which is the state in which the two readings diverge.

Test coverage: tests/all/list_vm_entitlements_connector.rs:501 `a_connector_resolves_for_a_read_in_every_modelled_state_but_deleted` and :565 `the_entitlements_an_environment_deletion_stopped_are_reported_through_its_connector` pin the reporting side; tests/all/delete_entitlement.rs:529 `the_environment_and_the_connector_are_resolved_before_anything_is_removed` pins only never-minted / other-environment / DELETED-environment rows.

## Steps to Reproduce

1. CreateEnvironment, wait for CREATED, then CreateEnvironmentConnector with type VCENTER on it.
2. CreateEntitlement for entitlementType WINDOWS_SERVER and vmIds ["vm-1"] through that connector.
3. DeleteEnvironment for the environment and do NOT wait for the deletion to come due: the environment is DELETING and its connector is DELETING, while the entitlement record is kept with status DELETED (stopped in place).
4. Call ListVmEntitlements with the same environmentId, connectorId and entitlementType: it resolves the connector through `reportable_connector` and answers 200 with the stopped record.
5. Call DeleteEntitlement with the same environmentId, connectorId, entitlementType and vmIds: it resolves the connector through `live_connector`, which refuses a DELETING record, and answers ResourceNotFoundException for the connector — not "the same reading ListVmEntitlements takes of the same member" its own comment claims.

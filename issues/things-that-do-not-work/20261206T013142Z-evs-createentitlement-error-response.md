Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 0718644a683bced12958bbfa91e8a60f4bc245b1

# CreateEntitlement skips the shared "environment deletion already accepted" gate, so it refuses with a not-found about a connector the service still reports

_Filed: 2026-12-06T01:31:42Z_
_Operation: CreateEntitlement | Class: error-response_

> _Note: this issue was identified against the code base at commit `0718644a683bced12958bbfa91e8a60f4bc245b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::StoredEnvironment::refuse_once_deleting` is the single-homed refusal the crate says EVERY operation that adds a resource to an environment answers once a deletion of that environment has been accepted (`EnvironmentState` `DELETING`). `CreateEnvironmentConnector` and `AssociateEipToVlan` call it; `CreateEntitlement` — which inserts into `environment.entitlements`, the sub-resource map the same state module names beside the connectors — never does.

The consequence is a wrong refusal rather than a wrong write. In the DELETING window, `DeleteEnvironment` has already moved every live connector to `DELETING` (`StoredEnvironment::start_dependent_deletions`), and `CreateEntitlement` resolves its `connectorId` through `crate::state::live_connector`, which refuses a `DELETING` record. So the caller is told `ResourceNotFoundException` / `resourceId` = the connectorId / "Connector <id> was not found" — about a connector the very same environment still holds and that `ListEnvironmentConnectors` and `ListVmEntitlements` still report in that window (both resolve a `DELETING` connector through `reportable_connector`). The real reason — the environment's accepted deletion, which would also force-stop any entitlement minted in that window via `finish_dependent_deletions` — is never stated, and the refusal is the wrong error class on the wrong member (`connectorId`/`ResourceNotFoundException` instead of the gate's `environmentId`/`ValidationException`).

The fix is the one line the two sibling creates already carry: call `environment.refuse_once_deleting(..)` with this operation's own consequence sentence, mapped to this operation's modelled `ValidationException`.

## Evidence

src/state.rs:1879-1881 — "/// The refusal every operation that would ADD a resource to this environment, or\n/// otherwise change the resources it holds, answers once this service has ACCEPTED\n/// the environment's deletion — `Ok(())` while it has not." and src/state.rs:1892-1893 — "/// Stated once here so every such operation applies the same rule: the one predicate\n/// that says a delete is in flight ([`Self::is_deleting`]) …"

src/state.rs:1983-1987 — "/// A resource whose parent is going away does not outlive it: the connectors and the\n/// entitlements are sub-resources of one environment (`Connector$environmentId`,\n/// `VmEntitlement$environmentId`), so once the environment's own deletion is accepted\n/// none of them is live any more …" (so an entitlement is exactly such a resource).

SIBLING THAT APPLIES IT — src/ops/create_environment_connector.rs:375-379: "environment\n    .refuse_once_deleting(\n        \"its connectors are deleted with it, so no connector can be created in it\",\n    )\n    .map_err(CreateEnvironmentConnectorErrorModeled::ValidationException)?;" and src/ops/associate_eip_to_vlan.rs:263-268: "environment\n    .refuse_once_deleting(\n        \"its VLAN subnets are deleted with it, so no Elastic IP address can be \\\n         associated with them\",\n    )\n    .map_err(AssociateEipToVlanErrorModeled::ValidationException)?;"

THE HANDLER THAT SKIPS IT — src/ops/create_entitlement.rs:224-250: the environment is resolved with `live_environment_in_region_mut` (which admits a `DELETING` record: src/state.rs:1846-1861 `is_live` = "not reached STATE_DELETED"), and the next guard is the connector one: "if crate::state::live_connector(environment, &input.connector_id)\n    .filter(|connector| connector.connector_type == crate::state::CONNECTOR_TYPE_VCENTER)\n    .is_none()\n{\n    return Err(CreateEntitlementErrorModeled::ResourceNotFoundException(\n        crate::state::connector_not_found(&input.connector_id),\n    )" — no `refuse_once_deleting` anywhere in the file.

WHY THE CONNECTOR GATE FIRES INSTEAD — src/state.rs:2001-2015 `start_dependent_deletions`: "for connector in self.connectors.values_mut() { … connector.state = CONNECTOR_DELETING.to_string();" and src/state.rs:4140-4148 `live_connector`: "…get(connector_id)\n    .filter(|connector| connector.is_live())" with src/state.rs:926-928 `is_live` = "state != CONNECTOR_DELETING && state != CONNECTOR_DELETED". Meanwhile src/ops/list_vm_entitlements.rs:247-258 keeps reporting that connector: "A record whose deletion has not come due yet is a resource this service still reports, so it resolves here … including the ones an accepted environment deletion stopped in place and kept."

TEST COVERAGE — tests/all/connector_create_in_deleting_environment.rs:346 is named `every_operation_that_adds_a_resource_to_an_environment_applies_the_same_deletion_gate` and its table comment at :356-359 says "Each operation of this service that adds a resource TO an environment is a row, because the rule is about the environment's state and not about one handler." — but the rows at :360-378 are only `CreateEnvironmentConnector` and `AssociateEipToVlan`; no row drives `CreateEntitlement`.

## Steps to Reproduce

1. CreateEnvironment with vcfVersion SELF_DEPLOYED and wait for the environment to reach CREATED.
2. CreateEnvironmentConnector with type VCENTER on it and let the connector settle to ACTIVE.
3. Call DeleteEnvironment and do NOT wait for the deletion to come due: the environment reports DELETING and its connector reports DELETING (ListEnvironmentConnectors still reports the record).
4. Call CreateEntitlement with that environmentId, that connectorId, entitlementType WINDOWS_SERVER and vmIds ["vm-1"].
5. Observed: ResourceNotFoundException with resourceId = the connectorId and message "Connector <id> was not found" — a connector the same service still reports in the same window.
6. Expected per the crate's own single-homed rule: the ValidationException `refuse_once_deleting` builds, naming `environmentId` and the environment's DELETING state, exactly as CreateEnvironmentConnector and AssociateEipToVlan answer for the identical window.

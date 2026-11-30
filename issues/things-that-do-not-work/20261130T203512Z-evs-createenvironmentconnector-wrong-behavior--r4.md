Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# CreateEnvironmentConnector mints a connector on an environment whose deletion has already been accepted, skipping the DELETING gate its sibling applies

_Filed: 2026-11-30T20:35:12Z_
_Operation: CreateEnvironmentConnector | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every handler of this crate that acts on an environment resolves it through `live_environment_in_region*`, which deliberately still resolves a record in `DELETING` ("A record that is only on its way out (DELETING) is still addressed"). The handlers that go on to CHANGE the environment's resources therefore carry a second, explicit gate on that state — `AssociateEipToVlan` refuses `STATE_DELETING` with its modelled `ValidationException`, and its comment states the gate as a rule shared with `CreateEnvironmentHost`'s "an environment that is not deployed" refusal.

`CreateEnvironmentConnector` never looks at `environment.state` at all. After resolving the environment it checks only whether the requested `type` is occupied, so a create addressed to an environment whose deletion this service has ALREADY accepted succeeds whenever that type is free (no connector of that type, or the only one has settled to `DELETED`). The handler then:

* advances the store's shared id seed (`state.mint_connector_id()`) for a connector that can never become usable,
* inserts a `CREATING` record with a pending move to `ACTIVE`,
* re-stamps the DELETING environment's `modifiedAt` through `note_child_change`, and
* answers HTTP 200 reporting that `CREATING` connector as the connector it created.

The record is then force-killed without ever reaching `ACTIVE`: when the environment's own deletion comes due, `finish_dependent_deletions` drives every connector to `DELETED`, which is exactly the case its doc names ("a record that reached the environment while its deletion was already in flight"). So the caller is handed a 200 and a `connectorId` for a connector the service has already decided cannot exist — the same outcome the crate refuses to produce for an Elastic IP association on the same environment in the same state, and the same "reports a connector that never comes to exist" failure the handler's own idempotent branch is written to avoid five lines earlier.

## Evidence

The sibling gate, with the rule stated as a shared one — services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/associate_eip_to_vlan.rs:249-273:
```
        // An association is "An Elastic IP address association with the elastic network
        // interface in the VLAN subnet" (`EipAssociation` doc), and "environment deletion
        // also deletes the associated Amazon EVS VLAN subnets" (`DeleteEnvironment` doc):
        // an environment whose deletion has been ACCEPTED has no VLAN subnet left to
        // associate an address into ... An environment that has already reached DELETED is
        // not found at all (above); this is the same rule for the one that is on its way
        // there, reported with the client error that fits a resource the service does hold
        // in a state the operation cannot be carried out in — the reading
        // `CreateEnvironmentHost` takes of an environment that is not deployed.
        if environment.state == crate::state::STATE_DELETING {
            return Err(AssociateEipToVlanErrorModeled::ValidationException(
```

The other half of that same "rule" — src/ops/create_environment_host.rs:295-305:
```
        // "This action can only be used after the Amazon EVS environment is deployed."
        if environment.state != crate::state::STATE_CREATED {
            failures.push(crate::state::field_failure(
                "environmentId",
                &format!(
                    "names an environment whose state is {}; a host can only be added after \
                     the environment is deployed",
```

The handler that skips it — src/ops/create_environment_connector.rs:291-303 resolves the environment and goes straight to the type check, with no `environment.state` test anywhere in `handle`:
```
        let environment = state
            .live_environment_in_region(&region, &input.environment_id)
            .ok_or_else(|| { ... })?;
        let environment_id = environment.environment_id.clone();

        // "You can create only one connector of each type per environment": ...
        if let Some(existing) = crate::state::live_connector_of_type(environment, &input.r#type) {
```
and then mints and stores — src/ops/create_environment_connector.rs:369-412:
```
        let connector_id = state.mint_connector_id();
        ...
        environment.note_child_change(created_at_ms);
        state.note_transition_due(due_at);
```

That `live_environment_in_region` deliberately admits `DELETING` — src/ops/delete_environment.rs:201-202: "A record that is only on its way out (DELETING) is still addressed, which is what the `@idempotent` repeat below reports."

And the store already knows this create reaches a dying environment — src/state.rs:1964-1972:
```
    /// Finish the deletion of every resource that belongs to this environment, as the
    /// environment's own deletion coming due does to it: a `DELETED` environment holds
    /// no live connector and no tracking entitlement at all.
    ///
    /// The terminal half of [`Self::start_dependent_deletions`], and what makes that
    /// rule hold for a record that reached the environment while its deletion was
    /// already in flight.
    pub fn finish_dependent_deletions(&mut self, settled_at_ms: i64) {
```
and src/state.rs:2227-2232 on the stamp this create moves: "the child records are part of the environment, so every accepted mutation of one is a modification of the environment itself ... A call that changes nothing (an idempotent repeat, or a refused request) must not reach here".

Test coverage: tests/all/connector_create_while_deleting.rs exercises a create during the environment's deletion ONLY for a type the dying connector still occupies — `a_create_for_a_type_whose_connector_the_environments_deletion_is_tearing_down_is_refused` (lines 349-412) always creates `"VCENTER"` after having created a VCENTER connector, so the refusal it observes comes from the type-is-taken branch, not from the environment's state. No test in tests/all/ creates a connector of a FREE type against a `DELETING` environment (tests/all/environment_deletion_cascade.rs only reads the cascade back), so adding the sibling's state gate leaves every existing assertion intact.

## Steps to Reproduce

1. Create an environment with an installed vcfVersion (e.g. VCF-5.2.2) and let its CREATING -> CREATED transition settle.
2. Call DeleteEnvironment for it: 200, and GetEnvironment reports environmentState DELETING (the move to DELETED is owed ~500 ms later). The environment holds no connector of type SDDC_MANAGER.
3. Inside that window call CreateEnvironmentConnector with {environmentId: <env>, type: "SDDC_MANAGER", applianceFqdn: "sddc-manager.evs.example.com", secretIdentifier: <a secret storing apiKey>}.
4. It answers HTTP 200 with a freshly minted connectorId in state CREATING, on an environment the service has already agreed to destroy. Compare AssociateEipToVlan on the same environment in the same state, which answers 400 ValidationException naming environmentId.
5. Call ListEnvironmentConnectors: the new CREATING connector is stored. Call GetEnvironment: modifiedAt has moved because of the create (note_child_change).
6. Let the environment's deletion come due: finish_dependent_deletions forces the new connector straight to DELETED, so it never reaches ACTIVE and every follow-up (UpdateEnvironmentConnector, CreateEntitlement) answers ResourceNotFoundException for the connectorId the create reported as created.

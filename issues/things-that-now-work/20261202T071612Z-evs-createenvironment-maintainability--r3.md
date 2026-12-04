Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# The "materialise one ESX host into a stored environment" sequence is written out twice — once in CreateEnvironment's add_requested_hosts and once in CreateEnvironmentHost

_Filed: 2026-12-02T07:16:12Z_
_Operation: CreateEnvironment | Class: maintainability_

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Adding one ESX host to a stored environment is a fixed five-step computation in this crate: take the next free addresses out of the environment's own `vmkManagement` VLAN subnet, launch the EC2 bare metal instance the host IS with a nine-field `HostLaunch`, build the `StoredHost::creating` record with the owed `PendingStatus`, `insert_host` it, and note the owed transition. That sequence is implemented TWICE in this crate's own code — once in `create_environment.rs::add_requested_hosts` for the `hosts` a create materialises, and once in the body of `CreateEnvironmentHost::handle` for the single host it adds — rather than single-homed the way this crate single-homes its other shared multi-step rules (the environment-scoped list two-step, the Elastic IP removal step, the page-token resolve step, the finished-record purge).

The crate itself states that the two paths implement ONE rule, so the copies are expected to agree; being two copies, they can drift. The drift is not hypothetical: `HostLaunch` carries nine fields built field-by-field in both places, so a fact added to a host's launch has to be added in both or the hosts of a created environment stop being the same kind of record as hosts added afterwards (exactly what happened when `placementGroupId`/`dedicatedHostId` had to reach the instance — see the fixed issue 20261119T093627Z-evs-createenvironmenthost-event-propagation--r2, which must touch both copies).

The fix is to state the step once (a `state`-level helper, or one function this crate's two host-adding paths both call) and have both paths call it. Every response and every existing test stays unchanged: the esxVersion source stays per-path (the request's or the default for CreateEnvironmentHost, the VCF version's default for a create, which the docs quoted in each path require), and so do the per-path re-stamp/summary steps.

## Evidence

Copy 1 — `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment_host.rs`:
```
387:        let addresses = environment.next_host_ips();
416:        let pending = crate::state::PendingStatus::starting_now(crate::state::HOST_CREATED);
428:        let ec2 = environment.vmk_management_vlan().and_then(|vlan| {
429:            crate::state::ec2_resources::launch_host_instance(
430:                &*self.engine,
431:                crate::state::ec2_resources::HostLaunch {
432:                    region: &region,
433:                    instance_type: &input.host.instance_type,
434:                    key_name: &input.host.key_name,
435:                    management_ip: &addresses.management,
438:                    standby_ips: &addresses.secondary,
439:                    management_subnet_id: &vlan.subnet_id,
440:                    service_access_subnet_id: &environment.service_access_subnet_id,
444:                    placement_group_id: input.host.placement_group_id.as_deref(),
445:                    dedicated_host_id: input.host.dedicated_host_id.as_deref(),
...
460:        let host = crate::state::StoredHost::creating(
461:            &input.host,
462:            addresses,
463:            esx_version,
464:            created_at_ms,
465:            ec2,
466:            pending,
467:        );
475:        environment.insert_host(host);
481:        state.note_transition_due(due_at);
```

Copy 2 — `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment.rs`:
```
1068:        let Some(management_subnet_id) = environment
1069:            .vmk_management_vlan()
1070:            .map(|vlan| vlan.subnet_id.clone())
1073:        else { break };
1074:        let Some(addresses) = environment.next_host_ips() else { break };
1081:        let ec2 = crate::state::ec2_resources::launch_host_instance(
1082:            engine,
1083:            crate::state::ec2_resources::HostLaunch {
1084:                region: &region,
1085:                instance_type: &host.instance_type,
1086:                key_name: &host.key_name,
1087:                management_ip: &addresses.management,
1090:                standby_ips: &addresses.secondary,
1091:                management_subnet_id: &management_subnet_id,
1092:                service_access_subnet_id: &service_access_subnet_id,
1095:                placement_group_id: host.placement_group_id.as_deref(),
1096:                dedicated_host_id: host.dedicated_host_id.as_deref(),
...
1101:        let pending = crate::state::PendingStatus::starting_now(crate::state::HOST_CREATED);
1102:        transitions_due.push(pending.due_at);
1103:        environment.insert_host(crate::state::StoredHost::creating(
1104:            host,
1106:            esx_version.clone(),
1107:            created_at_ms,
1108:            ec2,
1109:            pending,
1110:        ));
```

The crate's own statement that these are ONE rule, `create_environment.rs:1025-1027`:
```
/// host IS. Every part of that is the rule `CreateEnvironmentHost` follows for the single
/// host it adds, through the same state constructor and the same EC2 writer, so a host of
/// a created environment and a host added afterwards are one kind of record.
```

and the suite that pins it, `tests/all/created_environment_hosts.rs:7-10`:
```
//! it quotes): `hosts` is "The ESX hosts to add to the environment" and "When you specify
//! any other VCF version, Amazon EVS installs and configures VCF for you" — so a create
//! that carries hosts MATERIALISES them as hosts of the environment it mints, exactly as
//! `CreateEnvironmentHost` materialises the one host it adds:
```

Test coverage that must stay unchanged by the de-duplication: `tests/all/created_environment_hosts.rs` (the create path), `tests/all/hosts.rs`, `tests/all/host_ec2_instances.rs`, `tests/all/host_network_interfaces.rs`, `tests/all/host_placement_references.rs`, `tests/all/host_key_pair_references.rs` (the CreateEnvironmentHost path) and `tests/all/child_record_create_stamp.rs`.

## Steps to Reproduce

1. Read `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment_host.rs:387-481` — the address allocation, the nine-field `HostLaunch`, `StoredHost::creating`, `insert_host` and `note_transition_due` for the single host.
2. Read `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment.rs:1034-1112` (`add_requested_hosts`) — the same five steps and the same nine `HostLaunch` fields, written out a second time.
3. Note `create_environment.rs:1025-1027`, where the crate states that "Every part of that is the rule `CreateEnvironmentHost` follows for the single host it adds" — one rule, two copies, so a change to a host's launch or stored record has to be made twice.
4. Confirm the drift risk against the fixed issue 20261119T093627Z-evs-createenvironmenthost-event-propagation--r2 (placement references reaching the EC2 instance), which had to be applied in both copies.

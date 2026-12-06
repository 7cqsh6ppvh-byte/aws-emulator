Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8

# A DELETED host is still listed reporting the networkInterfaces ids its own deletion removed from the account's EC2 store

_Filed: 2026-12-06T22:36:02Z_
_Operation: ListEnvironmentHosts | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteEnvironmentHost` keeps the host record after it settles to `DELETED` (the retention rule on `MAX_HOSTS_PER_ENVIRONMENT`), and `ListEnvironmentHosts` reports every record of `environment.hosts` with no state filter, so a settled, DELETED host keeps appearing in the listing. `StoredHost::to_wire` then reports that record's `networkInterfaces` unconditionally — the two `eni-` ids EC2 minted for the host at creation.

But this crate's own deletion path makes those ids stop naming anything: `terminate_host_instance` terminates the instance the host IS, and the host's ENIs were launched with `delete_on_termination: true` precisely so that "nothing outlives the instance an ESX host IS". Once the termination settles, Amazon EC2 removes both interface records, which is exactly what this crate's own test waits for. From that instant on, `ListEnvironmentHosts` (and the idempotent repeat of `DeleteEnvironmentHost`) hands a client two `networkInterfaceId`s that `DescribeNetworkInterfaces` refuses with `InvalidNetworkInterfaceID.NotFound` — breaking the rule this crate's test module states at file scope for exactly these ids.

Second observable consequence of the same retained record: `next_host_ips` frees a DELETED host's addresses for the next host ("a host that has reached the terminal `DELETED` state is gone, its interfaces with it, so every address it used is free for the next host"), while the DELETED record keeps reporting `ipAddress` — so after one delete-then-create cycle one `ListEnvironmentHosts` page reports two hosts carrying the SAME `ipAddress`.

## Evidence

The rule this crate states for exactly these ids — services/service-com-amazonaws-evs-amazonelasticvmwareservice/tests/all/host_network_interfaces.rs:6-7:
```
//! The rule under test: an id this service reports for a resource it created in another
//! service's store names a record that store holds.
```

The same test file proving a deleted host's ENIs stop being held — tests/all/host_network_interfaces.rs:402-403 and :433-437:
```
    // A host's own interfaces, by contrast, resolve — and stop resolving once the host,
    // and so the instance they are attached to, is gone.
...
        assert!(
            Instant::now() < deadline,
            "a deleted host's ENIs must stop being held by the account; {still_held:?} still \
             resolve; last read {last}"
        );
```
(that loop only re-reads the ids it captured BEFORE the delete; it never re-reads the host from Amazon EVS afterwards, so nothing pins the EVS side.)

The crate's own statement that the interfaces do not outlive the instance — src/state/ec2_resources.rs:919-921 and :958:
```
    // Each is deleted with the instance it belongs to, because an ESX host's interfaces are
    // the host's: nothing outlives the instance an ESX host IS
    // ([`terminate_host_instance`]).
...
            delete_on_termination: true,
```

The record that keeps reporting them anyway — src/state.rs:1368-1374 and :1388-1395:
```
    /// This host as the modelled `Host` shape.
    ///
    /// `ec2InstanceId` and `networkInterfaces` are reported from the EC2 resources the
    /// host's creation launched ([`Self::ec2`]) — the instance id the account's own
    /// Amazon EC2 store minted, and the ENIs attached to it — so a caller can look the
    /// host's instance up in EC2 with the id reported here.
...
            network_interfaces: self.ec2.as_ref().map(|ec2| {
                ec2.network_interface_ids
                    .iter()
                    .map(|network_interface_id| NetworkInterface {
                        network_interface_id: Some(network_interface_id.clone()),
                    })
                    .collect()
            }),
```
Nothing on that path is gated on `self.state` / `is_finished()`.

The listing that reports the DELETED record — src/ops/list_environment_hosts.rs:219-232:
```
        let mut matching = environment
            .hosts
            .iter()
            .filter(|(host_name, _)| {
                start_at
                    .as_deref()
                    .is_none_or(|cursor| host_name.as_str() >= cursor)
            })
            .map(|(_, host)| host);
        let environment_hosts: Vec<Host> = matching
            .by_ref()
            .take(page_size)
            .map(crate::state::StoredHost::to_wire)
            .collect();
```

That the DELETED host really is listed is pinned by tests/all/host_deletion.rs:252-267:
```
        // The move to the terminal DELETED state the clock owes the host then comes due.
        settle(&router);
        let after = listed_hosts(&router, &environment).await;
        for (name, host) in &after {
            let expected = if name == target_name {
                "DELETED"
```

The address-reuse justification behind the second symptom — src/state.rs:2158-2161:
```
    /// An address is held by the hosts that still OCCUPY the environment
    /// ([`Self::live_hosts`], each through [`StoredHost::held_addresses`]): a host that
    /// has reached the terminal `DELETED` state is gone, its interfaces with it, so every
    /// address it used is free for the next host — the record is kept for reporting only.
```

Test coverage: tests/all/host_network_interfaces.rs asserts the EC2 side of the delete only; tests/all/host_deletion.rs asserts `hostState`, `modifiedAt` and name reuse for a DELETED host but never its `networkInterfaces` or `ipAddress`. No test asserts what a DELETED host reports for those two members, so the defect is uncovered.

## Steps to Reproduce

1. Mount Amazon EVS and Amazon EC2 on one shared engine (as tests/all/host_network_interfaces.rs does), register a VPC/subnet and an SSH key pair, grant Premium Support, and CreateEnvironment with a VCF version that installs VCF; poll until the environment is CREATED.
2. CreateEnvironmentHost with hostName `esx-1`; note the two `networkInterfaces[].networkInterfaceId` values and the `ipAddress` it reports, and confirm `DescribeNetworkInterfaces` answers 200 for both ids.
3. DeleteEnvironmentHost for `esx-1`, then let the clock settle so the host reaches `DELETED` and the EC2 instance reaches `terminated` (EC2 then removes both interfaces with `delete_on_termination: true`).
4. Call `DescribeNetworkInterfaces` for the two captured ids: both are now refused with `InvalidNetworkInterfaceID.NotFound`.
5. Call `ListEnvironmentHosts` for the environment: the `esx-1` entry is still reported (hostState `DELETED`) and still carries those same two `networkInterfaceId`s — ids the account holds no record for, contradicting the rule quoted at tests/all/host_network_interfaces.rs:6-7. The idempotent repeat of DeleteEnvironmentHost reports the same record.
6. CreateEnvironmentHost with a different hostName `esx-2`: it is handed the address `esx-1` released, so one `ListEnvironmentHosts` page now reports two hosts with the same `ipAddress`.

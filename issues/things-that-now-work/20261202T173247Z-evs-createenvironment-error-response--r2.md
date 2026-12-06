Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: b82e1968a55a3546fca1647f5207d4ce6f649bbf

# A multi-zone vpcId suppresses the VLAN-block, security-group and network-ACL clauses, although the gate's own stated reason covers only a VPC that does not exist or is taken

_Filed: 2026-12-02T17:32:47Z_
_Operation: CreateEnvironment | Class: error-response_

> _Note: this issue was identified against the code base at commit `b82e1968a55a3546fca1647f5207d4ce6f649bbf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateEnvironment` collects every request-level precondition failure into one aggregated `ValidationException` so a caller can correct all of them in one round trip — its own words. Three of those checks (the VLAN subnet blocks against the VPC's CIDR and its existing subnets, the service-access security groups, and the HCX network ACL) are run only behind a gate `vpc_refused`, which is computed as "any collected failure whose `name` is `vpcId`". The comment directly above that gate states the reason for it and enumerates exactly two cases: the `vpcId` "names no VPC, or it carries another environment" — in both of which there is genuinely no VPC to judge the other members against.

A THIRD clause now carries the member name `vpcId`: the single-Availability-Zone requirement, added in `ec2_resources::network_failures`, whose clause is built with `field_failure_stated("vpcId", …)`. That case is not one the gate's reason covers: the VPC EXISTS, the account's EC2 store holds its CIDR blocks, its subnets, its security groups and its network ACLs, and all three skipped checks read exactly those. So a request that names a VPC whose subnets span two zones AND, say, a VLAN CIDR block outside that VPC's address space (or a security group of another VPC, or an `initialVlans.hcxNetworkAclId` the account does not hold) is refused naming only `vpcId`; the caller moves its subnets into one zone, retries, and only then learns about the other members — the second round trip the handler says it exists to avoid.

Note that the suppressed clauses name DIFFERENT members than `vpcId` (`initialVlans.*`, `serviceAccessSecurityGroups.securityGroups[i]`, `initialVlans.hcxNetworkAclId`), so the gate's secondary rule ("only for the members no clause above already refuses, so one member draws one clause") does not account for them either. The sibling clause produced by the same `network_failures` call, `serviceAccessSubnetId`, is NOT gated and is reported beside the zone clause — which is the behaviour the existing suite asserts for a two-zone VPC.

The fix is the gate's condition, not the single-zone check: a VPC the store holds is a VPC those three checks can be judged against, however many zones its subnets are in.

## Evidence

The rule the handler states for itself — `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment.rs:427-430`:
```
        // Every request-level precondition, evaluated before anything is minted. They
        // are all collected rather than short-circuited: AWS reports a request's
        // failed preconditions together, so a caller can correct them in one round
        // trip instead of one refusal at a time.
```

The gate and the reason given for it — `src/ops/create_environment.rs:681-688`:
```
        // Judged only when there IS a VPC this environment can be deployed into: a
        // `vpcId` already refused (it names no VPC, or it carries another environment)
        // leaves nothing to place the blocks in, so the refusal names only the VPC —
        // exactly as an unresolved VPC leaves no VPC to judge the service access subnet
        // against. And only for the members no clause above already refuses, so one
        // member draws one clause.
        let vpc_refused = failures.iter().any(|failure| failure.name == "vpcId");
        if !vpc_refused {
```
and the three checks that block encloses: `vlan_placement_failures` (`src/ops/create_environment.rs:701-705`), `security_group_failures` (`:739-743`) and `network_acl_failures` (`:766-770`), the last two of which the handler itself says are judged "only once there IS a VPC to judge membership against" (`:713-714`, `:752`).

The third `vpcId`-named clause the gate's reason does not cover — `src/state/ec2_resources.rs:149-151`:
```
pub fn multi_zone_vpc_clause(vpc_id: &str, zones: &[String]) -> ValidationExceptionField {
    super::field_failure_stated(
        "vpcId",
```
raised for a VPC the store DOES hold — `src/state/ec2_resources.rs:226-233`:
```
    if !store.vpcs.contains_key(vpc_id) {
        return vec![invalid_vpc_clause(vpc_id)];
    }
    let mut failures = Vec::new();
    let zones = vpc_subnet_zones(&store, vpc_id);
    if zones.len() > 1 {
        failures.push(multi_zone_vpc_clause(vpc_id, &zones));
    }
```

That aggregation across members is what the existing suite expects in exactly this case — `tests/all/vpc_single_availability_zone.rs:195-202`:
```
        Row {
            // Two preconditions of the same request broken at once, reported together.
            case: "a two-zone VPC whose service access subnet belongs to another VPC",
            zones: &["us-west-2a", "us-west-2b"],
            other_vpc_zones: &["us-west-2d"],
            service_access_elsewhere: true,
            expected: &["serviceAccessSubnetId", "vpcId"],
        },
```
and no row of that suite pins the suppression, because every row deliberately keeps the VLAN blocks clear of its subnets — `tests/all/vpc_single_availability_zone.rs:103-108`:
```
/// The block of the `index`th subnet a row registers, high in its VPC's range and so clear
/// of every VLAN block [`vlans_with_prefix`] hands the environment.
fn subnet_cidr(vpc_cidr: &str, index: usize) -> String {
```
The VLAN-block, security-group and network-ACL clauses are owned by `tests/all/create_environment_network_membership.rs`, whose VPCs are single-zone, so neither suite exercises the combination.

## Steps to Reproduce

1. Create a VPC (EC2 `CreateVpc`, CIDR 10.0.0.0/16) and two subnets of it in two different Availability Zones (us-west-2a and us-west-2b), the way tests/all/vpc_single_availability_zone.rs does.
2. Call CreateEnvironment naming that `vpcId`, one of those subnets as `serviceAccessSubnetId`, and `initialVlans` whose `vmkManagement.cidr` is a block OUTSIDE the VPC's address space (for example 192.168.0.0/28), plus a `serviceAccessSecurityGroups.securityGroups` entry naming a group the account does not hold and an `initialVlans.hcxNetworkAclId` of an ACL the account does not hold.
3. Observed: HTTP 400 ValidationException whose `fieldList` names only `vpcId` (the two-zone clause). The out-of-VPC VLAN block, the unknown security group and the unknown network ACL draw no clause, because `vpc_refused` is true (create_environment.rs:687).
4. Move the second subnet into us-west-2a and repeat the same request: the refusal now names `initialVlans.vmkManagement`, `serviceAccessSecurityGroups.securityGroups[0]` and `initialVlans.hcxNetworkAclId` — the failures the first refusal withheld, so the caller needed two round trips.
5. Expected per create_environment.rs:427-430 and the gate's own stated reason at :681-686 (which covers only a VPC that does not exist or already carries an environment): a VPC the store holds is judged against, so all four clauses are reported together.

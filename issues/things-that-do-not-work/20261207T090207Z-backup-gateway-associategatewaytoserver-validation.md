Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: dc23636aac544c6fcb9ae9b3309f442096626896

# Two single-ARN region-scope censuses claim to span every such operation while each omits a different one (AssociateGatewayToServer, PutBandwidthRateLimitSchedule)

_Filed: 2026-12-07T09:02:07Z_
_Operation: AssociateGatewayToServer | Class: validation_

> _Note: this issue was identified against the code base at commit `dc23636aac544c6fcb9ae9b3309f442096626896`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The region/resource-type scope of a single ARN is decided in one place (`crate::state::resolve_resource_arn`) and this crate carries several test censuses of the operations that rule covers. Two of them state a completeness claim their own table does not keep, and they do not drift the same way:

1. `tests/all/region_scope_is_an_arn_validation_fault.rs` introduces its `rows()` table with "Every operation of this service that takes one of its resource ARNs, over all three resource kinds — including both ARN members of `AssociateGatewayToServer`, each crossed with an ARN of the owner's region while the other end is a record the refusing region really holds, so the row is about the member and not about the pair." The table under that sentence holds 19 rows and contains NO `AssociateGatewayToServer` row at all — neither of the two member-rows the sentence describes exists. (The file reaches that operation only in later, narrower tests: one cross-region `ServerArn` case at `:603-621` and the wrong-resource-type cases at `:729-738`; the paired per-member rows the sentence promises are not among the `rows()` the suite drives.)

2. The sibling suite `tests/all/region_scope_refusal_is_the_operations_own.rs` introduces its own table with "Every operation of this service that resolves a single ARN, paired with the refusal it states" — and `PutBandwidthRateLimitSchedule` appears nowhere in that file, although its handler resolves one `GatewayArn` through the same gate and answers the same `MissingResource::Gateway` refusal every other gateway operation answers. So the one operation that suite omits is a different one from the operation the first suite omits.

The behaviour is correct today; what is wrong is the two completeness claims. A maintainer who trusts either sentence cannot tell from it which table has to grow when the gate or the refusal changes, and this crate already holds a complete census of the same class (`tests/all/regional_single_resource_scope.rs`) plus a complete per-gateway-ARN one (`tests/all/gateway_arn_refusal_depends_on_what_it_names.rs`), so the two overclaiming sentences are the stale halves: each should either grow the missing rows or state what its table really spans and point at the complete census.

## Evidence

The claim and the table that does not keep it — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/tests/all/region_scope_is_an_arn_validation_fault.rs:186-195`:
```
/// Every operation of this service that takes one of its resource ARNs, over all three
/// resource kinds — including both ARN members of `AssociateGatewayToServer`, each crossed
/// with an ARN of the owner's region while the other end is a record the refusing region
/// really holds, so the row is about the member and not about the pair.
...
fn rows() -> Vec<Row> {
```
The rows under it (`:197-317`) name `GetGateway` (:199), `DeleteGateway` (:204), `UpdateGatewayInformation` (:209), `UpdateGatewaySoftwareNow` (:216), `PutMaintenanceStartTime` (:221), `GetBandwidthRateLimitSchedule` (:226), `PutBandwidthRateLimitSchedule` (:231), `DisassociateGatewayFromServer` (:248), `UntagResource` (:253), `GetHypervisor` (:258), `UpdateHypervisor` (:263), `DeleteHypervisor` (:268), `GetHypervisorPropertyMappings` (:273), `PutHypervisorPropertyMappings` (:278), `StartVirtualMachinesMetadataSync` (:289), `TagResource` (:294), `GetVirtualMachine` (:304), `ListTagsForResource` (:309), `TestHypervisorConfiguration` (:314) — and no `AssociateGatewayToServer`; `grep -n 'operation: "Associate' tests/all/region_scope_is_an_arn_validation_fault.rs` returns nothing (the only `Associate` hits are `:429`, `:606`, `:738`, none of them a `Row`).

The sibling claim, with a different hole — `tests/all/region_scope_refusal_is_the_operations_own.rs:166-174`:
```
/// Every operation of this service that resolves a single ARN, paired with the refusal it
/// states — the three missing-resource refusals for the operations that resolve the ARN,
/// and each gated operation's own.
...
fn rows() -> Vec<Row> {
```
Its rows (`:175-306`) name `GetGateway`, `DeleteGateway`, `UpdateGatewayInformation`, `UpdateGatewaySoftwareNow`, `PutMaintenanceStartTime`, `GetBandwidthRateLimitSchedule`, `AssociateGatewayToServer` (:216), `DisassociateGatewayFromServer`, `UntagResource`, `GetHypervisor`, `UpdateHypervisor`, `DeleteHypervisor`, `GetHypervisorPropertyMappings`, `PutHypervisorPropertyMappings`, `TagResource`, `GetVirtualMachine`, `ListTagsForResource`, `StartVirtualMachinesMetadataSync`, `TestHypervisorConfiguration` — and `grep -n 'PutBandwidth' tests/all/region_scope_refusal_is_the_operations_own.rs` returns NO match anywhere in the file.

That both omitted operations really are of the class: `src/ops/associate_gateway_to_server.rs:195-205` resolves BOTH members through the shared gate —
```
        for (arn, kind) in [
            (&input.gateway_arn, crate::state::MintedResource::Gateway),
            (&input.server_arn, crate::state::MintedResource::Hypervisor),
        ] {
            crate::state::resolve_resource_arn(
                arn,
                &[kind],
                ctx.parts(),
                AssociateGatewayToServerErrorModeled::ValidationException,
            )?;
        }
```
and `src/ops/put_bandwidth_rate_limit_schedule.rs:239-244` / `:261-263` resolves its single `GatewayArn` through the same gate and answers the shared missing-gateway refusal —
```
        crate::state::resolve_resource_arn(
            &gateway_arn,
            &[crate::state::MintedResource::Gateway],
            ctx.parts(),
            PutBandwidthRateLimitScheduleErrorModeled::ValidationException,
        )?;
...
            return Err(crate::state::MissingResource::Gateway.refusal(
                PutBandwidthRateLimitScheduleErrorModeled::ResourceNotFoundException,
            ));
```

The complete census of the same class, carrying the identical sentence — `tests/all/regional_single_resource_scope.rs:145`:
```
/// Every operation of this service that resolves a single ARN.
```
whose rows include `PutBandwidthRateLimitSchedule` (:184) and `AssociateGatewayToServer` (:204); the per-gateway-ARN census `tests/all/gateway_arn_refusal_depends_on_what_it_names.rs:117-164` likewise lists both (`PutBandwidthRateLimitSchedule` :139, `AssociateGatewayToServer` :148).

The rule all of them are censuses of, stated once in the store — `src/state.rs:3646-3647`:
```
/// How EVERY operation of this service refuses an `arn` that does not identify a resource
/// of one of `kinds` at THIS endpoint, and the kind it names where it does.
```

## Steps to Reproduce

1. Open `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/tests/all/region_scope_is_an_arn_validation_fault.rs:186-194` and read the census sentence: it promises rows for "both ARN members of `AssociateGatewayToServer`, each crossed with an ARN of the owner's region while the other end is a record the refusing region really holds".
2. Read the `fn rows()` table under it (`:195-318`): 19 rows, none of them `AssociateGatewayToServer`. Confirm with `grep -n 'operation: "Associate' tests/all/region_scope_is_an_arn_validation_fault.rs` — no match.
3. Open the sibling `tests/all/region_scope_refusal_is_the_operations_own.rs:166-168` and read "Every operation of this service that resolves a single ARN, paired with the refusal it states".
4. Run `grep -n 'PutBandwidth' tests/all/region_scope_refusal_is_the_operations_own.rs` — no match: the operation is absent from that suite entirely, so the table omits a different operation from the one the first suite omits.
5. Confirm both omitted operations belong to the class: `src/ops/put_bandwidth_rate_limit_schedule.rs:239-244` and `src/ops/associate_gateway_to_server.rs:195-205` both call `crate::state::resolve_resource_arn(..)`, the single place `src/state.rs:3646-3647` documents as how EVERY operation refuses an out-of-scope ARN.
6. Compare with the complete censuses carrying the same sentence — `tests/all/regional_single_resource_scope.rs:145` (rows at :184 and :204) and `tests/all/gateway_arn_refusal_depends_on_what_it_names.rs:117` (rows at :139 and :148) — and conclude the two sentences above overstate their tables: one sentence over four tables of three different widths, with nothing saying which is the authority.

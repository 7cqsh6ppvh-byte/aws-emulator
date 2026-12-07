Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: 6e1af11277d10d1e9dcc5c15e707f75e27e20977

# The single-ARN scope census in single_arn_scope_has_one_gate.rs claims to span every operation that resolves one ARN, but holds 3 of the 19 this service has

_Filed: 2026-12-07T00:01:47Z_
_Operation: DeleteGateway | Class: validation_

> _Note: this issue was identified against the code base at commit `6e1af11277d10d1e9dcc5c15e707f75e27e20977`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The region/resource-type scope of a single ARN is decided in one place (`crate::state::resolve_resource_arn`) and refused as `ValidationException` / `InvalidResourceARN`, and this crate carries two censuses of the operations that rule covers.

One of them is wrong. `tests/all/single_arn_scope_has_one_gate.rs` introduces its `CASES` table with "Every operation of this service that resolves a single ARN through the shared gate, plus BOTH ARN members of the one operation that resolves two" — and the table under that sentence holds five entries naming only THREE operations (`GetGateway`, `DisassociateGatewayFromServer`, `GetHypervisor`) plus the two ARN members of `AssociateGatewayToServer`. The service has sixteen more operations that resolve a single ARN through that very gate: `DeleteGateway`, `UpdateGatewayInformation`, `UpdateGatewaySoftwareNow`, `PutMaintenanceStartTime`, `PutBandwidthRateLimitSchedule`, `GetBandwidthRateLimitSchedule`, `TestHypervisorConfiguration`, `UpdateHypervisor`, `DeleteHypervisor`, `StartVirtualMachinesMetadataSync`, `PutHypervisorPropertyMappings`, `GetHypervisorPropertyMappings`, `GetVirtualMachine`, `TagResource`, `UntagResource`, `ListTagsForResource`.

The sibling suite `tests/all/regional_single_resource_scope.rs` carries the IDENTICAL sentence ("Every operation of this service that resolves a single ARN.") over a table that really does span all of them (25 rows, the three tagging operations once per resource kind). So the crate holds two censuses of one class under one sentence, one complete and one three-operation wide, and nothing in either says which is the authority. A reader adding a nineteenth single-ARN operation, or changing how the gate refuses, has no way to tell from the sentence which table has to grow — and the same file's own module doc states the narrower truth ("the operations whose single ARN used to be scoped by the shared gate alone (`GetGateway`, `GetHypervisor`, `DisassociateGatewayFromServer`)"), contradicting the sentence 85 lines below it.

The behaviour is correct today; what is wrong is the completeness claim, which should state what the table really spans (the three operations whose only gate is this one, crossed with the two-ended operation's members) and point at the sibling for the full census.

## Evidence

The overclaiming census and the table under it — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/tests/all/single_arn_scope_has_one_gate.rs:111-145`:
```
/// Every operation of this service that resolves a single ARN through the shared gate,
/// plus BOTH ARN members of the one operation that resolves two: the rule is about the
/// member that carried the ARN, not about how many a request carries.
const CASES: [Case; 5] = [
    Case { operation: "GetGateway", ... },
    Case { operation: "DisassociateGatewayFromServer", ... },
    Case { operation: "GetHypervisor", ... },
    Case { operation: "AssociateGatewayToServer", member: "GatewayArn", ... },
    Case { operation: "AssociateGatewayToServer", member: "ServerArn", ... },
];
```

The same file saying the narrower thing — `:21-27`:
```
//! The table below spans the class the rule generalises over: the operations whose single
//! ARN used to be scoped by the shared gate alone (`GetGateway`, `GetHypervisor`,
//! `DisassociateGatewayFromServer`) crossed with both ARN members of the two-ended
//! `AssociateGatewayToServer`, ...
```

The sibling census carrying the identical sentence over a table that really spans the class — `tests/all/regional_single_resource_scope.rs:145-151`:
```
/// Every operation of this service that resolves a single ARN.
///
/// `TagResource` and `UntagResource` spell the member `ResourceARN` and
/// `ListTagsForResource` spells it `ResourceArn`, as this service's model does; the three
/// take any resource of this service in that one member, so each appears once per resource
/// kind.
fn cases() -> Vec<Case> {
```
whose rows name `GetGateway` (:155), `DeleteGateway` (:160), `UpdateGatewayInformation` (:165), `UpdateGatewaySoftwareNow` (:172), `PutMaintenanceStartTime` (:177), `PutBandwidthRateLimitSchedule` (:184), `GetBandwidthRateLimitSchedule` (:194), `TestHypervisorConfiguration` (:199), `AssociateGatewayToServer` (:204), `DisassociateGatewayFromServer` (:211), `TagResource`/`UntagResource`/`ListTagsForResource` per kind (:216, :226, :231, :272, :282, :287, :297, :307, :312), `GetHypervisor` (:236), `UpdateHypervisor` (:241), `DeleteHypervisor` (:246), `StartVirtualMachinesMetadataSync` (:251), `PutHypervisorPropertyMappings` (:256), `GetHypervisorPropertyMappings` (:267) and `GetVirtualMachine` (:292).

That the omitted operations really do resolve their single ARN through the same gate — e.g. `src/ops/delete_gateway.rs:151-156`:
```
        crate::state::resolve_resource_arn(
            &input.gateway_arn,
            &[crate::state::MintedResource::Gateway],
            ctx.parts(),
            DeleteGatewayErrorModeled::ValidationException,
        )?;
```
and `src/ops/get_virtual_machine.rs:157-162`:
```
        crate::state::resolve_resource_arn(
            &input.resource_arn,
            &[crate::state::MintedResource::VirtualMachine],
            ctx.parts(),
            GetVirtualMachineErrorModeled::ValidationException,
        )?;
```

The rule both censuses are about, stated once in the store — `src/state.rs:3646-3648`:
```
/// How EVERY operation of this service refuses an `arn` that does not identify a resource
/// of one of `kinds` at THIS endpoint, and the kind it names where it does.
```

## Steps to Reproduce

1. Open `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/tests/all/single_arn_scope_has_one_gate.rs:111-113` and read the census sentence: "Every operation of this service that resolves a single ARN through the shared gate, plus BOTH ARN members of the one operation that resolves two".
2. Read the `const CASES: [Case; 5]` table under it (`:114-145`): it names `GetGateway`, `DisassociateGatewayFromServer`, `GetHypervisor` and the two ARN members of `AssociateGatewayToServer` — three operations, not every one.
3. Open `tests/all/regional_single_resource_scope.rs:145` and read the identical sentence "Every operation of this service that resolves a single ARN." over `fn cases()`, whose rows (`:155`-`:312`) name 19 operations including `DeleteGateway`, `GetVirtualMachine`, `UpdateHypervisor` and the three tagging operations once per resource kind.
4. Confirm the omitted operations really pass through the same gate: `src/ops/delete_gateway.rs:151-156` and `src/ops/get_virtual_machine.rs:157-162` both call `crate::state::resolve_resource_arn(..)` exactly as the three census members do.
5. Note that `single_arn_scope_has_one_gate.rs:21-27` already states the narrower truth about its own table, contradicting the sentence at `:111-113`, so the crate holds one sentence over two tables of different width and a reader cannot tell which census must grow when a single-ARN operation is added.

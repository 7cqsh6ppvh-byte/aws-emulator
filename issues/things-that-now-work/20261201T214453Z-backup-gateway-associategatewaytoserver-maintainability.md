Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 051d585a67fa7981d9e875b9afb1b5c38c59c064

# State the region-scope rule once: associate_gateway_to_server re-applies the region filter its caller has already applied through resolve_resource_arn

_Filed: 2026-12-01T21:44:53Z_
_Operation: AssociateGatewayToServer | Class: maintainability_

> _Note: this issue was identified against the code base at commit `051d585a67fa7981d9e875b9afb1b5c38c59c064`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` says the region/resource-type scope of a single-ARN operation is decided in ONE place — `resolve_resource_arn` — and that every operation asks it before touching the store. Every single-ARN store method follows that: `gateway`, `hypervisor`, `remove_gateway`, `remove_hypervisor`, `set_maintenance_start_time`, `set_bandwidth_rate_limit_schedule`, `update_gateway_software_now`, `disassociate_gateway_from_server`, `update_hypervisor`, `set_property_mappings`, `start_metadata_sync` all take the ARN alone and leave the region question to the handler's gate.

`associate_gateway_to_server` is the single exception: it takes a `region` parameter and re-applies `arn_is_in_region` to both ARNs. Its only caller, `AssociateGatewayToServer::handle`, has already run `resolve_resource_arn` over both `GatewayArn` and `ServerArn` with the very same `ctx.parts()`, and then derives `region` from `request_region(ctx.parts())` — the same value `arn_is_in_request_region` compares against — so both store-side `arn_is_in_region` tests are always true by the time they run. The region-scope rule is therefore written twice in this crate, and the second copy is unreachable: it can silently stop agreeing with `resolve_resource_arn` (which also normalises the region through `arn_region`) without any test noticing, because no test can reach it.

The fix is to drop the `region` parameter and the two `arn_is_in_region` tests from `associate_gateway_to_server`, leaving the handler's `resolve_resource_arn` as the one place the rule lives — exactly as every sibling store method already does. No response and no existing test changes: the handler's gate already refuses every out-of-region ARN with `ValidationException`/`InvalidResourceARN` before the store is called.

## Evidence

The crate's own statement that the rule lives in one place — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:103-111`:
```
//! That scope is not the listings' alone: an operation that takes
//! ONE of this service's resource ARNs acts only on the records of the region ITS request
//! was addressed to ([`arn_is_in_request_region`]), and only on resources of the KIND the
//! member that carried the ARN names. An ARN failing either — another region's segment, or
//! a resource type the member does not name — identifies no resource at THIS endpoint, so
//! it is refused as a fault in the resource IDENTIFIER: the common `ValidationException`
//! with [`INVALID_RESOURCE_ARN`] and the sentence for the way it failed
//! ([`INVALID_RESOURCE_ARN_MESSAGE`], [`UNEXPECTED_RESOURCE_TYPE_MESSAGE`]), composed in one
//! place ([`resolve_resource_arn`]), with nothing read and nothing written
```

Copy one — `src/state.rs:3614-3616` (inside `resolve_resource_arn`):
```
    if !arn_is_in_request_region(arn, parts) {
        return Err(refusal(INVALID_RESOURCE_ARN_MESSAGE));
    }
```

Copy two — `src/state.rs:2231-2244`:
```
    pub fn associate_gateway_to_server(
        &mut self,
        gateway_arn: &str,
        server_arn: &str,
        region: &str,
    ) -> Result<StoredGateway, AssociationRefusal> {
        if !(arn_is_in_region(gateway_arn, region) && self.gateways.contains_key(gateway_arn)) {
            return Err(AssociationRefusal::NoSuchGateway);
        }
        let server = self
            .hypervisors
            .get(server_arn)
            .filter(|_| arn_is_in_region(server_arn, region))
            .ok_or(AssociationRefusal::NoSuchServer)?;
```

The one caller, which has already applied copy one to BOTH ARNs with the same request parts before deriving the very same region — `src/ops/associate_gateway_to_server.rs:195-209` and `:228-230`:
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

        // The region the records of this endpoint are keyed under, handed to the store,
        // where both ends are resolved IN ORDER.
        let region = crate::state::request_region(ctx.parts());
```
```
        let mut store = state.lock();
        let associated = store
            .associate_gateway_to_server(&input.gateway_arn, &input.server_arn, &region)
```
and `arn_is_in_request_region` is literally `arn_is_in_region` against that same region — `src/state.rs:3571-3573`:
```
pub fn arn_is_in_request_region(arn: &str, parts: &::http::request::Parts) -> bool {
    arn_is_in_region(arn, &request_region(parts))
}
```

Sibling single-ARN store methods that carry NO second copy: `src/state.rs:2074` `pub fn gateway(&self, arn: &str)`, `:2084` `pub fn remove_gateway(&mut self, arn: &str)`, `:2198-2202` `set_maintenance_start_time(&mut self, arn: &str, window: MaintenanceStartTime)`, `:2280-2283` `disassociate_gateway_from_server(&mut self, gateway_arn: &str)`, `:2352` `pub fn hypervisor(&self, arn: &str)`, `:2379` `remove_hypervisor(&mut self, arn: &str)`, `:2431-2435` `update_hypervisor(&mut self, arn: &str, update: HypervisorUpdate)`, `:2484-2488` `set_property_mappings(&mut self, arn: &str, mappings: StoredPropertyMappings)`, `:2540` `start_metadata_sync(&mut self, arn: &str, now: SystemTime)`.

Test coverage that keeps the behaviour pinned after the duplicate is removed: `tests/all/gateway_server_association.rs:128` (the happy path and the already-associated conflict over the wire), `tests/all/region_scope_is_an_arn_validation_fault.rs:183` ("including both ARN members of `AssociateGatewayToServer`, each crossed...") with the cross-region rows at `:425` and `:602`, `tests/all/regional_single_resource_scope.rs:204` and `:435` (a cross-Region call reaches no record and changes nothing), and `tests/all/missing_resource_refusal_is_one_answer.rs:307` / `:417` (the not-found answer for either end).

## Steps to Reproduce

1. Read `src/state.rs:103-111`: the crate states the region/kind scope of a single-ARN operation is "composed in one place ([`resolve_resource_arn`])".
2. Read `src/state.rs:3614-3616`: that one place applies `arn_is_in_request_region`.
3. Read `src/state.rs:2231-2244`: `associate_gateway_to_server` takes a `region` and applies `arn_is_in_region` to both ARNs — a second copy of the same rule.
4. Read `src/ops/associate_gateway_to_server.rs:195-209`: the only caller already ran `resolve_resource_arn` over BOTH ARNs with `ctx.parts()`, and `:209` derives `region` from `request_region(ctx.parts())`.
5. Read `src/state.rs:3571-3573`: `arn_is_in_request_region(arn, parts)` is `arn_is_in_region(arn, &request_region(parts))` — the identical test against the identical region, so both store-side tests are always true when reached.
6. Compare with every sibling single-ARN store method (`src/state.rs:2074`, `:2084`, `:2198`, `:2280`, `:2352`, `:2379`, `:2431`, `:2484`, `:2540`): none takes a region, so `associate_gateway_to_server` is the one duplicate.
7. Confirm removing the `region` parameter and both `arn_is_in_region` tests leaves every response unchanged and keeps `tests/all/gateway_server_association.rs`, `tests/all/region_scope_is_an_arn_validation_fault.rs`, `tests/all/regional_single_resource_scope.rs` and `tests/all/missing_resource_refusal_is_one_answer.rs` green.

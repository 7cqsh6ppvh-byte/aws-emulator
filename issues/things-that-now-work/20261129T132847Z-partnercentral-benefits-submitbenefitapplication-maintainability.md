Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0ff696f9e9cd8d66517d14ae9cf454326c6522bf

# Six write handlers resolve the request's Catalog twice, although state::catalog documents the lookup as one resolution "rather than resolving the key again"

_Filed: 2026-11-29T13:28:47Z_
_Operation: SubmitBenefitApplication | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0ff696f9e9cd8d66517d14ae9cf454326c6522bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every writing operation of this crate opens with `crate::state::write_request_refusal(&*self.engine, &input.catalog)`, which takes the store lock and applies the catalog lookup itself (`store.catalog_refusal(catalog)`), answering `ResourceNotFoundException` for a catalog this service does not hold. Six of those handlers — SubmitBenefitApplication, UpdateBenefitApplication, AmendBenefitApplication, CancelBenefitApplication, AssociateBenefitApplicationResource and DisassociateBenefitApplicationResource — then take their own lock and apply the SAME rule a second time with another `store.catalog_refusal(&input.catalog)`.

The second application of the rule can never fire: the catalog SET is fixed at state init (`SEEDED_CATALOGS`; no code inserts into or removes from `catalogs` anywhere in the crate), so if the first lookup passed the second must pass too. The state module states the single-resolution rule explicitly — "ONE resolution for every operation that binds the member: the lookup and the refusal it fails with are the same step, so an operation that goes on to read the catalog reads the record this resolution found rather than resolving the key again" — and the handlers above resolve the key again anyway. (CreateBenefitApplication's second resolution is not of this kind: it calls `store.catalog(...)` because it needs the catalog RECORD to read the requested benefit out of it.)

The defect is that one rule — "a `Catalog` this service does not hold is a 404 naming the catalog, answered before any resource inside it is resolved" — is now stated in two places per handler, so the copies can drift: a change to where or how that lookup answers has to be made in `write_request_refusal` AND in each handler, and a handler whose second copy is edited (or whose first is) silently diverges from its siblings while the duplicated branch stays unreachable.

Deleting the redundant second `catalog_refusal` call from those six handlers leaves every response byte-identical (the first lookup already answers the same refusal, built by the same single construction) and leaves every existing test unchanged.

## Evidence

The stated rule, `services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/state.rs:1713-1717`:
```
    /// `ResourceNotFoundException` — through [`not_found_message`], the one construction. ONE
    /// resolution for every operation that binds the member: the lookup and the refusal it
    /// fails with are the same step, so an operation that goes on to read the catalog reads the
    /// record this resolution found rather than resolving the key again, and no operation can
    /// report a resource inside a catalog that is not there.
```

The first resolution, inside the shared write gate — `src/state.rs:3475-3485`:
```rust
pub fn write_request_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    catalog: &str,
) -> Option<WriteRequestRefusal> {
    let state = service_state(engine)?;
    let store = state.lock();
    if let Some(missing) = store.catalog_refusal(catalog) {
        return Some(WriteRequestRefusal::MissingCatalog(missing));
    }
```
its doc at `src/state.rs:3466-3468`: "the `Catalog` the request names is resolved FIRST ([`...::catalog_refusal`]), and the partner-entitlement gate applies only to a request whose catalog resolved".

The second, redundant resolution in the same handler — `src/ops/submit_benefit_application.rs:156` then `:180-188`:
```rust
        match crate::state::write_request_refusal(&*self.engine, &input.catalog) {
...
        let mut store = state.lock();
        // The catalog the request names is resolved FIRST: an application lives inside a
        // catalog, so a catalog that does not exist is the missing resource and is what
        // the answer names — see [`crate::state::catalog_refusal`].
        if let Some(missing) = store.catalog_refusal(&input.catalog) {
            return Err(
                SubmitBenefitApplicationErrorModeled::ResourceNotFoundException(missing).into(),
            );
        }
```
The same pair appears in each of the five siblings: `src/ops/update_benefit_application.rs:265` + `:319-323`; `src/ops/amend_benefit_application.rs:846` + `:909-913`; `src/ops/cancel_benefit_application.rs:169` + `:198-202`; `src/ops/associate_benefit_application_resource.rs:232` + `:266-271`; `src/ops/disassociate_benefit_application_resource.rs:174` + `:210-217`.

Why the second copy is unreachable — the catalog set never changes after init, `src/state.rs:1612-1613`: "BOUNDED: `CreateBenefitApplication` refuses a create that would take a catalog past [`MAX_APPLICATIONS_PER_CATALOG`], **the catalog set is fixed by [`SEEDED_CATALOGS`]**", and `src/state.rs:571-575`: "PartnerCentral models `Catalog` as a required input on every operation and offers no operation that creates one, so the set is fixed". A repo-wide search for `catalogs.insert|catalogs.remove|catalogs.entry|catalogs.clear|catalogs.retain` matches nothing outside the `Default` impl (`src/state.rs:1657`).

Test coverage that pins the behaviour the fix must preserve: `tests/all/unknown_catalog_lookup.rs:3-10` ("every operation whose required `Catalog` names no stored catalog ... answers 404 `ResourceNotFoundException` naming the CATALOG") driving `CATALOG_BOUND_OPERATIONS` at `tests/all/unknown_catalog_lookup.rs:34-49`, which lists all six handlers above (`SubmitBenefitApplication` at line 47), plus `tests/all/write_gate_order.rs:82` and `tests/all/catalog_resolution_one_accessor.rs`.

## Steps to Reproduce

1. Read `src/state.rs:1713-1717` — the catalog lookup is documented as ONE resolution per request, explicitly "rather than resolving the key again".
2. Read `src/state.rs:3475-3485` — `write_request_refusal`, which every writing handler calls first, already performs that resolution under the store lock.
3. Read `src/ops/submit_benefit_application.rs:156` and `:184` — the same handler calls `write_request_refusal` and then `store.catalog_refusal(&input.catalog)` again after taking its own lock; the same pair is in update, amend, cancel, associate and disassociate.
4. Grep the crate for `catalogs.insert|catalogs.remove|catalogs.entry|catalogs.clear|catalogs.retain`: no match outside the `Default` seeding at `src/state.rs:1657`, so no request can add or remove a catalog between the two lookups and the second branch is unreachable.
5. Delete the second `catalog_refusal` block from those six handlers and run `tests/all/unknown_catalog_lookup.rs`, `tests/all/write_gate_order.rs` and `tests/all/catalog_resolution_one_accessor.rs`: every answer is unchanged, because the first lookup produces the identical refusal through the same single construction.

Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: a7c26080e7ed67ffa2b594ed22ab5de6407c8d55

# An allocation is granted against an INACTIVE benefit, although the crate states nothing can be allocated against one

_Filed: 2026-12-05T15:30:44Z_
_Operation: GetBenefitAllocation | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `a7c26080e7ed67ffa2b594ed22ab5de6407c8d55`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states one reading of `BenefitStatus` for the allocation resource: a benefit that is not `ACTIVE` is no longer offered, so NOTHING can be allocated against it. Two places apply that reading — `CreateBenefitApplication` refuses an application for such a benefit (`benefit_not_offered_refusal`), and `applicable_benefit_ids` leaves an `INACTIVE` benefit out of an allocation's `ApplicableBenefitIds` for exactly that reason.

The one place in the crate that CREATES an allocation — `ComAmazonawsPartnercentralbenefitsPartnercentralbenefitsserviceState::grant_allocation`, the path the crate documents as AWS's own fulfillment workflow — never reads the benefit's status. It resolves the benefit, checks the catalog's allocation cap, and then asks only `Benefit::offered_fulfillment_type()`; its own enumeration of the cases that record nothing (`None` when the catalog does not exist, … no fulfillment type …, … cap reached) does not mention the status either. So a grant naming the seeded `INACTIVE` benefit (`Retired Innovation Sandbox`) succeeds and mints a record with `status: ALLOCATION_STATUS_ACTIVE`.

The resulting record is internally contradictory on the wire: `GetBenefitAllocation` and `ListBenefitAllocations` report an `ACTIVE` allocation whose `BenefitId` is a benefit `GetBenefit` reports as `INACTIVE` and `CreateBenefitApplication` refuses to serve, and that allocation's own `ApplicableBenefitIds` lists that `INACTIVE` base benefit while the same function excludes every other `INACTIVE` benefit of the catalog. The seeding path shows what the guarded shape looks like: `Catalog::seeded` drops a seeded row whose benefit does not offer the named fulfillment type rather than storing a record no read can make sense of — it just does not apply the status half of the same rule.

Not a cap or a limit, and not a new feature: the status check already exists in this crate (`Benefit::status`, `benefit_not_offered_refusal`, `applicable_benefit_ids`), and the rule is stated in the crate's own comment. Severity is LOW because no wire request reaches `grant_allocation` (the API models no operation that creates an allocation), so only an in-process caller holding the engine — a test, or a cross-service caller — can produce the contradictory record that these two reads then report.

## Evidence

The crate states the rule for the allocation resource — services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/state.rs:2844-2848 (doc of `benefit_not_offered_refusal`):
```
/// `BenefitStatus` is `ACTIVE | INACTIVE`
/// (`smithy_query(query="shape",shape="BenefitStatus")`), and a benefit that is not
/// `ACTIVE` is no longer offered, so nothing can be allocated against it and no
/// application for it can be served — the same reading of the status that keeps such a
/// benefit out of an allocation's `ApplicableBenefitIds` (see [`applicable_benefit_ids`]).
```

The sibling that applies that same reading — src/state.rs:1583-1584 and :1592:
```
/// granted under; a benefit that is no longer offered cannot be applied for, so an
/// `INACTIVE` one is not applicable — except the allocation's own benefit, which the
```
```rust
                || (candidate.status == BENEFIT_STATUS_ACTIVE
```

The only allocation-creating path skips it — src/state.rs:2027-2030 (its own list of what records nothing, with no status case):
```
    /// `None` when the catalog does not exist, when it holds no benefit `benefit_identifier`
    /// names, when `application_identifier` names no application of it, when that benefit
    /// offers no fulfillment type to be fulfilled with, or when the catalog already holds
    /// [`MAX_ALLOCATIONS_PER_CATALOG`] allocations.
```
and the body, src/state.rs:2057-2060, :2069, :2077 and :2087 — the benefit record is read and cloned, only its fulfillment offer is consulted, and the allocation is stored `ACTIVE`:
```rust
        let benefit_id = self
            .catalogs
            .get(catalog)?
            .resolve_benefit_id(catalog, DEFAULT_REGION, benefit_identifier)?;
...
        let benefit = stored.benefits.get(&benefit_id)?.clone();
...
        let fulfillment_type = benefit.offered_fulfillment_type()?.to_string();
...
            status: ALLOCATION_STATUS_ACTIVE.to_string(),
```

The catalog really does hold such a benefit — src/state.rs:631-637:
```rust
    SeededBenefit {
        name: "Retired Innovation Sandbox",
        description: "A retired sandbox benefit, kept for applications that reference it.",
        programs: &["ISV_ACCELERATE"],
        fulfillment_types: &["ACCESS"],
        status: BENEFIT_STATUS_INACTIVE,
```

Test coverage: the grant helper exists and is exercised, but never for a non-`ACTIVE` benefit — tests/all/benefit_allocations.rs:88-105 (`fn grant`, the out-of-API grant path) and :108-125 (`fn granted`); grepping the test tree for `Retired`/`INACTIVE` turns up only the APPLICATION-side rule (tests/all/benefit_catalog_record.rs:14-19, "A benefit the catalog no longer offers cannot be applied for") and allocation-EXPIRY assertions (tests/all/benefit_allocations.rs:853, tests/all/get_benefit_allocation.rs:647). No test grants an allocation of an `INACTIVE` benefit, so no existing assertion pins the current behaviour.

## Steps to Reproduce

1. Start the emulator with the in-memory engine and grant the emulator account the partner entitlement (`state::grant_partner_entitlement`), so the reporting gate passes.
2. Read the catalog's benefits over the wire with `ListBenefits` (`{"Catalog":"AWS"}`) and note the `Id` of the benefit whose `Status` is `INACTIVE` (the seeded `Retired Innovation Sandbox`, src/state.rs:631-637).
3. Confirm the application side refuses it: `CreateBenefitApplication` with `{"Catalog":"AWS","ClientToken":"t1","BenefitIdentifier":"<that id>"}` answers 400 `ValidationException` naming `benefitIdentifier` (`Member must name a benefit the catalog offers, which a INACTIVE benefit is not`).
4. From an in-process caller holding the engine — the same path tests/all/benefit_allocations.rs:88-105 uses — call `state.lock().grant_allocation("AWS", "<that id>", None, "retired allocation", now_millis())`.
5. Observe it returns `Some(<benalloc-…>)` rather than `None`: an allocation was recorded against a benefit the crate says nothing can be allocated against (src/state.rs:2846).
6. Call `GetBenefitAllocation` with `{"Catalog":"AWS","Identifier":"<that benalloc id>"}` and observe 200 with `Status: "ACTIVE"`, `BenefitId` = the `INACTIVE` benefit, and `ApplicableBenefitIds` containing that `INACTIVE` benefit — while `applicable_benefit_ids` (src/state.rs:1592) excludes every other `INACTIVE` benefit of the same catalog.
7. `ListBenefitAllocations` with `{"Catalog":"AWS"}` reports the same record among the summaries.

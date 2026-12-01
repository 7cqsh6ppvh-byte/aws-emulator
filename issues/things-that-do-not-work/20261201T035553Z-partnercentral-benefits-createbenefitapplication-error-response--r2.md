Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 1f566d0168cede49c6c05a2d3bac6c1260f786ee

# CreateBenefitApplication answers its own unmodelled content bounds before the benefit lookup's 404 and the ClientToken conflict, breaking the "state before content" rule its own header claims parity with

_Filed: 2026-12-01T03:55:53Z_
_Operation: CreateBenefitApplication | Class: error-response_

> _Note: this issue was identified against the code base at commit `1f566d0168cede49c6c05a2d3bac6c1260f786ee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateBenefitApplication` enforces three bounds that are this service's OWN, on members the model constrains not at all: the `BenefitApplicationDetails` document guards (`details_refusal`), the `Phone`/`BusinessUseCase` bound (`unconstrained_members_refusal`) and the associated-resource ARN length (`associated_resources_refusal`). The handler answers all three at the top of the body — before it even takes the store lock, and therefore before every refusal the MODELLED service owns for the same request further down the same body:

* the `ResourceNotFoundException` for a `BenefitIdentifier` that satisfies the modelled pattern but names no benefit of the catalog (`create_benefit_application.rs:432-447`);
* the `ValidationException` for a benefit whose `BenefitStatus` is not `ACTIVE` (`:453-460`);
* the `ConflictException` for a `ClientToken` already spent on a DIFFERENT create request (`:405-410`).

So a create that both breaks one of the emulator's own bounds and names a benefit the catalog does not hold is answered 400 `ValidationException` about a bound the model states nowhere, where the modelled service — which has no such bound — answers 404 `ResourceNotFoundException`; and a token-reuse request carrying an over-long `Phone` is told about the `Phone` instead of being refused as the reuse it is.

The crate states the opposite rule for exactly this class of bound, and the sibling `UpdateBenefitApplication` was written to it (and the amendment applies it to the same two stored members below its own gates). The create's own module header even claims parity with those two handlers for this very bound, while its body answers in the opposite order. This is not a request to drop or weaken the bounds — a FIXED issue introduced them — only to answer them after the refusals the modelled service owns, exactly as the update now does.

## Evidence

The rule, stated in this crate and implemented by the sibling write — `src/ops/update_benefit_application.rs:435-448`:
```rust
        // `BenefitApplicationDetails` is an unconstrained `Document`, so the bounds on a
        // document this update would store are this service's own, refused exactly as the
        // create refuses them — see [`crate::state::details_refusal`]. The `Phone` of a
        // supplied contact and the `BusinessUseCase` of a supplied attachment are
        // unconstrained strings this update also persists ...
        // The model states none of these
        // bounds, so AWS refuses such a value on nothing of its own: they judge the CONTENT
        // of the write, so they are answered here, after the gates on the state of the
        // record above and after the catalog and entitlement answers further up — every
        // refusal the modelled service owns for this request — so a request the modelled
        // service would answer with one of those still gets that answer.
```
The same rule as the crate's general one — `tests/all/write_gate_order.rs:13-25`:
```
//! The second rule, from the same family: a bound this service puts on a member the model
//! constrains NOT AT ALL is the emulator's own and no refusal the modelled service has, so
//! it is answered only after every refusal the modelled service owns for that request —
```

The create's own header claiming parity with those two handlers — `src/ops/create_benefit_application.rs:27-31`:
```
//! A caller string this create PERSISTS that the model constrains not at all — the `Phone`
//! of a supplied contact, the `BusinessUseCase` of a supplied attachment — carries this
//! service's own bound on such a value, so one past it is refused with the modelled
//! `ValidationException` (HTTP 400) and nothing is created, exactly as the update and the
//! amendment refuse it: see [`crate::state::unconstrained_members_refusal`].
```

The body that breaks it — `src/ops/create_benefit_application.rs:275-297`, all three service-owned bounds ahead of the store lock at `:315`:
```rust
        if let Some(refusal) = crate::state::details_refusal(
            crate::state::DETAILS_MEMBER,
            input.benefit_application_details.as_ref(),
        ) { ... }
        if let Some(refusal) = crate::state::unconstrained_members_refusal(
            input.partner_contacts.as_deref(),
            input.file_details.as_deref(),
        ) { ... }
        if let Some(refusal) =
            crate::state::associated_resources_refusal(input.associated_resources.as_deref())
        { ... }
```
and the modelled refusals they pre-empt, further down the SAME body — `:405-410`:
```rust
        match store.replayed_create(&input.client_token, &fingerprint) {
            Err(conflict) => {
                return Err(
                    CreateBenefitApplicationErrorModeled::ConflictException(conflict).into(),
                )
            }
```
`:432-447`:
```rust
            let Some(benefit) = catalog
                .resolve_benefit_id(&input.catalog, &region, &input.benefit_identifier)
                .and_then(|id| catalog.benefits.get(&id))
            else {
                return Err(
                    CreateBenefitApplicationErrorModeled::ResourceNotFoundException(
```
and `:453-460` (`benefit_not_offered_refusal`).

Test coverage leaves this order unpinned: `tests/all/write_gate_order.rs:556-557` and `:579-580` cross the bound-breaking create bodies only with an unheld catalog and an un-entitled caller (`requests_breaking_a_bound_this_service_owns(UNKNOWN_BENEFIT, UNKNOWN_APPLICATION, "1")`, asserting the 404/denial outrank the bound), while the other side of the order, `tests/all/write_gate_order.rs:594-626` (`a_bound_this_service_owns_answers_once_both_state_gates_have_passed`), builds the create rows with a VALID identifier — `let benefit_identifier = text("seed", &harness.active_benefit().await, "Id");` at `:597`, passed into the rows at `:621-622`. No row combines a broken bound with a benefit the catalog does not hold, or with a spent `ClientToken`. The sibling rule for the stored record IS pinned, for the update only: `the_status_gate_outranks_a_bound_this_service_owns` at `tests/all/write_gate_order.rs:786-793`.

## Steps to Reproduce

1. Start the emulator and grant the emulator account the partner entitlement (`grant_partner_entitlement`), so the entitlement gate passes.
2. POST `/` with `X-Amz-Target: PartnerCentralBenefitsService.CreateBenefitApplication` and body `{"Catalog":"AWS","ClientToken":"order-1","BenefitIdentifier":"ben-00000000000000","PartnerContacts":[{"Email":"ada@example.com","Phone":"<1001 characters>"}]}` — the identifier satisfies the modelled `^(arn:.+|ben-[0-9a-z]{14})$` and names no benefit of the catalog.
3. Observe 400 `ValidationException` naming `partnerContacts.1.phone` with the requirement `Member must have length less than or equal to 1000` — a bound the model states nowhere on this input.
4. Send the same body with a short `Phone` and observe 404 `ResourceNotFoundException` (``Benefit `ben-00000000000000` not found``): the modelled refusal the previous step pre-empted.
5. Second symptom: create successfully with `ClientToken: "order-2"`, then send a DIFFERENT create carrying `ClientToken: "order-2"`, a valid `BenefitIdentifier`, a different `Name`, and an over-long `Phone`. The answer is the 400 `ValidationException` about `Phone` instead of the 409 `ConflictException` (idempotent parameter mismatch) that the same request with a short `Phone` returns.
6. Compare `UpdateBenefitApplication`: a request naming an application the catalog does not hold, carrying an over-long `Phone`, is answered 404 `ResourceNotFoundException`, because `src/ops/update_benefit_application.rs:449-460` answers the service-owned bound only after the lookup at `:398-400` and the gates at `:409-433`.

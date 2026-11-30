Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: ac866f02d4ab1f58afd629e1f04c5cced38d3ff4

# The update answers its own unconstrained-member bounds before the application's status gate, contradicting its header's "state before content" rule and the order the amend path answers the same bounds in

_Filed: 2026-11-29T17:10:35Z_
_Operation: UpdateBenefitApplication | Class: error-response_

> _Note: this issue was identified against the code base at commit `ac866f02d4ab1f58afd629e1f04c5cced38d3ff4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/ops/update_benefit_application.rs` states two rules in its own header and breaks both with the ordering of its body.

1. Step 3 of the documented answer order places this service's own bounds on the members the model leaves unconstrained — the `BenefitApplicationDetails` document guard, `PartnerContacts[].Phone` and `FileDetails[].BusinessUseCase` — and justifies that position by saying such a bound "is therefore answered only once every refusal the MODELLED service owns ... has passed, so this service's own bound can never stand in for one of those". The status gate (step 6) and the revision gate (step 7) both answer the modelled `ConflictException`, so by the header's own stated reason they outrank step 3 — yet the code answers step 3 first.

2. The header then states flatly: "The state of the record is therefore answered before anything about the content ... so one logical request gets ONE answer whichever write path it arrives on." The document guard and the `Phone`/`BusinessUseCase` bounds ARE rules about the content this write would store, and they are answered before the status gate, so the sentence is false of the handler beneath it.

The observable consequence is the two-answers-for-one-request problem the sentence forbids, and it is visible inside this crate: the sibling `AmendBenefitApplication`, which applies the SAME rule to the SAME two stored members (`crate::state::unconstrained_member_clause`, reached from `apply_amendment`), answers its terminal-status `ConflictException` first and only then judges the value. So an `UpdateBenefitApplication` against a `CANCELED` application carrying an over-long `Phone` is answered 400 `ValidationException`, while the equivalent `AmendBenefitApplication` against the same record is answered 409 `ConflictException`.

This is the remaining half of a split the crate has already closed for the other shared content rule: `benefit_schema_refusal` was moved below the status and revision gates on the update path (src/ops/update_benefit_application.rs:453-463, "It judges the CONTENT of the write, so it runs after the gates on the state of the record above — the place `crate::ops::amend_benefit_application` applies the same rule"), and the document guard / unconstrained-member bounds beside it were left above them.

## Evidence

The header's step 3 and its stated reason — services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/ops/update_benefit_application.rs:27-33:
```
//! 3. the bounds this service puts on the members the model leaves unconstrained — the
//!    `BenefitApplicationDetails` document, and the `Phone` of a supplied contact and the
//!    `BusinessUseCase` of a supplied attachment. The model constrains none of them, so
//!    AWS refuses such a value on nothing of its own: these bounds exist to keep a stored
//!    record finite, and are therefore answered only once every refusal the MODELLED
//!    service owns — the walk above, and the resource and entitlement answers of step 2 —
//!    has passed, so this service's own bound can never stand in for one of those;
```

The rule the same header states, and the steps it is drawn from — src/ops/update_benefit_application.rs:36-44:
```
//! 6. the application's STATUS, which refuses the write whatever the request carries;
//! 7. optimistic concurrency — the request's `Revision` must be the current one;
//! 8. the rules on the CONTENT this write would store, which are the application's own
//!    benefit's.
//!
//! The state of the record is therefore answered before anything about the content: a
//! request aimed at an application that admits no content change is refused with the
//! modelled `ConflictException` (HTTP 409) even when the content it carries would also be
//! refused, so one logical request gets ONE answer whichever write path it arrives on.
```

The body, which answers the content bounds first — src/ops/update_benefit_application.rs:298-309:
```rust
        if let Some(refusal) = crate::state::details_refusal(
            crate::state::DETAILS_MEMBER,
            input.benefit_application_details.as_ref(),
        ) {
            return Err(UpdateBenefitApplicationErrorModeled::ValidationException(refusal).into());
        }
        if let Some(refusal) = crate::state::unconstrained_members_refusal(
            input.partner_contacts.as_deref(),
            input.file_details.as_deref(),
        ) {
            return Err(UpdateBenefitApplicationErrorModeled::ValidationException(refusal).into());
        }
```
and only then the state gate — src/ops/update_benefit_application.rs:427-438:
```rust
        if !application.is_updatable() {
            return Err(UpdateBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "updated",
                    ),
```

The sibling write path that answers the same rule in the other order — src/ops/amend_benefit_application.rs:977-988 (state gate) precedes src/ops/amend_benefit_application.rs:1007-1012 (the amendments, which carry the value check):
```rust
        if application.is_terminal() {
            return Err(AmendBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
...
        let mut amended = application.clone();
        for (position, amendment) in input.amendments.iter().enumerate() {
            if let Err(refusal) = apply_amendment(&mut amended, position, amendment, &principal, now)
```
and the very same bound inside `apply_amendment` — src/ops/amend_benefit_application.rs:693-699:
```rust
            if let Some(clause) = unconstrained_member_clause(
                CONTACT_UNCONSTRAINED_MEMBERS,
                member,
                &amendment.new_value,
            ) {
                return Err(refused_value(clause));
            }
```

That it is ONE rule across the two paths — src/state.rs:2922-2925:
```
/// Applied by every operation that supplies these lists — the create and the update to the
/// lists they were handed, `AmendBenefitApplication` to the single value an amendment
/// writes — so one rule refuses one value in one form wherever it holds, and no read can
/// report a value no other write path would accept.
```

The crate's own statement of where a self-owned bound sits — tests/all/write_gate_order.rs:13-20:
```
//! The second rule, from the same family: a bound this service puts on a member the model
//! constrains NOT AT ALL is the emulator's own and no refusal the modelled service has, so
//! it is answered only after every refusal the modelled service owns for that request —
//! the modelled constraints (the centralized walk) first, then the catalog lookup and the
//! entitlement gate above.
```

The precedent already applied to the other shared content rule — src/ops/update_benefit_application.rs:453-463:
```
        // A document this update would store has to satisfy the benefit's request schema,
        // exactly as the create's does: one rule, applied wherever the member is written.
        // It judges the CONTENT of the write, so it runs after the gates on the state of
        // the record above — the place `crate::ops::amend_benefit_application` applies the
        // same rule to the document its amendments produced.
```

Test coverage: `tests/all/write_gate_order.rs:584` `a_bound_this_service_owns_answers_once_both_state_gates_have_passed` exercises the bound only against a freshly created (`PENDING_SUBMISSION`) application with the current `Revision` (tests/all/write_gate_order.rs:586-615), and the two ordering tables above it (`an_unheld_catalog_outranks_a_bound_this_service_owns`:540, `the_entitlement_gate_outranks_a_bound_this_service_owns`:566) cover only the catalog and entitlement gates — "each of the two state gates" (tests/all/write_gate_order.rs:33). `tests/all/unconstrained_member_bounds.rs` contains no `terminal`/`CANCELED` case at all. So nothing in the crate pins the bound ahead of the status or revision gate.

## Steps to Reproduce

1. Grant the emulator account the partner entitlement, then `CreateBenefitApplication` in catalog `AWS` with `PartnerContacts: [{"Email": "ada@example.com", "Phone": "+1-555-0100"}]`; note the returned `Id` and `Revision`.
2. `CancelBenefitApplication` on that application, so its status becomes `CANCELED` — a `crate::state::TERMINAL_STATUSES` member, and therefore not in `UPDATABLE_STATUSES`.
3. Call `UpdateBenefitApplication` with that `Identifier`, the `Revision` from step 1, a fresh `ClientToken`, and `PartnerContacts: [{"Email": "ada@example.com", "Phone": "<1001 characters>"}]` (one past `crate::state::MAX_DETAILS_VALUE_LEN`). Observed: 400 `ValidationException` naming `partnerContacts.1.member.phone`. Expected per the handler's own header (src/ops/update_benefit_application.rs:41-44): 409 `ConflictException`, "the state of the record is ... answered before anything about the content".
4. Call `AmendBenefitApplication` on the same application with `Amendments: [{"FieldPath": "PartnerContacts.0.Phone", "NewValue": "<the same 1001 characters>"}]`, an `AmendmentReason` and the stored `Revision`: it is answered 409 `ConflictException` ("benefit application benappl-… is CANCELED, so it cannot be amended"), because src/ops/amend_benefit_application.rs:977 runs before `apply_amendment`.
5. Compare steps 3 and 4: one logical request — the same out-of-bound value for the same stored member of the same terminal record — gets two different answers on the two write paths, which is exactly what the header sentence and `src/state.rs:2922-2925` say must not happen.
6. Read src/ops/update_benefit_application.rs:27-33 and note that the status/revision gates answer the modelled `ConflictException`, so the step-3 justification ("answered only once every refusal the MODELLED service owns ... has passed") is not satisfied by the code's own ordering.

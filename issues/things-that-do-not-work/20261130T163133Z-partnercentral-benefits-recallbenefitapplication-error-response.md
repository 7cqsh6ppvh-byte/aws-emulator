Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 22c2c4e6721dc04762462758ad206a1d0e2edd8e

# RecallBenefitApplication answers its own unconstrained-member bounds before the application lookup and the status gate, unlike the sibling write that states the rule

_Filed: 2026-11-30T16:31:33Z_
_Operation: RecallBenefitApplication | Class: error-response_

> _Note: this issue was identified against the code base at commit `22c2c4e6721dc04762462758ad206a1d0e2edd8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`RecallBenefitApplication` enforces two bounds that are this service's OWN — `Reason` (1..1000 characters) and `ClientToken` (1..64) — because the model types both as bare `String`s on this operation and the centralized walk refuses neither. The handler answers both of them at the very top of the body: after `write_request_refusal` (catalog + entitlement), but BEFORE it takes the store lock, before `require_application_mut` resolves the application, and before the `is_recallable` status gate.

The crate states the opposite rule for exactly this class of bound, and `UpdateBenefitApplication` was written to it: a bound the model does not state is the emulator's own and no refusal the modelled service has, so it is answered only after every refusal the modelled service owns for the request — including the ones the stored record's own state owns (`ResourceNotFoundException` for a record that is not there, `ConflictException` for a record whose status admits no change). The recall breaks that rule, so:

* a recall naming an application the catalog does not hold, carrying an over-long (or empty) `Reason`, is answered 400 `ValidationException` instead of the 404 `ResourceNotFoundException` the lookup owns — and the caller is told about its `Reason` for a record that does not exist;
* a recall of an application in a status `RECALLABLE_STATUSES` excludes (`PENDING_SUBMISSION`, or terminal `CANCELED` / `APPROVED` / `REJECTED`), carrying the same `Reason`, is answered 400 `ValidationException` instead of the 409 `ConflictException` the record's state owns.

The same crate also asserts that no writing operation OTHER than the create, the update and the amendment owns a bound of this kind — which is false of the recall, by the recall's own header and by `state.rs`'s own notes on these two constants. That is why the rule is untested here: the table that pins "a bound this service owns answers after the state gates" spans only those three operations, and every existing recall bound test drives a recallable (`IN_REVIEW`) application, so nothing pins the current order.

This is not a request to drop the bounds (a FIXED issue introduced them). It is the same relocation the update already received: answer them below the record's state gates.

## Evidence

The rule, stated in this crate and implemented by the sibling write —
`src/ops/update_benefit_application.rs:435-448`:
```rust
        // `BenefitApplicationDetails` is an unconstrained `Document`, so the bounds on a
        // document this update would store are this service's own ...
        // The model states none of these
        // bounds, so AWS refuses such a value on nothing of its own: they judge the CONTENT
        // of the write, so they are answered here, after the gates on the state of the
        // record above and after the catalog and entitlement answers further up — every
        // refusal the modelled service owns for this request — so a request the modelled
        // service would answer with one of those still gets that answer. This is the place
        // `crate::ops::amend_benefit_application` answers the same bound on the same stored
        // members, below its own status and revision gates.
```
and the update's order that honours it: status gate at `src/ops/update_benefit_application.rs:409-420` (`if !application.is_updatable() { ... ConflictException ... }`), revision gate at `:422-433`, and only then the service-owned bounds at `:449-460`.

The same rule stated as a general one, `tests/all/write_gate_order.rs:20-25`:
```
//! of those passed. On a write aimed at a record the service already holds, the same reason
//! puts such a bound below the refusals that record's own state owns as well: the
//! application's STATUS and its `Revision` each answer the modelled `ConflictException`, so
//! a request aimed at a record that admits no content change is answered about that record
//! whatever content it carries, and one logical request gets ONE answer on either write
//! path.
```

The handler that breaks it — `src/ops/recall_benefit_application.rs:231-246`, the two service-owned length checks, ahead of everything that reads the record:
```rust
        if let Some(clause) = crate::state::length_clause(
            &input.reason,
            crate::state::MIN_STATUS_REASON_LEN,
            crate::state::MAX_STATUS_REASON_LEN,
        ) {
            return Err(refused("reason", &clause));
        }
        if let Some(client_token) = input.client_token.as_deref() {
            if let Some(clause) = crate::state::length_clause(
                client_token,
                crate::state::MIN_CLIENT_TOKEN_LEN,
                crate::state::MAX_CLIENT_TOKEN_LEN,
            ) {
                return Err(refused("clientToken", &clause));
            }
        }
```
and the refusals they pre-empt, further down the same body: `src/ops/recall_benefit_application.rs:248` `let mut store = state.lock();`, `:300-302`
```rust
        let application = store
            .require_application_mut(&input.catalog, &input.identifier)
            .map_err(RecallBenefitApplicationErrorModeled::ResourceNotFoundException)?;
```
and `:304-315`
```rust
        if !application.is_recallable() {
            return Err(RecallBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "recalled",
                    ),
```

That these two bounds ARE bounds of this service's own on members the model constrains not at all — the recall's own header, `src/ops/recall_benefit_application.rs:21-29`:
```
//! Both caller strings this operation PERSISTS are bounded before anything is written:
//! the model types `Reason` and `ClientToken` as bare `String`s here, so the centralized
//! walk refuses neither, and the handler applies BOTH ends of the bounds the model states
//! for those values elsewhere
```
and `src/state.rs:394-397`:
```
/// `RecallBenefitApplicationInput$ClientToken` is modelled as a bare `String`
/// (`smithy_query(query="operation",operation="RecallBenefitApplication")`), so there the
/// centralized walk refuses nothing and the handler applies this bound itself with
/// [`length_clause`]; the token the store holds is bounded either way.
```

The repo inconsistency this leaves — `tests/all/write_gate_order.rs:269-281` claims the recall owns no such member and therefore excludes it from the table that pins the rule:
```rust
/// The write operations that enforce a bound of this service's OWN on a member the model
/// constrains not at all: the create and the update, ... and
/// the amendment ... Every other writing operation carries no such member.
const OPERATIONS_WITH_A_BOUND_OF_THEIR_OWN: &[&str] = &[
    "AmendBenefitApplication",
    "CreateBenefitApplication",
    "UpdateBenefitApplication",
];
```
while `tests/all/write_gate_order.rs:92` does list `"RecallBenefitApplication"` in `WRITING_OPERATIONS`.

Test coverage: the recall's bounds are pinned only against a RECALLABLE application — `tests/all/persisted_string_bounds.rs:108-146` and `:243-291` both build the record through `recallable(&harness, ...)` (status `IN_REVIEW`) and `:309-329` explicitly notes "The refusal left the application recallable, so the rows pin a bound rather than a blanket refusal of this application." Nothing in the crate exercises an over-long/empty `Reason` against a non-recallable or missing application, so the current ordering is unpinned.

## Steps to Reproduce

1. Grant the emulator account the partner entitlement, then `CreateBenefitApplication` in catalog `AWS` and note the returned `Id` (its status is `PENDING_SUBMISSION`, which `RECALLABLE_STATUSES` excludes).
2. Call `RecallBenefitApplication` with `{"Catalog": "AWS", "Identifier": "<id>", "Reason": "<a well-formed reason>"}`: the request is refused 409 `ConflictException` ("benefit application benappl-… is PENDING_SUBMISSION, so it cannot be recalled") — the refusal the record's own state owns.
3. Repeat the same call with `Reason` set to 1001 characters (one past `MAX_STATUS_REASON_LEN`, a bound the model states nowhere on this input): the answer changes to 400 `ValidationException` naming `reason`, even though the record still admits no recall at all — so one logical request gets a different class of answer depending on a bound the modelled service does not have.
4. Now call `RecallBenefitApplication` with `{"Catalog": "AWS", "Identifier": "benappl-00000000000000", "Reason": "<1001 characters>"}` (an application the catalog does not hold): the answer is 400 `ValidationException` about `reason` instead of the 404 `ResourceNotFoundException` the lookup owns, which is what the same request with a well-formed `Reason` returns.
5. Compare with `UpdateBenefitApplication` on a submitted application carrying an over-long `PartnerContacts[0].Phone`: that request is answered 409 `ConflictException` about the record's status, because `src/ops/update_benefit_application.rs:449-460` answers the service-owned bound only after the gates at `:409-433`.

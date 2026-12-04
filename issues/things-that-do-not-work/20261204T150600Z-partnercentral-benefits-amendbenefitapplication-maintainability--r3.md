Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c7ec50cd8a70ff273ff3a9183a0cbeeabe767d29

# The optimistic-concurrency gate is hand-rolled in both revision-checking handlers, although the sibling state gate pairs gate and refusal in one construction

_Filed: 2026-12-04T15:06:00Z_
_Operation: AmendBenefitApplication | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c7ec50cd8a70ff273ff3a9183a0cbeeabe767d29`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate pairs a gate on the stored application's state with the refusal it is answered with in ONE construction: `state::terminal_change_refusal` both decides `is_terminal()` and builds the `ConflictException`, and four write handlers reach it (cancel, amend, associate, disassociate, plus the two tagging writes). The revision gate — the other gate on the stored record's state — is only half centralized: `state::revision_conflict_message` is the one construction of the SENTENCE, but the rule itself (compare `application.revision_text()` against the request's `Revision`, and on mismatch build the modelled `ConflictException` from the application's id, its current revision and the requested one) is written out twice, byte-identical apart from the per-operation error enum, in `update_benefit_application.rs` and `amend_benefit_application.rs`.

That is one rule in two places, so the copies can drift: a change to what the gate compares (e.g. trimming or normalising the `Revision` text, or reading the revision through a helper rather than `revision_text()`) has to be made in both handlers, and editing one silently gives the two revision-checking operations two different optimistic-concurrency rules — exactly the drift the crate removed for the terminal gate and for the two conflict MESSAGES.

Note this is NOT the already-fixed `UpdateBenefitApplication` maintainability issue ("The stale-revision ConflictException message is written out twice"): that one was about the message TEXT and was fixed by introducing `state::revision_conflict_message`, which both copies now call. What remains duplicated is the gate — the comparison plus the error construction around that message.

The fix is the shape the crate already uses one function above: a `state::revision_conflict_refusal(application, requested) -> Option<ConflictException>` beside `terminal_change_refusal`, which both handlers consume as `if let Some(refusal) = … { return Err(…ConflictException(refusal).into()); }`. Every response byte stays identical (the same message from the same single construction, the same modelled `ConflictException`, the same position in each handler's answer order), and every existing test passes unchanged.

## Evidence

The crate's own precedent for pairing a state gate with its refusal — `src/state.rs:3418-3435`:
```rust
/// The refusal a change to a stored application is answered with when AWS has already
/// finished with it, or `None` while the record still admits changes.
///
/// A terminal application ([`BenefitApplication::is_terminal`]) accepts no change to its
/// stored record, whichever part of that record the change names … so the gate is one
/// construction every operation that refuses such a change reaches, worded by
/// [`status_conflict_message`].
pub fn terminal_change_refusal(
    application: &BenefitApplication,
    action: &str,
) -> Option<crate::ops::types::ConflictException> {
```
and how a handler consumes it — `src/ops/cancel_benefit_application.rs:241-247`:
```rust
        // … The gate and the refusal it is answered with are the one construction
        // [`crate::state::terminal_change_refusal`], which every write path of this
        // service that refuses a change to a terminal record reaches.
        if let Some(refusal) = crate::state::terminal_change_refusal(application, "canceled") {
            return Err(CancelBenefitApplicationErrorModeled::ConflictException(refusal).into());
        }
```

What IS centralized for the revision rule — only the sentence — `src/state.rs:3437-3448`:
```rust
/// One construction for every revision refusal this service makes
/// (`UpdateBenefitApplication`, `AmendBenefitApplication`), for the same reason
/// [`status_conflict_message`] is written once …
pub fn revision_conflict_message(id: &str, current: &str, requested: &str) -> String {
    format!("benefit application {id} is at revision {current}, not {requested}")
}
```

Copy 1 of the gate — `src/ops/update_benefit_application.rs:413-424`:
```rust
        if application.revision_text() != input.revision {
            return Err(UpdateBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::revision_conflict_message(
                        &application.id,
                        &application.revision_text(),
                        &input.revision,
                    ),
                },
            )
            .into());
        }
```

Copy 2, identical apart from the error enum — `src/ops/amend_benefit_application.rs:973-984`:
```rust
        if application.revision_text() != input.revision {
            return Err(AmendBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::revision_conflict_message(
                        &application.id,
                        &application.revision_text(),
                        &input.revision,
                    ),
                },
            )
            .into());
        }
```

Test coverage the fix must leave unchanged: `tests/all/revision_conflict_message.rs:38-44` drives BOTH copies and compares their answers —
```rust
/// The two operations that check the revision a request names against the stored one.
const REVISION_CHECKERS: &[(&str, RequestBuilder)] = &[
    ("UpdateBenefitApplication", update_body),
    ("AmendBenefitApplication", amend_body),
];
```
with its stated rule at `tests/all/revision_conflict_message.rs:11-16` ("in the same words from whichever operation refuses, because both read that sentence from the one place the service writes it"), plus `tests/all/write_gate_order.rs:20-25` (which pins where the `Revision` refusal sits relative to the handler's own content bounds) and `tests/all/status_transition_revision.rs`.

## Steps to Reproduce

1. Read `src/state.rs:3418-3435`: `terminal_change_refusal` is documented and implemented as ONE construction that both decides the state gate and builds the `ConflictException`, and `src/ops/cancel_benefit_application.rs:241-247`, `src/ops/amend_benefit_application.rs:969-971`, `src/ops/associate_benefit_application_resource.rs:278-284` and `src/ops/disassociate_benefit_application_resource.rs:222-230` each reach it in one call.
2. Read `src/state.rs:3437-3448`: for the revision gate only the MESSAGE is a single construction.
3. Compare `src/ops/update_benefit_application.rs:413-424` with `src/ops/amend_benefit_application.rs:973-984`: the comparison and the `ConflictException` built around that message are duplicated verbatim, differing only in the error enum name.
4. Grep the crate for `revision_conflict` / `revision_text() != `: there is no `revision_conflict_refusal` helper — the two handlers are the only implementations of the rule.
5. Extract `state::revision_conflict_refusal(application, requested) -> Option<ConflictException>` beside `terminal_change_refusal`, call it from both handlers, and run `tests/all/revision_conflict_message.rs`, `tests/all/write_gate_order.rs` and `tests/all/status_transition_revision.rs`: every response is unchanged, because the message comes from the same single construction and the gate sits in the same place in each handler.

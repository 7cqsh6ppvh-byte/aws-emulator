Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 50775cebbbc9286cd1c78652c6acbd50de80fbae

# The terminal-application refusal is hand-rolled in four write handlers although state::terminal_change_refusal is documented as the one construction of that gate

_Filed: 2026-12-03T11:27:26Z_
_Operation: CancelBenefitApplication | Class: maintainability_

> _Note: this issue was identified against the code base at commit `50775cebbbc9286cd1c78652c6acbd50de80fbae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::terminal_change_refusal` exists precisely to build the refusal a change to a terminal benefit application is answered with, and both it and `BenefitApplication::is_terminal` document it as THE single construction of that gate. Two handlers (`TagResource`, `UntagResource`) reach it. Four handlers that apply the very same rule to the very same record — `CancelBenefitApplication`, `AmendBenefitApplication`, `AssociateBenefitApplicationResource` and `DisassociateBenefitApplicationResource` — re-implement it inline instead: each writes its own `if application.is_terminal()` test, its own `ConflictException { .. }` literal and its own `crate::state::status_conflict_message(&application.id, &application.status, <action>)` call, which is byte-for-byte the body of the helper.

So one rule — "a terminal application (`TERMINAL_STATUSES`) accepts no change to its stored record, and the refusal is a `ConflictException` worded by `status_conflict_message`" — is now implemented in five places in this crate. The copies can drift: a change to what the gate tests (e.g. widening `TERMINAL_STATUSES` handling) or to how the refusal is built has to be made in `terminal_change_refusal` AND in each of the four inline copies, and an edit to one of them silently diverges from its siblings while `is_terminal`'s own doc still points callers at the helper.

This is the same class of duplication that was already removed for the sibling lookups in this crate (the application-not-found refusal and the taggable-resource not-found refusal were each collapsed onto a single construction). Replacing each inline copy with `if let Some(refusal) = crate::state::terminal_change_refusal(application, "<action>") { return Err(<Op>ErrorModeled::ConflictException(refusal).into()); }` leaves every response byte-identical — the helper produces the same `ConflictException` message through the same `status_conflict_message` call with the same `action` word — and leaves every existing test unchanged.

## Evidence

The helper that documents itself as the one construction, `services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/state.rs:3418-3436`:
```rust
/// The refusal a change to a stored application is answered with when AWS has already
/// finished with it, or `None` while the record still admits changes.
///
/// A terminal application ([`BenefitApplication::is_terminal`]) accepts no change to its
/// stored record, whichever part of that record the change names — its content, its status,
/// the resources it is linked to, or the tag set it carries — so the gate is one
/// construction the tag-MUTATING operations share, worded by [`status_conflict_message`]
/// exactly as the application write paths word their own. `action` is the past participle
/// of the refused change.
pub fn terminal_change_refusal(
    application: &BenefitApplication,
    action: &str,
) -> Option<crate::ops::types::ConflictException> {
    application
        .is_terminal()
        .then(|| crate::ops::types::ConflictException {
            message: status_conflict_message(&application.id, &application.status, action),
        })
}
```

`is_terminal`'s own doc naming that helper as the refusal, `src/state.rs:1283-1289`:
```rust
    /// Whether AWS has finished with this application: true exactly for the statuses in
    /// [`TERMINAL_STATUSES`]. No change to its stored record is accepted in one — whichever
    /// part of that record the change names; see [`terminal_change_refusal`], the refusal
    /// such a change is answered with.
    pub fn is_terminal(&self) -> bool {
        TERMINAL_STATUSES.contains(&self.status.as_str())
    }
```

The two handlers that DO reach it — `src/ops/tag_resource.rs:240`:
```rust
        if let Some(refusal) = crate::state::terminal_change_refusal(resource, "tagged") {
```
and `src/ops/untag_resource.rs:223`:
```rust
        if let Some(refusal) = crate::state::terminal_change_refusal(resource, "untagged") {
```

Copy 1 — `src/ops/cancel_benefit_application.rs:242-253`:
```rust
        if application.is_terminal() {
            return Err(CancelBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "canceled",
                    ),
                },
            )
            .into());
        }
```

Copy 2 — `src/ops/amend_benefit_application.rs:968-979`:
```rust
        if application.is_terminal() {
            return Err(AmendBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "amended",
                    ),
                },
            )
            .into());
        }
```

Copy 3 — `src/ops/associate_benefit_application_resource.rs:277-290`:
```rust
        if application.is_terminal() {
            return Err(
                AssociateBenefitApplicationResourceErrorModeled::ConflictException(
                    ConflictException {
                        message: crate::state::status_conflict_message(
                            &application.id,
                            &application.status,
                            "associated with an AWS resource",
                        ),
                    },
                )
                .into(),
            );
        }
```

Copy 4 — `src/ops/disassociate_benefit_application_resource.rs:221-234`:
```rust
        if application.is_terminal() {
            return Err(
                DisassociateBenefitApplicationResourceErrorModeled::ConflictException(
                    ConflictException {
                        message: crate::state::status_conflict_message(
                            &application.id,
                            &application.status,
                            "disassociated from an AWS resource",
                        ),
                    },
                )
                .into(),
            );
        }
```
(These four are the only `is_terminal()` call sites outside `state.rs` — grep for `is_terminal()\|terminal_change_refusal` in `src/` matches exactly `disassociate_benefit_application_resource.rs:221`, `associate_benefit_application_resource.rs:277`, `cancel_benefit_application.rs:242`, `amend_benefit_application.rs:968`, the two helper calls in `tag_resource.rs:240` / `untag_resource.rs:223`, and the helper itself at `state.rs:3427-3432`. `UpdateBenefitApplication:400` uses `is_updatable()`, `SubmitBenefitApplication:188` compares against `STATUS_PENDING_SUBMISSION` and `RecallBenefitApplication:296` uses `is_recallable()` — three DIFFERENT rules, correctly not this gate.)

Test coverage the fix must leave unchanged: `tests/all/application_status_gates.rs:12-19` states the rule under test ("a terminal status (`APPROVED`, `REJECTED`, `CANCELED`) is one AWS has finished with, so it admits no change at all — not an `AmendBenefitApplication`, not a `CancelBenefitApplication`, and not a change to the tag set the same stored record carries (`TagResource`, `UntagResource`)") and imports `status_conflict_message` and `TERMINAL_STATUSES` at `tests/all/application_status_gates.rs:28-32` so the expected message comes from the single construction; also `tests/all/amend_terminal_refusal.rs`, `tests/all/associate_benefit_application_resource.rs`, `tests/all/disassociate_benefit_application_resource.rs` and `tests/all/resource_tagging/tagging_refusal_one_construction.rs`.

## Steps to Reproduce

1. Read `src/state.rs:3418-3436`: `terminal_change_refusal` tests `is_terminal()` and builds the `ConflictException` from `status_conflict_message`, and its doc calls itself "one construction the tag-MUTATING operations share, worded by [`status_conflict_message`] exactly as the application write paths word their own".
2. Read `src/state.rs:1283-1289`: `is_terminal`'s doc points every caller at `terminal_change_refusal` as "the refusal such a change is answered with".
3. Grep `src/` for `is_terminal()|terminal_change_refusal`: the helper is reached only from `tag_resource.rs:240` and `untag_resource.rs:223`; `cancel_benefit_application.rs:242`, `amend_benefit_application.rs:968`, `associate_benefit_application_resource.rs:277` and `disassociate_benefit_application_resource.rs:221` each re-implement the same test, the same exception literal and the same `status_conflict_message` call.
4. Replace each of those four inline blocks with `if let Some(refusal) = crate::state::terminal_change_refusal(application, "<same action word>") { return Err(<Op>ErrorModeled::ConflictException(refusal).into()); }`.
5. Run `tests/all/application_status_gates.rs`, `tests/all/amend_terminal_refusal.rs`, `tests/all/associate_benefit_application_resource.rs`, `tests/all/disassociate_benefit_application_resource.rs` and `tests/all/resource_tagging/tagging_refusal_one_construction.rs`: every answer is unchanged, because the helper builds the identical message from the identical action word.

Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: d37cc889332fe7f495d1e5acb1d3fe2b70fe9d35

# The status-gate refusal is hand-rolled in the three remaining status gates, although this crate pairs a gate with its refusal in one construction everywhere else

_Filed: 2026-12-06T15:17:29Z_
_Operation: RecallBenefitApplication | Class: maintainability_

> _Note: this issue was identified against the code base at commit `d37cc889332fe7f495d1e5acb1d3fe2b70fe9d35`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states a policy for every gate a write handler applies to a stored benefit application: the COMPARISON and the ConflictException it is answered with are ONE construction that every operation applying that gate reaches. Two of its gates follow it — `state::terminal_change_refusal` (the terminal-status gate) and `state::revision_conflict_refusal` (the optimistic-concurrency gate), each of which pairs the test with the exception it builds and says so in its own doc.

The three remaining status gates do not. `UpdateBenefitApplication` (`!application.is_updatable()`), `SubmitBenefitApplication` (`application.status != STATUS_PENDING_SUBMISSION`) and `RecallBenefitApplication` (`!application.is_recallable()`) each re-implement the same pairing inline: the predicate, then a hand-written `ConflictException { message: crate::state::status_conflict_message(&application.id, &application.status, <action>) }` and the per-operation `ErrorModeled::ConflictException(..).into()` wrap. That is one rule — "a status gate that refuses a write answers a ConflictException worded by `status_conflict_message` from the application's id and its CURRENT status" — written three times, beside two sibling gates in the same crate that are written once each. The copies can drift: a change to how a status refusal is built (which fields it reads, how the current status is rendered, whether the gate is read before or after the message is built) now has to be made in `terminal_change_refusal`, in `revision_conflict_refusal` AND in three inline copies, and an edit to one of them silently diverges from the others.

Submit's copy also computes a predicate the crate already owns: `state::UPDATABLE_STATUSES` is `&[STATUS_PENDING_SUBMISSION]` and `BenefitApplication::is_updatable()` is exactly `UPDATABLE_STATUSES.contains(&self.status)`, while submit asks the same "is this record still an unsubmitted draft?" question with a raw `!=` against the same constant — so the one status set is tested two ways.

The fix is the one the crate already applied twice: give each remaining gate the same gate+refusal construction in `state.rs` (e.g. a `status_change_refusal(application, allowed_statuses, action)` the three handlers reach, each passing its OWN status set and its OWN action word). This does not reverse the earlier terminal-gate consolidation — `terminal_change_refusal` stays exactly as it is, and these three gates keep their distinct status sets (`PENDING_SUBMISSION` for update and submit, `RECALLABLE_STATUSES` for recall) and their distinct action words ("updated", "submitted", "recalled"). Every response stays byte-identical, because the message still comes from the same `status_conflict_message` call with the same action word, and every existing test stays unchanged.

## Evidence

The policy, stated by the two gates that follow it — `services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/state.rs:3418-3435`:
```rust
/// The refusal a change to a stored application is answered with when AWS has already
/// finished with it, or `None` while the record still admits changes.
///
/// A terminal application ([`BenefitApplication::is_terminal`]) accepts no change to its
/// stored record, whichever part of that record the change names ... so the gate is one
/// construction every operation that refuses such a change reaches, worded by
/// [`status_conflict_message`]. `action` is the past participle of the refused change.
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
and `src/state.rs:3450-3467`:
```rust
/// The optimistic-concurrency gate: a write carrying any revision other than the stored
/// one ([`BenefitApplication::revision_text`]) is refused rather than overwriting a newer
/// write, whichever operation checks a revision (`UpdateBenefitApplication`,
/// `AmendBenefitApplication`) — so, exactly as for the state gate above
/// ([`terminal_change_refusal`]), the comparison and the refusal it is answered with are
/// one construction every such operation reaches, worded by [`revision_conflict_message`].
pub fn revision_conflict_refusal(
    application: &BenefitApplication,
    requested: &str,
) -> Option<crate::ops::types::ConflictException> {
```

Copy 1 — `src/ops/update_benefit_application.rs:400-411`:
```rust
        if !application.is_updatable() {
            return Err(UpdateBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "updated",
                    ),
                },
            )
            .into());
        }
```

Copy 2 — `src/ops/submit_benefit_application.rs:188-199`:
```rust
        if application.status != crate::state::STATUS_PENDING_SUBMISSION {
            return Err(SubmitBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "submitted",
                    ),
                },
            )
            .into());
        }
```

Copy 3 — `src/ops/recall_benefit_application.rs:273-284`:
```rust
        if !application.is_recallable() {
            return Err(RecallBenefitApplicationErrorModeled::ConflictException(
                ConflictException {
                    message: crate::state::status_conflict_message(
                        &application.id,
                        &application.status,
                        "recalled",
                    ),
                },
            )
            .into());
        }
```

The predicate submit re-computes, `src/state.rs:182` and `src/state.rs:1277-1281`:
```rust
pub const UPDATABLE_STATUSES: &[&str] = &[STATUS_PENDING_SUBMISSION];
```
```rust
    /// Whether `UpdateBenefitApplication` may rewrite this application's members: true
    /// exactly for the statuses in [`UPDATABLE_STATUSES`].
    pub fn is_updatable(&self) -> bool {
        UPDATABLE_STATUSES.contains(&self.status.as_str())
    }
```

The message helper that is already single-construction (so the duplication is the gate+exception pairing around it, not the sentence), `src/state.rs:3406-3416`:
```rust
/// One construction for every status refusal this service makes (`submitted`, `recalled`,
/// `updated`, `amended`, `canceled`), so a client reading a `ConflictException` learns
/// the current status from any of them in the same words. `action` is the past participle
/// of the refused change.
pub fn status_conflict_message(id: &str, status: &str, action: &str) -> String {
    format!("benefit application {id} is {status}, so it cannot be {action}")
}
```

Test coverage the fix must leave unchanged: `tests/all/application_status_gates.rs` (the per-status gate table, which builds its expected message from `status_conflict_message`), `tests/all/status_transition_revision.rs`, `tests/all/recall_benefit_application.rs` and `tests/all/write_gate_order.rs` (the order each write handler answers its gates in).

## Steps to Reproduce

1. Read `src/state.rs:3418-3435` and `src/state.rs:3450-3467`: both gates of this crate that were consolidated pair the comparison with the ConflictException it is answered with, and each doc states that pairing is "one construction every such operation reaches".
2. Grep `src/ops` for `status_conflict_message`: besides the two helper call sites inside `state.rs`, it is called inline from `update_benefit_application.rs:403`, `submit_benefit_application.rs:191` and `recall_benefit_application.rs:276`, each inside its own hand-written `ConflictException { .. }` literal preceded by its own status test.
3. Compare `submit_benefit_application.rs:188` (`application.status != crate::state::STATUS_PENDING_SUBMISSION`) with `src/state.rs:182` + `src/state.rs:1279-1281` (`UPDATABLE_STATUSES = &[STATUS_PENDING_SUBMISSION]`, `is_updatable()`): the same status-set membership is computed two ways in this crate.
4. Add one gate+refusal construction in `state.rs` for the status gates (taking the application, the allowed statuses and the action word) and replace the three inline blocks with `if let Some(refusal) = crate::state::status_change_refusal(application, <statuses>, "<action>") { return Err(<Op>ErrorModeled::ConflictException(refusal).into()); }`, leaving `terminal_change_refusal` and `revision_conflict_refusal` untouched.
5. Run `tests/all/application_status_gates.rs`, `tests/all/status_transition_revision.rs`, `tests/all/recall_benefit_application.rs` and `tests/all/write_gate_order.rs`: every status, message and answer order is unchanged, because the refusal is still built from the same `status_conflict_message` call with the same action word.

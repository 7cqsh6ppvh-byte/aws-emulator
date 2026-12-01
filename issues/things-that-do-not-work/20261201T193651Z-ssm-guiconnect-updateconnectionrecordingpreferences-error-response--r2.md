Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: f422e20124eed00372e0e03e13da3380aa5cfb0e

# Update resolves this service's store handle before the IAM decision, so an unauthorized caller can be answered 500 where Get and Delete answer the modelled 403

_Filed: 2026-12-01T19:36:51Z_
_Operation: UpdateConnectionRecordingPreferences | Class: error-response_

> _Note: this issue was identified against the code base at commit `f422e20124eed00372e0e03e13da3380aa5cfb0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three handlers of this crate are documented to take the caller's identity-based IAM decision FIRST — before anything of this service's own state is reached — and `GetConnectionRecordingPreferences` and `DeleteConnectionRecordingPreferences` do exactly that: `authorization::refusal(...)` runs, and only then `crate::state::service_state(&*self.engine)`.

`UpdateConnectionRecordingPreferences` inverts that order: it resolves this service's store handle through `crate::state::service_state(&*self.engine)` as its very first act (src/ops/update_connection_recording_preferences.rs:171) and returns `InternalServerException` from that branch, and only afterwards (line 202) asks `authorization::refusal`. Two consequences inside this crate:

1. The order contradicts the rule the crate states for `authorization::refusal` itself ("Asked with NO store guard of this service held, and before anything of this service's own state is read") and the state module's claim that the IAM decision is one "every operation is refused by before it reads or writes anything". `::engine::InMemoryEngine::state::<T>()` is documented as "initializing with `Default` if absent", so the call Update makes first is this service's state entry being reached and materialised ahead of the decision that is supposed to precede it.
2. Where the handle cannot be resolved (`service_state` answers `None` — the engine is not an `InMemoryEngine`), the SAME unauthorized caller is answered differently per operation: Update answers 500 `InternalServerException` with "the connection recording preferences store is unavailable", while Get and Delete answer the modelled 403 `AccessDeniedException` with IAM's own sentence, because they decide authorization before they ask for the handle. The crate's own IAM suite states the rule as holding for every operation ("Every other caller is refused with the modelled `AccessDeniedException` (HTTP 403) BEFORE the operation reads or writes anything"), and it exercises all three operations against that rule, but only over an engine where the handle always resolves — so nothing pins Update's divergent order.

The fix is to move Update's `authorization::refusal` block ahead of its `service_state` block, matching both siblings; no response of any currently-tested path changes, since `refuse_preferences` reads only the input and the IAM decision takes no guard of this service.

## Evidence

THE RULE THIS CRATE STATES FOR THE IAM DECISION — services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/state/authorization.rs:172-173:
    `/// Asked with NO store guard of this service held, and before anything of this service's`
    `/// own state is read.`
and src/state/authorization.rs:3-5:
    `//! Whether the CALLER's own identity-based IAM policies let a request perform the action`
    `//! it asks for — the decision every operation of this service takes before it reads or`
    `//! writes anything, and before the account-level just-in-time node access gate.`
and src/state.rs:34-36:
    `//! * [`authorization`] — whether the CALLER's own identity-based IAM policies allow the`
    `//!   action an operation asks for, which every operation is refused by before it reads`
    `//!   or writes anything, and before the account gate above.`

THE HANDLER THAT BREAKS IT — src/ops/update_connection_recording_preferences.rs:171-180 (first act of the handler):
    `let Some(state) = crate::state::service_state(&*self.engine) else {`
    `    audit(Self::NAME, ctx, AuditOutcome::StoreUnavailable);`
    `    return Err(UpdateConnectionRecordingPreferencesErrorModeled::InternalServerException(`
    `        InternalServerException {`
    `            message: "the connection recording preferences store is unavailable"`
and only then src/ops/update_connection_recording_preferences.rs:202-204:
    `if let Some(message) =`
    `    crate::state::authorization::refusal(&*self.engine, ctx, Self::NAME)`

THE SIBLINGS, WHICH DO THE OPPOSITE — src/ops/delete_connection_recording_preferences.rs:150-164:
    `// IAM FIRST: the caller's own identity-based policies decide this call before`
    `// anything is read or removed, so a refused call changes nothing.`
    `if let Some(message) =`
    `    crate::state::authorization::refusal(&*self.engine, ctx, Self::NAME)`
    ... then `let Some(state) = crate::state::service_state(&*self.engine) else {`
and src/ops/get_connection_recording_preferences.rs:158-170:
    `// IAM FIRST: the caller's own identity-based policies decide this call before`
    `// anything of this service's state is read ...`
    `if let Some(message) =`
    `    crate::state::authorization::refusal(&*self.engine, ctx, Self::NAME)`
    ... then `let Some(state) = crate::state::service_state(&*self.engine) else {`

WHAT THE FIRST CALL ACTUALLY DOES — vendor/engine/src/lib.rs:129 and :139:
    `/// Get a handle to a service's state, initializing with `Default` if absent.`
    `pub fn state<T: Default + Send + 'static>(&self) -> ServiceState<T> {`
reached by src/state.rs:947-952 `pub fn service_state<Eng ...>` via `::engine::InMemoryEngine::state::<ComAmazonawsSsmguiconnectSsmguiconnectState>`.

TEST COVERAGE that states the rule for every operation but never varies the engine, so the divergence is unpinned — tests/all/identity_authorization.rs:9-11:
    `//! modelled `AccessDeniedException` (HTTP 403) BEFORE the operation reads or writes`
    `//! anything, so a refused caller learns nothing about what the account holds and a refused`
    `//! mutation changes nothing.`
and tests/all/identity_authorization.rs:765-768 `async fn a_refused_call_discloses_nothing_and_changes_nothing()`, whose rows cover `GET`, `UPDATE` and `DELETE` on an engine where `service_state` always resolves.

## Steps to Reproduce

1. Open services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/state/authorization.rs:172-173 and read the rule that the IAM decision is taken "before anything of this service's own state is read".
2. Open src/ops/get_connection_recording_preferences.rs:158-170 and src/ops/delete_connection_recording_preferences.rs:150-164: both call `crate::state::authorization::refusal` and only afterwards `crate::state::service_state`.
3. Open src/ops/update_connection_recording_preferences.rs: line 171 calls `crate::state::service_state(&*self.engine)` (returning `InternalServerException` on `None`) and line 202 calls `crate::state::authorization::refusal` — the reverse order.
4. Confirm with vendor/engine/src/lib.rs:129-147 that `state::<T>()` reaches and initialises this service's state entry, i.e. Update touches its own state before the decision that is documented to precede it.
5. Serve all three operations over an engine for which `crate::state::service_state` answers `None` (any engine that is not `::engine::InMemoryEngine`, since src/state.rs:950 downcasts to it) with a caller whose IAM policies allow none of this service's actions: Get and Delete answer 403 `AccessDeniedException`, while Update answers 500 `InternalServerException` ("the connection recording preferences store is unavailable") for the same refused caller.

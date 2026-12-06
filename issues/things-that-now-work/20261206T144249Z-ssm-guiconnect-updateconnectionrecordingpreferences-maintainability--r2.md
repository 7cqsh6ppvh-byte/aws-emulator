Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 79242e49dfeb1303cb0edfb71a31c1b32f9c23f7

# Apply the `@idempotencyToken` default in one place instead of once per mutating handler

_Filed: 2026-12-06T14:42:49Z_
_Operation: UpdateConnectionRecordingPreferences | Class: maintainability_

> _Note: this issue was identified against the code base at commit `79242e49dfeb1303cb0edfb71a31c1b32f9c23f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule "`ClientToken` is `@idempotencyToken`: the service provides one when the caller does not" is implemented twice in this crate — once in `UpdateConnectionRecordingPreferences` and once, byte-identically (comment included), in `DeleteConnectionRecordingPreferences`. The two copies are the branch that decides WHEN the service mints (`Option::unwrap_or_else(crate::state::mint_client_token)`), while the minting itself already lives once in `crate::state::mint_client_token`.

This is the one shared rule of the two mutating operations that `crate::state` does not own. The crate's own state module enumerates "the rules the operations share, so no handler can drift from another" and lists `mint_client_token` among them, and the duplicated comment itself ends with "both mutating operations must share one policy" as the reason the idempotency cap is applied in the state API rather than in the handler — yet the default-application branch sits in both handlers, where the two copies can drift (a later change such as "mint when the token is blank", or normalising the token before it is used as a key, would have to be made twice and would silently apply to only one operation).

The fix is a single accessor in `crate::state` beside `mint_client_token` (e.g. taking `Option<String>` and answering the effective token) that both handlers call. No response changes and no existing test changes: both handlers keep returning the same effective token in the same member.

## Evidence

Copy 1 — `services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/ops/update_connection_recording_preferences.rs:271-284`:
```
        // `ClientToken` is `@idempotencyToken`: the service provides one when the
        // caller does not, and the response reports whichever value was used. Its
        // modeled `@length(1, 64)` was already enforced by the framework's boundary
        // walk before this handler ran, so the value here is inside that bound.
        //
        // BOUNDED STATE: ... The cap
        // is applied by the state API this handler writes through, not here, because
        // both mutating operations must share one policy.
        let client_token = input
            .client_token
            .unwrap_or_else(crate::state::mint_client_token);
```

Copy 2 — `services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/ops/delete_connection_recording_preferences.rs:175-188`, the identical comment and the identical computation:
```
        // `ClientToken` is `@idempotencyToken`: the service provides one when the
        // caller does not, and the response reports whichever value was used. Its
        // modeled `@length(1, 64)` was already enforced by the framework's boundary
        // walk before this handler ran, so the value here is inside that bound.
        //
        // BOUNDED STATE: ... The cap
        // is applied by the state API this handler writes through, not here, because
        // both mutating operations must share one policy.
        let client_token = input
            .client_token
            .unwrap_or_else(crate::state::mint_client_token);
```

The convention the two copies sit outside of — `services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/state.rs:20-21` and `:42-43`:
```
//! Besides the record this module owns the rules the operations share, so no handler
//! can drift from another:
...
//! * [`mint_client_token`] — the service-provided value for an `@idempotencyToken`
//!   member the caller left unset.
```

Test coverage that must stay unchanged: `services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/tests/all/connection_recording_preferences.rs:803-869` — "`ClientToken` is `@idempotencyToken`, so a request that omits it still gets one back: within the modeled `@length(1, 64)`, distinct per call, and the value the resource records. Asserted for Update and, over the same store, for Delete." (`an_omitted_client_token_is_service_provided`), plus `the_lookup_key_and_the_record_key_are_one_derivation` (`:558-801`) and `an_idempotency_token_is_scoped_to_its_own_region` (`:2524`), which exercise the effective token through both operations.

This is distinct from the two already-fixed maintainability issues on this crate: `20261120T095756Z` centralised the idempotency KEY derivation (`idempotency_key`) and `20261127T151607Z` centralised building a RESPONSE from a stored record (`to_response`); neither touched the token-default branch.

## Steps to Reproduce

1. Open `src/ops/update_connection_recording_preferences.rs` and read lines 271-284.
2. Open `src/ops/delete_connection_recording_preferences.rs` and read lines 175-188 — the comment and the `unwrap_or_else(crate::state::mint_client_token)` computation are identical text in both handlers.
3. Open `src/state.rs:20-21` and `:42-43`: the module declares that the rules the operations share live there, and already holds `mint_client_token`, but not the branch that applies it when the caller omitted the member.
4. Confirm the duplication is the whole rule: grep the crate for `unwrap_or_else(crate::state::mint_client_token)` — two hits, both in handlers, none in `state.rs`.
5. Note that a change to the rule (e.g. minting for a blank token, or normalising the token before it becomes part of the idempotency key) has to be applied in two places and would otherwise take effect for only one of the two `@idempotent` operations.

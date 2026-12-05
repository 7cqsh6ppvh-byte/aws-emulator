Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3b6c59ad74d3bd42456127567557049f59afdbfc

# ActivateEmailContact swallows the failure of its mutating re-lookup and answers 200 having written nothing, where SendActivationCode refuses the identical re-lookup with the modelled 404

_Filed: 2026-12-01T20:52:56Z_
_Operation: ActivateEmailContact | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3b6c59ad74d3bd42456127567557049f59afdbfc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both activation handlers resolve the contact twice under one held store guard: once immutably to decide the outcome, then again mutably to persist it. `SendActivationCode` treats the second, mutable resolution as fallible and answers the modelled `ResourceNotFoundException` when it yields nothing. `ActivateEmailContact` writes the same re-lookup as a bare `if let Some(..)` with no `else`: if it yields nothing, every write of the call is skipped — the attempt is not spent, the status is not flipped to `active`, `updateTime` is not moved — and the handler falls through to `Ok(ActivateEmailContactOutput {})`, i.e. a 200 that claims an activation happened while the store is untouched. The same swallow is nested one level deeper on the activation token (`if let Some(token) = contact.activation_token.as_mut()`), although the block above already proved the token present under the very same guard.

The defect is the missing refusal on a path the crate's own sibling refuses, under identical reasoning about the held guard. Today's guard makes the lookup succeed, so no response changes; what the code loses is the property the sibling keeps — a resolution that fails can only produce a modelled error, never a hollow success. Giving the `if let` an `else` that returns `crate::state::contact_not_found(&input.arn)` (the helper this crate already has, used by this very handler forty lines earlier) makes the two activation handlers agree and makes the success status of this operation mean that the write landed.

## Evidence

Swallowing side — src/ops/activate_email_contact.rs:235-253:
```
        let activated_at = code_matches.then(|| store.next_instant_millis());
        if let Some(contact) = store.contact_mut(&input.arn) {
            if let Some(token) = contact.activation_token.as_mut() {
                token.record_attempt();
            }
            if let Some(activated_at) = activated_at {
                contact.status = crate::state::STATUS_ACTIVE.to_string();
                contact.update_time_millis = activated_at;
            }
        }

        if !code_matches {
            return Err(ActivateEmailContactErrorModeled::ValidationException(
                crate::state::activation_token_mismatch(&input.arn),
            )
            .into());
        }

        Ok(ActivateEmailContactOutput {})
```
There is no `else` on either `if let`, so a resolution that yields `None` reaches `Ok(ActivateEmailContactOutput {})` (HTTP 200) with nothing written.

Sibling side, same crate, same two-step pattern, same guard — src/ops/send_activation_code.rs:195-203:
```
        let code = store.fresh_activation_code();
        let issued_at = store.next_instant_millis();
        // The same record the lookup above resolved — nothing can have removed it, the
        // one guard has been held throughout — taken mutably to persist the code on it.
        let contact = store.contact_mut(&input.arn).ok_or_else(|| {
            SendActivationCodeErrorModeled::ResourceNotFoundException(
                crate::state::contact_not_found(&input.arn),
            )
        })?;
```
The sibling states the same "nothing can have removed it" invariant and STILL answers the modelled 404 rather than succeeding; `ActivateEmailContact` already uses that same helper for its first lookup (src/ops/activate_email_contact.rs:175-179: `store.contact(&input.arn).ok_or_else(|| ... crate::state::contact_not_found(&input.arn) ...)`), so no new behaviour is being invented — the existing refusal is simply not wired to the mutating path.

The writes that get skipped are the ones this crate's tests treat as the operation's whole observable effect: tests/all/activation_code_bounds.rs:288-292 ("case {spent}: the activating call is an attempt too", asserting `token_attempts(&em, &arn) == Some(spent as u32 + 1)`) and tests/all/activation_code_bounds.rs:283-287 ("case {spent}: the activated contact must read back {STATUS_ACTIVE}"). Those suites exercise only the lookup-succeeds path, so the swallowed branch is untested on both handlers.

## Steps to Reproduce

1. Read src/ops/send_activation_code.rs:195-203 — the mutable re-lookup of the contact under the already-held store guard is `.ok_or_else(|| ...ResourceNotFoundException(crate::state::contact_not_found(&input.arn)))?`, i.e. a failed resolution is the modelled 404.
2. Read src/ops/activate_email_contact.rs:236-244 — the same mutable re-lookup under the same held guard is `if let Some(contact) = store.contact_mut(&input.arn) { .. }` with no `else`, and the nested `if let Some(token) = contact.activation_token.as_mut()` likewise.
3. Follow the control flow from src/ops/activate_email_contact.rs:244 to :253: when either `if let` yields `None` the function reaches `Ok(ActivateEmailContactOutput {})` — HTTP 200 — with no status change, no `updateTime` move and no attempt spent, while the sibling's equivalent step answers 404.
4. Confirm the refusal already exists in this handler: src/ops/activate_email_contact.rs:175-179 builds `crate::state::contact_not_found(&input.arn)` for its first (immutable) lookup, so wiring an `else` arm needs no new helper and leaves every existing test (tests/all/activation_code_bounds.rs, tests/all/activation_refusal_turns_on_the_token.rs, tests/all/activation_token_resource.rs) unchanged.

Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 975a89a414181396f4b57e0e32a04bd6db5db1d5

# The ResourceChangeError -> modelled-error classification is written twice, once in each resource-change handler

_Filed: 2026-12-01T23:46:44Z_
_Operation: DisassociateResourcesFromSubscription | Class: maintainability_

> _Note: this issue was identified against the code base at commit `975a89a414181396f4b57e0e32a04bd6db5db1d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state::subscription_resources` decides WHY a resource change is refused and hands back a two-variant `ResourceChangeError` (`Conflict` / `Validation`). Turning that into the operation's own modelled error — conflict arm to `ConflictException`, validation arm to `ValidationException` — is then written out twice: once as a helper in `associate_resources_to_subscription.rs` and once inline in `disassociate_resources_from_subscription.rs`. The two copies are the same branch over the same enum, and the associate side's own doc comment says so ("the same classes `DisassociateResourcesFromSubscription` answers, because it is the same rule"), so the rule is asserted to be one rule while being spelled in two places that can drift: a third arm added to `ResourceChangeError`, or a change of which class an arm maps to, has to be made in both handlers or the two operations start classifying the same refusal differently.

A fix can state it once — e.g. a method on `ResourceChangeError` in `state/subscription_resources.rs` that takes the two per-operation constructors and returns the chosen one — leaving every response byte and every existing test unchanged.

## Evidence

Copy 1, `src/ops/associate_resources_to_subscription.rs:330-347`:
```rust
/// This operation's answer to a resource change the rule refuses: the conflict for a
/// request the record's own pending state refuses, the business-rule failure for one its
/// resources or its timing refuse — the same classes `DisassociateResourcesFromSubscription`
/// answers, because it is the same rule.
fn refused(
    refusal: crate::state::ResourceChangeRefusal,
    arn: &str,
) -> AssociateResourcesToSubscriptionError {
    match refusal.into_modelled(arn) {
        crate::state::ResourceChangeError::Conflict(conflict) => {
            AssociateResourcesToSubscriptionErrorModeled::ConflictException(conflict)
        }
        crate::state::ResourceChangeError::Validation(validation) => {
            AssociateResourcesToSubscriptionErrorModeled::ValidationException(validation)
        }
    }
    .into()
}
```

Copy 2, `src/ops/disassociate_resources_from_subscription.rs:225-239` — the identical branch, inline:
```rust
            Err(refusal) => {
                return Err(match refusal.into_modelled(&arn) {
                    crate::state::ResourceChangeError::Conflict(conflict) => {
                        DisassociateResourcesFromSubscriptionErrorModeled::ConflictException(
                            conflict,
                        )
                    }
                    crate::state::ResourceChangeError::Validation(validation) => {
                        DisassociateResourcesFromSubscriptionErrorModeled::ValidationException(
                            validation,
                        )
                    }
                }
                .into());
```

The one enum both classify, `src/state/subscription_resources.rs:150-159`:
```rust
/// The modelled error a [`ResourceChangeRefusal`] is answered with: the conflict for a
/// request the record's own pending state refuses, the business-rule failure for a request
/// whose resources or whose timing the rule refuses.
pub enum ResourceChangeError {
    /// `ConflictException`, HTTP 409.
    Conflict(ConflictException),
    /// `ValidationException`, HTTP 400.
    Validation(ValidationException),
}
```

Tests that cover both copies over the wire and must stay unchanged: `tests/all/resource_change_admission_rule.rs:1-22` ("driven through BOTH operations that ask it … a status that is not the one resources may be changed in is the modelled business-rule failure (`ValidationException`, HTTP 400) naming that status, a change already scheduled on the record is the modelled conflict (`ConflictException`, HTTP 409)") and `tests/all/subscription_lifecycle.rs:3013-3094` (the 409 conflict and the 400 SYNC_IN_PROGRESS refusal for a resource change).

## Steps to Reproduce

1. Read `src/ops/associate_resources_to_subscription.rs:330-347` and `src/ops/disassociate_resources_from_subscription.rs:225-239`: the same `ResourceChangeError::Conflict`/`Validation` branch is written in both, one as a helper and one inline.
2. Imagine adding a third arm to `crate::state::ResourceChangeError` (or moving one arm's class): the compiler forces an edit in both handlers, and an edit made in only one makes the two operations answer the same refusal with different classes.
3. Confirm the responses the two copies produce are pinned identically by `tests/all/resource_change_admission_rule.rs`, so stating the mapping once keeps every response and test unchanged.

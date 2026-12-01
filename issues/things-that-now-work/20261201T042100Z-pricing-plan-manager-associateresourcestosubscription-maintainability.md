Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 73eeb8df2b98db7b0807cf46a86c24c4082563a4

# The "ACTIVE and no pending change" admission rule for a resource change is written twice in subscription_resources.rs

_Filed: 2026-12-01T04:21:00Z_
_Operation: AssociateResourcesToSubscription | Class: maintainability_

> _Note: this issue was identified against the code base at commit `73eeb8df2b98db7b0807cf46a86c24c4082563a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule that decides whether a stored subscription admits a change to its resource set at all — status must be `RESOURCE_CHANGE_STATUS`, and no `scheduled_change` may be attached — is implemented twice, verbatim (including its doc comment), at the top of `plan_resource_addition` (the path `AssociateResourcesToSubscription` calls) and at the top of `plan_resource_removal` (the path `DisassociateResourcesFromSubscription` calls). The two copies can drift: a third admission condition, or a change to which status admits a change, has to be made in both places or the two operations will disagree about the same record. Everything else in this module is deliberately stated once ("this crate places a resource ARN in exactly one place", "this module is the one place either is reached"), so these two guards are the exception. Hoisting them into one predicate over `&SubscriptionRecord` leaves every response and every existing test unchanged — both copies already return the same two `ResourceChangeRefusal` variants in the same order.

## Evidence

Copy 1 — `services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state/subscription_resources.rs:248-255` (`plan_resource_removal`):
```rust
    if record.status != RESOURCE_CHANGE_STATUS {
        return Err(ResourceChangeRefusal::Status(record.status));
    }
    // "The subscription must be in an active state that is not pending other changes" — a
    // subscription with a downgrade or a cancellation already scheduled is pending one.
    if record.scheduled_change.is_some() {
        return Err(ResourceChangeRefusal::ChangePending);
    }
```
Copy 2 — same file, `:298-305` (`plan_resource_addition`):
```rust
    if record.status != RESOURCE_CHANGE_STATUS {
        return Err(ResourceChangeRefusal::Status(record.status));
    }
    // "The subscription must be in an active state that is not pending other changes" — a
    // subscription with a downgrade or a cancellation already scheduled is pending one.
    if record.scheduled_change.is_some() {
        return Err(ResourceChangeRefusal::ChangePending);
    }
```
The crate's own one-place principle, same file `:42-44`: "Which ARN names a CloudFront distribution and which names a WAF web ACL is read through [`super::resource_eligibility`]'s own classification, so this crate places a resource ARN in exactly one place."

Tests that cover both copies and must keep passing unchanged: `src/state/subscription_resources.rs:480-481` `fn a_removal_is_weighed_against_the_set_it_leaves_behind()` ("a subscription that is not active, or that is already applying or pending a change of its own, refuses the change outright", `:478-479`) and `:728-729` `fn an_addition_is_weighed_against_the_set_it_would_leave_covered()` ("a subscription that is not active, or that is pending a change of its own, refuses the change outright", `:726-727`), plus the integration pin `tests/all/subscription_lifecycle.rs:2984-3045` `a_resource_change_is_refused_while_another_change_is_pending`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state/subscription_resources.rs.
2. Read lines 248-255 (plan_resource_removal) and lines 298-305 (plan_resource_addition): the same two guards, the same refusal variants and the same comment appear in both.
3. Note that `grep -n 'scheduled_change.is_some' src/state/subscription_resources.rs` reports both lines 253 and 303, so the admission rule has two homes in one file.

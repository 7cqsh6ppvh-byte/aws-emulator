Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 51cb761685f87067b71bde2045b6f6aca4d91d2b

# CancelSubscription overwrites an already-pending scheduled change instead of refusing it

_Filed: 2026-11-30T22:37:30Z_
_Operation: CancelSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `51cb761685f87067b71bde2045b6f6aca4d91d2b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CancelSubscription` attaches a pending `CANCELLATION` unconditionally: it never looks at `record.scheduled_change`. Every other mutator of this crate refuses a subscription that already carries a pending change, through the one shared constructor `crate::state::scheduled_change_pending` whose own doc says it is how EVERY such operation states it.

Two consequences follow from the missing guard:

1. State loss. A subscription carrying a pending `DOWNGRADE` (the target `planTier` and `usageLevel` live only inside that `ScheduledChangeRecord`) answers `CancelSubscription` with 200 and the downgrade is silently discarded — overwritten by the cancellation. `CancelSubscriptionChange` then cannot honour its documented promise for it ("The subscription returns to its state before the change was scheduled"): the scheduled downgrade no longer exists anywhere in the store.
2. A cancel on a subscription whose `CANCELLATION` is already pending replaces that change with a freshly dated one, moving `confirm_at`/`due_at` forward, so each repeated call postpones the termination the previous call scheduled.

The same record answers 409 to `UpdateSubscription`, `AssociateResourcesToSubscription` and `DisassociateResourcesFromSubscription`, so two mutators of one record disagree about whether it admits another change.

## Evidence

Handler — no check of `record.scheduled_change`, unconditional overwrite:
`services/.../src/ops/cancel_subscription.rs:225-228`
```
        record.scheduled_change = Some(crate::state::ScheduledChangeRecord::pending_cancellation(
            now,
        ));
        record.touch(now);
```
(the whole handler body is `:157-234`; the only state check it makes is `if record.status == crate::state::Status::PendingApproval` at `:210`).

The rule the crate states for every mutator:
`services/.../src/state.rs:534-542` "How every operation that changes a subscription refuses one that is already applying a change of its own: the modelled `ConflictException` (HTTP 409 …). A change cannot be stacked on a pending one — \"You cannot update a subscription while a scheduled change is pending. To make a new change, first cancel the pending change using CancelSubscriptionChange\" — so every mutator states it identically through this one constructor."
`services/.../src/state/subscription_resources.rs:123-126` "The subscription already has a change scheduled on it, so another one cannot be stacked on top — the conflict every mutator of this service reports."

The siblings that do apply it:
`services/.../src/ops/update_subscription.rs:231-236` `if record.scheduled_change.is_some() { return Err(UpdateSubscriptionErrorModeled::ConflictException(crate::state::scheduled_change_pending(&arn)).into()); }`
`services/.../src/state/subscription_resources.rs:253-255` (`plan_resource_removal`) and `:303-305` (`plan_resource_addition`) `if record.scheduled_change.is_some() { return Err(ResourceChangeRefusal::ChangePending); }`

What is lost: `services/.../src/state.rs:231-234` — the downgrade's target lives only on the change (`plan_tier: Option<String>`, `usage_level: Option<String>`), and `services/.../src/ops/cancel_subscription_change.rs:245-250` restores "its state before the change was scheduled" by dropping whatever change is attached, so an overwritten downgrade is unrecoverable.

Test coverage: `services/.../tests/all/subscription_lifecycle.rs:532-580` (`an_update_is_refused_while_a_change_is_pending`) pins the 409 for `UpdateSubscription` after either writer schedules a change; no test exercises `CancelSubscription` against a record that already carries one, and `tests/all/cancel_completes_after_a_refused_cancel.rs:58-93` only cancels records with no pending change.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PREMIUM","resourceArns":[<a distribution and a web ACL>],"approvalMode":"IMMEDIATE"} — note the arn and the ETag.
2. POST /v1/UpdateSubscription {"arn":"<arn>","planTier":"FREE"} with that ETag as If-Match — 200, and the answer carries scheduledChange.changeType == "DOWNGRADE"; note the new ETag.
3. POST /v1/AssociateResourcesToSubscription (or UpdateSubscription) against the same arn with the new ETag — HTTP 409 ConflictException "the subscription has a scheduled change pending; cancel it with CancelSubscriptionChange before making another change".
4. POST /v1/CancelSubscription {"arn":"<arn>"} with the same new ETag — observe HTTP 200 and scheduledChange.changeType == "CANCELLATION": the pending DOWNGRADE and its target planTier/usageLevel are gone from the store, where the sibling mutators refused the identical precondition.
5. POST /v1/CancelSubscriptionChange with the resulting ETag — 200, and the subscription is left with no pending change at all: the downgrade it was supposed to revert to can no longer be observed.
6. Alternatively, after step 4 call CancelSubscription again with each new ETag — each call re-dates the pending cancellation, pushing its due instant further out.

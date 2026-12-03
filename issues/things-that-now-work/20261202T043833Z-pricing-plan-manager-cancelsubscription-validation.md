Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 00ad914b78a6054a7e565f266ce720c1d305fdbe

# CancelSubscription schedules a cancellation on a SYNC_IN_PROGRESS subscription, the state its sibling mutators refuse

_Filed: 2026-12-02T04:38:33Z_
_Operation: CancelSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `00ad914b78a6054a7e565f266ce720c1d305fdbe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CancelSubscription`'s only state check is `if record.status == crate::state::Status::PendingApproval` (src/ops/cancel_subscription.rs:210). Every other status — including `SYNC_IN_PROGRESS`, i.e. a subscription whose previous change is still being applied — falls through to the branch whose own comment says it is for ACTIVE subscriptions ("For active subscriptions, the cancellation is scheduled to take effect at the end of the current billing period", src/ops/cancel_subscription.rs:219-221), and a pending `CANCELLATION` is attached unconditionally.

The crate implements the opposite rule for its resource mutators, in one shared place, and grounds it in the model's own `Status` sentence: `state_admits_a_resource_change` refuses any record whose status is not `RESOURCE_CHANGE_STATUS` (= `Status::Active`), so at the very same instant, against the very same record, `AssociateResourcesToSubscription`/`DisassociateResourcesFromSubscription` answer HTTP 400 "the subscription is SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE" while `CancelSubscription` answers 200 and writes a scheduled change. Two mutators of one record disagree about whether that record admits a change, and the one that admits it leaves the store in a combination the crate's own admission rule treats as impossible: a record that is `SYNC_IN_PROGRESS` AND carries a pending change (after which `CancelSubscriptionChange` is the only way back, and the resource mutators are refused for a second, different reason).

The analogous hole in `UpdateSubscription` is already filed separately (UpdateSubscription/validation, "Refuse UpdateSubscription while the subscription's status does not admit a change"); this is the same missing gate in the other non-resource mutator, and note that for `CancelSubscription` the model mandates the `PENDING_APPROVAL` branch explicitly, so the gap is only about the statuses the model tells callers to wait out.

## Evidence

Model, `smithy_query(query="doc", shape="Status")`:
> "`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the operation to complete before making additional changes."

Handler — the only status it weighs, and the comment on the branch every other status takes — `src/ops/cancel_subscription.rs:207-228`:
```rust
        // "For subscriptions in PENDING_APPROVAL status, the subscription is deleted
        // immediately without scheduling." ...
        if record.status == crate::state::Status::PendingApproval {
            let removed = record.clone();
            store.remove_subscription(&arn);
            ...
        }

        // "For active subscriptions, the cancellation is scheduled to take effect at the
        // end of the current billing period. The subscription remains active until that
        // date." ...
        record.scheduled_change = Some(crate::state::ScheduledChangeRecord::pending_cancellation(
            now,
        ));
        record.touch(now);
```
(no `record.status` test guards that branch, so a `SYNC_IN_PROGRESS` record is treated as "active".)

The rule the crate states once for the record's own state — `src/state/subscription_resources.rs:63-67`:
```rust
/// The status in which a subscription's resource set may be changed: the one in which
/// "resources are covered by flat-rate pricing" ... A subscription waiting for approval,
/// applying a change, or failed is not in the state such a request requires.
pub const RESOURCE_CHANGE_STATUS: Status = Status::Active;
```
and the gate itself — `src/state/subscription_resources.rs:284-295`:
```rust
fn state_admits_a_resource_change(
    record: &SubscriptionRecord,
) -> Result<(), ResourceChangeRefusal> {
    if record.status != RESOURCE_CHANGE_STATUS {
        return Err(ResourceChangeRefusal::Status(record.status));
    }
```
with its module doc grounding it in the same model sentence — `src/state/subscription_resources.rs:27-32`: "and only while the subscription's own state admits a change — \"The subscription must be in an active state that is not pending other changes\" ... and \"`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the operation to complete before making additional changes.\""

The callers that DO apply it: `src/ops/associate_resources_to_subscription.rs:231` (`crate::state::plan_resource_addition(record, &resource_arns)`) and `src/ops/disassociate_resources_from_subscription.rs:223` (`crate::state::plan_resource_removal(record, &resource_arns)`); the refusal they produce is `src/state/subscription_resources.rs:209-217` "Cannot change the resources of subscription {arn}: the subscription is {status}; its resources can be changed only while it is {ACTIVE}."

Test coverage: `tests/all/resource_change_admission_rule.rs:226-243` drives a record into `SYNC_IN_PROGRESS` (`Blocked::ChangeBeingApplied`) and `:413-497` pins the 400 refusal for BOTH resource directions in that state; the same suite uses `CancelSubscription` only against a freshly created ACTIVE record (`:244-257`). No test in the crate calls `CancelSubscription` against a `SYNC_IN_PROGRESS` record, so nothing pins the current 200.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<a distribution>,<a web ACL>,<a hosted zone Z1>],"approvalMode":"IMMEDIATE"} — 200; note the arn and the ETag.
2. POST /v1/AssociateResourcesToSubscription {"arn":"<arn>","resourceArns":[<a hosted zone Z2>]} with that ETag as If-Match — 200, the answer reports status SYNC_IN_PROGRESS; note the new ETag.
3. Immediately (inside the sync span) POST /v1/CancelSubscription {"arn":"<arn>"} with the new ETag — observe HTTP 200 and scheduledChange.changeType == "CANCELLATION" attached to a record whose status is still SYNC_IN_PROGRESS.
4. For contrast, at the same moment POST /v1/DisassociateResourcesFromSubscription {"arn":"<arn>","resourceArns":[<Z1>]} with that same ETag — observe HTTP 400 ValidationException "Cannot change the resources of subscription <arn>: the subscription is SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE.": the two mutators disagree about whether the record admits a change.
5. POST /v1/GetSubscription {"arn":"<arn>"} — observe a record reporting status SYNC_IN_PROGRESS together with a pending scheduledChange, the combination the crate's own admission rule treats as impossible.

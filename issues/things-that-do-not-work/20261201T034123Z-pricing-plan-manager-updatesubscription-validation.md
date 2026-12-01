Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 6a5fe7b28563a206174205d3848510563b17781f

# Refuse UpdateSubscription while the subscription's status does not admit a change

_Filed: 2026-12-01T03:41:23Z_
_Operation: UpdateSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `6a5fe7b28563a206174205d3848510563b17781f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateSubscription` never looks at the subscription's `status`. It resolves the ARN, enforces `If-Match`, resolves the new tier against the plan catalog, refuses a record that already carries a `scheduledChange`, and then writes the tier.

So a subscription that is `SYNC_IN_PROGRESS` — one whose previous change is still being applied — accepts a tier change, even though the model says a caller must "wait for the operation to complete before making additional changes", and even though the sibling resource mutators of this same crate refuse exactly that state through the shared `RESOURCE_CHANGE_STATUS` gate. At the same instant, with the same record, `AssociateResourcesToSubscription`/`DisassociateResourcesFromSubscription` answer 400 "the subscription is SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE" while `UpdateSubscription` answers 200.

The same hole lets a `PENDING_APPROVAL` subscription — one not yet approved and not yet billed — have its tier rewritten; `ApprovePaidSubscription` is the only operation that weighs that status, and it does so in the opposite direction.

## Evidence

Smithy, `smithy_query(query="shape", shape="Status")`:
> "`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the operation to complete before making additional changes."

Handler, `src/ops/update_subscription.rs:201-267` — every gate it applies, with no status among them:
```rust
        let record = match store.resolve_for_mutation(&arn, &if_match) { ... };
        if let Err(refusal) = crate::state::resolve_plan(&record.plan_family, &plan_tier) { ... }
        if record.scheduled_change.is_some() { ... }
        ...
            record.plan_tier = plan_tier;
```

Sibling of the same crate, `src/state/subscription_resources.rs:53-57`:
```rust
/// The status in which a subscription's resource set may be changed ...
pub const RESOURCE_CHANGE_STATUS: Status = Status::Active;
```
and `src/state/subscription_resources.rs:298-300` (mirrored at 248-250):
```rust
    if record.status != RESOURCE_CHANGE_STATUS {
        return Err(ResourceChangeRefusal::Status(record.status));
    }
```
whose module doc grounds it in the same model sentence, `src/state/subscription_resources.rs:20-25`: "and only while the subscription's own state admits a change — \"The subscription must be in an active state that is not pending other changes\" ... and \"`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the operation to complete before making additional changes.\""

`ApprovePaidSubscription` weighs status for its own rule, `src/ops/approve_paid_subscription.rs:208-220`: `if record.status != crate::state::Status::PendingApproval { ... ConflictException ... }`.

Existing test pinning the sibling refusal (and NOT the update): `tests/all/subscription_lifecycle.rs:3072-3094` asserts the 400 "the subscription is SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE" for a second resource change; no test covers `UpdateSubscription` against a SYNC_IN_PROGRESS or PENDING_APPROVAL record.

## Steps to Reproduce

1. CreateSubscription for a CloudFront PRO subscription over a distribution, a web ACL and a hosted zone with approvalMode IMMEDIATE — note the ETag.
2. POST /v1/AssociateResourcesToSubscription adding a KeyValueStore with that ETag — the answer reports status SYNC_IN_PROGRESS and a new ETag.
3. POST /v1/UpdateSubscription with {"arn":...,"planTier":"PREMIUM"} and the SYNC_IN_PROGRESS record's ETag — observe HTTP 200 and the tier changed while a change is in flight.
4. For contrast, POST /v1/DisassociateResourcesFromSubscription at the same moment with the same ETag — observe HTTP 400 "the subscription is SYNC_IN_PROGRESS; its resources can be changed only while it is ACTIVE".
5. Separately: CreateSubscription with approvalMode MANUAL on a paid tier (status PENDING_APPROVAL), then UpdateSubscription with its ETag — observe HTTP 200 rewriting the tier of a subscription nobody has approved.

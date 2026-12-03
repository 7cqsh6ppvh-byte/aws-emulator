Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 975a89a414181396f4b57e0e32a04bd6db5db1d5

# An absent approvalMode is treated as IMMEDIATE on a paid tier, so the documented MANUAL default is never applied

_Filed: 2026-12-01T23:46:44Z_
_Operation: CreateSubscription | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `975a89a414181396f4b57e0e32a04bd6db5db1d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateSubscription` defaults an absent `approvalMode` to `IMMEDIATE` for EVERY tier, so a paid-tier subscription created without the member is minted `ACTIVE` and billing starts at once.

The `approvalMode` member's own documentation states a per-tier default: paid tier plans default to `MANUAL`, the FREE tier defaults to `IMMEDIATE`. The handler applies only the second half: `None => ApprovalMode::Immediate` is unconditional, taken before the tier is ever consulted, and the tier is consulted afterwards only to force the free tier ACTIVE (`is_free_plan_tier(..) || approval_mode == ApprovalMode::Immediate`). Nothing in the crate reads the tier when choosing the default, so there is no path on which a paid subscription without `approvalMode` reaches `PENDING_APPROVAL`.

Consequences inside this crate: `ApprovePaidSubscription` — "Approves a subscription that is in PENDING_APPROVAL status, activating it and starting billing" — is unreachable unless the caller explicitly sends `approvalMode: MANUAL`; and the `IMMEDIATE` the handler invented is persisted on the record (`SubscriptionRecord::approval_mode`) and then used as part of the subscription's identity for `clientToken` replay matching (`state/subscription_identity.rs:38-41`, "after `CreateSubscription`'s own default has been applied"), so the wrong default also decides which replay is "the same request".

Disclosure: the OPERATION-level note of the same model says "When `approvalMode` is set to `IMMEDIATE` or is not specified, the subscription is activated immediately", which is the sentence the handler comment quotes. The two model sentences conflict for the one case "paid tier, member absent"; the member doc is the statement about this member's DEFAULT and is the one that distinguishes paid from free, and it is the half the code implements nowhere.

## Evidence

Smithy, `smithy_query(query="doc", shape="CreateSubscriptionInput", member="approvalMode")` — verbatim:
> "Determines whether the subscription requires explicit approval before billing starts. Set to `MANUAL` to require a separate `ApprovePaidSubscription` call, or `IMMEDIATE` to activate the subscription right away. **For paid tier plans, this defaults to `MANUAL` if not specified.** For the `FREE` plan tier, only `IMMEDIATE` is supported, and it is the default."

Handler, `src/ops/create_subscription.rs:229-232` — the default, applied with no reference to the tier:
```rust
        let approval_mode = match approval_mode.as_deref() {
            // "When approvalMode is set to IMMEDIATE or is not specified, the
            // subscription is activated immediately." — CreateSubscription's doc.
            None => ApprovalMode::Immediate,
```
and `src/ops/create_subscription.rs:351-357`, where the tier is weighed only to force the free tier active:
```rust
        let status = if crate::state::is_free_plan_tier(&plan_tier)
            || approval_mode == ApprovalMode::Immediate
        {
            crate::state::Status::Active
        } else {
            crate::state::Status::PendingApproval
        };
```

The invented mode is persisted and then identifies the subscription: `src/state.rs:373-378` ("The approval mode the `CreateSubscription` call that minted this subscription asked for, after that operation's own default was applied") and `src/state/subscription_identity.rs:52-58` (`self.approval_mode == record.approval_mode`).

The documented flow this closes off, `smithy_query(query="doc", shape="ApprovePaidSubscription")`:
> "Approves a subscription that is in `PENDING_APPROVAL` status, activating it and starting billing."
Handler gate it can never pass for such a record: `src/ops/approve_paid_subscription.rs:208-220` (`if record.status != crate::state::Status::PendingApproval { ... ConflictException ... }`).

Test coverage: `tests/all/subscription_lifecycle.rs:598-602` pins the current reading for a paid tier with no `approvalMode` —
```rust
        Case { approval: Some("IMMEDIATE"), tier: "PRO", deleted: false },
        Case { approval: None, tier: "BUSINESS", deleted: false },
```
(`deleted: false` is the ACTIVE path: a `PENDING_APPROVAL` row is "deleted outright", see the same file's `cancel_schedules_for_an_active_subscription_and_deletes_a_pending_one`). The reason stated for that row is the operation-note sentence quoted in the handler comment, which is exactly the sentence the member doc contradicts for this case. No test covers a paid tier with no `approvalMode` reaching `PENDING_APPROVAL`.

## Steps to Reproduce

1. POST /v1/CreateSubscription with {"planFamily":"CloudFront","planTier":"BUSINESS","resourceArns":[<distribution>,<web acl>]} and NO approvalMode member.
2. Observe HTTP 200 with subscription.status == "ACTIVE" — billing has started with no approval call, while the approvalMode member doc says a paid tier defaults to MANUAL if not specified (i.e. PENDING_APPROVAL).
3. POST /v1/ApprovePaidSubscription for that ARN with the returned ETag — observe HTTP 409 ConflictException "the subscription is ACTIVE; only a PENDING_APPROVAL subscription can be approved": the documented approval step is unreachable for a request that omitted approvalMode.
4. For contrast, repeat step 1 with "approvalMode":"MANUAL" — status is PENDING_APPROVAL and the approval call succeeds, showing the only difference is the default the handler applies.

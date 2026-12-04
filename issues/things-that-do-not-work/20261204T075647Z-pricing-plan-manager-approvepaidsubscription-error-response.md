Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: a2749f753cfda81e3dad36c06b572a5d6eb310ca

# ApprovePaidSubscription answers a non-PENDING_APPROVAL subscription with 409 ConflictException, the class this crate's own sibling handler states is wrong for "not in the required state"

_Filed: 2026-12-04T07:56:47Z_
_Operation: ApprovePaidSubscription | Class: error-response_

> _Note: this issue was identified against the code base at commit `a2749f753cfda81e3dad36c06b572a5d6eb310ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ApprovePaidSubscription refuses a subscription whose status is not PENDING_APPROVAL with the modelled ConflictException (HTTP 409) and an inline, hand-written sentence of its own. That is the refusal class this crate states, in two places, is NOT the one for "the subscription is not in the state this operation requires":

* `cancel_subscription_change.rs` refuses the same kind of condition (the record is not in the state the operation needs) with ValidationException and the comment there explicitly rules the conflict out for this class.
* `state/subscription_change_admission.rs` states the rule for every mutator of a subscription: a status the operation's own documentation names no branch for is the modelled business-rule refusal `ValidationException`, HTTP 400 — and the module owns the wording, so "a caller reading a refusal reads the statuses the call it made is admitted in".

ApprovePaidSubscription is a mutator whose documentation names exactly one branch ("Approves a subscription that is in PENDING_APPROVAL status"); a record in ACTIVE, SYNC_IN_PROGRESS or FAILED names no branch. Yet the handler neither asks `crate::state::status_admits_change` nor words the refusal through `crate::state::status_admission_refusal`: it holds a second, inline reading of the status rule, in a different error class (409 vs 400) and a different sentence from the three sibling mutators that refuse the very same record state at the very same instant.

The Smithy model's own error docs point the same way as the crate's rule: ValidationException's documented trigger names this condition verbatim, while ConflictException's names the If-Match case. The crate already classifies the If-Match case separately (`state::stale_etag`), so the 409 here is not the ETag conflict ConflictException documents.

Consequence: a client that branches on the error code sees a retryable state conflict ("Retrieve the latest version and retry") for a condition that is not retryable — re-reading an ACTIVE subscription and re-approving it with the fresh ETag loops forever — and sees a different code/status for "wrong state" depending on which of this service's mutators it called.

## Evidence

Handler, services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/ops/approve_paid_subscription.rs:205-220:
```
        // "Approves a subscription that is in PENDING_APPROVAL status": there is nothing
        // to approve in any other status, so the request conflicts with the current state
        // of the resource.
        if record.status != crate::state::Status::PendingApproval {
            let status = record.status.wire();
            return Err(ApprovePaidSubscriptionErrorModeled::ConflictException(
                ConflictException {
                    message: format!(
                        "the subscription is {status}; only a PENDING_APPROVAL subscription \
                         can be approved"
                    ),
                    resource_id: arn,
                },
            )
            .into());
        }
```

The crate's own classification rule, src/ops/cancel_subscription_change.rs:209-213:
```
        // "Cancels a PENDING scheduled change": a subscription carrying none is not in the
        // state this operation requires, which is the modelled business-rule refusal
        // (`ValidationException`, HTTP 400, "… the subscription might not be in the required
        // state for this operation") and not the conflict, which answers a request weighed
        // against the record's current VERSION or against a change already in flight on it.
```

The same rule, src/state/subscription_change_admission.rs:17-28:
```
//! So the record's STATUS is weighed before a mutator writes anything, and a status the
//! operation's own documentation names no branch for is the modelled business-rule refusal
//! (`ValidationException`, HTTP 400 — "The request failed a business rule validation … or
//! the subscription might not be in the required state for this operation"), which leaves
//! the stored record exactly as it stood.
...
//! two mutators of one record cannot hold two readings of whether it admits a change, and a
//! caller reading a refusal reads the statuses the call it made is admitted in.
```
and src/state/subscription_resources.rs:54-56: "the half of that question that is about the record's STATUS is [`super::subscription_change_admission`]'s, which every operation that changes a subscription asks".

Sibling mutators do exactly that — src/ops/cancel_subscription.rs:215-227 calls `crate::state::status_admits_change(...)` and `crate::state::status_admission_refusal(...)`; src/state/subscription_resources.rs:296-298 does the same for Associate/Disassociate via `state_admits_a_resource_change`.

Smithy model (`smithy_query(query="shape", shape="ValidationException,ConflictException")`):
* ValidationException, httpError 400 — "The request failed a business rule validation. For example, the specified resource might already be associated with another subscription, **or the subscription might not be in the required state for this operation**."
* ConflictException, httpError 409 — "The request conflicts with the current state of the resource. **This typically occurs when the `ETag` value in the `If-Match` header does not match the current version of the subscription.** Retrieve the latest version and retry." (and this crate answers the If-Match case elsewhere, src/state.rs:585-592 `stale_etag`).

Test coverage that currently pins the 409 (both assert the status/code only, with no reason beyond restating it): tests/all/subscription_lifecycle.rs:944-948 ("approving an already-active subscription must conflict") and tests/all/approval_mode_tier_default.rs:277-287 ("an already active subscription has nothing to approve"). Contrast tests/all/cancel_subscription_status_admission.rs:408-479 `every_mutator_reads_one_record_state_the_same_way`, whose doc says "At one instant, against one record, every mutator of a subscription reads its status the same way" and asserts `(400, Some("ValidationException"))` with the shared sentence — for CancelSubscription, AssociateResourcesToSubscription and DisassociateResourcesFromSubscription, with ApprovePaidSubscription absent from the list.

## Steps to Reproduce

1. Boot the emulator and CreateSubscription a CloudFront PRO plan with approvalMode=MANUAL; the subscription is returned in PENDING_APPROVAL with an ETag.
2. Call ApprovePaidSubscription with that arn and If-Match set to the returned ETag: 200, status ACTIVE, new ETag.
3. Call ApprovePaidSubscription again with the arn and the NEW (current) ETag.
4. Observe HTTP 409 with x-amzn-errortype ConflictException and message "the subscription is ACTIVE; only a PENDING_APPROVAL subscription can be approved".
5. Call CancelSubscription on a SYNC_IN_PROGRESS subscription in the same emulator (see tests/all/cancel_subscription_status_admission.rs) and observe HTTP 400 ValidationException with the shared "… only while it is …" sentence: two mutators of the same service answer the same class of wrong-state condition with different statuses, codes and wordings.

Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 55d8740f9acd891ae7c0466b1ce3506c82bff470

# A stale If-Match is answered ValidationException (400) on every mutator, but ConflictException's own model doc names exactly that trigger

_Filed: 2026-12-06T16:04:43Z_
_Operation: ApprovePaidSubscription | Class: error-response_

> _Note: this issue was identified against the code base at commit `55d8740f9acd891ae7c0466b1ce3506c82bff470`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every mutating operation of this service enforces the `@required` `ifMatch` header against the record's current eTag through `ComAmazonawsPricingplanmanagerAwspricingplanmanagerState::resolve_for_mutation`, and answers a mismatch with `crate::state::stale_etag(..)`, which builds a `ValidationException` (HTTP 400, `resourceId: None`).

The model partitions the two client errors explicitly, and the If-Match case falls on the other side of that partition:

* `ConflictException` (HTTP 409) is documented: "The request conflicts with the current state of the resource. This typically occurs when the `ETag` value in the `If-Match` header does not match the current version of the subscription. Retrieve the latest version and retry." — the ETag/If-Match mismatch is the documented trigger of this error, and its `resourceId` member is `@required` ("The identifier of the resource that has a conflicting state").
* `ValidationException` (HTTP 400) is documented for something else entirely: "The request failed a business rule validation. For example, the specified resource might already be associated with another subscription, or the subscription might not be in the required state for this operation." — it names the resource-already-subscribed case and the wrong-status case, and says nothing about an entity tag.

So the one failure mode the model attaches to `ConflictException` is the one failure mode no handler of this crate ever answers with it: the six mutators (`ApprovePaidSubscription`, `AssociateResourcesToSubscription`, `CancelSubscription`, `CancelSubscriptionChange`, `DisassociateResourcesFromSubscription`, `UpdateSubscription`) all answer it 400 `ValidationException`. A client doing optimistic concurrency branches on the code — re-read the subscription and retry on 409, surface the call as a bad request on 400 — so the wrong class turns a retryable version conflict into a non-retryable input error, and the response also drops the `resourceId` the conflict shape requires (the subscription whose state conflicts).

The crate is aware of the model sentence and overrides it on the strength of an uncited recording (see evidence); that rationale is reported here for the reviewer rather than hidden, because the model sentence is the only thing either side can be checked against from the repo.

## Evidence

Model, `smithy_query(query="shape", shape="ConflictException")` — httpError 409, `resourceId` required:
> "The request conflicts with the current state of the resource. This typically occurs when the `ETag` value in the `If-Match` header does not match the current version of the subscription. Retrieve the latest version and retry."

Model, `smithy_query(query="shape", shape="ValidationException")` — httpError 400:
> "The request failed a business rule validation. For example, the specified resource might already be associated with another subscription, or the subscription might not be in the required state for this operation."

Handler side — `services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state.rs:585`:
```
pub fn stale_etag(if_match: &str) -> ValidationException {
    ValidationException {
        message: format!(
            "Invalid or outdated ETag '{if_match}': retrieve current ETag and retry."
        ),
        resource_id: None,
```
and its own doc comment at `state.rs:580-584`, which states the override and its (uncited) ground:
```
/// re-reads the resource to learn the current tag — so this is the modelled
/// `ValidationException` (HTTP 400), which is the class AWS was recorded answering a
/// subscription mutation that carried a tag it had not issued; the model's
/// `ConflictException` text names the `If-Match` case, so the recording is what decides it
/// here.
```

Call sites, one per mutator: `src/ops/approve_paid_subscription.rs:198-200`, `src/ops/cancel_subscription.rs:203-205`, `src/ops/cancel_subscription_change.rs:201-203`, `src/ops/update_subscription.rs:209-211`, `src/ops/disassociate_resources_from_subscription.rs:209-212`, `src/ops/associate_resources_to_subscription.rs:330-332` — each maps `crate::state::PreconditionFailure::ETagMismatch` to its own `ValidationException` variant, e.g. `src/ops/approve_paid_subscription.rs:198`:
```
            Err(crate::state::PreconditionFailure::ETagMismatch) => {
                return Err(ApprovePaidSubscriptionErrorModeled::ValidationException(
                    crate::state::stale_etag(&if_match),
```

Test coverage that pins the current class (would need updating with the fix): `tests/all/subscription_refusal_surface.rs:364` `a_stale_if_match_is_a_validation_failure_that_echoes_the_tag`, asserting `refused.status, 400` (line 392) and `Some("ValidationException")` (line 398) across `GetSubscription`/`CancelSubscription`/`UpdateSubscription`/`ApprovePaidSubscription`/`AssociateResourcesToSubscription` rows; its header states the reason at lines 20-21: "An `If-Match` that is not the subscription's current entity tag is an input the caller must correct, not a conflict with the record's state". The model sentence quoted above contradicts that reason by naming the If-Match mismatch as `ConflictException`'s own trigger.

## Steps to Reproduce

1. POST /v1/CreateSubscription with {"planFamily":"CloudFront","planTier":"FREE","resourceArns":[<one distribution ARN>,<one web ACL ARN>],"approvalMode":"IMMEDIATE"} and note the `ETag` response header (e.g. `2`).
2. POST /v1/CancelSubscription with {"arn":"<arn>"} and header `If-Match: 999` (a tag this service never issued for that record).
3. Observe HTTP 400 with `__type` `ValidationException` and message `Invalid or outdated ETag '999': retrieve current ETag and retry.`, and no `resourceId`.
4. Expected per `ConflictException`'s model documentation ("This typically occurs when the ETag value in the If-Match header does not match the current version of the subscription"): HTTP 409 `ConflictException` carrying the subscription in its `@required` `resourceId`.
5. Repeat with `ApprovePaidSubscription`, `UpdateSubscription`, `AssociateResourcesToSubscription`, `DisassociateResourcesFromSubscription` and `CancelSubscriptionChange` — all six answer 400 `ValidationException`.

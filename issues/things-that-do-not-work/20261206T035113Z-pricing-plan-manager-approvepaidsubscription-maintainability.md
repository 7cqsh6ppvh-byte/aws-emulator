Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: bb134d5428e478141cfeb7d516c7f2a380db95a2

# The PreconditionFailure -> modelled-error mapping is hand-copied into five handlers instead of being stated once like the sibling resource-change mapping

_Filed: 2026-12-06T03:51:13Z_
_Operation: ApprovePaidSubscription | Class: maintainability_

> _Note: this issue was identified against the code base at commit `bb134d5428e478141cfeb7d516c7f2a380db95a2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate already states, in its own words, that the choice of which modelled error class answers a shared refusal belongs in ONE place rather than once per handler, and it implements that for resource-change refusals via `ResourceChangeError::into_operation_error(conflict, validation)` — a function that takes the asking operation's two error constructors and returns the right one. The identical rule for `state::PreconditionFailure` (NotFound -> `ResourceNotFoundException(subscription_not_found(arn))`, ETagMismatch -> `ValidationException(stale_etag(if_match))`) is instead hand-copied as a verbatim `match` into five handlers, and a sixth (`AssociateResourcesToSubscription`) wraps it in a private `resolve` helper of its own. Six copies of one decision can drift: changing which class an arm answers with, or adding a third `PreconditionFailure` arm, has to be edited in six places. The fix is the mapping the crate already uses next door — a `PreconditionFailure::into_operation_error(not_found, validation)` the handlers call with their own two constructors — which changes no response and no existing test.

## Evidence

The rule the crate states for exactly this situation — services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state/subscription_resources.rs:214-218:
```
    /// Which class each arm is answered with is ONE rule, the same for every operation that
    /// changes a subscription's resource set, so it is stated here rather than once per
    /// handler: an operation names only its own two constructors, and an arm added to this
    /// enum, or a change of which class an arm answers with, is made in a single place
    /// instead of having to be repeated in each handler that could drift from it.
```

The same decision, copied per handler instead. src/ops/approve_paid_subscription.rs:188-204:
```
        let record = match store.resolve_for_mutation(&arn, &if_match) {
            Ok(record) => record,
            Err(crate::state::PreconditionFailure::NotFound) => {
                return Err(
                    ApprovePaidSubscriptionErrorModeled::ResourceNotFoundException(
                        crate::state::subscription_not_found(&arn),
                    )
                    .into(),
                );
            }
            Err(crate::state::PreconditionFailure::ETagMismatch) => {
                return Err(ApprovePaidSubscriptionErrorModeled::ValidationException(
                    crate::state::stale_etag(&if_match),
                )
                .into());
            }
        };
```
The same block appears at src/ops/cancel_subscription.rs:195-209, src/ops/cancel_subscription_change.rs:191-207, src/ops/update_subscription.rs:201-215 and src/ops/disassociate_resources_from_subscription.rs:199-217, each differing only in the operation's error-enum name; and src/ops/associate_resources_to_subscription.rs:318-338 is a sixth copy, already factored into a private helper:
```
fn resolve<'store>(
    store: &'store mut crate::state::ComAmazonawsPricingplanmanagerAwspricingplanmanagerState,
    arn: &str,
    if_match: &str,
) -> Result<&'store mut crate::state::SubscriptionRecord, AssociateResourcesToSubscriptionError> {
    store.resolve_for_mutation(arn, if_match).map_err(|failure| {
        match failure {
            crate::state::PreconditionFailure::NotFound => { ... }
            crate::state::PreconditionFailure::ETagMismatch => { ... }
```
Compare the existing single statement it should look like — src/state/subscription_resources.rs:219-228 (`into_operation_error`) and its two call sites, src/ops/associate_resources_to_subscription.rs:346-357 and src/ops/disassociate_resources_from_subscription.rs:256-267.

Test coverage that must stay unchanged: tests/all/subscription_refusal_surface.rs (rules 2 and 3 of its header: the 404 `Subscription not found: <arn>` sentence and the 400 `Invalid or outdated ETag '<tag>': retrieve current ETag and retry.` sentence, asserted across every ARN-taking operation — see `a_stale_if_match_is_a_validation_failure_that_echoes_the_tag` at tests/all/subscription_refusal_surface.rs:364), tests/all/subscription_lifecycle.rs:289-385, tests/all/cancel_completes_after_a_refused_cancel.rs:115-141 and tests/all/listed_token_is_the_if_match_token.rs:338-365.

## Steps to Reproduce

1. grep -n 'PreconditionFailure::NotFound' services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/ops/*.rs — six handlers each carry their own copy of the two-arm mapping.
2. Read src/state/subscription_resources.rs:214-228: the crate states that this exact kind of per-arm class choice is to live in one place and already does so for `ResourceChangeError`.
3. Observe that no equivalent exists for `PreconditionFailure` (src/state.rs:516-523, :709-722), so the six copies are free to drift.
4. Confirm the behaviour is pinned: run the crate's integration suites named above; they assert the 404 and 400 sentences for every operation, so a single shared mapping must reproduce them byte for byte.

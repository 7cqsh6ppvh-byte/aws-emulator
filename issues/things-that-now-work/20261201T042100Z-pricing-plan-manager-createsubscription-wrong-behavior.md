Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 73eeb8df2b98db7b0807cf46a86c24c4082563a4

# A clientToken replay is weighed against the subscription's CURRENT fields, so an identical retry after any tier/resource change is refused 409

_Filed: 2026-12-01T04:21:00Z_
_Operation: CreateSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `73eeb8df2b98db7b0807cf46a86c24c4082563a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateSubscription` resolves a replayed `clientToken` to the stored record and then compares the REQUEST's identifying members against that record's *current* fields (`plan_tier`, `usage_level`, `resource_arns`). Those three fields are mutable after the mint — `UpdateSubscription` writes `plan_tier`/`usage_level`, `AssociateResourcesToSubscription`/`DisassociateResourcesFromSubscription` write `resource_arns`, and `apply_due_changes` writes `plan_tier`/`usage_level` when a downgrade falls due — so the comparison drifts away from the request the token actually stands for. Two wrong answers follow from the one comparison:

1. False negative: replaying the VERBATIM original `CreateSubscription` body after the subscription has been upgraded (or had a resource associated) no longer matches, so the handler answers HTTP 409 `ConflictException` "The clientToken matches a previous request but the request parameters differ" — for a request whose parameters are byte-for-byte the first one. The model promises the opposite, and the message the caller is handed is factually false.
2. False positive: a request that was NEVER made — the same token with the tier the subscription was later moved to — now matches, so it is answered with the stored subscription instead of the modelled conflict, i.e. the token's protection is handed to a different request than the one it was minted for.

A second symptom of the same gap: the handler deliberately drops the store guard across the CloudFront eligibility `await` and, on re-acquiring it, re-runs `apply_due_changes` and `resource_in_another_subscription` but NOT the idempotency lookup. A client retry sent while the first call is still inside that `await` therefore never sees the first call's record: with the same resources it is refused 400 ("resource must belong to your account and not be used in another subscription"), and with any other resource set it inserts a SECOND subscription whose `insert_subscription` overwrites `idempotency[token]`, leaving two live records carrying one token — after which removing either record drops the other's token entry, the exact drift `insert_subscription`'s own comment says cannot happen.

## Evidence

Model (the promise being broken) — `smithy_query(query="doc", shape="CreateSubscriptionInput", member="clientToken")`:
"A unique, case-sensitive identifier that you provide to ensure that the request is handled only once. If you send the same request with the same client token, the API returns the original response without creating a duplicate subscription."

The comparison, against the record's current fields — `services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state/subscription_identity.rs:52-58`:
```rust
    pub fn matches(&self, record: &SubscriptionRecord) -> bool {
        self.plan_family == record.plan_family
            && self.plan_tier == record.plan_tier
            && self.usage_level == record.usage_level.as_deref()
            && self.approval_mode == record.approval_mode
            && same_resources(self.resource_arns, &record.resource_arns)
    }
```
The handler that refuses on it — `src/ops/create_subscription.rs:272-287`:
```rust
            if let Some(existing) = client_token
                .as_deref()
                .and_then(|token| store.idempotency.get(token))
                .and_then(|arn| store.subscriptions.get(arn))
            {
                if !requested.matches(existing) {
                    return Err(CreateSubscriptionErrorModeled::ConflictException(
                        crate::state::client_token_parameters_differ(&existing.arn),
```

The fields it compares ARE written after the mint — `src/ops/update_subscription.rs:262-265` `record.plan_tier = plan_tier; ... record.usage_level = usage_level;`; `src/ops/associate_resources_to_subscription.rs:295` `record.resource_arns = covering;`; `src/ops/disassociate_resources_from_subscription.rs:253` `record.resource_arns = retained;`; `src/state.rs:714-717` (`apply_due_changes`) `record.plan_tier = tier; ... record.usage_level = change.usage_level;`.

The crate's own rule, which the implementation keeps only for the fields no handler rewrites — `src/state/subscription_identity.rs:207-209` (test doc):
"RULE: what the subscription has DONE since it was minted is not part of its identity — a replay of the token is still the same request once the subscription has taken a change of its own."
That test (`a_replay_matches_a_record_that_has_moved_on`, :210-223) only moves `status`, `status_reason` and `scheduled_change`; no test moves `plan_tier`, `usage_level` or `resource_arns` before replaying, and the integration replay test `tests/all/subscription_lifecycle.rs:250-279` (`a_repeated_client_token_returns_the_original_subscription`) replays immediately with no intervening mutation — so neither direction of the drift is pinned.

The dropped-guard symptom — `src/ops/create_subscription.rs:266-288` (comment and block): "Neither path writes anything. The guard is taken and DROPPED here: the eligibility gate below asks another service, and no lock of this store may be held across that call." then `src/ops/create_subscription.rs:310-347` re-locks and re-runs only the clock and the resource gates ("Up to the clock first, exactly as the read above was", :311), with no second `store.idempotency` lookup; and `src/state.rs:620-628`:
```rust
    /// The caller must have checked [`Self::at_capacity`] first; this is the one place a
    /// subscription enters the store, so the two maps cannot drift apart.
    pub fn insert_subscription(&mut self, record: SubscriptionRecord) {
        if let Some(token) = record.client_token.clone() {
            self.idempotency.insert(token, record.arn.clone());
```

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution>,<web acl>],"approvalMode":"IMMEDIATE","clientToken":"tok-1"} — HTTP 200; note the arn and the ETag.
2. POST /v1/UpdateSubscription {"arn":"<arn>","planTier":"PREMIUM"} with that ETag as If-Match — HTTP 200, the upgrade is applied immediately (planTier PREMIUM).
3. Re-send the step-1 body verbatim (same clientToken "tok-1", same planTier "PRO") — observe HTTP 409 ConflictException "The clientToken matches a previous request but the request parameters differ. Reuse a clientToken only for an identical request.", although it is the identical request the token was minted for; expected per the clientToken doc: the original response and no duplicate.
4. Now send the same token with "planTier":"PREMIUM" — a request never made before — and observe HTTP 200 returning the stored subscription, i.e. the token answers for a request that is not the original.
5. Same with resources: create with token "tok-2" over [<distribution>,<web acl>], POST /v1/AssociateResourcesToSubscription adding a hosted zone, then replay the token-"tok-2" create body verbatim — HTTP 409 for an identical request.
6. Concurrency symptom: send two CreateSubscription calls carrying the same clientToken at the same time (the canonical client retry) so both enter the handler before either reaches `store.insert_subscription`; with identical resources the second is answered 400 "resource must belong to your account and not be used in another subscription" instead of the original response, and with different resources two subscriptions are stored under one idempotency entry.

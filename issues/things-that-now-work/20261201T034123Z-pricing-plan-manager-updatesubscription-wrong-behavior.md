Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 6a5fe7b28563a206174205d3848510563b17781f

# UpdateSubscription moves a subscription to a tier that does not cover the resources it holds

_Filed: 2026-12-01T03:41:23Z_
_Operation: UpdateSubscription | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `6a5fe7b28563a206174205d3848510563b17781f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The tier a subscription is on decides which resources it may cover: this crate's eligibility rule says the FREE tier does not cover a CloudFront KeyValueStore while every paid tier does, and `CreateSubscription` and `AssociateResourcesToSubscription` both run the resource set through `ineligible_resources(...).refusal(&plan_tier)` before they write.

`UpdateSubscription` is the operation that CHANGES the tier, and it never asks that question. It validates the new tier against the plan catalog only, then either writes the tier in place (upgrade) or schedules a DOWNGRADE that `apply_due_changes` later writes with no check either. The result is a stored subscription on the FREE tier covering a KeyValueStore — exactly the state the crate refuses to create and refuses to associate into, reported by `GetSubscription`/`ListSubscriptions` as a live FREE subscription. From there the record is also wedged for association: any further `AssociateResourcesToSubscription` on it is weighed against the now-FREE tier.

## Evidence

The rule and the helper this crate already has, `src/state/resource_eligibility.rs:219-227`:
```rust
/// Only one resource kind is placed by the tier (see the module docs): a CloudFront
/// KeyValueStore, which the free tier does not carry and every paid tier does. ...
fn covered_by_plan_tier(plan_tier: &str, value: &str) -> bool {
    !super::is_free_plan_tier(plan_tier) || !names_a_key_value_store(value)
}
```

Paths that call it — `src/ops/create_subscription.rs:298-308`:
```rust
        let ineligible = crate::state::ineligible_resources(
            ctx, &region, &plan_family, &plan_tier, &resource_arns,
        ).await;
        if let Some(refusal) = ineligible.refusal(&plan_tier) {
            return Err(CreateSubscriptionErrorModeled::ValidationException(refusal).into());
```
and `src/ops/associate_resources_to_subscription.rs:269-282` (the same two calls).

The path that does not: `src/ops/update_subscription.rs:225-266` — the only tier gate is `crate::state::resolve_plan(&record.plan_family, &plan_tier)` (225), then `record.plan_tier = plan_tier;` (262) or `ScheduledChangeRecord::pending_downgrade(now, plan_tier, usage_level)` (256). `grep -rn 'ineligible_resources' src/ops` matches only `create_subscription.rs:298` and `associate_resources_to_subscription.rs:269`.

The state the update produces is one the crate states is refusable, `src/state/resource_eligibility.rs:85-90`:
```rust
pub fn resources_incompatible_with_plan_tier_message(plan_tier: &str) -> String {
    format!("Resources are incompatible with plan tier '{plan_tier}': modify resources or select a different tier.")
```
Test coverage of the rule for the other two writers, `tests/all/plan_tier_incompatibility_refusal.rs:284-335` ("a_create_the_tier_refuses_states_the_same_plan_tier_sentence") and `:116-234` for the association; no suite exercises a tier change into a tier that does not cover the held resources.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution>,<web acl>,<key-value-store>],"approvalMode":"IMMEDIATE"} — HTTP 200 (a paid tier covers a KeyValueStore).
2. POST /v1/UpdateSubscription {"arn":...,"planTier":"FREE"} with the current ETag — observe HTTP 200 and a scheduled DOWNGRADE to FREE.
3. Wait for the downgrade to be applied (or re-read after it falls due) and POST /v1/GetSubscription — observe planTier FREE with the KeyValueStore still in resourceArns.
4. For contrast, POST /v1/CreateSubscription with the same resources and planTier FREE — observe HTTP 400 "Resources are incompatible with plan tier 'FREE': modify resources or select a different tier.", the state the update just produced.

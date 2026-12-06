Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 7d51c69f4bbcb803c8dee005aade57f357fca18a

# A removal can strip the web ACL that fronts a still-covered distribution: the eligibility gate its two sibling writers run is never asked

_Filed: 2026-12-03T02:43:15Z_
_Operation: DisassociateResourcesFromSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `7d51c69f4bbcb803c8dee005aade57f357fca18a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DisassociateResourcesFromSubscription` weighs the set a removal would leave behind against ONE rule only — `crate::state::plan_resource_removal` (status, pending change, the plan family's required KINDS, non-empty). It never asks the crate's other rule about a resulting set, `crate::state::ineligible_resources`, which is the gate that establishes the CloudFront family's documented pair: the covered distribution must be fronted by a web ACL the subscription covers. The handler cannot even ask it — it discards the operation context with `let _ = ctx;` on its first line, and the gate needs `ctx` to reach CloudFront.

Both sibling writers of the same member DO ask it, and both ask it of the set the subscription would end up covering: `CreateSubscription` over the named set, `AssociateResourcesToSubscription` over `covering` (the stored set plus the additions). So a resource set that neither of them would admit can be reached through a removal:

1. Create a CloudFront-family subscription over [distribution D, web ACL A (which fronts D), web ACL B]. `plan_composition_refusal` is satisfied (a distribution and a web ACL are present) and the eligibility gate passes, because D's association IS one of the named web ACLs (A).
2. `DisassociateResourcesFromSubscription(arn, resourceArns=[A])`. `plan_resource_removal` computes `retained = [D, B]`; `unsatisfied_kinds` is empty because B is still a web ACL, so the removal is admitted and written.
3. The stored subscription now covers a distribution fronted by nothing it covers — the state the create gate exists to refuse. Presenting that same set to `CreateSubscription` (or adding D to such a subscription via `AssociateResourcesToSubscription`) is refused 400 "The following resources are not eligible for this subscription tier: <D>."

The removal is not a no-op either: `begin_sync` is called, so the record is rewritten into SYNC_IN_PROGRESS and the subscription afterwards reports (and keeps reporting) flat-rate cover over a pair this service refuses to sell.

## Evidence

The rule the removal path skips — `src/state/resource_eligibility.rs:14-20`:
> "A flat-rate CloudFront plan is bought over a distribution WAF is already protecting, so the pair a request names has to be a REAL pair: the named distribution's own web ACL association — a fact only CloudFront holds — must be the web ACL the same request names. A subscription over a distribution that web ACL does not front would report cover the client does not have, so such a request is refused through the modelled business-rule error (`ValidationException`, HTTP 400 …) and nothing is stored."

The crate's own statement that a resource change is weighed on the set it leaves behind — `src/state/subscription_resources.rs:21-26`:
> "So a request that changes the set is weighed against the set it would LEAVE BEHIND rather than against the resources it names — a subscription covering two resources of a required kind may lose one of them, because what is left still satisfies the family's composition …"
and `src/state/subscription_resources.rs:350-351`, which keeps the second question out of that module: "Whether a resource may join this subscription's PLAN is a different question, and one that may need another service's answer: [`super::resource_eligibility`] owns it."

Sibling 1 — `src/ops/associate_resources_to_subscription.rs:242-257`:
```rust
        // Whether a resource may join this subscription's PLAN is the other question, and
        // it is asked of the set the subscription WOULD cover: a distribution being added
        // is eligible when a web ACL the subscription already covers fronts it, exactly as
        // it would have been had the same resources been named at create time.
        let ineligible = crate::state::ineligible_resources(
            ctx, &region, &plan_family, &plan_tier, &covering,
        ).await.only_named(&resource_arns);
```
Sibling 2 — `src/ops/create_subscription.rs:318-328`: `let ineligible = crate::state::ineligible_resources(ctx, &region, &plan_family, &plan_tier, &resource_arns).await; if let Some(refusal) = ineligible.refusal(&plan_tier) { return Err(... ValidationException(refusal) ...); }`

This handler — `src/ops/disassociate_resources_from_subscription.rs:165` `let _ = ctx;` (the context the gate needs is thrown away), and the only rule it applies, `:223`:
```rust
        let retained = match crate::state::plan_resource_removal(record, &resource_arns) {
```
with the write at `:252-255` `if retained != record.resource_arns { record.resource_arns = retained; record.begin_sync(now); }`. `plan_resource_removal` (`src/state/subscription_resources.rs:309-338`) asks only `state_admits_a_resource_change`, `unsatisfied_kinds(&record.plan_family, &retained)` and `retained.is_empty()` — no eligibility question.

Test coverage: the pair gate is exercised for `CreateSubscription` only. `tests/all/resource_eligibility_grounding.rs:11-15` — "This suite mounts Pricing Plan Manager ALONE … The half where an owning service does answer — a distribution fronted by a named web ACL, one fronted by nothing, one CloudFront does not hold — needs CloudFront and WAFv2 beside this service and lives in `core/router/tests/all/pricing_plan_subscription_resource_eligibility.rs`" — and that cross-service suite only creates subscriptions (`a_cloudfront_subscription_needs_each_distribution_fronted_by_a_named_web_acl`, `the_same_subscription_is_admitted_once_the_web_acl_fronts_the_distribution`); no test removes one of two covered web ACLs. The crate's disassociate suites (`tests/all/disassociate_no_op_removal.rs`, `tests/all/subscription_lifecycle.rs:2300-2380`) cover only removals of non-covered resources and of the sole required resource.

## Steps to Reproduce

1. Mount pricing-plan-manager beside cloudfront and wafv2 (as `core/router/tests/all/pricing_plan_subscription_resource_eligibility.rs` does).
2. wafv2: CreateWebACL A and CreateWebACL B (CLOUDFRONT scope); cloudfront: CreateDistribution D and associate web ACL A with D so CloudFront reports D's WebACLId == A.
3. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[D, A, B],"approvalMode":"IMMEDIATE"} — HTTP 200 (the eligibility gate passes: D is fronted by A, which the request names). Keep the arn and the ETag.
4. POST /v1/DisassociateResourcesFromSubscription {"arn":<arn>,"resourceArns":[A]} with that ETag as If-Match — observe HTTP 200 and resourceArns == [D, B]: the subscription now covers a distribution fronted by no web ACL it covers.
5. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[D, B], ...} (after releasing D and B) — observe HTTP 400 ValidationException "The following resources are not eligible for this subscription tier: <D>.", i.e. the state step 4 stored is one this service refuses to create.

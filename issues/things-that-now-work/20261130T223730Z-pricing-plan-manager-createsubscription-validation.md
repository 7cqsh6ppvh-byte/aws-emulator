Issue-Severity: HIGH
Issue-Gap-Class: validation
Issue-Commit: 51cb761685f87067b71bde2045b6f6aca4d91d2b

# CreateSubscription never checks the CloudFront plan family's required resource composition

_Filed: 2026-11-30T22:37:30Z_
_Operation: CreateSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `51cb761685f87067b71bde2045b6f6aca4d91d2b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateSubscription` applies four gates to `resourceArns` — the set must name no resource twice, the plan must be on offer, every entry must be written as a resource ARN, and (only for a named CloudFront *distribution*, and only when this emulator's CloudFront can be asked) the distribution must be fronted by a web ACL the same request names. Nothing checks the family's documented COMPOSITION, so a `planFamily: CloudFront` subscription is created over a set that provides no CloudFront distribution and no WAF web ACL at all (e.g. a single Route 53 hosted zone, or distributions with no web ACL).

The crate already implements that composition rule — `unsatisfied_kinds` in `src/state/subscription_resources.rs` — but calls it only from `plan_resource_removal`. The result is a record the crate's own rule treats as inadmissible: for a CloudFront subscription created without a required kind, EVERY `DisassociateResourcesFromSubscription` call is refused 400 "Resources are incompatible with plan tier …", including a removal that names nothing the subscription covers — the exact request the crate pins as a 200 no-op for a compliant record. The resource set is also unchangeable in the other direction in spirit: the subscription is permanently stuck with whatever the create admitted.

## Evidence

Smithy (`smithy_query(query="doc", shape="CreateSubscriptionInput", member="resourceArns")`): "The ARNs of the resources to include in the subscription. Specify one or more supported resources. … For subscriptions in the CloudFront plan family, the resources must include exactly one Amazon CloudFront distribution and exactly one WAF web ACL. You can also include other supported resources, such as Amazon Route 53 hosted zones and CloudFront KeyValueStores."

Handler — every gate `CreateSubscription` applies, none of them the composition:
`services/.../src/ops/create_subscription.rs:202` `if let Some(refusal) = crate::state::duplicate_resource_refusal(&resource_arns) {`
`services/.../src/ops/create_subscription.rs:212` `if let Err(refusal) = crate::state::resolve_plan(&plan_family, &plan_tier) {`
`services/.../src/ops/create_subscription.rs:222` `if let Some(refusal) = crate::state::malformed_resource_refusal(&resource_arns) {`
`services/.../src/ops/create_subscription.rs:298-308` `let ineligible = crate::state::ineligible_resources(ctx, &region, &plan_family, &plan_tier, &resource_arns).await;` — and that gate asks nothing when the set names no distribution (`src/state/resource_eligibility.rs:209-211`: `let Some(id) = distribution_id(resource_arn) else { continue; };`).

The rule the crate DOES implement, and the only call site:
`services/.../src/state/subscription_resources.rs:9-11` (module doc) "the associated resources must always include exactly one Amazon CloudFront distribution and exactly one WAF web ACL. You cannot remove these required resources."
`services/.../src/state/subscription_resources.rs:109-119` `fn unsatisfied_kinds(plan_family: &str, resource_arns: &[String]) -> Vec<RequiredKind>`
`services/.../src/state/subscription_resources.rs:269-273` (inside `plan_resource_removal`) `if !unsatisfied_kinds(&record.plan_family, &retained).is_empty() { return Err(ResourceChangeRefusal::IncompatibleWithPlanTier(record.plan_tier.clone())); }` — `retained` equals the stored set for a removal that names nothing covered (`:240-243` "The returned set is therefore EQUAL to the stored one for a request that removes nothing at all"), so the refusal fires on a no-op too.

The no-op rule this breaks for such records: `services/.../tests/all/disassociate_no_op_removal.rs:59-135` `a_removal_naming_nothing_the_subscription_covers_writes_nothing` asserts 200 — and every CloudFront row there is created holding BOTH required kinds (`:79-98` `held: vec![distribution("E1NOOP"), web_acl("acl-noop"), …]`), so no test covers a record the create admitted without them.

Tests that currently depend on the missing gate: `services/.../tests/all/resource_eligibility_grounding.rs:97-102` row "the CloudFront family over a distribution alone" expects 200, and `services/.../tests/all/subscription_wire_form.rs:199-203` builds every CloudFront body from distributions only (`format!("arn:aws:cloudfront::{ACCOUNT}:distribution/E{subscription}X{index}")`) — the stated reason there is about the eligibility gate having no owning service to ask, which the composition rule does not need.

## Steps to Reproduce

1. POST /v1/CreateSubscription with {"planFamily":"CloudFront","planTier":"FREE","resourceArns":["arn:aws:route53:::hostedzone/Z1D633PJN98FT9"],"approvalMode":"IMMEDIATE"} — observe 200 and a stored CloudFront subscription that holds neither a CloudFront distribution nor a WAF web ACL, contrary to the `resourceArns` note.
2. POST /v1/GetSubscription with that arn — the record reads back, so the invalid set is persisted.
3. POST /v1/DisassociateResourcesFromSubscription with {"arn":"<arn>","resourceArns":["arn:aws:route53:::hostedzone/Z9NEVERHELD"]} and the current ETag as If-Match — observe HTTP 400 ValidationException "Resources are incompatible with plan tier 'FREE': modify resources or select a different tier." even though the request takes nothing off the set, where `disassociate_no_op_removal.rs` pins 200 and an unchanged record for the same call against a compliant subscription.
4. Repeat step 1 with {"planFamily":"CloudFront","planTier":"PRO","resourceArns":["arn:aws:cloudfront::<account>:distribution/E1A2B3C4D5E6F7"]} (no web ACL) — observe 200, and the same permanent 400 on any disassociate against it.

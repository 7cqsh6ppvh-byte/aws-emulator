Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 72ef480abf6b97a5bab97b1a47a513fcc5ffb598

# CloudFront composition gate checks presence, not the documented "exactly one" distribution / web ACL

_Filed: 2026-12-06T01:58:54Z_
_Operation: CreateSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `72ef480abf6b97a5bab97b1a47a513fcc5ffb598`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

For the CloudFront plan family the model does not say "at least one" of each required kind — it says EXACTLY one. The create-time composition gate (`crate::state::plan_composition_refusal` -> `composition_refusal` -> `unsatisfied_kinds`) only asks whether SOME entry of the request provides each required kind, so a CloudFront-family `CreateSubscription` naming two CloudFront distributions (or two WAF web ACLs) is admitted and the record is persisted. The crate then carries that forbidden composition for the rest of the subscription's life: because `plan_resource_removal` weighs only the set left behind, a subscription holding two distributions may also drop one of them, which is the other half of the same documented rule (`DisassociateResourcesFromSubscription`: "You cannot remove these required resources"). The crate's own test module quotes the "exactly one" sentence verbatim and then pins the two-of-a-kind set as a 200, so the quoted rule and the implemented rule disagree inside this crate too.

## Evidence

Smithy, `smithy_query(query="doc", shape="CreateSubscriptionInput", member="resourceArns")`: "For subscriptions in the CloudFront plan family, the resources must include **exactly one** Amazon CloudFront distribution and **exactly one** WAF web ACL. You can also include other supported resources, such as Amazon Route 53 hosted zones and CloudFront KeyValueStores."

Handler gate — services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/ops/create_subscription.rs:237-241:
```
        if let Some(refusal) =
            crate::state::plan_composition_refusal(&plan_family, &plan_tier, &resource_arns)
```

The rule it calls only checks PRESENCE — services/.../src/state/subscription_resources.rs:130-140:
```
fn unsatisfied_kinds(plan_family: &str, resource_arns: &[String]) -> Vec<RequiredKind> {
    required_kinds(plan_family)
        .iter()
        .copied()
        .filter(|kind| {
            !resource_arns
                .iter()
                .any(|held| required_kind(held) == Some(*kind))
        })
        .collect()
}
```
and src/state/subscription_resources.rs:163-165: `if unsatisfied_kinds(plan_family, resource_arns).is_empty() { return None; }` — no count is ever compared, so two distributions satisfy the gate.

The crate contradicts itself: tests/all/subscription_plan_composition.rs:8-10 quotes "the resources must include exactly one Amazon CloudFront distribution and exactly one WAF web ACL", while tests/all/subscription_plan_composition.rs:216-226 pins the opposite as admitted:
```
        Case {
            label: "two resources of a required kind",
            family: "CloudFront",
            tier: "PREMIUM",
            named: vec![
                distribution("E4SATISFY"),
                distribution("E5SATISFY"),
                web_acl("acl-satisfy-4"),
                web_acl("acl-satisfy-5"),
            ],
        },
```
asserted `created.status == 200` at tests/all/subscription_plan_composition.rs:251-255. The module doc that states the reason for the at-least-one reading (src/state/subscription_resources.rs:22-24: "a subscription covering two resources of a required kind may lose one of them") is about REMOVAL, and the quoted sentence contradicts its premise that such a subscription may exist.

## Steps to Reproduce

1. POST /v1/CreateSubscription with {"planFamily":"CloudFront","planTier":"PREMIUM","resourceArns":["arn:aws:cloudfront::000000000000:distribution/E4SATISFY","arn:aws:cloudfront::000000000000:distribution/E5SATISFY","<web acl arn>"],"approvalMode":"IMMEDIATE"}
2. Observe 200 and a stored subscription covering TWO CloudFront distributions, although `resourceArns` is documented as "must include exactly one Amazon CloudFront distribution".
3. POST /v1/GetSubscription for the minted arn — the forbidden composition reads back.
4. POST /v1/DisassociateResourcesFromSubscription removing one of the two distributions with the current ETag — observe 200, because `plan_resource_removal` only checks that the set left behind still provides the kind.

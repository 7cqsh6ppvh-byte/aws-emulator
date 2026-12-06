Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 114b42c34c02a443fc3989ff22acd8a6486f7364

# The CloudFront family's "exactly one distribution and exactly one web ACL" composition is enforced only as "at least one", so a second distribution or web ACL is admitted

_Filed: 2026-12-02T13:24:00Z_
_Operation: AssociateResourcesToSubscription | Class: validation_

> _Note: this issue was identified against the code base at commit `114b42c34c02a443fc3989ff22acd8a6486f7364`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states the CloudFront plan family's resource composition as an EXACT multiplicity: the resources of a CloudFront-family subscription "must include exactly one Amazon CloudFront distribution and exactly one WAF web ACL". The crate quotes that sentence in three places (the Associate handler header, the Disassociate handler header, and the module header of the rule itself) but implements only the PRESENCE half of it:

* `AssociateResourcesToSubscription` runs no composition check at all — its only resource-set rules are the already-associated test and the modelled 1..10 count — so adding a SECOND CloudFront distribution (or a second WAF web ACL) to a CloudFront-family subscription answers 200 and the stored set then names two resources of a kind the model says there must be exactly one of.
* `CreateSubscription`'s composition gate (`plan_composition_refusal` -> `unsatisfied_kinds`) asks only which required kinds NO resource provides, so a create naming two distributions and one web ACL is admitted as well.

The result is a stored subscription whose resource set the model's own sentence excludes, reported by `GetSubscription`/`ListSubscriptions` as a live CloudFront subscription, and `DisassociateResourcesFromSubscription` then treats one of the two as droppable ("what is left still satisfies the family's composition"), which is only true under the at-least-one reading.

Nothing in the crate grounds the narrower reading: the module header quotes "exactly one" verbatim and the code under it filters on presence only. The two places that pin the current acceptance do so without a reason for the divergence — the integration row's own comment quotes the "exactly one" sentence while expecting 200 for two distributions.

## Evidence

Model — `smithy_query(query="doc", shape="CreateSubscriptionInput", member="resourceArns")`:
> "For subscriptions in the CloudFront plan family, the resources must include **exactly one** Amazon CloudFront distribution and **exactly one** WAF web ACL. You can also include other supported resources, such as Amazon Route 53 hosted zones and CloudFront KeyValueStores."

Model — `smithy_query(query="doc", shape="DisassociateResourcesFromSubscription")`:
> "For subscriptions in the CloudFront plan family, the associated resources must always include exactly one Amazon CloudFront distribution and exactly one WAF web ACL. You cannot remove these required resources."

The same sentence, quoted by the handler that admits the second one — `src/ops/associate_resources_to_subscription.rs:52-56`:
```
//! Adds one or more resources to an existing subscription. The subscription must be in an
//! active state that is not pending other changes. For subscriptions in the CloudFront plan
//! family, the associated resources must include exactly one Amazon CloudFront distribution
//! and one WAF web ACL.
```

The rule as implemented — presence only — `src/state/subscription_resources.rs:117-129`:
```rust
/// The kinds `plan_family` requires that NO resource in `resource_arns` provides, in the
/// order the family names them; empty when the set satisfies the family's composition.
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
and its only create-time caller, `src/state/subscription_resources.rs:147-159` (`composition_refusal`: `if unsatisfied_kinds(...).is_empty() { return None; }`), reached from `src/ops/create_subscription.rs:237-241`.

The add path weighs no composition at all — `src/state/subscription_resources.rs:352-379` (`plan_resource_addition`: `state_admits_a_resource_change`, then `AlreadyAssociated`, then `covering.len() > MAX_SUBSCRIPTION_RESOURCES`) — and that is the only set rule the handler calls, `src/ops/associate_resources_to_subscription.rs:231-234`:
```rust
            let covering = match crate::state::plan_resource_addition(record, &resource_arns) {
                Ok(covering) => covering,
                Err(refusal) => return Err(refused(refusal, &arn)),
            };
```
(`grep -n 'plan_composition_refusal' src/ops` matches `create_subscription.rs:238` only.)

The crate's own module header quotes the exact rule two paragraphs above the presence-only code — `src/state/subscription_resources.rs:9-12`: "the associated resources must always include exactly one Amazon CloudFront distribution and exactly one WAF web ACL. You cannot remove these required resources." — while `:21-26` already assumes multiples are storable: "a subscription covering two resources of a required kind may lose one of them, because what is left still satisfies the family's composition".

Existing coverage of the current behaviour, neither giving a reason for the divergence: the unit row `src/state/subscription_resources.rs:837-845` ("a second distribution of a CloudFront subscription" -> `expected: Ok(&[DISTRIBUTION, WEB_ACL, SECOND_DISTRIBUTION])`), and the integration row `tests/all/resource_eligibility_grounding.rs:109-114` ("the CloudFront family over two distributions and a web ACL") asserted 200 at `:157-161` under a comment that itself quotes "the resources must include exactly one Amazon CloudFront distribution and exactly one WAF web ACL" (`:91-95`). `tests/all/subscription_plan_composition.rs:6-15` states the crate's rule as "provides a resource of every kind", i.e. the presence reading.

## Steps to Reproduce

1. POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution E1>,<web ACL A>],"approvalMode":"IMMEDIATE"} — 200; note the arn and ETag.
2. POST /v1/AssociateResourcesToSubscription {"arn":"<arn>","resourceArns":[<distribution E2>]} with that ETag as If-Match — observe HTTP 200 with resourceArns naming TWO CloudFront distributions, although the operation's own documented note says a CloudFront-family subscription's resources "must include exactly one Amazon CloudFront distribution".
3. POST /v1/GetSubscription {"arn":"<arn>"} — observe the stored subscription still naming two distributions.
4. Alternatively on the create path: POST /v1/CreateSubscription {"planFamily":"CloudFront","planTier":"PRO","resourceArns":[<distribution E1>,<distribution E2>,<web ACL A>],"approvalMode":"IMMEDIATE"} — observe HTTP 200, because `unsatisfied_kinds` only asks whether SOME resource provides each required kind.
5. Same with two web ACLs and one distribution — also 200.

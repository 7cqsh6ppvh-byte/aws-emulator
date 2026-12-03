Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 32a30a0a3f063386e39b1f85734dbe6f48234104

# The disassociation matches a stored rule association by raw ARN where its two sibling readers normalise it, so a bare-spelled association would be reported but never ended

_Filed: 2026-12-03T09:22:34Z_
_Operation: DisassociatePricingRules | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `32a30a0a3f063386e39b1f85734dbe6f48234104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PricingPlanRecord` is asked "does this stored association record name rule X?" in three places in this crate. Two of them put the stored `association.arn` through `normalize_pricing_rule_arn` first — because the `PricingRuleArn` pattern admits the full ARN and the bare 10-character id and both name one rule — and the doc of one of them states that premise outright. The third, `end_rule_associations`, is the WRITE path `DisassociatePricingRules` ends an association through, and it compares the stored `association.arn` byte-for-byte against the normalised (full-ARN) list the handler resolved.

The consequence of the drift is a success that writes nothing: `DisassociatePricingRules` decides its `PRICINGRULES_NOT_ASSOCIATED` gate from `associated_pricing_rule_arns` (which normalises, so a bare-spelled stored record passes the gate), then calls `end_rule_associations`, whose `contains` misses that record and leaves it live. The call answers 200 with the plan's ARN, `LastModifiedTime` is moved and a generation is frozen, while `ListPricingRulesAssociatedToPricingPlan` and `Size` keep reporting the rule as associated — and `DeletePricingRule` keeps refusing to delete it.

To be precise about reach: every writer of `pricing_rule_associations` today (`CreatePricingPlan` and `AssociatePricingRules`, both via `resolve_pricing_rule_arns`) stores the normalised full ARN, so no request currently produces the bare spelling. The defect is therefore the one path in the crate that needs the existing `normalize_pricing_rule_arn` helper and does not call it, against the stated premise of the two readers beside it — the crate's own doc says the comparison must be about the rule rather than the spelling, and this one comparison is about the spelling.

## Evidence

The reader that normalises, and its stated premise — `src/state.rs:1332-1342`:
```
/// The association is to the RULE, not to the spelling it was recorded with, so
/// two spellings of one rule collapse to one association.
pub fn associated_rule_arns(&self, billing_period: &str) -> Vec<String> {
    self.pricing_rule_associations
        .iter()
        .filter(|association| association.covers(billing_period))
        .map(|association| normalize_pricing_rule_arn(&association.arn))
```

The second reader, which normalises the same field — `src/state.rs:3904-3911` (`pricing_plans_referencing_rule_in_any_period`):
```
        plan.pricing_rule_associations.iter().any(|association| {
            association.covers_any_period()
                && normalize_pricing_rule_arn(&association.arn) == rule_arn
        })
```

The write path, which does NOT — `src/state.rs:1361-1366`:
```
pub fn end_rule_associations(&mut self, rule_arns: &[String], billing_period: &str) {
    for association in &mut self.pricing_rule_associations {
        if association.is_live() && rule_arns.contains(&association.arn) {
            association.exclusive_end_billing_period = Some(billing_period.to_string());
        }
    }
```
its own doc (`src/state.rs:1348`) states what it is comparing against: "`rule_arns` are FULL rule ARNs ([`normalize_pricing_rule_arn`])".

The handler that joins the normalising gate to the non-normalising write — `src/ops/disassociate_pricing_rules.rs:218-227` reads the gate through the normalising helper:
```
        let associated: std::collections::BTreeSet<String> = state
            .associated_pricing_rule_arns(&plan_arn, &billing_period)
```
and `src/ops/disassociate_pricing_rules.rs:270` performs the write:
```
        updated.end_rule_associations(&requested, &billing_period);
```

Test coverage of the surface that would change: `tests/all/disassociate_pricing_rules.rs`, `tests/all/pricing_rule_association_billing_periods.rs`, `tests/all/pricing_rule_association_period_subsets.rs`, `tests/all/pricing_rules_associated_to_pricing_plan.rs` — all of them drive the normalised spelling only, which is why the drift is not caught.

## Steps to Reproduce

1. Read `PricingPlanRecord::associated_rule_arns` at `src/state.rs:1334-1342`: the stored `association.arn` is compared only after `normalize_pricing_rule_arn`, and the doc above it states the comparison is about the rule rather than the spelling it was recorded with.
2. Read `ComAmazonawsBillingconductorAwsbillingconductorState::pricing_plans_referencing_rule_in_any_period` at `src/state.rs:3904-3915`: the same field is again put through `normalize_pricing_rule_arn` before it is compared.
3. Read `PricingPlanRecord::end_rule_associations` at `src/state.rs:1361-1366`: the same field is compared with `rule_arns.contains(&association.arn)` — the one asker of this question in the crate that does not call the helper.
4. Follow `src/ops/disassociate_pricing_rules.rs:218-227` and `:270`: the handler's gate normalises (so a bare-spelled stored association passes `PRICINGRULES_NOT_ASSOCIATED`) and its write does not (so that association is never ended), leaving the operation answering 200 having written nothing while the rule stays associated for every later read.

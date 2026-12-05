Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e222b0ab06c9daba90bbe5e6cca1482b38f0abcc

# The pricing-rule delete gate reads only LIVE pricing plans, so a deleted plan's kept rule associations do not hold the rule back — contradicting the rule state.rs states for exactly this gate

_Filed: 2026-12-01T17:52:45Z_
_Operation: DeletePricingRule | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e222b0ab06c9daba90bbe5e6cca1482b38f0abcc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeletePricingRule` refuses the delete while a pricing plan still associates the rule, and `src/ops/delete_pricing_rule.rs:187-191` states the rule the gate exists for: "the associations that block the delete are the ones in force in ANY period — otherwise a closed period would go on reporting a rule ARN that resolves to nothing". `crate::state::remove_pricing_rule`'s own doc restates it and names the gate as the enforcement point: "refusing the delete outright while any billing period reports an association to it ([`Self::pricing_plans_referencing_rule_in_any_period`]), so no association a plan still holds can name a rule this removal took away".

The state method that decides it walks only `self.pricing_plans` — the plans the store still holds. It never consults `self.deleted_pricing_plans`.

That is exactly the record `remove_pricing_plan` keeps, and its own doc says so in the opposite direction: a deleted plan "is kept as a `DeletedPricingPlanRecord` and a read scoped to one of the periods before the delete still reports the plan as it stood then — with the generation and the rule associations it really held there". So the crate holds two contradictory statements about the same records: `remove_pricing_rule` justifies the weaker gate with "A plan's own associations go with the plan ([`Self::remove_pricing_plan`]), which is what makes the rule deletable again", while `remove_pricing_plan` states that the plan's rule associations are kept and go on being reported for every period before the delete — which is also what `pricing_plans_referencing_rule` (the period-scoped reader `ListPricingRulesAssociatedToPricingPlan` and `AssociatedPricingPlanCount` are answered from) says it reports: "a plan a delete has since removed included, for the periods before that delete, which are closed bills it really associated the rule in".

The consequence in the store is that after `DeletePricingPlan` of a plan that associated the rule, `DeletePricingRule` is answered 200 even though a deleted-plan record still holds an association naming the rule it just took away — the stored condition the gate's own comment says must refuse the call. The sibling gate was already extended for precisely this class of holder: `billing_groups_referencing_pricing_plan` chains `self.deleted_billing_groups` and documents why ("a DELETED group's still-reportable generations hold a plan back exactly as a stored group's do"). The rule-side gate is the one that was not.

The fix is to decide this gate against the deleted plans' kept associations too — the same records `pricing_plans_in` / `pricing_plans_referencing_rule` report from — the way `billing_groups_referencing_pricing_plan` already does for a deleted group.

## Evidence

The gate and the rule it claims to enforce — `src/ops/delete_pricing_rule.rs:187-191`:
```
        // An association is in force over billing PERIODS, and a read scoped to one of
        // them reports it even after a later call ended it, so the associations that
        // block the delete are the ones in force in ANY period — otherwise a closed
        // period would go on reporting a rule ARN that resolves to nothing.
        let holders = state.pricing_plans_referencing_rule_in_any_period(&rule_arn);
```

The state method it decides from, which walks only the LIVE plan map — `src/state.rs:3904-3915`:
```
    pub fn pricing_plans_referencing_rule_in_any_period(&self, rule_arn: &str) -> Vec<String> {
        self.pricing_plans
            .iter()
            .filter(|(_, plan)| {
                plan.pricing_rule_associations.iter().any(|association| {
                    association.covers_any_period()
                        && normalize_pricing_rule_arn(&association.arn) == rule_arn
                })
            })
            .map(|(arn, _)| arn.clone())
            .collect()
    }
```
(`self.deleted_pricing_plans` is never consulted.)

The claim the gate is justified with — `src/state.rs:3772-3778` (doc of `remove_pricing_rule`):
```
    /// an association names a resource that exists is enforced for a pricing rule
    /// one step earlier, by refusing the delete outright while any billing period reports
    /// an association to it ([`Self::pricing_plans_referencing_rule_in_any_period`]), so
    /// no association a plan still holds can name a rule this removal took away — and the
    /// ended associations a read of a closed period reports keep the periods they really
    /// were in force in. A plan's own associations go with the plan
    /// ([`Self::remove_pricing_plan`]), which is what makes the rule deletable again.
```

The contradicting statement about the SAME records — `src/state.rs:3829-3838` and `3839-3842` (doc and body of `remove_pricing_plan`):
```
    /// What the delete does NOT erase is the plan's own record of the billing periods it
    /// existed in: ... so the
    /// removed record is kept as a [`DeletedPricingPlanRecord`] and a read scoped to one of
    /// the periods before the delete still reports the plan as it stood then — with the
    /// generation and the rule associations it really held there
    /// ([`Self::pricing_plans_in`], [`Self::pricing_plan_in`])
    pub fn remove_pricing_plan(&mut self, plan_arn: &str) -> Option<PricingPlanRecord> {
        let removed = self.pricing_plans.remove(plan_arn)?;
        self.pricing_plan_names.remove(&removed.name);
        self.record_deleted_pricing_plan(removed.clone(), now_millis());
```
(`removed.clone()` carries `pricing_rule_associations` into the deleted store.)

The period-scoped reader that reports them — `src/state.rs:3922-3940`:
```
    /// The plans those reads report are [`Self::pricing_plans_in`]'s, so this inverse index
    /// reports a plan for exactly the periods the plan's own listing reports it for — a
    /// plan a delete has since removed included, for the periods before that delete, which
    /// are closed bills it really associated the rule in.
    pub fn pricing_plans_referencing_rule(
        &self,
        rule_arn: &str,
        billing_period: &str,
    ) -> Vec<String> {
        self.pricing_plans_in(billing_period)
```

The sibling gate that DOES walk the deleted store, with its stated reason — `src/state.rs:3864-3890`:
```
    /// the groups a delete has since removed, for the periods before that delete took
    /// effect — so a DELETED group's still-reportable generations
    /// ([`DeletedBillingGroupRecord::reported_versions`]) hold a plan back exactly as a
    /// stored group's do
    pub fn billing_groups_referencing_pricing_plan(&self, plan_arn: &str) -> Vec<String> {
        ...
        let deleted = self
            .deleted_billing_groups
            .iter()
            .filter(|deleted| names_the_plan(&deleted.reported_versions()))
            .map(|deleted| deleted.record.arn.clone());
```

Test coverage: `tests/all/pricing_rule_delete_reader_agreement.rs` and `tests/all/association_delete_gate_spans_billing_periods.rs` are the suites for this gate; neither deletes the holding PLAN before deleting the rule — every row keeps the plan stored and repoints it with `DisassociatePricingRules`. `tests/all/deleted_pricing_plan_period_reads.rs` asserts a deleted plan's associations are still reported for earlier periods, but never deletes the rule afterwards.

## Steps to Reproduce

1. Designate the emulated account as the payer so the control plane is reachable.
2. POST /create-pricing-rule — keep the ARN R.
3. POST /create-pricing-plan — keep the ARN P.
4. PUT /associate-pricing-rules with {"Arn":P,"PricingRuleArns":[R]} — 200.
5. POST /delete-pricing-rule with {"Arn":R} — refused 409 ConflictException PRICING_RULE_ATTACHED_TO_PRICING_PLAN_DELETE_CONFLICT, as the gate's comment requires.
6. POST /delete-pricing-plan with {"Arn":P} — 200. `remove_pricing_plan` keeps the plan record, rule associations included, in `deleted_pricing_plans`.
7. POST /delete-pricing-rule with {"Arn":R} — now answered 200, because `pricing_plans_referencing_rule_in_any_period` iterates only `self.pricing_plans`. A deleted-plan record still holds an association naming R, which is the stored condition `state.rs:3774-3775` says must refuse the call.
8. Compare with the plan-side gate under the same shape: delete a billing group that computes with a plan, then delete that plan — refused 409, because `billing_groups_referencing_pricing_plan` chains `self.deleted_billing_groups`.

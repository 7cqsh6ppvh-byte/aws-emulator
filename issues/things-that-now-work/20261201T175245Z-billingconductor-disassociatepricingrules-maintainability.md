Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e222b0ab06c9daba90bbe5e6cca1482b38f0abcc

# The AWS-managed-pricing-plan refusal (MISMATCHED_PRICINGPLAN_ARN) is written out inline four times instead of once in state/refusals.rs

_Filed: 2026-12-01T17:52:45Z_
_Operation: DisassociatePricingRules | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e222b0ab06c9daba90bbe5e6cca1482b38f0abcc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Four handlers of this crate refuse a write addressed to one of the pricing plans Amazon Web Services owns with the same rule: recognise the plan through `crate::state::is_aws_managed_pricing_plan`, then answer the modelled 400 `ValidationException` with reason `MISMATCHED_PRICINGPLAN_ARN`, member `Arn`, and a message of the form "the pricing plan {plan_arn} is managed by Amazon Web Services and …". The branch, the reason, the member and the message shape are copied into each of `AssociatePricingRules`, `DisassociatePricingRules`, `UpdatePricingPlan` and `DeletePricingPlan`; two of the four copies are byte-identical.

This crate already has one home for exactly this: `src/state/refusals.rs`, whose header states "The modelled refusals several of this service's operations share, built from the request so one fault is reported the same way whichever operation carried it", and which holds `accounts_already_associated`, `account_not_in_billing_family`, `duplicate_account`, `billing_group_already_exists_in_current_billing_period`, `too_many_auto_associate_billing_groups` and even `cannot_delete_auto_associate_billing_group` — the last of which only ONE operation calls. The AWS-managed-plan refusal, shared by four operations, is the one refusal of this crate that was left inline, so the four copies can drift in reason, member or wording while the pricing-plan surface is supposed to answer every write to an AWS-managed plan the same way (`src/ops/delete_pricing_plan.rs:16` already asserts it does: "`MISMATCHED_PRICINGPLAN_ARN`, the same answer `UpdatePricingPlan` gives them").

The fix is one shared constructor in `state/refusals.rs` taking the plan ARN and the action clause, called from the four guards. Every response byte and every existing test stays the same: the two identical copies collapse onto one call, and the two that differ only in the trailing verb pass that verb in.

## Evidence

`src/state/refusals.rs:1-5` states the module's purpose and is where every other shared refusal of this crate lives:
```
//! The modelled refusals several of this service's operations share, built from the
//! request so one fault is reported the same way whichever operation carried it.
```
and `src/state/refusals.rs:172-184` shows a refusal kept there even though a single operation raises it:
```
pub fn cannot_delete_auto_associate_billing_group(
    field: &str,
    group_arn: &str,
) -> crate::ops::types::ValidationException {
```

Copy 1 — `src/ops/associate_pricing_rules.rs:173-182`:
```
        if crate::state::is_aws_managed_pricing_plan(&plan_arn) {
            return Err(validation(
                "MISMATCHED_PRICINGPLAN_ARN",
                "Arn",
                format!(
                    "the pricing plan {plan_arn} is managed by Amazon Web Services and its \
                     pricing rules cannot be changed"
                ),
            ));
        }
```

Copy 2 — `src/ops/disassociate_pricing_rules.rs:175-184` (byte-identical to copy 1):
```
        if crate::state::is_aws_managed_pricing_plan(&plan_arn) {
            return Err(validation(
                "MISMATCHED_PRICINGPLAN_ARN",
                "Arn",
                format!(
                    "the pricing plan {plan_arn} is managed by Amazon Web Services and its \
                     pricing rules cannot be changed"
                ),
            ));
        }
```

Copy 3 — `src/ops/update_pricing_plan.rs:187-196`:
```
        if crate::state::is_aws_managed_pricing_plan(&plan_arn) {
            return Err(validation(
                "MISMATCHED_PRICINGPLAN_ARN",
                "Arn",
                format!(
                    "the pricing plan {plan_arn} is managed by Amazon Web Services and cannot \
                     be updated"
                ),
            ));
        }
```

Copy 4 — `src/ops/delete_pricing_plan.rs:185-194`:
```
        if crate::state::is_aws_managed_pricing_plan(&plan_arn) {
            return Err(validation(
                "MISMATCHED_PRICINGPLAN_ARN",
                "Arn",
                format!(
                    "the pricing plan {plan_arn} is managed by Amazon Web Services and cannot \
                     be deleted"
                ),
            ));
        }
```

Test coverage pinning all four copies, so a collapse is verifiable without changing any response: `tests/all/associate_pricing_rules.rs:750`, `tests/all/disassociate_pricing_rules.rs:526`, `tests/all/pricing_plan_update.rs:760,768` and `tests/all/pricing_plan_delete.rs:615` each assert `reason == "MISMATCHED_PRICINGPLAN_ARN"`; `tests/all/aws_managed_pricing_plan_tagging.rs` covers the tagging door onto the same plans.

## Steps to Reproduce

1. Open `src/state/refusals.rs` and read its header: every modelled refusal several operations of this crate share is built there, including one (`cannot_delete_auto_associate_billing_group`) that a single operation raises.
2. grep -n 'MISMATCHED_PRICINGPLAN_ARN' services/service-com-amazonaws-billingconductor-awsbillingconductor/src — four inline copies in src/ops/associate_pricing_rules.rs, src/ops/disassociate_pricing_rules.rs, src/ops/update_pricing_plan.rs and src/ops/delete_pricing_plan.rs, and none in state/refusals.rs.
3. Compare the associate and disassociate copies: the guard, the reason, the member and the message are identical text, so a change to one leaves the other behind.
4. Run `cargo test -p service-com-amazonaws-billingconductor-awsbillingconductor` and note that associate_pricing_rules.rs, disassociate_pricing_rules.rs, pricing_plan_update.rs and pricing_plan_delete.rs all assert the refusal, so the four copies can be collapsed onto one constructor with no response or test change.

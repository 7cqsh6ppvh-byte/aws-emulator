Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c3d3ab078c289ca2fa547d98cbf585f7fe008708

# A BillingPeriodRange whose start precedes the item's creation period puts the item into a billing period it never existed in

_Filed: 2026-12-02T22:37:53Z_
_Operation: UpdateCustomLineItem | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c3d3ab078c289ca2fa547d98cbf585f7fe008708`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateCustomLineItem`'s merge replaces the item's billing-period stretches with the request's range verbatim, with no lower bound at the periods the item ever applied in. `check_billing_period_range_is_modifiable` admits a start in the CURRENT **or the PREVIOUS** billing period, so an item that was created in the current period can be moved back into the previous one — a period in which the item did not exist.

That contradicts the rule the sibling create path states and enforces: `CreateCustomLineItem` bounds the item's stretch below through `BillingPeriodSpan::started_now`, whose own doc gives the reason ("A resource is in effect no earlier than the billing period the call that minted it was made in, because it did not exist in any period before that one"). `put_custom_line_item` does not restore the bound either: it only ever NARROWS what the write took away (`billing_periods_lost` / `end_associations_outside_item_periods`), so a widened span is stored as given.

Two observable consequences:

1. Item created in the current period with no `BillingPeriodRange`, then updated with `BillingPeriodRange.InclusiveStartBillingPeriod` = the previous period: the previous generation's spans `[current, )` lose everything from the previous period on and are dropped, and the live generation now covers `[previous, )`. `ListCustomLineItems` / `ListCustomLineItemVersions` / `GetBillingGroupCostReport` for the previous period then report the item (and price its charge) although its `CreationTime` falls in the current period.
2. Item created bounded to the current period alone, then updated with a range bounded to the previous period alone: the item disappears from the period its create put it in and appears only in a period that preceded its existence.

In case 1 the widened period also holds no resource association of the item (associations are only ever narrowed), so a percentage item reported for the previous period is priced at 0 and `ListResourcesAssociatedToCustomLineItem` answers 200 with nothing there.

## Evidence

The rule and its enforcement on the create path — `src/ops/create_custom_line_item.rs:308-321`:
```
        // The billing periods the item this create mints applies in: the range the
        // create named, bounded below by the period this call was made in, because a
        // billing period that closed before the item existed never carries it
        // ([`crate::state::BillingPeriodSpan::started_now`]). ...
        let item_periods = crate::state::BillingPeriodSpan::started_now(
```
and `src/ops/create_custom_line_item.rs:459-464`:
```
            // The billing periods the item applies in: the range the create named, or —
            // when it named none — the one stretch that runs from the billing period
            // this create was made in on, because a billing period that closed before
            // the item existed never carries it
            // ([`crate::state::BillingPeriodSpan::started_now`]).
            spans: vec![item_periods],
```

The rule stated once more, on the helper itself — `src/state.rs:392-408`:
```
    /// The span a resource MINTED NOW is in effect over, given the bounds the minting
    /// call named.
    ///
    /// A resource is in effect no earlier than the billing period the call that minted it
    /// was made in, because it did not exist in any period before that one and a closed
    /// bill never acquires a resource that was not in it. ...
    pub fn started_now(inclusive_start: Option<String>, exclusive_end: Option<String>) -> Self {
```

The update path, which skips that bound — `src/ops/update_custom_line_item.rs:372-381`:
```
        if let Err((reason, field, message)) =
            crate::state::check_billing_period_range_is_modifiable(range)
        {
            return Err(validation(reason, field, message));
        }
        updated.spans = vec![crate::state::BillingPeriodSpan::new(
            Some(range.inclusive_start_billing_period.clone()),
            range.exclusive_end_billing_period.clone(),
        )];
```

The gate it passes through admits the PREVIOUS period as a start — `src/state/billing_period_checks.rs:100-108`:
```
pub fn billing_period_is_modifiable(billing_period: &str) -> bool {
    ...
    (current - MODIFIABLE_BILLING_PERIODS_BACK..=current).contains(&wanted)
}
```
with `MODIFIABLE_BILLING_PERIODS_BACK: i64 = 1` (`src/state/billing_period_checks.rs:91`).

The stored write never re-bounds the widened span — `src/state.rs:3725-3735`:
```
        // The billing periods the item applies in once this write lands — in every
        // generation of it — so the ones it no longer applies in anywhere come out of
        // every association keyed on it before the record goes in.
        let applied_after = updated.applied_periods();
        self.end_associations_outside_item_periods(
```
and `src/state/item_associations.rs:146-148` confirms widening is simply passed through: "A write that left the item applying in every period it already did — one that only widened the stretches, or restated them — takes nothing out of any association".

The spans ARE part of what makes the write land, so this is reached — `src/state.rs:2448-2457` (`CustomLineItemRecord::holds_same_members_as` compares `self.spans`).

Test coverage pinning the OPPOSITE for the create path — `tests/all/custom_line_item_creation_billing_period.rs:7-12`:
```
//! RULE: a custom line item is in effect no earlier than the billing period the create
//! that minted it was made in — a create that names no `BillingPeriodRange` applies the
//! item from that period on ... so a read scoped to an earlier, already closed billing
//! period reports no version of the item at all and no bill of such a period carries its
//! charge.
```
with the row `"a flat item created with no range at all"` (`first_period: period(0)`, lines 302-308) probed at `("one month back", period(-1))` (line 361) and asserted absent (lines 381-387). No test covers the same question after an `UpdateCustomLineItem`: `tests/all/update_custom_line_item.rs:1288-1295` exercises exactly the offending request (`"the previous billing period as the range start"`, `BillingPeriodRange: { InclusiveStartBillingPeriod: period(-1) }`) but asserts only that `LastModifiedTime` moves.

## Steps to Reproduce

1. Make the emulated account the payer of the consolidated billing family so the control-plane gate passes.
2. CreateBillingGroup with ComputationPreference.PricingPlanArn = arn:aws:billingconductor::aws:pricingplan/BasicPricingPlan.
3. CreateCustomLineItem against that group with NO BillingPeriodRange and ChargeDetails {Type: FEE, Flat: {ChargeValue: 10}} — the item's only stretch is [current, ) (create_custom_line_item.rs:314 `started_now`).
4. ListCustomLineItems with BillingPeriod = the PREVIOUS billing period: the item is correctly absent (the rule tests/all/custom_line_item_creation_billing_period.rs pins).
5. UpdateCustomLineItem on that item with BillingPeriodRange = { InclusiveStartBillingPeriod: <the previous billing period> } (no end). The request is served 200.
6. ListCustomLineItems again with BillingPeriod = the PREVIOUS billing period: the item is now reported, although its CreationTime falls in the current period and no generation of it ever existed in that period. ListCustomLineItemVersions reports a version starting in that period, and GetBillingGroupCostReport for it now carries the item's charge.
7. Repeat with a create bounded to the current period alone (ExclusiveEndBillingPeriod = current+1) and an update bounded to the previous period alone: the item vanishes from the period it was created in and is reported only for the period before it existed.

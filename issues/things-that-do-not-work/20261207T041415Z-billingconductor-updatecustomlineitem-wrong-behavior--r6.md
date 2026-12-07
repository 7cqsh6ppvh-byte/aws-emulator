Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 6a3ed61c7dacf6440d87b2be7d4b32e7833e646a

# A bounded UpdateCustomLineItem range is bounded only at the item's FIRST applied period, so it puts the item back into billing periods a bounded delete took every generation out of

_Filed: 2026-12-07T04:14:15Z_
_Operation: UpdateCustomLineItem | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `6a3ed61c7dacf6440d87b2be7d4b32e7833e646a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateCustomLineItem`'s `merge` bounds the request's `BillingPeriodRange` below by intersecting it with ONE open-ended span that starts at the first billing period the item applies in (`from_the_item_on`), and then stores that intersection as the item's whole stretch (`updated.spans = vec![applied_over]`).

The comment right above that intersection states the bound it is applying is "the one the association writers apply to this very shape ([`crate::state::ComAmazonawsBillingconductorAwsbillingconductorState::associable_billing_periods`])". But `associable_billing_periods` intersects the requested range with EVERY stretch of `item.applied_periods()`, not with a single span running from the first stretch's start. Where the item's applied periods have a HOLE — which the crate explicitly supports, because a bounded `DeleteCustomLineItem` takes a range out of the middle of the item's stretch and `spans` is a list for exactly that reason — the two bounds differ: the update's bound admits the hole, the association writers' bound excludes it.

Consequence: an `UpdateCustomLineItem` whose `BillingPeriodRange` names only billing periods a bounded `DeleteCustomLineItem` removed the item from is served 200 and re-instates the item there, so `ListCustomLineItems` / `ListCustomLineItemVersions` / `GetBillingGroupCostReport` report a version of the item (and price its charge) for a period that held no generation of it when the request arrived. The sibling writer of the same shape in this crate REFUSES exactly such a range: `BatchAssociateResourcesToCustomLineItem` computes `intersect_billing_periods(&target_periods, &requested)` over `target.applied_periods()` and answers `ILLEGAL_BILLING_PERIOD_RANGE` — "the billing period range names no billing period the custom line item {target_arn} applies in" — for a range the item applies in no period of.

The narrowing half of the same write already honours the per-stretch view (`put_custom_line_item` -> `end_associations_outside_item_periods` -> `billing_periods_lost`, which works stretch by stretch), so only the lower bound in `merge` is out of step.

## Evidence

The update path's bound, and the comment that claims it is the association writers' bound — `src/ops/update_custom_line_item.rs:386-404`:
```
        // The periods the item HAS APPLIED IN run from the earliest billing period any
        // generation of it applies in on — the first period a read reports a version of it
        // for ([`crate::state::CustomLineItemRecord::applied_periods`]), ...
        let from_the_item_on = crate::state::BillingPeriodSpan::new(
            stored
                .applied_periods()
                .first()
                .and_then(|span| span.inclusive_start.clone()),
            None,
        );
        // The range this update is applied over is BOUNDED BELOW at that period: a write
        // never puts the item into a billing period that closed before the item existed,
        // ... — the bound the create path applies to its own range,
        // and the one the association writers apply to this very shape
        // ([`crate::state::ComAmazonawsBillingconductorAwsbillingconductorState::associable_billing_periods`]).
```
and the write of the intersection as the item's whole stretch — `src/ops/update_custom_line_item.rs:407-425`:
```
        let Some(applied_over) = from_the_item_on.intersection(&requested) else {
            ...
        };
        bounded_start = applied_over.inclusive_start.clone();
        updated.spans = vec![applied_over];
```

The bound it names, which intersects against EVERY stretch — `src/state.rs:4189-4204`:
```
    pub fn associable_billing_periods(
        &self,
        resource_arn: &str,
        requested: &[BillingPeriodSpan],
    ) -> Vec<BillingPeriodSpan> {
        match self.custom_line_items.get(resource_arn) {
            Some(item) => {
                let applied = item.applied_periods();
                requested
                    .iter()
                    .flat_map(|span| intersect_billing_periods(&applied, span))
                    .collect()
            }
            None => requested.to_vec(),
        }
    }
```

The sibling writer of the same shape, which refuses a range the item applies in no period of — `src/ops/batch_associate_resources_to_custom_line_item.rs:271-274` and `:324-337`:
```
        // The billing periods the TARGET applies in, in ANY generation of it — exactly
        // the periods a read reports a version of it in, and so the periods it is there
        // to hold an association in at all.
        let target_periods = target.applied_periods();
...
        let within_target = crate::state::intersect_billing_periods(&target_periods, &requested);
        ...
        if within_target.is_empty() {
            return Err(validation(
                "ILLEGAL_BILLING_PERIOD_RANGE",
                "BillingPeriodRange",
                format!(
                    "the billing period range names no billing period the custom line item \
                     {target_arn} applies in"
                ),
            ));
        }
```

That a hole in an item's applied periods is a state this store really holds — `src/state.rs:2289-2293`:
```
    /// It is a LIST because a call that deletes the item in a bounded billing period
    /// range deletes it only there: taking a range out of the middle of the item's
    /// stretch leaves the periods on either side of it, which one span cannot hold.
```

Test coverage: `tests/all/update_custom_line_item.rs` and `tests/all/bounded_update_narrows_resource_associations.rs` cover a bounded update that NARROWS an item; `tests/all/bounded_delete_narrows_resource_associations.rs` and `tests/all/delete_custom_line_item.rs` cover the bounded delete that carves the hole. No test combines the two — i.e. no test names, in an update's `BillingPeriodRange`, a period a bounded delete has already taken every generation of the item out of.

## Steps to Reproduce

1. Make the emulated account the payer of the consolidated billing family so the control-plane gate passes, and create a billing group computing with arn:aws:billingconductor::aws:pricingplan/BasicPricingPlan.
2. CreateCustomLineItem against that group with ChargeDetails {Type: FEE, Flat: {ChargeValue: 10}} and no BillingPeriodRange, so the item's one stretch runs from the period of the create (call it M0) on.
3. Reach a billing period M2 >= M0 + 2 (either by letting the clock cross two month boundaries, or by seeding the stored CustomLineItemRecord's `spans` with [[M0, M1), [M2, )] the way the period-scoped suites seed past state).
4. DeleteCustomLineItem on that item with BillingPeriodRange { InclusiveStartBillingPeriod: M1, ExclusiveEndBillingPeriod: M2 } (M1 = the previous billing period, so the modifiable-window check passes). The item now applies in [M0, M1) and [M2, ) and in NOTHING at M1.
5. ListCustomLineItems with BillingPeriod = M1: the item is correctly absent, and BatchAssociateResourcesToCustomLineItem with TargetArn = that item and BillingPeriodRange { InclusiveStartBillingPeriod: M1, ExclusiveEndBillingPeriod: M2 } is refused 400 ILLEGAL_BILLING_PERIOD_RANGE ("names no billing period the custom line item ... applies in").
6. UpdateCustomLineItem on the same item with the SAME range { InclusiveStartBillingPeriod: M1, ExclusiveEndBillingPeriod: M2 } and any changed member (e.g. Description). It is served 200 instead of being refused the same way.
7. ListCustomLineItems with BillingPeriod = M1 again: the item is now reported for M1, a period no generation of it applied in when the request arrived, and GetBillingGroupCostReport for M1 now carries its charge.

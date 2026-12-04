Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 45ee540c1151956313b5c3016cb2ab0f81a594ba

# A split of a credit with an amount reserved for an un-finalized bill leaves that reservation permanently un-finalizable: the parent is set DISABLED, which the credit-application pass drops before its own "still to finalize" check

_Filed: 2026-12-04T08:24:41Z_
_Operation: SplitCredit | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `45ee540c1151956313b5c3016cb2ab0f81a594ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SplitCredit` leaves the original credit holding exactly the amount that was reserved for a bill that isn't finalized (`remainingAmount` = reserved, `estimatedAmount` = 0.00) and, in the same write, sets its `credit_status` to `DISABLED`.

The credit-application pass is the ONLY thing in this crate that finalizes an in-flight application: when the same bill is later recorded as finalized it rewrites the allocation entry with `is_estimated_bill: false` and takes the already-applied amount out of the credit's unused balance (and sets `exhaustDate` when the balance reaches zero). That pass filters every `DISABLED` credit out of `credit_budgets()` BEFORE it consults `CreditBudget::has_work()` — the predicate whose second disjunct (`remaining_minor > estimated_minor`) exists precisely to keep a credit with "an application of it to a bill still in flight that the pass finalizes once that bill is" in the walk. A split parent is exactly that credit, so the filter defeats the very case `has_work` and the `finalizing` branch were written for.

Consequences, all permanent and observable over the wire:
* `GetCredits` keeps reporting the split parent's `remainingAmount` as the reserved amount and `estimatedAmount` as `0.00` for ever — even after the bill that reservation was for is finalized and the money is spent for good — and never records `exhaustDate` ("the date the credit balance reached zero").
* `GetCreditAllocationHistory` keeps reporting that credit's allocation entry with `isEstimatedBill` true after the bill it was applied to has been finalized, although the crate quotes that member as "`true` when the entry was applied to an in-flight bill that has not yet been finalized".

The `DISABLED` status is meant to stop the credit being applied to NEW charges ("participates in no billing run"); finalizing an application the pass already recorded is bookkeeping on money already committed, not a new application, and the crate's own pass states that rule unconditionally.

The handler cannot repair this itself: it runs `store.apply_credits_to_bills(now)` right after the split (src/ops/split_credit.rs:462) and that pass skips the parent for the same reason.

## Evidence

The split, which sets both halves of the broken state — services/service-com-amazonaws-billing-awsbilling/src/state/credit_splits.rs:475-494:
```
        // "A reserved amount stays on the original credit and still applies to
        // that bill": the available balance went to the new credits, so what is
        // left of the original's unused balance is exactly what was reserved,
        // and it has no available balance of its own any more.
        let reserved_minor = remaining_minor.saturating_sub(available_minor).max(0);
        let parent_key = parent.credit_id.clone();
        if let Some(stored) = self.credits.get_mut(&parent_key) {
            stored.remaining_amount.currency_amount = amount(reserved_minor);
            stored.estimated_amount = (reserved_minor > 0).then(|| CreditAmount {
                currency_code: currency_code.clone(),
                currency_amount: amount(0),
            });
...
            // "Cancels the original credit": a cancelled credit participates in
            // no billing run, so the credit-application pass applies it to
            // nothing more.
            stored.credit_status = Some(CREDIT_STATUS_DISABLED.to_string());
        }
```

The rule the pass states it applies — src/state/credit_application.rs:146-150:
```
    /// Convergent and so safe to run at every event that can make an
    /// application due: an application already recorded covers that much of the
    /// charge, so it is neither recorded nor consumed a second time (see the
    /// module docs). An application to an in-flight bill reduces only the
    /// estimated balance — the bill is not final, so the credit's unused
    /// balance is not spent yet — and is finalized, against the credit's
    /// `remainingAmount`, by the pass that sees the same bill recorded as
    /// finalized.
```
...and the predicate written for exactly this credit — src/state/credit_application.rs:115-120:
```
    /// Whether this credit can still change anything: it has a balance to draw
    /// on, or an application of it to a bill still in flight that the pass
    /// finalizes once that bill is.
    fn has_work(&self) -> bool {
        self.estimated_minor > 0 || self.remaining_minor > self.estimated_minor
    }
```
...which is never reached, because the `DISABLED` filter runs first — src/state/credit_application.rs:289-299:
```
    /// Left out: a credit recording [`CREDIT_STATUS_DISABLED`], which
    /// participates in no billing run; one with neither a balance to draw on nor
    /// an application still to finalize ([`CreditBudget::has_work`]); and one
    /// whose balance is not an amount this service's money arithmetic can read,
    /// which is applied rather than rounded nowhere.
    fn credit_budgets(&self) -> Vec<CreditBudget> {
        let mut budgets: Vec<CreditBudget> = self
            .credits
            .values()
            .filter(|credit| credit.credit_status.as_deref() != Some(CREDIT_STATUS_DISABLED))
```

What the finalization would have rewritten — src/state/credit_application.rs:221-238 and 254-257:
```
                    // An amount this credit applied to the bill while it was in
                    // flight is spent for good once that bill is finalized, so
                    // the pass that sees it finalized takes it out of the unused
                    // balance as well.
                    let finalizing = already_minor > 0 && was_in_flight && !spend.is_estimated_bill;
```
```
                            // "`true` when the entry was applied to an in-flight
                            // bill that has not yet been finalized" — the bill's
                            // own standing, which the record of it carries.
                            is_estimated_bill: spend.is_estimated_bill,
```

The handler's own post-split pass, which therefore changes nothing for the parent — src/ops/split_credit.rs:456-462:
```
        // A credit entering the ledger is one of the events that can make an
        // application to a bill due, so the credit-application pass runs here exactly
...
        let applications = store.apply_credits_to_bills(now);
```

Test coverage: the sibling (non-split) path is pinned — tests/all/credit_application.rs:753-809, `an_application_to_an_in_flight_bill_is_finalized_with_the_bill` ("what the estimated balance had taken comes out of the unused balance, the entry stops reporting an estimated bill"). The split path is pinned only for the instant after the split — tests/all/credit_split.rs:313-325:
```
        Row {
            case: "a credit with an amount reserved for a bill that isn't finalized",
            stored: reserved,
...
            reserved: "400.00".to_string(),
        },
```
and the DISABLED row of tests/all/credit_application.rs:698-702 carries no in-flight application, so nothing pins the behaviour this issue is about.

## Steps to Reproduce

1. Seed a credit of 1000.00 for the caller's account and record a bill for its billing month with a 400.00 charge marked in flight (`is_estimated_bill: true`), the way tests/all/credit_application.rs does with `record_bill(..., bill(ACCOUNT_ID, &billing_month, &[(EC2, units(400))], true))`.
2. Trigger the credit-application pass (any RedeemCredits/SplitCredit call): the pass records an allocation entry with `isEstimatedBill: true` and leaves the credit `remainingAmount` 1000.00 / `estimatedAmount` 600.00.
3. Call SplitCredit on that credit with two portions of 300.00 (the available balance is the 600.00 estimated amount). It succeeds; the parent is now `remainingAmount` 400.00, `estimatedAmount` 0.00, `credit_status` DISABLED (src/state/credit_splits.rs:479-493).
4. Record the SAME bill again as finalized (`is_estimated_bill: false`) and trigger the pass again (e.g. another RedeemCredits, or the pass SplitCredit itself runs at src/ops/split_credit.rs:462).
5. Call GetCredits: the parent still reports `remainingAmount` 400.00, `estimatedAmount` 0.00 and no `exhaustDate`. Call GetCreditAllocationHistory for the month: that credit's entry still reports `isEstimatedBill` true.
6. Repeat steps 1-2 and 4-5 WITHOUT the split: the same pass moves `remainingAmount` to 600.00 and rewrites the entry with `isEstimatedBill` false (the behaviour tests/all/credit_application.rs:753-809 pins), showing the split is what makes the finalization unreachable.

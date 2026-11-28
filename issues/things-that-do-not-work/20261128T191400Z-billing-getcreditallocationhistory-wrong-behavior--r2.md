Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9ac304f6524e6f2576955a60b54da953f86d92ce

# The date range selects the billing months the two bounds FALL IN, so an exclusive endDate on a month boundary reports that whole extra month and a mid-month startDate reports a period the model excludes

_Filed: 2026-11-28T19:14:00Z_
_Operation: GetCreditAllocationHistory | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9ac304f6524e6f2576955a60b54da953f86d92ce`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetCreditAllocationHistory` resolves the requested window to the billing month each bound's timestamp falls in and then walks the whole inclusive key range from the first of those months to the last. The model documents a different selection: a billing period is reported only when the PERIOD STARTS inside the half-open window `[startDate, endDate)`.

Two consequences, both observable:

1. The documented "one billing month" recipe returns TWO months. `endDate` is modelled as the EXCLUSIVE end, and its own doc spells out the canonical call: set `startDate` to the first day of month M and `endDate` to the first day of month M+1. The handler computes `end_month = billing_month_of(endDate) = "M+1"` and takes `month_key_bounds("M+1").1` as the (exclusive) range end, which sits ABOVE every key of M+1 — so every allocation of M+1 is reported as well, even though month M+1's billing period starts exactly AT the exclusive `endDate` and therefore not before it.

2. A mid-period `startDate` reports the period it falls in, which the `startDate` doc excludes in so many words. For `startDate = 2025-02-14T12:00:00Z`, the lower bound becomes `month_key_bounds("2025-02").0`, so all of February's allocations are reported although February's billing period started on 02-01, i.e. before `startDate`.

The selection is also the only place the window is applied — `is_selected` deliberately does not re-check it ("The billing-month range is NOT checked here: the walk below seeks straight to the keys of the requested months, so every entry this sees is already in range") — so nothing downstream narrows the extra month back out. The entries are reported with a 200 and counted towards the page, so a caller paging the documented single-month request walks a second month's history.

## Evidence

Model (smithy_query query="shape" shape="GetCreditAllocationHistoryRequest"):
- `startDate`: "The inclusive start date of the range, in Unix epoch seconds. This value must be earlier than `endDate`. **You get credit allocations for bills whose billing period starts on or after `startDate` and before `endDate`. If `startDate` is in the middle of a billing period, that period isn't included.** The range can't exceed 24 calendar months."
- `endDate`: "**The exclusive end date of the range**, in Unix epoch seconds. **To get one billing month, set `startDate` to the first day of that month. Then set `endDate` to the first day of the next month.** Use 00:00 UTC for both."

Handler — the months the bounds FALL IN become the inclusive range:
services/service-com-amazonaws-billing-awsbilling/src/ops/get_credit_allocation_history.rs:380-383
```
        let (start_month, start_index) = billing_month_of(&input.start_date)
            .ok_or_else(|| invalid_field("startDate", "must name a representable calendar date"))?;
        let (end_month, end_index) = billing_month_of(&input.end_date)
            .ok_or_else(|| invalid_field("endDate", "must name a representable calendar date"))?;
```
services/service-com-amazonaws-billing-awsbilling/src/ops/get_credit_allocation_history.rs:446-447
```
        let (lower, _) = crate::state::CreditAllocation::month_key_bounds(&start_month);
        let (_, end_upper) = crate::state::CreditAllocation::month_key_bounds(&end_month);
```
services/service-com-amazonaws-billing-awsbilling/src/ops/get_credit_allocation_history.rs:460
```
            for (key, allocation) in state.credit_allocations.range(lower..upper).rev() {
```
and `end_upper` is above EVERY key of the end month — services/service-com-amazonaws-billing-awsbilling/src/state.rs:660-671
```
    /// The lowest [`CreditAllocation::key`] of the billing month `month`, and
    /// the lowest key ABOVE every key of that month ...
    pub fn month_key_bounds(month: &str) -> (String, String) {
        (month.to_string(), format!("{month}\u{20}"))
    }
```
So `startDate=2025-02-01T00:00:00Z`, `endDate=2025-03-01T00:00:00Z` walks `"2025-02" .. "2025-03 "`, i.e. February AND March.

The same handler also states the window is half-open — services/service-com-amazonaws-billing-awsbilling/src/ops/get_credit_allocation_history.rs:384-385: "The requested window is HALF-OPEN: `endDate` is exclusive" — which the month range above does not honour at its upper end.

Test coverage that pins the contradicted behaviour (so it has to move with the fix): services/service-com-amazonaws-billing-awsbilling/tests/all/credit_allocation_history.rs:8-9 "whose `billingMonth` lies in the inclusive range of billing months the two request timestamps fall in", and the row at tests/all/credit_allocation_history.rs:445-453:
```
            "one month, both bounds mid-month: a billing month is the unit",
            at(2025, 2, 14, 12),
            at(2025, 2, 14, 12) + 1,
            vec![ ("2025-02" ...), ("2025-02" ...) ],
```
The modelled sentence "If `startDate` is in the middle of a billing period, that period isn't included" contradicts that row's stated reason ("a billing month is the unit"): no billing period starts inside that one-second window, so the documented answer is empty.

## Steps to Reproduce

1. Seed two credit allocations for the caller's account through `ComAmazonawsBillingAwsbillingState::record_credit_allocation`: one with `billing_month = "2025-02"` and one with `billing_month = "2025-03"` (the emulator runs no billing pipeline, which is how the crate's own tests populate this store).
2. POST `/` with `X-Amz-Target: AWSBilling.GetCreditAllocationHistory` and body `{"accountId":"<caller account>","startDate":<epoch secs of 2025-02-01T00:00:00Z>,"endDate":<epoch secs of 2025-03-01T00:00:00Z>}` — the `endDate` doc's own "to get one billing month" recipe.
3. Observe `creditAllocationHistoryList` contains the 2025-03 entry as well as the 2025-02 entry. Expected: only the 2025-02 entry, because March's billing period starts AT the exclusive `endDate`, not before it.
4. POST the same target with `{"accountId":"<caller account>","startDate":<epoch secs of 2025-02-14T12:00:00Z>,"endDate":<epoch secs of 2025-02-14T12:00:01Z>}`.
5. Observe the whole 2025-02 month is reported. Expected per `startDate`'s doc ("If `startDate` is in the middle of a billing period, that period isn't included"): an empty list, since no billing period starts inside that window.

Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 32a30a0a3f063386e39b1f85734dbe6f48234104

# SplitCredit accepts a credit whose validity period has already closed and mints children that become valid after they expire, cancelling the parent balance into credits no bill can use

_Filed: 2026-12-03T09:20:37Z_
_Operation: SplitCredit | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `32a30a0a3f063386e39b1f85734dbe6f48234104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SplitCredit` weighs four things about the credit it is asked to split: that the ledger holds it, that the caller owns it or pays for its owner, that no earlier split already cancelled it, and that the portions divide its available balance. It never looks at the credit's validity period. `TransferCredit`, the sibling writer of the same ledger, does exactly that one line above its own split-lineage check, and refuses an expired credit with the modelled `ConflictException`.

So a credit whose `endDate` has passed is split. `state::split_credit` then mints each child with `start_date: at` (the instant of the split) and `end_date: parent.end_date` — a stored credit that "becomes valid" after the date it "expires" — and leaves the parent cancelled (`CREDIT_STATUS_DISABLED`, unused balance reduced to the reserved amount). The children are unusable by construction: the credit-application pass only applies a credit to a bill whose month starts before the credit's end and ends after its start, so a child whose start is now and whose end is in the past matches NO billing month — past months fail `start_secs < month_end`, current and future months fail `end_secs >= month_start`. The whole available balance therefore leaves a cancelled credit and lands in credits that can never be applied to anything, with no refusal reported to the caller.

The two sides disagree inside one crate about the same question ("may a credit in this state still be split or transferred?") and the record the split writes contradicts the model's own reading of the two instants it writes.

## Evidence

The sibling writer applies the gate — services/service-com-amazonaws-billing-awsbilling/src/ops/transfer_credit.rs:288-309:
```
        // "You can't transfer a credit that has ended, has no available balance, or
        // is the original credit of a split." Each is the current state of the
        // credit rather than anything a caller could fix in the request, which is
        // what the modeled conflict reports. A credit's end date is the instant its
        // validity period closes, so the clock alone decides the first; ...
        if credit.end_date.is_some_and(|end| end <= now) {
            return Err(credit_conflict(&credit.credit_id, ENDED_MESSAGE));
        }
        ...
        if store.is_split_credit(&credit.credit_id) {
```
The split applies only the second half of that same pair — src/ops/split_credit.rs:284-289, the ONLY current-state gate in the handler (its state checks run from :249 to :331 and never mention `end_date`):
```
        // "After a split, you can't split or transfer the original credit." That is
        // the current state of the credit rather than anything a caller could fix in
        // the request, which is what the modeled conflict reports.
        if store.is_split_credit(&parent_credit_id) {
            return Err(credit_conflict(&parent_credit_id, ALREADY_SPLIT_MESSAGE));
        }
```
The balance the split divides ignores the period too — src/state.rs:855-859:
```
    pub fn available_balance_minor(&self) -> Option<i64> {
        match self.estimated_amount.as_ref() {
            Some(estimated) => amount_minor(&estimated.currency_amount),
            None => amount_minor(&self.remaining_amount.currency_amount),
        }
    }
```
The record the split writes — src/state/credit_splits.rs:425-444 and :490-493:
```
            let stored = self.insert_credit(Credit {
                credit_id: child_id.clone(),
                ...
                start_date: at,
                end_date: parent.end_date,
```
```
            // "Cancels the original credit": a cancelled credit participates in
            // no billing run, so the credit-application pass applies it to
            // nothing more.
            stored.credit_status = Some(CREDIT_STATUS_DISABLED.to_string());
```
The model's reading of those two members — `smithy_query(query="doc", shape="CreditData", member="startDate")`: "The date the credit becomes valid, as Unix epoch seconds." and `member="endDate"`: "The date the credit expires, as Unix epoch seconds." A child with `start_date = at` and an `end_date` already in the past becomes valid after it has expired.

Why such a child can pay for nothing — src/state/credit_application.rs:102-113:
```
    fn applies_to(&self, spend: &SupportEligibleSpend, service: &str, month: (f64, f64)) -> bool {
        let (month_start, month_end) = month;
        self.account_id == spend.account_id
            && self.currency_code == spend.currency_code
            && self.start_secs < month_end
            && self.end_secs.is_none_or(|end| end >= month_start)
```
and the pass the split itself runs straight afterwards — src/ops/split_credit.rs:448 `let applications = store.apply_credits_to_bills(now);` — therefore applies the new credits to no bill, while the parent is excluded as DISABLED (credit_application.rs:294-298: `.filter(|credit| credit.credit_status.as_deref() != Some(CREDIT_STATUS_DISABLED))`).

Test coverage: tests/all/credit_split.rs exercises portions, dry runs, token replay and the split-family limit; no test covers a credit whose `endDate` has passed, and tests/all/credit_transfer.rs pins the ENDED refusal only for `TransferCredit`.

## Steps to Reproduce

1. Read src/ops/transfer_credit.rs:288-298: `TransferCredit` refuses a credit with `end_date <= now` with the modelled ConflictException, quoting "You can't transfer a credit that has ended".
2. Read src/ops/split_credit.rs:249-331: the only state gates are existence, owner/payer, `is_split_credit`, a readable balance, the portion sum, the portion minimum and the split-family count — the credit's `end_date` is never consulted.
3. Hold a credit in the ledger whose `end_date` has passed (a promotional credit minted by `RedeemCredits` once its promotion's expiry is behind the clock, or any child of an earlier split of one — children inherit `end_date` at src/state/credit_splits.rs:443) and whose available balance is at least 2 × 100.00.
4. Call `SplitCredit(creditId=<that credit>, portions=[{amount:"100.00"},{amount:"100.00"}])`: observe HTTP 200 with two `childCredits`, where `TransferCredit` on the same credit answers 409 ConflictException.
5. Call `GetCredits` for the owner: the parent reports `creditStatus: DISABLED` with its balance reduced to the reserved amount, and each child reports a `startDate` (the split instant) LATER than its `endDate` — "the date the credit becomes valid" after "the date the credit expires".
6. Record a bill for that account in any billing month and observe through `GetCreditAllocationHistory` that no child is ever applied: src/state/credit_application.rs:102-113 can match no month for a credit whose start is now and whose end is in the past.

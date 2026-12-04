Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 86958af9bcc2d99243150b3bbb8351bdac8d4053

# The credit-application pass applies a credit whose validity period closed exactly at the first instant of the billing month, a credit the crate's own has_ended reports as ended

_Filed: 2026-12-04T16:53:55Z_
_Operation: RedeemCredits | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `86958af9bcc2d99243150b3bbb8351bdac8d4053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The credit-application pass decides whether a credit covers a bill with `CreditBudget::applies_to`. The billing month is the HALF-OPEN period `[first instant of the month, first instant of the next)` (`month_period`), and the start side is tested strictly (`self.start_secs < month_end`), but the end side is tested with `>=`: `self.end_secs.is_none_or(|end| end >= month_start)`.

So a credit whose `end_date` is exactly the first instant of billing month M — the spelling of "valid to the end of the previous month", which is how a month-end expiry is written on this scale — is treated as covering the WHOLE of month M. The crate's own reading of that same instant is the opposite: `Credit::has_ended` is `end <= now`, documented as "the period is closed once that instant has been reached" and "a credit whose validity period has closed can pay for nothing". SplitCredit and TransferCredit both refuse that very credit with the modelled ConflictException on that basis, while the pass spends its balance on the month that begins where it closed: it writes a credit-allocation entry `GetCreditAllocationHistory` then reports, reduces `remainingAmount`/`estimatedAmount`, and can set `exhaustDate`.

The function's own doc comment states the intended rule and contradicts the code under it: "a credit that starts when the month has ended, or expired before it began, covers none of it". A credit that expired at the month's first instant covered no instant of the month, yet it is applied. The end test has to be `end > month_start` to match the start test, `has_ended`, and the comment.

## Evidence

The code and the comment above it — services/service-com-amazonaws-billing-awsbilling/src/state/credit_application.rs:99-107:
```
    /// The month's period is half-open — the first instant of the month to the
    /// first instant of the next — so a credit that starts when the month has
    /// ended, or expired before it began, covers none of it.
    fn applies_to(&self, spend: &SupportEligibleSpend, service: &str, month: (f64, f64)) -> bool {
        let (month_start, month_end) = month;
        self.account_id == spend.account_id
            && self.currency_code == spend.currency_code
            && self.start_secs < month_end
            && self.end_secs.is_none_or(|end| end >= month_start)
```
The half-open month those bounds come from — src/state/billing_month.rs:272-274:
```
/// The half-open UTC period a billing month's charges accrue in: the first
/// instant of the month, and the first instant of the month after it.
pub fn month_period(
```
The crate's own reading of `end_date`, which the same store's writers act on — src/state.rs:827-838:
```
    /// Whether this credit's validity period has CLOSED by `now` — the credit
    /// has ended.
    ///
    /// `end_date` is "the date the credit expires" (the modeled
    /// `CreditData$endDate`), so the clock alone decides this: the period is
    /// closed once that instant has been reached, ... This is the state the
    /// writers of this ledger refuse to move a balance out of — a credit whose
    /// validity period has closed can pay for nothing, and neither can anything
    /// minted from it.
    pub fn has_ended(&self, now: SystemTime) -> bool {
        self.end_date.is_some_and(|end| end <= now)
    }
```
The two writers that refuse the same credit — src/ops/split_credit.rs:294-296:
```
        if credit.has_ended(now) {
            return Err(credit_conflict(&parent_credit_id, ENDED_MESSAGE));
        }
```
and src/ops/transfer_credit.rs:296-298:
```
        if credit.has_ended(now) {
            return Err(credit_conflict(&credit.credit_id, ENDED_MESSAGE));
        }
```
Where the pass is driven from a request: src/ops/redeem_credits.rs:276 `let applications = store.apply_credits_to_bills(now);` (and src/state/recorded_charges.rs:265 for a bill that grows).

Test coverage: tests/all/credit_application.rs:703-705 pins only the far-away case —
```
        ("a credit that expired before the billing month", |now| {
            candidate("1", units(50), before(now, 400), Some(before(now, 380)), &[])
        }),
```
— 380 days before now, so nothing pins the exact month-boundary instant, and no test or comment states a reason for admitting it.

## Steps to Reproduce

1. Read src/state/billing_month.rs:272-274: a billing month's period is [first instant of the month, first instant of the next).
2. Read src/state/credit_application.rs:99-107: the end test is `end >= month_start`, so a credit with `end_date` equal to the month's first instant passes.
3. Read src/state.rs:837-838: `has_ended` is `end <= now`, so at every instant of that month the credit has ended, and src/ops/split_credit.rs:294 / src/ops/transfer_credit.rs:296 refuse it as ENDED on that basis.
4. Seed a credit for the caller's account with `end_date` = 2026-03-01T00:00:00Z and a balance, and record a bill (support-eligible spend) for billing month 2026-03 with a charge.
5. Call RedeemCredits (or let any charge reach src/state/recorded_charges.rs:265) so the pass runs, then call GetCreditAllocationHistory for 2026-03 and GetCredits: an allocation entry is reported and the balance is consumed for a month the credit's validity period did not cover.
6. Call SplitCredit or TransferCredit on the same credit: it is refused with the ConflictException for a credit that has ended — the two readings of one `end_date` disagree.

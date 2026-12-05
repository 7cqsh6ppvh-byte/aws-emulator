Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 86c06c0e338d4a9febe80eb8d1718d975c682900

# TransferCredit moves a credit between accounts without running the credit-application pass, so the new owner's recorded bills stay uncredited until an unrelated charge triggers it

_Filed: 2026-12-01T01:11:22Z_
_Operation: TransferCredit | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `86c06c0e338d4a9febe80eb8d1718d975c682900`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TransferCredit` changes exactly the field the credit-application pass matches a credit to a bill by — the credit's owning `account_id` — and then returns without running that pass. Every other writer in this crate that makes an application due runs it: `RedeemCredits` runs it after minting a credit, and both bill-recording paths in `crate::state` run it after a bill changes. The pass is explicitly documented as convergent precisely so it can be run "at every event that can make an application due".

A credit moving to another account of the family IS such an event: `CreditBudget::applies_to` selects a credit for a bill with `self.account_id == spend.account_id`, and `move_credit_to_account` rewrites that very field. So after a transfer the moved credit covers the destination account's already-recorded bills, but nothing materialises those applications: `GetCreditAllocationHistory` for the destination reports no entry and `GetCredits` still reports the credit's full `remainingAmount`. The missing applications appear only once some unrelated later charge or bill recording happens to run the pass, which contradicts the crate's own stated invariant that "whichever order a credit and the bill it covers are recorded in, the applications they owe each other are materialised" — here the answer depends on whether a further, unrelated write happens afterwards.

## Evidence

The rule, stated by the pass itself — services/service-com-amazonaws-billing-awsbilling/src/state/credit_application.rs:27-31:
```
//! It is CONVERGENT, not incremental: an application already recorded is the
//! amount of that charge the credit has already covered, so running the pass
//! again over the same bills and credits records and consumes nothing. That is
//! what lets it run at every event that can make an application due — a credit
//! entering the ledger, a bill being recorded — without applying one twice.
```
What the pass matches a credit to a bill by — credit_application.rs:102-105:
```
    fn applies_to(&self, spend: &SupportEligibleSpend, service: &str, month: (f64, f64)) -> bool {
        let (month_start, month_end) = month;
        self.account_id == spend.account_id
```
What the transfer changes — services/service-com-amazonaws-billing-awsbilling/src/state/credit_transfers.rs:161-162:
```
        let credit = self.credits.get_mut(&key)?;
        credit.account_id = destination_account_id.to_string();
```
The sibling that DOES run the pass after the same kind of event — services/service-com-amazonaws-billing-awsbilling/src/ops/redeem_credits.rs:266-276:
```
        // "The credit is then automatically applied to subsequent bills according to
        // the standard credit application order." A credit entering the ledger is one
        // of the two events that can make an application due, so the
        // credit-application pass runs here: ...
        let applications = store.apply_credits_to_bills(now);
```
...and the bill-recording paths — src/state/support_charges.rs:213-218, 227:
```
    /// A bill recorded here is a bill the account's credits are applied to, so
    /// the credit-application pass runs over the store afterwards (see the
    /// `credit_application` module): whichever order a credit and the bill it
    /// covers are recorded in, the applications they owe each other are
    /// materialised. ...
        self.apply_credits_to_bills(::std::time::SystemTime::now());
```
and src/state/recorded_charges.rs:259-265:
```
        // A charge raised a bill the account's credits are applied to, so the
        // credit-application pass runs over the store ...
        self.apply_credits_to_bills(charge.charged_at);
```
The path that skips it — services/service-com-amazonaws-billing-awsbilling/src/ops/transfer_credit.rs:344-392: the handler calls `store.move_credit_to_account(...)`, records the transfer under the client token, emits the `tracing::info!` audit line and returns `TransferCreditOutput`; `apply_credits_to_bills` is never called (grep for `apply_credits_to_bills` finds only redeem_credits.rs:276, support_charges.rs:227 and recorded_charges.rs:265).

Test coverage: tests/all/credit_application.rs exercises the pass from `RedeemCredits` and from bill recording (`a_redeemed_credit_is_applied_to_the_charges_of_the_bill_it_covers`, `an_application_to_an_in_flight_bill_is_finalized_with_the_bill`, `applying_the_credits_again_applies_nothing`); tests/all/credit_transfer.rs asserts only balances, ownership and refusals and never looks at the allocation history, so nothing pins the current behaviour.

## Steps to Reproduce

1. Provision a consolidated billing family with payer account P (the caller) and member account M, and record a Support-eligible bill for M with a positive per-service charge (src/state/recorded_charges.rs path), which runs the credit-application pass.
2. Put a credit C in the ledger owned by P, in the bill's currency, with a remaining balance that covers the charge, no product restriction and an open validity period.
3. Call TransferCredit(creditId=C, destinationAccountId=M). The handler calls `move_credit_to_account` (src/ops/transfer_credit.rs:344), which sets C's `account_id` to M (src/state/credit_transfers.rs:162), and then returns without calling `apply_credits_to_bills`.
4. Call GetCreditAllocationHistory(accountId=M, ...) over the bill's month: no allocation entry for C is reported, and GetCredits still reports C's full `remainingAmount` — although `CreditBudget::applies_to` (src/state/credit_application.rs:104) now matches C to M's recorded bill.
5. Record any further charge for any account (or redeem any credit): the pass runs, and the application that was due at step 3 appears retroactively — so whether M's bill is credited depends on an unrelated later write, contrary to src/state/support_charges.rs:213-218 ("whichever order a credit and the bill it covers are recorded in, the applications they owe each other are materialised").

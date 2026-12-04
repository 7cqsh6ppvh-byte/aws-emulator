Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: 86958af9bcc2d99243150b3bbb8351bdac8d4053

# No production path ever records a month's Support proration instant or additional charges, so supportProrateStartDate and both additionalCharge lists are absent for every request a client can make

_Filed: 2026-12-04T16:53:55Z_
_Operation: GetEnterpriseSupportContractDetails | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `86958af9bcc2d99243150b3bbb8351bdac8d4053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`supportProrateStartDate`, `additionalSupportCharge` and `additionalSupportEligibleUsageSpend` are all read off `EnterpriseSupportContract::monthly_details`. Nothing in `src/` ever writes that map: its three writers (`set_support_prorate_start_date`, `record_additional_support_charge`, `record_additional_support_eligible_usage_spend`) are called only from `tests/all/enterprise_support_contract_details.rs`. So on a running emulator the read answers 200 with those three members permanently absent whatever a client does, and the branches that project them are dead code.

Both the state module and the handler's own doc admit the gap, and the handler's stated precondition for closing it is already satisfied elsewhere in this crate: it says the members stay absent "until an operation that bills usage exists", but that operation DOES exist — `state::recorded_charges::record_usage_charge` is the production entry point other services of this emulator hand a usage charge over through, and it opens and grows the very bills the sibling Enterprise Support read prices (`record_support_eligible_usage_charge`, which even runs the credit-application pass afterwards). The charge path that materialises a month's bill therefore never materialises that month's proration instant or additional charges, although it is the event that would.

## Evidence

The state module admits it — services/service-com-amazonaws-billing-awsbilling/src/state/enterprise_support.rs:595-601:
```
    /// Apply one additional Support charge to the contract for a billing month.
    ///
    /// Answers `false` without writing when the month already holds
    /// [`MAX_ADDITIONAL_SUPPORT_CHARGES`] of them, the modeled list bound, or
    /// when the month detail store is full. The only writer today is this
    /// service's test suite: an additional charge comes from a billing run,
    /// which this emulator does not perform.
```
and src/state/enterprise_support.rs:420-424:
```
    /// Empty on a fresh emulator, for the reason the spend store is: a month's
    /// proration and additional charges come from a billing run, which this
    /// emulator does not perform.
    pub monthly_details: BTreeMap<String, EnterpriseSupportMonthDetails>,
```
The handler admits it, with a precondition the crate already meets — src/ops/get_enterprise_support_contract_details.rs:22-29:
```
//! NOTE: nothing in this emulator writes a month's proration or additional
//! charges yet — they come from a billing run, and the emulator performs none.
//! So on a running emulator this reports the contract with no additional
//! charges until an operation that bills usage exists; the suite at
//! `tests/all/enterprise_support_contract_details.rs` persists them through
//! `EnterpriseSupportContract::record_additional_support_charge` and its
//! siblings to exercise the reporting, activity and refusal rules. Nothing here
//! synthesises a record.
```
The usage-billing path that DOES exist — src/state/recorded_charges.rs:141-143 and 194:
```
/// Put one Amazon Web Services usage charge on the account's bill in `engine`'s
/// billing store: the entry point a charging service's handler calls.
```
```
    pub fn record_support_eligible_usage_charge(
```
...and which already drives a downstream pass from that same event — src/state/recorded_charges.rs:265: `self.apply_credits_to_bills(charge.charged_at);`

What the dead branches are — src/ops/get_enterprise_support_contract_details.rs:342-351:
```
            support_prorate_start_date: month
                .and_then(|month| month.prorate_start_date)
                .map(timestamp),
            additional_support_charge: month
                .and_then(|month| additional_charge_list(&month.additional_charges)),
            additional_support_eligible_usage_spend: month.and_then(|month| {
                additional_charge_list(&month.additional_eligible_usage_spend)
            }),
```
The only writers, all in the test suite — tests/all/enterprise_support_contract_details.rs:564, 568, 579, 590, 682 (e.g. `contract.set_support_prorate_start_date(PAST_MONTH, instant(MID_PAST_MONTH_SECS))`); grep over `src/` finds no caller of any of the three.

## Steps to Reproduce

1. grep the crate for `set_support_prorate_start_date|record_additional_support_charge|record_additional_support_eligible_usage_spend`: every call site is in tests/all/enterprise_support_contract_details.rs; `src/` holds none.
2. Read src/ops/get_enterprise_support_contract_details.rs:342-351: all three members come only from `contract.month_details(&input.billing_month)`.
3. Start the emulator, have any service charge usage through state::recorded_charges::record_usage_charge for a past month (which opens the month's bill the sibling GetEnterpriseSupportChargeSummary then prices).
4. Call GetEnterpriseSupportContractDetails for that past month: supportProrateStartDate, additionalSupportCharge and additionalSupportEligibleUsageSpend are absent, and no sequence of API calls can make them present.

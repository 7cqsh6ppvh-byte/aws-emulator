Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3f4ce96ce1f2ba85075b1e9951d6528ab23e262b

# A credit/{creditId}/status preference set to DISABLED is stored but never reaches the credit, so the credit keeps participating in billing runs and GetCredits keeps reporting ENABLED

_Filed: 2026-12-03T00:53:00Z_
_Operation: UpdateBillingPreferences | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3f4ce96ce1f2ba85075b1e9951d6528ab23e262b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateBillingPreferences` accepts, authorises and stores the `credit/{creditId}/status` key of `CREDIT_PREFERENCE_OPTIONS` (it is the one option the handler deliberately treats as a NON-sharing key so a member account may set it for a credit it owns), and `GetBillingPreferences` reads it back. But the write lands ONLY in `state.billing_preferences`: nothing in `src/` ever moves the stored credit's own `credit_status` field, which is the field the crate decides credit participation by.

So after a caller sets `credit/{creditId}/status` = `DISABLED`:

* the credit-application pass still treats the credit as participating and applies its balance to the account's recorded bills, persisting allocation entries `GetCreditAllocationHistory` then reports — although the crate's own doc says a credit with that status "is applied to no bill";
* `GetCredits` still reports `creditStatus: "ENABLED"` for that credit (the value `RedeemCredits` minted), so the surface contradicts the preference the same service just accepted.

Conversely, because no production path ever writes `DISABLED` into `Credit::credit_status`, the guard in `credit_budgets` is unreachable through the API — the same shape of defect the crate's own comment in `credit_transfers.rs` presumes is wired, when it explains why the `status` key is the one credit preference a transfer must NOT clear.

## Evidence

The crate states the rule in two places:

`services/service-com-amazonaws-billing-awsbilling/src/state/credit_transfers.rs:174-178`:
```
/// The credit's own `status` key is NOT one of them — it says whether the
/// credit participates in billing runs, which a transfer does not change —
/// and neither is any key naming another credit, whichever spelling of an id
/// it uses ([`canonical_credit_id`]).
```

`services/service-com-amazonaws-billing-awsbilling/src/state/credit_application.rs:41-48`:
```
/// `DISABLED`, the `CreditStatus` of a credit that does not participate in
/// billing runs.
/// From the modeled `CreditData$creditStatus` doc — "Whether the credit
/// participates in billing runs. Valid values: `ENABLED`, `DISABLED`" — so a
/// credit recording this status is applied to no bill, while one recording
/// nothing records no such restriction and is applied.
```

The code under it decides participation from the CREDIT RECORD only — `services/service-com-amazonaws-billing-awsbilling/src/state/credit_application.rs:298`:
```
            .filter(|credit| credit.credit_status.as_deref() != Some(CREDIT_STATUS_DISABLED))
```

but the preference write never touches that record. `services/service-com-amazonaws-billing-awsbilling/src/ops/update_billing_preferences.rs:393-395`:
```
        for preference in &input.billing_preferences_per_key {
            state.set_preference(feature, &preference.key, &preference.value, now);
        }
```
and `services/service-com-amazonaws-billing-awsbilling/src/state.rs:1383-1391` (the whole of the write):
```
    pub fn set_preference(&mut self, feature: &str, key: &str, value: &str, at: SystemTime) {
        let key = preference_slot_key(key);
        let key = key.as_ref();
        let slot = (feature.to_string(), key.to_string());
        let changed = self.billing_preferences.get(&slot).map(String::as_str) != Some(value);
        self.billing_preferences.insert(slot, value.to_string());
```

The only writer of the field in the whole crate is the mint in `services/service-com-amazonaws-billing-awsbilling/src/ops/redeem_credits.rs:238-240`:
```
            // "The credit is then automatically applied to subsequent bills": a redeemed
            // credit participates in billing runs, which is what `ENABLED` says.
            credit_status: Some(CREDIT_STATUS_ENABLED.to_string()),
```
and `grep -n 'credits.get_mut|\.credit_status ='` over `src/` finds only `credit_transfers.rs:161` (owner/sharing fields) and `credit_application.rs:161` (balances) — neither assigns `credit_status`. `services/service-com-amazonaws-billing-awsbilling/src/ops/get_credits.rs:317` reports the unchanged field: `credit_status: credit.credit_status.clone(),`.

Test coverage stops at storage and read-back, so nothing pins the inert behaviour: `tests/all/billing_preferences.rs:909-933` (`the_credit_status_key_is_settable_and_read_back`) asserts only that the key comes back from `GetBillingPreferences`, and `tests/all/credit_transfer.rs:746-817` asserts only that the `status` key survives a transfer.

## Steps to Reproduce

1. Redeem a promotional code with `RedeemCredits` so the ledger holds a credit (minted with `creditStatus: ENABLED`, redeem_credits.rs:240); note its `creditId` from `GetCredits`.
2. Call `UpdateBillingPreferences` with `feature: "CREDIT_PREFERENCE_OPTIONS"` and `billingPreferencesPerKey: [{ key: "credit/{creditId}/status", value: "DISABLED" }]` — answers 200.
3. Call `GetBillingPreferences` with `features: ["CREDIT_PREFERENCE_OPTIONS"]`: the key is reported as `DISABLED`.
4. Call `GetCredits` for the owning account: the same credit still reports `creditStatus: "ENABLED"`.
5. Record a Support-eligible bill for the account (or redeem a second code, which runs `apply_credits_to_bills`) and call `GetCreditAllocationHistory`: the credit the caller disabled has still been applied to the bill's charges, because the pass filters on `Credit::credit_status` (credit_application.rs:298), which the preference never moved.

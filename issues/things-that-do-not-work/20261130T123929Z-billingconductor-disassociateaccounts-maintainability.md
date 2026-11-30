Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: dd9bc6143138196395da28ff59541fe4f4f1b7ab

# "Is this account a member of this billing group?" is answered from two copies of the membership — the group record's own list and the account-association index

_Filed: 2026-11-30T12:39:29Z_
_Operation: DisassociateAccounts | Class: maintainability_

> _Note: this issue was identified against the code base at commit `dd9bc6143138196395da28ff59541fe4f4f1b7ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate holds a billing group's membership twice: on the record, as `BillingGroupRecord.linked_account_ids`, and in the per-account index `account_associations`, which `associate_account` / `release_account` maintain. The state module names the index as THE answer to the question, and three handlers already decide membership through it — but `DisassociateAccounts` decides the very same question from the record's own list instead, so one rule is implemented twice and the two copies can drift.

Concretely, `DisassociateAccounts` snapshots `group.linked_account_ids` and refuses an account with `ACCOUNTS_NOT_ASSOCIATED` when that list does not contain it, while `CreateCustomLineItem` asks the index through `state.billing_group_bills_account(..)` for the identical question ("is this account one the group bills?"), and `AssociateAccounts` / `CreateBillingGroup` decide one-account-one-group through `state.conflicting_association(..)`, also the index. `AssociateAccounts` reads BOTH copies in one handler: the index for the exclusivity refusal and the record's list to compute which accounts the call actually adds.

The drift this allows is concrete rather than theoretical: `DisassociateAccounts` gates on the record copy and then writes through `state.release_account(account_id, &group_arn)`, which ends a membership only when the account's LIVE indexed membership is that group. If the two copies ever disagreed, the handler would take the account out of `linked_account_ids` while leaving the index untouched, so `ListAccountAssociations` would keep reporting the account under the group it was just disassociated from. Nothing in the crate detects that divergence; it is kept out only by every writer remembering to touch both copies.

The fix is the one the crate already applied to the sibling derivation (the FIXED issue "Billing group `Size` is derived twice (membership index vs. the record's linked_account_ids)" made `Size` come from the index alone): decide the membership PREDICATE through the one index accessor as well, so `DisassociateAccounts` reads membership the way `CreateCustomLineItem` does. Because every writer keeps the two copies in lockstep today, the substitution changes no response and no existing test.

## Evidence

The rule the state module states — the index is the ONE answer — services/service-com-amazonaws-billingconductor-awsbillingconductor/src/state.rs:4283-4291:
```
    /// Whether the billing group `group_arn` bills `account_id` right now.
    ///
    /// Decided from the account's LIVE membership
    /// ([`Self::account_billing_group`]) — the same index `AssociateAccounts` and
    /// `DisassociateAccounts` maintain — so there is one answer to which group an
    /// account is billed in.
    pub fn billing_group_bills_account(&self, group_arn: &str, account_id: &str) -> bool {
        self.account_billing_group(account_id) == Some(group_arn)
    }
```
and src/state.rs:3429-3438, which says the same for the exclusivity decision:
```
    /// The billing group `account_id` belongs to NOW, or `None` when it is in none —
    /// the decision "not associated with another billing group" is made from.
    pub fn account_billing_group(&self, account_id: &str) -> Option<&str> {
```

Copy 1 — the index, as `CreateCustomLineItem` asks it (src/ops/create_custom_line_item.rs:270-283):
```
        // "The Amazon Web Services account in which this custom line item will be
        // applied to": the charge lands on that account's bill, and the only accounts
        // this billing group bills are its own members — so an account the group does
        // not bill cannot carry the item's charge.
        if let Some(account_id) = &input.account_id {
            if !state.billing_group_bills_account(&billing_group_arn, account_id) {
```

Copy 2 — the record's own list, as `DisassociateAccounts` asks the same question (src/ops/disassociate_accounts.rs:187-188 and :225-235):
```
        let primary_account_id = group.primary_account_id.clone();
        let members = group.linked_account_ids.clone();
```
```
        for account_id in &input.account_ids {
            if !members.contains(account_id) {
                return Err(validation(
                    "ACCOUNTS_NOT_ASSOCIATED",
                    "AccountIds",
                    format!(
                        "account {account_id} is not associated with billing group {group_arn}"
                    ),
                ));
            }
        }
```
and the write it gates, which consults the OTHER copy — src/ops/disassociate_accounts.rs:262-264:
```
        for account_id in &input.account_ids {
            state.release_account(account_id, &group_arn);
        }
```
with `release_account`'s own rule (src/state.rs:3414-3423): "A no-op on the memberships of an account that group does not hold now" — it ends a membership only `if let Some(live) = memberships.iter_mut().rev().find(|held| held.is_live() && held.billing_group_arn == group_arn)`.

The same two copies read in ONE handler — src/ops/associate_accounts.rs:223 (index) beside :240-251 (record list):
```
            if let Some(owner) = state.conflicting_association(account_id, &group_arn) {
```
```
        let to_add: Vec<String> = state
            .billing_groups
            .get(&group_arn)
            .map(|group| {
                input
                    .account_ids
                    .iter()
                    .filter(|account_id| !group.linked_account_ids.contains(account_id))
```

Test coverage that pins the behaviour the fix must preserve: tests/all/disassociate_accounts.rs (the `ACCOUNTS_NOT_ASSOCIATED` refusal and the successful release), tests/all/billing_group_core_loop.rs (create → associate → disassociate → `Size`), tests/all/billing_family_membership.rs and tests/all/account_association_group_filter.rs (what `ListAccountAssociations` reports from the index), tests/all/account_exclusivity_refusal.rs and tests/all/duplicate_account_refusal.rs (the index-decided exclusivity refusals), and tests/all/auto_associate_new_family_accounts.rs (the automatic writer that touches both copies).

## Steps to Reproduce

1. Read src/state.rs:4283-4291: `billing_group_bills_account` states that the account-association index is "the same index `AssociateAccounts` and `DisassociateAccounts` maintain — so there is one answer to which group an account is billed in".
2. Read src/ops/create_custom_line_item.rs:275: the question "is this account one the group bills?" is answered through that accessor.
3. Read src/ops/disassociate_accounts.rs:188 and :226: the same question is answered from a clone of `group.linked_account_ids` instead, so the rule exists in two places.
4. Read src/ops/associate_accounts.rs:223 and :240-251: one handler reads both copies for two halves of the same membership question.
5. Note that src/ops/disassociate_accounts.rs:262-264 then writes through `release_account`, which consults the index copy — so the gate and the write it authorises read different copies of the same fact.
6. Confirm the copies are only kept equal by convention: every writer (`CreateBillingGroup`, `AssociateAccounts`, `DisassociateAccounts`, `associate_accounts_that_joined_the_family`, `remove_billing_group`) updates both by hand, and no assertion or test compares them.

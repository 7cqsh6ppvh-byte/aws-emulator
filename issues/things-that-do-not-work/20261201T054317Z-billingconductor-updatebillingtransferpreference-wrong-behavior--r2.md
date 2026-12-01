Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: cd037af755c260ef7c820d026d244c077decb629

# Enabling the auto billing group creation preference records the preference but never creates the indirect billing transfer billing group the operation documents

_Filed: 2026-12-01T05:43:17Z_
_Operation: UpdateBillingTransferPreference | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `cd037af755c260ef7c820d026d244c077decb629`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateBillingTransferPreference` stores `AutoBillingTransferBillingGroupCreation` and enforces every rule AROUND it — the `MISSING_PRICING_PLAN_ARN` refusal when `Enabled` is true with no plan, the `FIELD_VALIDATION_FAILED` refusal when a plan is named beside a disabled preference, the plan-exists check, and the `PRICING_PLAN_REFERENCED_BY_PREFERENCE_DELETE_CONFLICT` that makes `DeletePricingPlan` refuse to remove a plan an enabled preference names — but the one thing the operation's own documented effect consists of never happens: no billing group is ever created for an account that transfers its bill to the bill source account, so `BillingGroupType=TRANSFER_BILLING` groups are only ever reachable by a caller passing `AccountGrouping.ResponsibilityTransferArn` to `CreateBillingGroup` by hand.

The handler declines the creation on a stated reason, and that reason misreads the very sentence it quotes: "the preference applies only to billing groups that are created after you enable it" bounds WHICH groups the preference affects (it is not retroactive to groups that already exist); it does not say that no group is created. The second half of the reason — "the accounts that transfer their bill to the bill source account are Organizations state this service does not hold" — is contradicted by the crate itself: this crate already reads three Organizations-owned facts through the shared engine (`organization_management_account_id`, `organization_linked_accounts`, `organization_billing_transfers`) and already SETTLES the structurally identical rule for the sibling preference. `AccountGrouping.AutoAssociate` elects a billing group to automatically take in accounts that join the consolidated billing family — an event that happens in Organizations with no request of this service involved — and the crate materialises it in front of every operation through `settle_automatic_account_associations`. `AutoBillingTransferBillingGroupCreation` is the same shape of rule (a stored preference naming a pricing plan, materialised on an Organizations event) and has no settle path at all; `organization_billing_transfers` even throws away everything but the transfer ARN, so the accounts behind a transfer are not read even though the Organizations store holds the transfer records.

Consequence: a client that enables the preference gets HTTP 200 and a stored, readable preference, and then sees nothing — `ListBillingGroups` never reports a group the preference created, `BillingGroupRecord::billing_group_type()`'s `TRANSFER_BILLING` branch and `ListBillingGroupsFilter.ResponsibilityTransferArns` stay unexercised by this path, and the preference is a value with no effect.

## Evidence

The operation's documented effect, carried verbatim in the handler's OWN module header — services/service-com-amazonaws-billingconductor-awsbillingconductor/src/ops/update_billing_transfer_preference.rs:49-55:
```
//! Sets the auto billing group creation preference for a billing transfer. When the
//! preference is enabled, Billing Conductor automatically creates an indirect billing
//! transfer billing group in your account, with the pricing plan that you specify, for each
//! account that transfers its bill to the bill source account of this billing transfer. The
//! preference applies only to billing groups that are created after you enable it. Enabling
//! the preference requires the iam:CreateServiceLinkedRole permission. While a pricing plan
//! is specified in an enabled preference, you can't delete that pricing plan.
```
(the same sentence from the model: `smithy_query(query="doc",shape="UpdateBillingTransferPreference")` -> "When the preference is enabled, Billing Conductor automatically creates an indirect billing transfer billing group in your account, with the pricing plan that you specify, for each account that transfers its bill to the bill source account of this billing transfer.")

The handler declining it, in the same file — src/ops/update_billing_transfer_preference.rs:296-300:
```
        // Anything else REPLACES whatever the transfer held: the whole preference is one
        // required member, so there is no member to carry over. Nothing is created here —
        // "the preference applies only to billing groups that are created after you
        // enable it", and the accounts that transfer their bill to the bill source account
        // are Organizations state this service does not hold.
```
and the write that follows is the preference and the idempotency entry and nothing else — src/ops/update_billing_transfer_preference.rs:306-315:
```
        let stored = match restated {
            Some(held) => held,
            None => state.set_billing_transfer_preference(
                &transfer_arn,
                requested.enabled,
                plan_arn,
                crate::state::now_millis(),
            ),
        };
        state.record_idempotent_arn(Self::NAME, input.client_token.as_deref(), &transfer_arn);
```
No `billing_groups.insert`, no `mint_resource_id`, no helper call. `grep -n 'indirect'` over this crate's `*.rs` returns exactly two sites, both in this file: the doc header (line 50) and the declining comment (line 299).

The sibling rule the crate DOES materialise — src/state/auto_association.rs:129-137:
```
/// Settle the automatic associations the consolidated billing family's roster has made
/// due, ahead of the operation that is about to run.
///
/// An account joins a consolidated billing family in AWS Organizations, so the roster is
/// read from THAT store first, guard-free, and this store's guard is taken after it — one
/// lock at a time, in one direction, exactly as [`caller_is_payer_account`] reads the two.
/// The association the elected group owes such an account was owed from the instant it
/// joined, so settling it here makes every operation answer the same, whichever one looks
/// first;
```
wired in front of every payer-gated operation — src/service.rs:495-497:
```
            if self.payer_gated {
                crate::state::settle_automatic_account_associations(&*self.engine);
            }
```
and the crate's own statement that this is the rule for an Organizations-owned fact — src/state/auto_association.rs:14-19:
```
//! Which accounts a family holds is an AWS Organizations fact (`organization_linked_accounts`),
//! so the join happens outside this service and the association it elects is owed from the
//! instant it happens, whether or not anybody calls: it is therefore SETTLED — observed and
//! materialised — ahead of every operation this service serves, through
//! [`settle_automatic_account_associations`], and the answer is the same whichever
//! operation looks first.
```

That the "Organizations state this service does not hold" reason no longer holds — src/state.rs:4894-4909 already reads the transfer records out of the Organizations store and discards all but the ARN:
```
pub fn organization_billing_transfers<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<BTreeSet<String>> {
    ...
        organizations
            .responsibility_transfers
            .values()
            .map(|transfer| transfer.arn.clone())
            .collect(),
```

The derived member that stays unreachable through this path — src/state.rs:1763-1771:
```
    /// `BillingGroupType`: a group that bills through a transfer relationship is
    /// `TRANSFER_BILLING`, every other group is `STANDARD`.
    pub fn billing_group_type(&self) -> &'static str {
        if self.responsibility_transfer_arn.is_some() {
```

Test coverage: tests/all/billing_transfer_preference.rs and tests/all/billing_transfer_preference_unchanged_update.rs assert only that the preference round-trips through `GetBillingTransferPreference`; no test asserts that any billing group comes into being after the preference is enabled, and tests/all/auto_associate_new_family_accounts.rs is the suite that pins the sibling AutoAssociate materialisation this one lacks.

## Steps to Reproduce

1. Start the emulator and make the emulated account the organization's management account (Organizations CreateOrganization) so the payer-gated billingconductor control plane is reachable, and record a billing transfer in the Organizations store so `organization_billing_transfers` resolves it.
2. POST /create-pricing-plan with {"Name":"TransferPlan"} and keep the returned Arn.
3. PUT /update-billing-transfer-preference with {"ResponsibilityTransferArn":"<the transfer ARN>","AutoBillingTransferBillingGroupCreation":{"Enabled":true,"PricingPlanArn":"<the plan Arn>"}} — observe HTTP 200 and the stored preference.
4. POST /get-billing-transfer-preference with the same ARN — observe Enabled=true and the PricingPlanArn, so the preference really is enabled.
5. POST /list-billing-groups with {} and with {"Filters":{"BillingGroupTypes":["TRANSFER_BILLING"]}} — observe that no billing group exists: nothing was created for any account transferring its bill to the bill source account, although the operation's own documented effect (quoted at src/ops/update_billing_transfer_preference.rs:49-53) is that Billing Conductor creates one per such account.
6. POST /list-billing-groups again after adding another account to the organization — still no group, confirming no settle path exists for this preference, unlike `AccountGrouping.AutoAssociate` (src/service.rs:495-497).

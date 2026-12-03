// SPDX-License-Identifier: CC0-1.0

//! The billing groups an ENABLED auto billing group creation preference brings into
//! being: "Billing Conductor automatically creates an indirect billing transfer billing
//! group in your account, with the pricing plan that you specify, for each account that
//! transfers its bill to the bill source account of this billing transfer"
//! (`smithy_query(query="doc",shape="AutoTransferBillingGroupCreationPreference")`).
//!
//! One concern, so the rule is decided in ONE place — beside the roster observation and
//! the preference it is decided from — and every reader of a billing group (the listing,
//! its type, its size, the account listing, a delete) answers from the records this
//! module writes rather than from a rule of its own.
//!
//! Which accounts bill through a transfer is not something this API decides either: a
//! billing transfer is an AWS Organizations resource whose ARN names the management
//! account and the organization it belongs to, and the accounts of a consolidated billing
//! family transfer their bill to that family's management account — the bill SOURCE
//! account of the transfer — by consolidated billing, which happens in AWS Organizations
//! with no request of this service involved. The group such an account is owed is
//! therefore owed from the instant the account joined the family, whether or not anybody
//! calls: it is SETTLED — observed and materialised — ahead of every operation this
//! service serves, through [`settle_automatic_transfer_billing_groups`], exactly as the
//! sibling preference `AccountGrouping.AutoAssociate` is
//! ([`super::settle_automatic_account_associations`]), so the answer is the same whichever
//! operation looks first.
//!
//! What the preference does NOT do: it is not retroactive ("the preference applies only to
//! billing groups that are created after you enable it"), so a group created once for an
//! account under a transfer is never created a second time — a caller that deletes one is
//! not overruled by the next read — and a disabled preference creates nothing while
//! leaving the groups an enabled one created where they are.

use super::*;

impl ComAmazonawsBillingconductorAwsbillingconductorState {
    /// The billing group this store already created for `account_id` under the billing
    /// transfer `transfer_arn`, or `None` when it has created none.
    ///
    /// The record of what the preference has already materialised, so the group is created
    /// exactly once per account and transfer however many operations look.
    pub fn transfer_billing_group_for(
        &self,
        transfer_arn: &str,
        account_id: &str,
    ) -> Option<&str> {
        self.transfer_billing_groups
            .get(transfer_arn)?
            .get(account_id)
            .map(String::as_str)
    }

    /// Create the indirect billing transfer billing groups the ENABLED preferences have
    /// made due, and answer the ARNs of the groups this call created.
    ///
    /// The rule is the preference's own: while it is enabled for a billing transfer,
    /// Billing Conductor holds one billing group, computing with the plan the preference
    /// names and billing through that transfer, for each account that transfers its bill
    /// to the transfer's bill source account — the accounts of the consolidated billing
    /// family the transfer's ARN names, other than the family's own management account,
    /// which is that bill source account and bills directly rather than through it.
    ///
    /// A preference materialises nothing while:
    ///
    /// * NO roster is known ([`Self::billing_family`]), since then no account is known to
    ///   bill through anything — the same evidence every other membership rule needs;
    /// * the transfer it names is no transfer of this organization
    ///   ([`Self::billing_transfer`]), or the plan it names is no longer stored: the group
    ///   would name a resource no reader can resolve;
    /// * the account already belongs to a billing group, since an account belongs to at
    ///   most one and a group a caller's request put it in is not taken from it — the same
    ///   way [`Self::associate_accounts_that_joined_the_family`] leaves such an account
    ///   where it is. The preference stays owed, so the group is created once the account
    ///   is in no group again;
    /// * the store is at [`MAX_BILLING_GROUPS`], or the name the group would carry is one
    ///   a stored group holds or a deleted group still occupies in the current billing
    ///   period: a group is never created past a bound, or under a name a
    ///   `CreateBillingGroup` could not claim either.
    ///
    /// The membership is written by the one writer of both sides of a membership
    /// ([`Self::associate_account`]), so a size, a listing, an exclusivity refusal and a
    /// `DisassociateAccounts` answer for an automatically created group exactly as they do
    /// for one a request created.
    ///
    /// The work is bounded by what the stores are bounded by: at most
    /// [`MAX_BILLING_TRANSFER_PREFERENCES`] preferences, each looked at against the
    /// family's own roster, which no request of this API grows, and no group is ever
    /// created past [`MAX_BILLING_GROUPS`].
    pub fn create_due_transfer_billing_groups(
        &mut self,
        organization: Option<&BTreeMap<String, LinkedAccountIdentity>>,
        organization_management_account: Option<&str>,
        organization_transfers: Option<&BTreeSet<String>>,
    ) -> Vec<String> {
        // The preferences that are ENABLED and name a plan, keyed by transfer ARN so the
        // sequence is the same whatever order they were set in. Collected before anything
        // is read or written, because a store with no enabled preference owes no group at
        // all and settles without looking at the family — the early-out
        // [`Self::associate_accounts_that_joined_the_family`] takes when no group elects
        // its flag.
        let enabled: Vec<(String, String)> = self
            .billing_transfer_preferences
            .values()
            .filter(|preference| preference.enabled)
            .filter_map(|preference| {
                preference
                    .pricing_plan_arn
                    .clone()
                    .map(|plan_arn| (preference.responsibility_transfer_arn.clone(), plan_arn))
            })
            .collect();
        if enabled.is_empty() {
            return Vec::new();
        }
        let Some(roster) = self.billing_family(organization) else {
            return Vec::new();
        };
        let billing_period = current_billing_period();
        let mut created: Vec<String> = Vec::new();
        for (transfer_arn, plan_arn) in enabled {
            let Some(transfer) = self.billing_transfer(
                &transfer_arn,
                organization_management_account,
                organization_transfers,
            ) else {
                continue;
            };
            if !self.pricing_plan_exists(&plan_arn) {
                continue;
            }
            for account_id in roster.keys() {
                // The bill source account IS the management account the transfer's ARN
                // names: the family's bill accumulates there, so that account does not
                // transfer its bill to itself and the preference owes it no group.
                if *account_id == transfer.management_account_id {
                    continue;
                }
                if self
                    .transfer_billing_group_for(&transfer_arn, account_id)
                    .is_some()
                {
                    continue;
                }
                if self.account_billing_group(account_id).is_some() {
                    continue;
                }
                if self.billing_groups.len() >= MAX_BILLING_GROUPS {
                    // A group is never created past the store's bound, however the
                    // groups accumulated — which is what a `CreateBillingGroup` past it
                    // is refused with. Never an account id, only how full the store is.
                    ::tracing::warn!(
                        responsibility_transfer_arn = %transfer_arn,
                        cap = MAX_BILLING_GROUPS,
                        "an indirect billing transfer billing group was not created: the \
                         store holds the maximum number of billing groups"
                    );
                    return created;
                }
                let name = transfer_billing_group_name(&transfer.transfer_id, account_id);
                if self.billing_group_names.contains_key(&name)
                    || self
                        .deleted_billing_group_occupying_name(&name, &billing_period)
                        .is_some()
                {
                    // A billing group name is unique, and a deleted group keeps its claim
                    // on the name for the billing periods it billed in, so the name this
                    // group would carry is not always free. The preference stays owed
                    // rather than overwriting somebody else's group.
                    ::tracing::warn!(
                        responsibility_transfer_arn = %transfer_arn,
                        "an indirect billing transfer billing group was not created: the \
                         name it would carry is taken"
                    );
                    continue;
                }
                let id = self.mint_resource_id(TaggableResourceKind::BillingGroup);
                let arn = billing_group_arn(&id);
                let now = now_millis();
                let record = BillingGroupRecord {
                    arn: arn.clone(),
                    name: name.clone(),
                    description: None,
                    // "When specified, the PrimaryAccountId is no longer required": the
                    // transfer relationship is this group's billing owner, so no account
                    // is designated its main one.
                    primary_account_id: None,
                    pricing_plan_arn: plan_arn.clone(),
                    // Written by the membership write below, the one writer of both sides
                    // of a membership.
                    linked_account_ids: Vec::new(),
                    auto_associate: None,
                    responsibility_transfer_arn: Some(transfer_arn.clone()),
                    requested_status: None,
                    tags: BTreeMap::new(),
                    creation_time_millis: now,
                    last_modified_time_millis: now,
                    superseded_versions: Vec::new(),
                };
                self.billing_groups.insert(arn.clone(), record);
                self.billing_group_names.insert(name, arn.clone());
                self.associate_account(account_id, &arn);
                self.transfer_billing_groups
                    .entry(transfer_arn.clone())
                    .or_default()
                    .insert(account_id.clone(), arn.clone());
                created.push(arn);
            }
        }
        if !created.is_empty() {
            // The audit record of a billing group created without a caller asking for
            // one: how many groups came into being, never the account ids behind them and
            // never a group's `@sensitive` name — the shape every other write of a group
            // logs (`CreateBillingGroup`).
            ::tracing::info!(
                created_billing_groups = created.len(),
                outcome = "created",
                "indirect billing transfer billing groups were created for the accounts \
                 billing through a transfer whose preference is enabled"
            );
        }
        created
    }
}

/// Settle the indirect billing transfer billing groups the enabled preferences have made
/// due, ahead of the operation that is about to run.
///
/// Both facts the rule is decided from live in AWS Organizations — the consolidated
/// billing family's roster and which transfers the organization has — so they are read
/// from THAT store first, guard-free, and this store's guard is taken after them: one lock
/// at a time, in one direction, exactly as [`settle_automatic_account_associations`] and
/// [`caller_is_payer_account`] read the two. A store with no roster, no enabled preference
/// or no account left to create a group for settles nothing.
pub fn settle_automatic_transfer_billing_groups<Eng: Send + Sync + 'static>(engine: &Eng) {
    let organization = organization_linked_accounts(engine);
    let organization_management_account = organization_management_account_id(engine);
    let organization_transfers = organization_billing_transfers(engine);
    let Some(state) = service_state(engine) else {
        return;
    };
    state.lock().create_due_transfer_billing_groups(
        organization.as_ref(),
        organization_management_account.as_deref(),
        organization_transfers.as_ref(),
    );
}

/// The `Name` an automatically created indirect billing transfer billing group carries:
/// [`TRANSFER_BILLING_GROUP_NAME_PREFIX`], the transfer's own id and the account the group
/// bills, joined by `-`.
///
/// A CHOSEN spelling — AWS documents no name for these groups, and a billing group must
/// have one ("The billing group name. The names must be unique.") — made of the two things
/// that identify the group: the transfer it bills through and the account that transfers
/// its bill. So it is unique per group, stable across calls, inside
/// `BillingGroupName`'s modelled `@length` of 1..128 and its pattern
/// `^[a-zA-Z0-9_\+=\.\-@]+$`.
fn transfer_billing_group_name(transfer_id: &str, account_id: &str) -> String {
    format!("{TRANSFER_BILLING_GROUP_NAME_PREFIX}-{transfer_id}-{account_id}")
}

/// The first segment of the name an automatically created indirect billing transfer
/// billing group carries; see [`transfer_billing_group_name`].
pub const TRANSFER_BILLING_GROUP_NAME_PREFIX: &str = "BillTransfer";

// SPDX-License-Identifier: CC0-1.0

//! The account memberships of a billing group: the two sides of one membership — the
//! account's, kept per billing period, and the group's own roster of the accounts it
//! holds — written by the one pair of methods here, and the reads answered from them (the
//! group an account belongs to, the accounts a billing period reports, a group's `Size`).

use super::*;

impl ComAmazonawsBillingconductorAwsbillingconductorState {
    /// Record a linked account this service has SEEN belong to no billing group, so a
    /// later `ListAccountAssociations` reports it as `UNMONITORED` even where no family
    /// roster is known. Capped at [`MAX_UNASSOCIATED_ACCOUNTS`], oldest evicted first.
    ///
    /// An evicted account is forgotten whole: the memberships it once had go with it,
    /// unless it is in a billing group NOW, in which case the membership that stands
    /// is what keeps it reportable. So this memory of past writes is bounded, and it is
    /// only a memory: the family's accounts are reported from the family's own roster
    /// ([`Self::billing_family`]), which no cap of this store evicts, so an account of
    /// the family stays `UNMONITORED` in the listing however many releases followed it.
    pub fn note_unassociated_account(&mut self, account_id: &str) {
        if self
            .unassociated_accounts
            .iter()
            .any(|known| known == account_id)
        {
            return;
        }
        self.unassociated_accounts.push_back(account_id.to_string());
        while self.unassociated_accounts.len() > MAX_UNASSOCIATED_ACCOUNTS {
            let Some(evicted) = self.unassociated_accounts.pop_front() else {
                break;
            };
            if self.account_billing_group(&evicted).is_none() {
                self.account_associations.remove(&evicted);
            }
        }
    }

    /// Associate `account_id` with `group_arn` from the CURRENT billing period on —
    /// the period the associating call is made in, the same sense a pricing rule
    /// association ([`PricingRuleAssociationRecord`]) records.
    ///
    /// At most one membership stands at a time, so the one to end is the newest live
    /// one: a membership of ANOTHER group is ended in this same period, and restating
    /// the membership the account already has changes nothing — the period it began in
    /// is the one it is still in force from.
    ///
    /// What is left is then pruned the way every billing-period history here is
    /// ([`prune_period_history`]): a membership ended in the very period it began in
    /// was a membership of no period at all, so it is not kept, and the kept history is
    /// at most [`MAX_ENDED_ACCOUNT_ASSOCIATIONS_PER_ACCOUNT`] ENDED memberships with
    /// the oldest ended one dropped first — never the membership in force, and never
    /// one an earlier period still reports while a membership covering nothing is held.
    ///
    /// A membership has two sides — the account's, kept per billing period in
    /// `account_associations`, and the group's own roster of the accounts it holds
    /// ([`BillingGroupRecord::linked_account_ids`]) — and BOTH are written here, through
    /// [`Self::put_account_on_roster`]. So the one write records the whole membership:
    /// no caller has to remember the second side, and no two callers can record it
    /// differently ([`Self::release_account`] ends both sides the same way).
    pub fn associate_account(&mut self, account_id: &str, group_arn: &str) {
        let billing_period = current_billing_period();
        let mut left_behind: Option<String> = None;
        {
            let memberships = self
                .account_associations
                .entry(account_id.to_string())
                .or_default();
            let live = memberships.iter_mut().rev().find(|held| held.is_live());
            let restated = match live {
                Some(live) if live.billing_group_arn == group_arn => true,
                Some(live) => {
                    live.exclusive_end_billing_period = Some(billing_period.clone());
                    left_behind = Some(live.billing_group_arn.clone());
                    false
                }
                None => false,
            };
            if !restated {
                memberships.push(AccountAssociationRecord {
                    billing_group_arn: group_arn.to_string(),
                    inclusive_start_billing_period: billing_period,
                    exclusive_end_billing_period: None,
                });
                prune_period_history(memberships, MAX_ENDED_ACCOUNT_ASSOCIATIONS_PER_ACCOUNT);
            }
        }
        // The group a membership was ended on no longer holds the account either, so its
        // roster is updated by the same write that ended the membership.
        if let Some(previous_group_arn) = left_behind {
            self.take_account_off_roster(&previous_group_arn, account_id);
        }
        self.put_account_on_roster(group_arn, account_id);
    }

    /// Record `account_id` on the roster of the accounts the billing group `group_arn`
    /// holds ([`BillingGroupRecord::linked_account_ids`]) — the group side of the
    /// membership this write records, kept here rather than by each caller so a
    /// membership and the roster of the group holding it cannot say different things.
    ///
    /// An account already on the roster is left where it is, so the roster carries each
    /// account once and in the order the memberships were recorded in. A roster of a
    /// group this store does not hold is nothing to write: a deleted group keeps the
    /// roster it had when it was deleted ([`Self::remove_billing_group`]).
    fn put_account_on_roster(&mut self, group_arn: &str, account_id: &str) {
        if let Some(group) = self.billing_groups.get_mut(group_arn) {
            if !group
                .linked_account_ids
                .iter()
                .any(|held| held == account_id)
            {
                group.linked_account_ids.push(account_id.to_string());
            }
        }
    }

    /// Take `account_id` off the roster of the billing group `group_arn` — the group side
    /// of ending a membership, the inverse of [`Self::put_account_on_roster`] and kept
    /// beside it for the same reason.
    fn take_account_off_roster(&mut self, group_arn: &str, account_id: &str) {
        if let Some(group) = self.billing_groups.get_mut(group_arn) {
            group.linked_account_ids.retain(|held| held != account_id);
        }
    }

    /// Release `account_id` from `group_arn`: the membership of that group it still
    /// has ends at the CURRENT billing period, and the account is recorded as
    /// belonging to no billing group — which is what `UNMONITORED` reports. A no-op
    /// on the memberships of an account that group does not hold now, so a release
    /// never rewrites what some other group's membership says.
    ///
    /// A membership released in the very period it began in was a membership of no
    /// period at all, so its record is DROPPED rather than kept as a span covering
    /// nothing, and the kept history stays bounded — both through the pruning every
    /// billing-period history here shares ([`prune_period_history`]).
    ///
    /// The group's own roster of the accounts it holds
    /// ([`BillingGroupRecord::linked_account_ids`]) loses the account here too, through
    /// [`Self::take_account_off_roster`] — the same both-sides-in-one-write rule
    /// [`Self::associate_account`] records a membership by, so a release cannot leave the
    /// two sides of one membership disagreeing. A group this store no longer holds has no
    /// roster to update, which is what makes the release a delete performs after removing
    /// the group ([`Self::remove_billing_group`]) leave the deleted record's roster as it
    /// stood.
    pub fn release_account(&mut self, account_id: &str, group_arn: &str) {
        let billing_period = current_billing_period();
        if let Some(memberships) = self.account_associations.get_mut(account_id) {
            if let Some(live) = memberships
                .iter_mut()
                .rev()
                .find(|held| held.is_live() && held.billing_group_arn == group_arn)
            {
                live.exclusive_end_billing_period = Some(billing_period);
            }
            prune_period_history(memberships, MAX_ENDED_ACCOUNT_ASSOCIATIONS_PER_ACCOUNT);
        }
        self.take_account_off_roster(group_arn, account_id);
        self.note_unassociated_account(account_id);
    }

    /// The billing group `account_id` belongs to NOW, or `None` when it is in none —
    /// the decision "not associated with another billing group" is made from.
    pub fn account_billing_group(&self, account_id: &str) -> Option<&str> {
        self.account_associations
            .get(account_id)?
            .iter()
            .rev()
            .find(|membership| membership.is_live())
            .map(|membership| membership.billing_group_arn.as_str())
    }

    /// The accounts the billing group `group_arn` holds: its own roster
    /// ([`BillingGroupRecord::linked_account_ids`]), in the order the memberships were
    /// recorded in. Empty for a group this store does not hold, which holds no account.
    ///
    /// The GROUP side of the memberships [`Self::associate_account`] and
    /// [`Self::release_account`] record, so it is read here, beside those writes, rather
    /// than copied out of the group's record by each caller.
    pub fn billing_group_roster(&self, group_arn: &str) -> &[String] {
        self.billing_groups
            .get(group_arn)
            .map(|group| group.linked_account_ids.as_slice())
            .unwrap_or_default()
    }

    /// Whether the billing group `group_arn` holds `account_id` on its own roster
    /// ([`Self::billing_group_roster`]) — the GROUP side of the membership, which is what
    /// a request addressed to the group asks about (`DisassociateAccounts`: "Removes the
    /// specified list of account IDs from the given billing group").
    ///
    /// The account side of the same membership is [`Self::account_billing_group`] and the
    /// predicate over it [`Self::billing_group_bills_account`]; both sides are written by
    /// the ONE write that records a membership ([`Self::associate_account`],
    /// [`Self::release_account`]), so they answer the same about any account and this read
    /// lives beside that write rather than in the handler that gates on it.
    pub fn billing_group_holds_account(&self, group_arn: &str, account_id: &str) -> bool {
        self.billing_group_roster(group_arn)
            .iter()
            .any(|held| held == account_id)
    }

    /// Every linked account this service can report, in account-id order, each with
    /// the billing group it was associated with IN `billing_period` (`None` when it
    /// was in none then).
    ///
    /// The roster is the consolidated billing family's own roster ([`Self::billing_family`]),
    /// together with every account this service has seen, whatever period is asked about: a
    /// linked account stays in the consolidated billing family whether or not it was in a
    /// billing group then, so one that joined a group later is reported for an earlier
    /// period with no group at all, and a family account no group has ever held is reported
    /// with none too — including one the group electing `AccountGrouping.AutoAssociate` has
    /// not taken in because it was already in the family then
    /// ([`Self::associate_accounts_that_joined_the_family`], which writes the membership of
    /// one it HAS taken in, so this read answers for it from the same index as for any
    /// other member).
    ///
    /// `organization` is the family as the organization itself records it, read from the
    /// Organizations store before this store's guard was taken
    /// ([`organization_linked_accounts`]).
    pub fn linked_accounts(
        &self,
        billing_period: &str,
        organization: Option<&BTreeMap<String, LinkedAccountIdentity>>,
    ) -> BTreeMap<String, Option<String>> {
        let mut accounts: BTreeMap<String, Option<String>> = self
            .billing_family(organization)
            .into_iter()
            .flatten()
            .map(|(account_id, _)| (account_id, None))
            .chain(
                self.unassociated_accounts
                    .iter()
                    .map(|account_id| (account_id.clone(), None)),
            )
            .collect();
        for (account_id, memberships) in &self.account_associations {
            let group_arn = membership_in(memberships, billing_period).map(str::to_string);
            accounts.insert(account_id.clone(), group_arn);
        }
        accounts
    }

    /// `Size` — "The number of accounts in the particular billing group" — as of
    /// `billing_period`, for each of the groups in `group_arns` (a group nothing was
    /// a member of then counts zero).
    ///
    /// ONE rule answers every period, the membership index through [`membership_in`],
    /// so the count cannot disagree with the listing that reports the same
    /// memberships. And ONE pass over that index answers every group asked about, so a
    /// listing reporting `Size` for a page of groups never rescans the accounts per
    /// group: the work is a single bounded pass, whatever period is asked about.
    pub fn billing_group_sizes_in(
        &self,
        group_arns: &[String],
        billing_period: &str,
    ) -> BTreeMap<String, i64> {
        let mut sizes: BTreeMap<String, i64> = group_arns
            .iter()
            .map(|group_arn| (group_arn.clone(), 0))
            .collect();
        for memberships in self.account_associations.values() {
            let Some(group_arn) = membership_in(memberships, billing_period) else {
                continue;
            };
            if let Some(size) = sizes.get_mut(group_arn) {
                *size = size.saturating_add(1);
            }
        }
        sizes
    }
}

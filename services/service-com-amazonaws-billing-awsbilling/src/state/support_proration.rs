// SPDX-License-Identifier: CC0-1.0

//! When Support billing began or ended for an account the Enterprise Support
//! contract covers — the instant a billing month's Support billing is prorated
//! from, which `GetEnterpriseSupportContractDetails` reports.
//!
//! The modeled `supportProrateStartDate` is "the start date for accounts
//! subscribed or unsubscribed to Support billing during the billing month": a
//! month in which a covered account came under the payer account's Support
//! billing, or left it, is prorated from that change, and a month in which no
//! covered account's Support billing moved is billed whole and reports no
//! instant at all.
//!
//! That change is NOT a fact kept beside the contract. An account's Support
//! billing inside the profile runs for as long as it is linked to the payer
//! account and subscribed to Enterprise Support, which is what
//! [`EnterpriseSupportLinkedAccount`][super::EnterpriseSupportLinkedAccount]
//! records — the store `ListEnterpriseSupportLinkedAccountCharges` reports
//! those periods from and counts a month's billable seconds over — and an
//! account comes under the payer's billing by joining its organization, which
//! is AWS Organizations' own record of when it joined. The organization is
//! therefore READ off that service's store at the instant a read is answered,
//! under its own guard, the way the segment timeline reads an account's
//! relationships (see the `account_relationships` module); nothing is copied
//! here, and nothing synthesises a change.

use std::collections::BTreeMap;

use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;

use super::{date_time_secs, epoch_secs, ComAmazonawsBillingAwsbillingState, MAX_CONTRACT_ACCOUNTS};

/// The instants, inside the billing period `period_start..period_end`, at which
/// an account joined the organization AWS Organizations holds, keyed by account.
///
/// `JoinedTimestamp` is that store's own record of when an account became a
/// member of the organization — the instant it came under the payer account's
/// consolidated billing, and so under the Support billing of the profile billed
/// for that family. An account that joined at the first instant of the period
/// was a member for the whole of it, so none of its Support billing was
/// prorated: only an instant strictly inside the period is a change inside the
/// month.
///
/// Empty when that store holds no organization, when no member joined inside
/// the period, and when this service is mounted on an engine that holds no
/// Organizations store at all — the three ways no account joined inside a
/// month. The store is read under its own guard, which is released before this
/// answers, so a caller holds no second guard while it takes one of its own —
/// the lock discipline every cross-store read of this service follows.
pub fn organization_joins_in_period<Eng: Send + Sync + 'static>(
    engine: &Eng,
    period_start: &::aws_smithy_types::DateTime,
    period_end: &::aws_smithy_types::DateTime,
) -> BTreeMap<String, f64> {
    let from_secs = date_time_secs(period_start);
    let to_secs = date_time_secs(period_end);
    let Some(organizations) = organizations_state::service_state(engine) else {
        return BTreeMap::new();
    };
    let organizations = organizations.lock();
    if organizations.organization.is_none() {
        return BTreeMap::new();
    }
    organizations
        .accounts
        .values()
        .filter_map(|account| {
            let joined_secs = date_time_secs(&account.joined_timestamp);
            (from_secs < joined_secs && joined_secs < to_secs)
                .then(|| (account.id.clone(), joined_secs))
        })
        .collect()
}

impl ComAmazonawsBillingAwsbillingState {
    /// The instant the Support billing of the billing period
    /// `period_start..period_end` is prorated from, or `None` for a period no
    /// covered account's Support billing began or ended inside — a month billed
    /// whole, which reports no proration instant.
    ///
    /// Taken over the accounts the contract covers
    /// ([`Self::enterprise_support_contract_accounts`], the same traversal of
    /// the consolidated billing family and the same bound), so a change to an
    /// account the contract covers is what prorates its month and a change
    /// outside the family prorates nobody's. A covered account's Support
    /// billing moved inside the period when:
    ///
    /// * one of its recorded Enterprise Support subscription periods began or
    ///   ended inside it — the account subscribed or unsubscribed;
    /// * one of its recorded linkage periods to the payer account began or
    ///   ended inside it — the account came under, or left, the billing of the
    ///   family the profile is billed for;
    /// * it joined the organization inside it (`joined_in_period`, read off AWS
    ///   Organizations' store before this service's own is locked).
    ///
    /// The member is a START date, so the EARLIEST of those changes is what the
    /// period is prorated from.
    pub fn support_prorate_start_date(
        &self,
        period_start: &::aws_smithy_types::DateTime,
        period_end: &::aws_smithy_types::DateTime,
        joined_in_period: &BTreeMap<String, f64>,
    ) -> Option<::aws_smithy_types::DateTime> {
        let from_secs = date_time_secs(period_start);
        let to_secs = date_time_secs(period_end);
        let mut earliest: Option<f64> = None;
        for account_id in self
            .consolidated_billing_family
            .keys()
            .take(MAX_CONTRACT_ACCOUNTS)
        {
            let recorded = self
                .enterprise_support_linked_account(account_id)
                .into_iter()
                .flat_map(|account| {
                    account
                        .linked_periods
                        .iter()
                        .chain(account.subscription_periods.iter())
                })
                .flat_map(|period| [Some(period.begin), period.end])
                .flatten()
                .map(epoch_secs);
            for change_secs in recorded.chain(joined_in_period.get(account_id).copied()) {
                if change_secs <= from_secs || to_secs <= change_secs {
                    continue;
                }
                earliest = Some(earliest.map_or(change_secs, |first| first.min(change_secs)));
            }
        }
        earliest.map(::aws_smithy_types::DateTime::from_secs_f64)
    }
}

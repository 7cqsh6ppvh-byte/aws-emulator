// SPDX-License-Identifier: CC0-1.0

//! The accounts AWS Organizations records as belonging to the caller's
//! organization, and the refusal of a request member that names an account
//! outside them.
//!
//! Several members of this service's API are documented as naming an account of
//! the caller's organization in Organizations: `AssociateAdminAccount`'s
//! `AdminAccount` ("This account must be a member account of the organization in
//! Organizations whose resources you want to protect") and
//! `ListDiscoveredResources`' `MemberAccountIds` ("The account must be a member
//! of your organization"). Who belongs to an organization is Organizations' own
//! state, so an account such a member names is resolved THERE — the same shared
//! engine this crate already reads the organization's management account out of
//! ([`super::organization_management_account`]) — and an account that
//! organization does not hold is refused with the modelled
//! `InvalidInputException` ("The parameters of the request were invalid") rather
//! than written into this service's state.
//!
//! What Organizations holds about the caller's organization depends on how the
//! caller belongs to it, and this reads exactly that and no more
//! ([`caller_organization_accounts`]):
//!
//! * an organization the caller MANAGES: that store holds the organization's
//!   whole account roster, so the roster is the answer;
//! * an organization ANOTHER account manages: a member account cannot read that
//!   organization's roster, so Organizations holds just the two accounts it
//!   records as belonging to it — the calling account, which belongs to the
//!   organization it is recorded in, and that organization's management account;
//! * no organization at all, and no Organizations control plane on this engine:
//!   there is no organization to resolve an account against, so nothing is known
//!   and nothing is refused — the same stance
//!   [`super::organization_management_account`] takes when it falls back to the
//!   account this emulator presents.
//!
//! LOCK ORDER: the read takes the Organizations store's lock and hands back an
//! owned set, so it is made with NO Firewall Manager store guard held — the
//! one-directional cross-service read this crate's other readers of another
//! service's store keep to.

use std::collections::BTreeSet;

use crate::ops::types::InvalidInputException;

/// Every account AWS Organizations records as belonging to the organization the
/// CALLING account belongs to, or `None` when it records no organization for
/// this caller at all (and when no Organizations control plane is mounted on
/// this engine, which is the same absence of an organization from this service's
/// point of view).
///
/// `None` is "unknown", not "empty": a caller that belongs to no organization
/// has no roster an account could be weighed against, so a caller of this
/// answers such a request from its own state instead of refusing it.
///
/// A `BTreeSet` so membership is a key lookup and the set is total — two
/// accounts Organizations records twice are one account.
pub fn caller_organization_accounts<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<BTreeSet<String>> {
    let state =
        ::service_com_amazonaws_organizations_awsorganizationsv20161128::state::service_state(
            engine,
        )?;
    let store = state.lock();
    let organization = store.caller_organization()?;
    // The organization the caller MANAGES is the one whose roster this store
    // holds; the roster of an organization another account manages is not state
    // a member account can read, so only the accounts Organizations records as
    // belonging to it are known.
    let managed = store
        .organization
        .as_ref()
        .is_some_and(|managed| managed.id == organization.id);
    let mut accounts = BTreeSet::new();
    // The management account belongs to the organization it manages, and the
    // calling account to the organization Organizations records it in.
    accounts.insert(organization.master_account_id.clone());
    accounts.insert(::engine::emulator_account_id().to_string());
    if managed {
        accounts.extend(store.accounts.keys().cloned());
    }
    Some(accounts)
}

/// The refusal of a request member documented to name an account of the caller's
/// organization that names an account the organization does not hold — or `None`
/// when the account belongs to it, and when Organizations records no
/// organization for this caller ([`caller_organization_accounts`]).
///
/// `member` is the member the account was sent in, so the caller is told which
/// value of its request to correct; `account` is that value, echoed back. The
/// ONE wording this service gives the class, so two operations making the same
/// documented check cannot word it differently.
///
/// LOCK ORDER: as [`caller_organization_accounts`] — called with no Firewall
/// Manager store guard held.
pub fn non_member_account_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    member: &str,
    account: &str,
) -> Option<InvalidInputException> {
    let accounts = caller_organization_accounts(engine)?;
    if accounts.contains(account) {
        return None;
    }
    Some(not_an_organization_member(member, account))
}

/// The modelled `InvalidInputException` for a request member that names an
/// account the caller's organization does not hold.
///
/// Built from the request: the member's own name and the account id it carried,
/// never a literal account id — an account id is per-environment.
pub fn not_an_organization_member(member: &str, account: &str) -> InvalidInputException {
    InvalidInputException {
        message: Some(format!(
            "{member} names account {account}, which is not a member of your organization"
        )),
    }
}

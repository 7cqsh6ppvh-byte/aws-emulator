// SPDX-License-Identifier: CC0-1.0

//! The refusal of a Firewall Manager call that only the organization's
//! management account can perform.
//!
//! Two operations of this service CHANGE or ENUMERATE the organization's
//! Firewall Manager ADMINISTRATION — the set of administrator accounts and the
//! `AdminScope` each of them manages — and the model documents that
//! administration as the management account's alone:
//! `ListAdminAccountsForOrganization` ("This operation can be called only from
//! the organization's management account") and `PutAdminAccount` ("Only the
//! organization's management account can create an Firewall Manager
//! administrator account").
//!
//! So each of them is refused for a caller that is not that account: the account
//! the request is made by, compared against the management account of the
//! organization that account belongs to, BEFORE the call reads or writes the
//! organization's administration
//! ([`management_account_only_caller_refusal`]). What the organization's
//! administration currently holds cannot admit a caller the call is reserved away
//! from, so a member of an organization it does not manage is refused whichever
//! administrators that organization holds.
//!
//! And until an organization is onboarded to Firewall Manager by
//! `AssociateAdminAccount` there is no such administration to enumerate or
//! write: the organization has no Firewall Manager administrator, so the call is
//! not possible for the account making it either, and the live service refuses it
//! as one only the organization's management account can perform
//! ([`management_account_administration_at`]). Both refusals are the class of the
//! modelled `InvalidOperationException` ("The operation failed because
//! there was nothing to do or the operation wasn't possible"), which both
//! operations declare; `AccessDeniedException` — the refusal the broader
//! administrator gate states ([`super::no_administrator_refusal`]) — is in NONE
//! of their modelled error unions, so it cannot be the refusal here.
//!
//! `GetAdminScope` is the READ side of what `PutAdminAccount` writes, and the
//! same administration is the management account's to read account by account:
//! as recorded, a caller that is a member of an organization it does not manage
//! is refused this same `InvalidOperationException` for a read of ANOTHER
//! account's scope ([`other_account_scope_refusal`]). What it is NOT is an
//! admission test on the organization's state: a caller the call is not reserved
//! away from — the management account, an account asking about itself, an account
//! in no organization — is answered from this operation's OWN lookup of the one
//! account its request names, so an account that is no administrator is its
//! modelled `ResourceNotFoundException` whether or not the organization holds any
//! administration at all.
//!
//! The refusal's message is built from state, never from a literal: the account
//! the request is made by, and the organization's management account as AWS
//! Organizations records it ([`organization_management_account`], the same value
//! `DescribeOrganization` reports as `Organization$MasterAccountId`). Both are
//! read where they live, so a change to the organization's management account
//! changes what this names.

use std::time::SystemTime;

use super::{AdminAccountRecord, ComAmazonawsFmsAwsfms20180101State};
use crate::ops::types::InvalidOperationException;

/// The organization's management account, read from the AWS Organizations
/// service's OWN store through the shared engine — the same account its
/// `DescribeOrganization` reports as `Organization$MasterAccountId`.
///
/// Read across services the way this crate already reads the stores of the
/// services that own the organization's resources
/// ([`super::discovered_resources`]): the engine is shared, so the organization
/// a Firewall Manager call is scoped to is the one Organizations holds, not a
/// second copy kept here that could drift from it.
///
/// LOCK ORDER: this takes the Organizations store's lock, holds no other while
/// it does, and hands back an owned value rather than a guard — so it is called
/// with NO Firewall Manager store guard held, which is what keeps the
/// cross-service read one-directional and a lock cycle unreachable.
///
/// Falls back to the account this emulator presents
/// ([`::engine::emulator_account_id`]) when no Organizations control plane is
/// mounted on this engine, or when the calling account belongs to no
/// organization: the account then belongs to no organization any other service
/// can see, and the only account there is to name is that one — which is also
/// the account Organizations records as the management account of the
/// organization it belongs to, because an organization's management account is
/// the account it was created from.
pub fn organization_management_account<Eng: Send + Sync + 'static>(engine: &Eng) -> String {
    caller_organization_management_account(engine)
        .unwrap_or_else(|| ::engine::emulator_account_id().to_string())
}

/// The management account of the organization the CALLING account belongs to, or
/// `None` when it belongs to none — and when no Organizations control plane is
/// mounted on this engine, which is the same absence of an organization from this
/// service's point of view.
///
/// Membership is Organizations' own per-account state, so WHICH organization the
/// caller belongs to is read from that store's one answer to it
/// (`caller_organization`): the organization the account created, which it
/// manages, or the one it joined, which another account manages.
pub fn caller_organization_management_account<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<String> {
    let state =
        ::service_com_amazonaws_organizations_awsorganizationsv20161128::state::service_state(
            engine,
        )?;
    let store = state.lock();
    store
        .caller_organization()
        .map(|organization| organization.master_account_id.clone())
}

/// The modelled `InvalidOperationException` the live service answers a caller
/// that performs an action only the organization's management account can
/// perform.
///
/// The text is the service's own, with the two accounts it names taken from
/// state: `caller_account` is the account the request is made by, and
/// `management_account` the organization's management account
/// ([`organization_management_account`]). Neither is a literal — an account id
/// is per-environment — and the fixed text around them is the whole requirement.
pub fn not_management_account(
    caller_account: &str,
    management_account: &str,
) -> InvalidOperationException {
    InvalidOperationException {
        message: Some(format!(
            "{caller_account} is not the management account of the Organization but is \
             attempting to perform an action that only the Organization management account can \
             perform. The Organization management account is {management_account}"
        )),
    }
}

/// [`not_management_account`] for the account THIS request is made by: the
/// account the emulator presents, against the organization's management account
/// as Organizations records it.
///
/// The ONE refusal constructor the management-account-only operations share, so
/// no two of them can word this refusal differently. Called with no Firewall
/// Manager store guard held (see [`organization_management_account`]).
pub fn management_account_only_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> InvalidOperationException {
    let caller = ::engine::emulator_account_id();
    let management_account = organization_management_account(engine);
    not_management_account(caller, &management_account)
}

/// The refusal of a call only the organization's management account can perform,
/// made by a caller that is NOT that account — or `None` when this caller may
/// make it.
///
/// The ONE comparison behind every such refusal: the account the request is made
/// by, against the management account of the organization that account belongs to
/// ([`caller_organization_management_account`]). The caller may make the call
/// when it IS that management account, and when it belongs to no organization at
/// all — there is then no other account the call could be reserved to, so nothing
/// is refused for it and the operation is answered from its own state.
///
/// It is a fact about the CALLER's standing, not about what this store holds, so
/// what the organization's Firewall Manager administration currently is cannot
/// admit a caller the call is reserved away from: a member of an organization it
/// does not manage is refused whether that organization holds administrators or
/// none.
///
/// LOCK ORDER: as [`organization_management_account`] — the Organizations store's
/// lock only, with no Firewall Manager store guard held.
pub fn management_account_only_caller_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<InvalidOperationException> {
    let caller = ::engine::emulator_account_id();
    let management_account = caller_organization_management_account(engine)?;
    if management_account == caller {
        return None;
    }
    Some(not_management_account(caller, &management_account))
}

/// The refusal of a read of ANOTHER account's Firewall Manager administrative
/// scope made by an account that is not its organization's management account,
/// or `None` when this caller may make this call.
///
/// Which accounts administer the organization — the set of administrator accounts
/// and the `AdminScope` each of them manages — is the management account's to
/// write (`PutAdminAccount`: "Only the organization's management account can
/// create an Firewall Manager administrator account") and, as recorded, its to
/// READ account by account as well: a caller that is a member of an organization
/// it does not manage is refused the modelled `InvalidOperationException` naming
/// it and that management account, ahead of the lookup the request would
/// otherwise answer from.
///
/// Two callers are NOT refused, and each for its own reason:
///
/// * the organization's management account, which is the account the call is
///   reserved to;
/// * an account asking about ITSELF, which is not performing an action only the
///   management account can perform — its own administrative scope is what the
///   recorded reads of an unconfigured organization are answered from, with that
///   read's own modelled `ResourceNotFoundException`.
///
/// An account that belongs to no organization at all has no management account to
/// be measured against, so nothing is refused for it either.
///
/// The second of those is the only thing this adds to
/// [`management_account_only_caller_refusal`], which the comparison itself lives
/// in: a read a caller makes about its OWN account is excused here, and
/// everything else about a caller's standing is decided there, so this refusal
/// and the ones the management-account-only operations state cannot drift apart.
///
/// LOCK ORDER: as [`organization_management_account`] — the Organizations store's
/// lock only, with no Firewall Manager store guard held.
pub fn other_account_scope_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    admin_account: &str,
) -> Option<InvalidOperationException> {
    if admin_account == ::engine::emulator_account_id() {
        return None;
    }
    management_account_only_caller_refusal(engine)
}

/// The organization's Firewall Manager administration AS OF `now`: the
/// default-administrator association that makes the organization onboarded to
/// Firewall Manager, or `None` when it holds none at that instant.
///
/// The gate of the operations only the organization's management account can
/// perform, and the counterpart of [`super::require_administrator_at`] for them:
/// the ADMISSION test is the same one — the association that is still an
/// administrator at the instant the request decides from
/// ([`ComAmazonawsFmsAwsfms20180101State::active_admin_account_at`]), so a
/// tear-down the clock has completed closes this gate too — and only the REFUSAL
/// differs, because what these operations model for it differs
/// ([`management_account_only_refusal`]).
///
/// It answers with an OWNED record so the caller can drop the store guard before
/// building that refusal, which the cross-service read it does needs.
pub fn management_account_administration_at(
    store: &ComAmazonawsFmsAwsfms20180101State,
    now: SystemTime,
) -> Option<AdminAccountRecord> {
    store.active_admin_account_at(now).cloned()
}

// SPDX-License-Identifier: CC0-1.0

//! Moving a credit to another account of the consolidated billing family: what
//! the move changes in this store, and the record of a completed move a
//! replayed request is answered from.
//!
//! `TransferCredit` "moves a credit to another account in the same consolidated
//! billing family. The credit keeps its ID, balance, end date, and applicable
//! products. Only the account that owns the credit changes. The transfer removes
//! the credit's sharing settings." So the move is ONE change to the credit's
//! record — [`ComAmazonawsBillingAwsbillingState::move_credit_to_account`] — and
//! it reaches the credit's sharing settings wherever this store keeps them: the
//! sharing members of the credit itself ([`Credit::shareable_accounts`] and the
//! sharing scope beside it, which `GetCredits` reports), and the
//! `credit/{creditId}/{option}` sharing preferences of that credit, which
//! `UpdateBillingPreferences` writes and `GetBillingPreferences` reports. Both
//! are the credit's sharing configuration, so one call clears both and "the new
//! owner or the payer can set them again".
//!
//! The balance is NOT touched: the credit keeps it, and an amount already
//! reserved for a bill that is not finalized stays reserved on the credit and
//! recorded against that bill, which is what "any amount reserved for a bill
//! that isn't finalized moves with the credit and still applies to that bill"
//! states.
//!
//! A transfer is also idempotent in the `clientToken` the request carries: "if
//! you retry a successful request with the same client token and parameters, the
//! retry completes without performing any further actions". A completed transfer
//! is therefore remembered under its token as a [`CreditTransfer`] — the outcome
//! that transfer reported — so the retry answers with it rather than moving a
//! credit again, and a token reused for a DIFFERENT credit or destination is
//! recognised as the reuse the same doc refuses.

use super::{
    canonical_credit_id, credit_key_parts, is_sharing_key, ComAmazonawsBillingAwsbillingState,
    Credit, MAX_CREDITS, CREDIT_PREFERENCE_OPTIONS_FEATURE,
};

/// The `resourceType` the modeled error shapes name a credit by — the resource
/// a `creditId` identifies, as [`super::BILLING_VIEW_RESOURCE_TYPE`] names a
/// billing view.
pub const CREDIT_RESOURCE_TYPE: &str = "credit";

/// How many completed transfers this store remembers by `clientToken`.
///
/// A transfer is remembered so that a retry of it performs nothing, and the
/// record is per token, so the store needs a ceiling for the same reason
/// [`MAX_CREDITS`] gives the ledger one: nothing a caller sends may grow the
/// process without bound. One remembered transfer per credit the ledger can
/// hold is as many as the family's credits can have been moved. This is an
/// emulator resource bound, not a published AWS quota.
pub const MAX_CREDIT_TRANSFERS: usize = MAX_CREDITS;

/// What one completed transfer did, remembered under the `clientToken` that
/// performed it: the credit that moved, the account that owns it afterwards, and
/// the available balance the transfer reported.
///
/// This is the answer a retry carrying the same token and parameters is given,
/// so it holds the whole of that transfer's outcome: the retry "completes
/// without performing any further actions", which includes not re-reading a
/// balance that later bills may have moved on.
#[derive(Debug, Clone)]
pub struct CreditTransfer {
    /// The credit that moved, in the spelling the ledger holds it under — the
    /// `sourceCreditId` the transfer reported, which is also its `newCreditId`
    /// ("a transfer moves the credit and creates no new one").
    pub source_credit_id: String,
    /// The account that owns the credit after the transfer.
    pub destination_account_id: String,
    /// The available balance the transfer reported, as the modeled
    /// `DecimalAmountString` states it.
    pub amount: String,
}

impl CreditTransfer {
    /// Whether a request naming `credit_id` and `destination_account_id` is a
    /// retry of the transfer this record was made by, i.e. carries the same
    /// parameters.
    ///
    /// A `creditId` is the number its digits denote (see
    /// [`canonical_credit_id`]), so a retry that spells the same credit with
    /// leading zeros names the same credit and is the same request.
    pub fn was_made_by(&self, credit_id: &str, destination_account_id: &str) -> bool {
        canonical_credit_id(credit_id) == canonical_credit_id(&self.source_credit_id)
            && self.destination_account_id == destination_account_id
    }
}

impl ComAmazonawsBillingAwsbillingState {
    /// The transfer `client_token` has already completed, or `None` when this
    /// store remembers none under that token.
    pub fn credit_transfer_of_token(&self, client_token: &str) -> Option<&CreditTransfer> {
        self.credit_transfers.get(client_token)
    }

    /// Whether this store has room to remember a transfer under `client_token`,
    /// i.e. whether [`Self::record_credit_transfer`] would keep one rather than
    /// refuse it. Read-only, so a handler can refuse BEFORE it moves a credit it
    /// could not then answer a retry for.
    ///
    /// A token this store already remembers takes the slot it is already using,
    /// and a request carrying no token is remembered under none, so neither
    /// needs room.
    pub fn has_room_for_a_credit_transfer(&self, client_token: Option<&str>) -> bool {
        match client_token {
            Some(token) => {
                self.credit_transfers.contains_key(token)
                    || self.credit_transfers.len() < MAX_CREDIT_TRANSFERS
            }
            None => true,
        }
    }

    /// Remember `transfer` as what the request carrying `client_token`
    /// performed, replacing a record already held under that token.
    ///
    /// Answers `false` without keeping anything when the store is already at
    /// [`MAX_CREDIT_TRANSFERS`] — the predicate
    /// [`Self::has_room_for_a_credit_transfer`] decides, so a caller that asked
    /// it first is never refused here.
    pub fn record_credit_transfer(
        &mut self,
        client_token: String,
        transfer: CreditTransfer,
    ) -> bool {
        if !self.credit_transfers.contains_key(&client_token)
            && self.credit_transfers.len() >= MAX_CREDIT_TRANSFERS
        {
            return false;
        }
        self.credit_transfers.insert(client_token, transfer);
        true
    }

    /// Move the credit `credit_id` names to `destination_account_id`, and hand
    /// back the credit as it stands afterwards; `None` when this store holds no
    /// credit under that id ([`Self::credit_of_id`], the numeric reading of an
    /// id).
    ///
    /// "Only the account that owns the credit changes" — so the id, the type,
    /// every balance, the validity period, the applicable products, the
    /// application type, the purchase types and the credit's status are left
    /// exactly as they stand — "the transfer removes the credit's sharing
    /// settings", which are the credit's own sharing members and the sharing
    /// preferences stored for it ([`Self::forget_credit_sharing_preferences`]).
    ///
    /// `accountHasCreditSharingEnabled` is cleared with them: it reports
    /// "whether the OWNING account has account-level credit sharing turned on",
    /// and the owning account is what this call changes, so the former owner's
    /// setting is no longer a fact about this credit and the new owner's is not
    /// this call's to assert.
    ///
    /// The account this changes is the one a credit is matched to a bill BY
    /// (the `credit_application` module of `crate::state`), so moving a credit
    /// can make an
    /// application to the new owner's already-recorded bills due: the caller
    /// runs the credit-application pass after this move, as every other writer
    /// that makes an application due does.
    pub fn move_credit_to_account(
        &mut self,
        credit_id: &str,
        destination_account_id: &str,
    ) -> Option<&Credit> {
        // The key the ledger holds the credit under, which a request may have
        // spelled differently (leading zeros name the same credit).
        let key = self.credit_of_id(credit_id)?.credit_id.clone();
        self.forget_credit_sharing_preferences(&key);
        let credit = self.credits.get_mut(&key)?;
        credit.account_id = destination_account_id.to_string();
        credit.shareable_accounts.clear();
        credit.credit_sharing_type = None;
        credit.cost_category_arn = None;
        credit.rule_name = None;
        credit.account_has_credit_sharing_enabled = None;
        Some(credit)
    }

    /// Drop every stored sharing preference of the credit `credit_id`: the
    /// `credit/{creditId}/{option}` keys of [`CREDIT_PREFERENCE_OPTIONS_FEATURE`]
    /// that [`is_sharing_key`] counts as sharing keys.
    ///
    /// The credit's own `status` key is NOT one of them — it says whether the
    /// credit participates in billing runs, which a transfer does not change —
    /// and neither is any key naming another credit, whichever spelling of an id
    /// it uses ([`canonical_credit_id`]).
    fn forget_credit_sharing_preferences(&mut self, credit_id: &str) {
        let moved = canonical_credit_id(credit_id);
        self.billing_preferences.retain(|(feature, key), _| {
            !(feature == CREDIT_PREFERENCE_OPTIONS_FEATURE
                && is_sharing_key(feature, key)
                && credit_key_parts(key)
                    .is_some_and(|(named, _)| canonical_credit_id(named) == moved))
        });
    }
}

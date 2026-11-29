// SPDX-License-Identifier: CC0-1.0

//! The private pricing contracts an account of this emulator is an eligible
//! payer account of — the records `ListContracts` reports.
//!
//! A private pricing contract is NEGOTIATED with Amazon Web Services outside
//! this API: no operation of this service mints one, which is why the store is
//! empty on a fresh emulator and the account is an eligible payer account of no
//! contract until one is recorded — the same reason the credit and
//! Support-eligible-spend stores start empty. Only this service's test suite
//! writes it today, through
//! [`ComAmazonawsBillingAwsbillingState::record_private_pricing_contract`];
//! nothing synthesises a contract.
//!
//! Which account a contract belongs to is the account its ARN names — the
//! reading of a resource ARN every ARN-addressed operation of this service
//! already makes (see [`super::is_caller_account_arn`]) — so a contract
//! recorded for another account is reported to nobody. Whether the account has
//! associated the contract is the record's own
//! [`PrivatePricingContract::associated`], which `AssociateContract` and
//! `DisassociateContract` move.

use std::time::SystemTime;

use super::{arn_account_id, ComAmazonawsBillingAwsbillingState};

/// `ASSOCIATED`, the `AssociationStatus` of a contract the account has
/// associated with itself.
///
/// From the modeled `ContractSummary$associationStatus` doc: "`ASSOCIATED`
/// means the contract is associated with your account." One of
/// `ASSOCIATION_STATUS_VALUES` in `crate::ops::types`.
pub const ASSOCIATION_STATUS_ASSOCIATED: &str = "ASSOCIATED";

/// `NOT_ASSOCIATED`, the `AssociationStatus` of a contract the account is an
/// eligible payer account of but has not associated: "`NOT_ASSOCIATED` means
/// the contract is not associated with your account" (same doc).
pub const ASSOCIATION_STATUS_NOT_ASSOCIATED: &str = "NOT_ASSOCIATED";

/// One private pricing contract, as the store holds it.
///
/// `associationStatus` and `lastUpdatedAt` are NOT two independent fields: the
/// first is whether the account currently holds the association
/// ([`Self::associated`]) and the second the instant the account last took it
/// ([`Self::last_associated_at`]), so a contract that was associated and then
/// disassociated still reports when that association happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivatePricingContract {
    /// The contract's ARN, in the modeled
    /// `arn:aws[a-z-]*:billing::[0-9]{12}:contract/…` form — the key the
    /// contract is stored under, and the value `GetContractInformation`,
    /// `AssociateContract` and the contractual-investment reads identify it by.
    /// The account it names is the account the contract belongs to.
    pub arn: String,
    /// The first instant of the contract's term, as the modeled
    /// `Interval$startDateInclusive` reports it.
    pub term_start: SystemTime,
    /// The last instant of the contract's term, as the modeled
    /// `Interval$endDateInclusive` reports it. Inclusive, so a term of one day
    /// has both ends inside that day.
    pub term_end: SystemTime,
    /// The contract's classification, one of `CONTRACT_TYPE_VALUES` in
    /// `crate::ops::types`; `None` for a contract whose classification is not
    /// recorded, which the model leaves optional.
    pub contract_type: Option<String>,
    /// Whether the account currently has the contract associated with it — what
    /// `AssociateContract` sets and `DisassociateContract` clears.
    pub associated: bool,
    /// When the account LAST associated the contract, which the modeled
    /// `ContractSummary$lastUpdatedAt` documents as "the time when the contract
    /// was last associated with your account". `None` for a contract the
    /// account has never associated; it survives a disassociation, since the
    /// association it dates did happen.
    pub last_associated_at: Option<SystemTime>,
}

impl PrivatePricingContract {
    /// The most private pricing contracts this emulator keeps resident.
    ///
    /// The store grows with every recorded contract, so it needs a ceiling for
    /// the same reason `billing_views` does. An emulator resource bound, not a
    /// published AWS quota: [`ComAmazonawsBillingAwsbillingState::record_private_pricing_contract`]
    /// refuses a write past it rather than growing without limit.
    pub const MAX_RESIDENT: usize = 1024;

    /// The contract's `AssociationStatus`: whether the account holds the
    /// association right now.
    pub fn association_status(&self) -> &'static str {
        if self.associated {
            ASSOCIATION_STATUS_ASSOCIATED
        } else {
            ASSOCIATION_STATUS_NOT_ASSOCIATED
        }
    }
}

/// The ARN of the private pricing contract with resource id `contract_id`, in
/// the modeled `arn:aws[a-z-]*:billing::[0-9]{12}:contract/…` form. Billing is
/// a global service, so the region segment is empty — the same ARN shape
/// [`super::billing_view_arn`] builds for a billing view.
pub fn contract_arn(contract_id: &str) -> String {
    ::engine::emulator_arn("billing", "", &format!("contract/{contract_id}"))
}

impl ComAmazonawsBillingAwsbillingState {
    /// Persist one private pricing contract under its ARN, replacing the record
    /// stored for that ARN rather than duplicating it.
    ///
    /// Answers `false` without writing when the store is already at
    /// [`PrivatePricingContract::MAX_RESIDENT`], so the caller refuses rather
    /// than growing the store without a bound.
    pub fn record_private_pricing_contract(&mut self, contract: PrivatePricingContract) -> bool {
        if !self
            .private_pricing_contracts
            .contains_key(&contract.arn)
            && self.private_pricing_contracts.len() >= PrivatePricingContract::MAX_RESIDENT
        {
            return false;
        }
        self.private_pricing_contracts
            .insert(contract.arn.clone(), contract);
        true
    }

    /// The private pricing contracts `account_id` is an eligible payer account
    /// of, ascending by ARN — the sequence `ListContracts` walks.
    ///
    /// A contract belongs to the account its own ARN names, the decision every
    /// ARN-addressed operation of this service makes
    /// ([`super::is_caller_account_arn`]), applied to each stored contract: so
    /// the contracts this enumerates are exactly the contracts an ARN-addressed
    /// read of the same caller resolves, and a contract of another account is no
    /// more observable through a listing than through its ARN. The store is
    /// keyed by ARN, so the walk's order — and therefore a page boundary in it —
    /// is stable across calls.
    pub fn payer_eligible_contracts<'a>(
        &'a self,
        account_id: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a PrivatePricingContract)> {
        self.private_pricing_contracts
            .iter()
            .filter(move |(arn, _)| arn_account_id(arn) == Some(account_id))
    }
}

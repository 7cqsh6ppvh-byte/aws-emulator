// SPDX-License-Identifier: CC0-1.0

//! The private pricing contracts an account of this emulator is an eligible
//! payer account of — the records `ListContracts` reports.
//!
//! A private pricing contract is NEGOTIATED with Amazon Web Services outside
//! this API: no operation of this service mints one. An account that holds an
//! agreement therefore holds it before its first call, so this emulator's
//! account is PROVISIONED with the agreements of [`PROVISIONED_CONTRACTS`] when
//! its store is created — the way the same store is provisioned with the
//! account's PRIMARY billing view and with the Enterprise Support price
//! schedule its profile is billed under, and the way the benefit catalog of an
//! allocation nothing mints is provisioned in the service that owns it. A
//! contract recorded after that — one a test or a later provisioning adds —
//! goes through
//! [`ComAmazonawsBillingAwsbillingState::record_private_pricing_contract`],
//! which bounds the store.
//!
//! Which account a contract belongs to is the account its ARN names — the
//! reading of a resource ARN every ARN-addressed operation of this service
//! already makes (see [`super::is_caller_account_arn`]) — so a contract
//! recorded for another account is reported to nobody. Whether the account has
//! associated the contract is the record's own
//! [`PrivatePricingContract::associated`], which `AssociateContract` and
//! `DisassociateContract` move.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// The `resourceType` an error reports for a private pricing contract — the
/// resource segment its own ARN carries (see [`contract_arn`]).
pub const CONTRACT_RESOURCE_TYPE: &str = "contract";

/// `ATTESTATION_SELF_SERVICE_BLOCKED`, the one `ContractRestriction` the model
/// declares: "a restriction that limits the self-service actions you can take
/// on a contract", and the action it blocks is submitting an attestation
/// yourself. One of `CONTRACT_RESTRICTION_VALUES` in `crate::ops::types`.
pub const CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED: &str =
    "ATTESTATION_SELF_SERVICE_BLOCKED";

/// The message the modeled `ResourceNotFoundException` documents for this
/// service: "The specified ARN in the request doesn't exist." Fixed for the
/// error class, so it names nothing of the request — which ARN did not resolve
/// is reported by the error's own `resourceId` and `resourceType`.
pub const ARN_NOT_FOUND_MESSAGE: &str = "The specified ARN in the request doesn't exist.";

/// One private pricing contract, as the store holds it.
///
/// `associationStatus` and `lastUpdatedAt` are NOT two independent fields: the
/// first is whether the account currently holds the association
/// ([`Self::associated`]) and the second the instant the account last took it
/// ([`Self::last_associated_at`]), so a contract that was associated and then
/// disassociated still reports when that association happened.
#[derive(Clone, PartialEq, Eq)]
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
    /// The contract id printed on the contract document, as the modeled
    /// `ContractDocumentId` carries it: "the contract ID from the contract
    /// document, located in the top-right corner of the private pricing
    /// contract pages". A caller submitting an attestation presents it, and
    /// "this value confirms that you have access to the contract", so it is a
    /// fact of the contract rather than of any request; `@sensitive`, so it is
    /// never reported by a read or written to a log.
    pub contract_document_id: String,
    /// "The accounts that are eligible to receive investments under the private
    /// pricing addendum" — the modeled
    /// `PrivatePricingAddendum$investmentAccounts`, of which "an
    /// `InvestmentDistribution` must target one".
    pub investment_accounts: Vec<String>,
    /// "The restrictions that limit the self-service actions you can take on
    /// the private pricing addendum. An empty or absent value indicates that no
    /// restrictions apply" — each one a `ContractRestriction` value, e.g.
    /// [`CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED`].
    pub contract_restrictions: Vec<String>,
    /// "The legal entities on the private pricing addendum", each one the
    /// modeled `LegalEntity$legalEntityName`: "the name of the legal entity as
    /// it appears on the contract document". A fact of the paper contract, like
    /// [`Self::contract_document_id`], so it is recorded with the agreement and
    /// no call of this service changes it; `@sensitive`, so it is never written
    /// to a log. The model admits at most ten.
    pub legal_entities: Vec<String>,
}

impl std::fmt::Debug for PrivatePricingContract {
    /// Renders every fact of the contract EXCEPT the id printed on its
    /// document, which the model marks `@sensitive`: a derived `Debug` is how a
    /// value nobody meant to disclose reaches a log, so the place it would take
    /// carries [`super::REDACTED_VALUE`] instead.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivatePricingContract")
            .field("arn", &self.arn)
            .field("term_start", &self.term_start)
            .field("term_end", &self.term_end)
            .field("contract_type", &self.contract_type)
            .field("associated", &self.associated)
            .field("last_associated_at", &self.last_associated_at)
            .field("contract_document_id", &super::REDACTED_VALUE)
            .field("investment_accounts", &self.investment_accounts)
            .field("contract_restrictions", &self.contract_restrictions)
            .field("legal_entities", &super::REDACTED_VALUE)
            .finish()
    }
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

    /// Whether the contract's restrictions block the self-service actions
    /// [`CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED`] names, i.e.
    /// whether an account may submit an attestation against this contract
    /// itself.
    pub fn blocks_self_service_attestation(&self) -> bool {
        self.contract_restrictions
            .iter()
            .any(|restriction| restriction == CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED)
    }

    /// The one account eligible to receive an investment under this contract,
    /// or `None` when the contract names no eligible investment account or
    /// names several.
    ///
    /// It is the account a submission that names no distribution allocates the
    /// whole investment to: "If you omit this value, the full investment is
    /// allocated to the single eligible investment account on the contract.
    /// This value is required when multiple investment accounts are eligible"
    /// (the modeled `AttestationDetails$investmentDistributions` doc).
    pub fn single_investment_account(&self) -> Option<&str> {
        match self.investment_accounts.as_slice() {
            [only] => Some(only.as_str()),
            _ => None,
        }
    }

    /// "The payer accounts that are eligible under the private pricing
    /// addendum": the account the contract belongs to, which is the account its
    /// own ARN names.
    ///
    /// Ownership has exactly ONE reading in this service — the account an ARN
    /// embeds ([`super::is_caller_account_arn`], [`arn_account_id`]) — and this
    /// is that reading applied to the contract's own ARN, so the payer accounts
    /// a read reports for a contract are exactly the accounts whose listing
    /// reports it ([`ComAmazonawsBillingAwsbillingState::payer_eligible_contracts`]).
    /// Empty for an ARN that embeds no account, which no stored contract ARN
    /// does.
    pub fn eligible_payer_accounts(&self) -> Vec<String> {
        arn_account_id(&self.arn)
            .map(|account_id| vec![account_id.to_string()])
            .unwrap_or_default()
    }

    /// Whether `account_id` is one of the accounts eligible to receive an
    /// investment under this contract — the rule every distribution of an
    /// attested investment is checked against.
    pub fn is_investment_account(&self, account_id: &str) -> bool {
        self.investment_accounts
            .iter()
            .any(|account| account == account_id)
    }
}

/// What the private pricing contract an ARN names admits from the caller: the
/// facts every contract-plane access refusal of this service is decided from,
/// each one a fact of the STORED contract weighed against what the request
/// presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractAccess {
    /// Whether the `contractDocumentId` the request presented is the one
    /// printed on the contract document
    /// ([`PrivatePricingContract::contract_document_id`]): "this value confirms
    /// that you have access to the contract", so a request presenting another
    /// one is refused.
    pub confirms_access: bool,
    /// Whether the contract's recorded restrictions block the self-service
    /// actions [`CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED`] names
    /// ([`PrivatePricingContract::blocks_self_service_attestation`]).
    pub blocks_self_service_attestation: bool,
}

/// The access facts of the contract this store holds under `contract_arn`,
/// weighed against the `contract_document_id` a request presented — or `None`
/// when the store holds no contract under that ARN, which refuses the ARN as
/// the resource that did not resolve rather than the caller.
///
/// The facts are read under a guard this takes and RELEASES again, so the
/// refusal a handler composes from them is composed with NO lock of this
/// service held: composing it resolves the caller's identity
/// ([`super::caller_identity_arn`]), which reaches another service's store, and
/// that must never happen inside this service's critical section. Every
/// contract-plane refusal that names the caller takes its facts from this one
/// helper, the way every read of the Enterprise Support profile decides its
/// boundary through [`super::enterprise_support_read_refusal`].
///
/// The presented id is weighed HERE rather than handed back, so the
/// `@sensitive` value the contract document carries never leaves this module.
pub fn contract_access(
    state: &::engine::ServiceState<ComAmazonawsBillingAwsbillingState>,
    contract_arn: &str,
    contract_document_id: &str,
) -> Option<ContractAccess> {
    let store = state.lock();
    let contract = store.private_pricing_contracts.get(contract_arn)?;
    Some(ContractAccess {
        confirms_access: contract.contract_document_id == contract_document_id,
        blocks_self_service_attestation: contract.blocks_self_service_attestation(),
    })
}

/// The ARN of the private pricing contract with resource id `contract_id`, in
/// the modeled `arn:aws[a-z-]*:billing::[0-9]{12}:contract/…` form. Billing is
/// a global service, so the region segment is empty — the same ARN shape
/// [`super::billing_view_arn`] builds for a billing view.
pub fn contract_arn(contract_id: &str) -> String {
    ::engine::emulator_arn("billing", "", &format!("contract/{contract_id}"))
}

/// `Cross-Service`, the `ContractType` of a contract whose "terms apply across
/// multiple Amazon Web Services services" (the modeled `ContractType` doc). One
/// of `CONTRACT_TYPE_VALUES` in `crate::ops::types`.
pub const CONTRACT_TYPE_CROSS_SERVICE: &str = "Cross-Service";

/// `Service-Specific`, the `ContractType` of one whose "terms apply to a
/// specific Amazon Web Services service" (same doc).
pub const CONTRACT_TYPE_SERVICE_SPECIFIC: &str = "Service-Specific";

/// `Other`, the `ContractType` of one whose "terms apply to other arrangements"
/// (same doc).
pub const CONTRACT_TYPE_OTHER: &str = "Other";

/// The resource id of the provisioned agreement whose terms apply across
/// multiple Amazon Web Services services ([`CONTRACT_TYPE_CROSS_SERVICE`]) —
/// named here because the investment terms provisioned into it hang off this
/// very agreement (see the `provisioned_investments` module).
pub(crate) const PROVISIONED_CROSS_SERVICE_CONTRACT_ID: &str = "ppa-cross-service";

/// The resource id of the provisioned agreement whose terms apply to one
/// service ([`CONTRACT_TYPE_SERVICE_SPECIFIC`]).
pub(crate) const PROVISIONED_SERVICE_SPECIFIC_CONTRACT_ID: &str = "ppa-service-specific";

/// The resource id of the provisioned agreement whose terms apply to other
/// arrangements ([`CONTRACT_TYPE_OTHER`]).
pub(crate) const PROVISIONED_OTHER_ARRANGEMENT_CONTRACT_ID: &str = "ppa-other-arrangement";

/// One private pricing agreement this emulator's account holds, as its
/// agreement document states it — the facts of the paper contract, before the
/// clock the store is created on turns its term into two instants.
struct ProvisionedContract {
    /// The resource id the agreement's ARN carries ([`contract_arn`]).
    contract_id: &'static str,
    /// The contract id printed on the agreement document, which a caller
    /// presents to confirm it has access to that document
    /// ([`PrivatePricingContract::contract_document_id`]). The document is
    /// handed over outside this API, so this is where this emulator hands it
    /// over.
    document_id: &'static str,
    /// The agreement's classification, one of [`CONTRACT_TYPE_CROSS_SERVICE`],
    /// [`CONTRACT_TYPE_SERVICE_SPECIFIC`] and [`CONTRACT_TYPE_OTHER`].
    contract_type: &'static str,
    /// How many whole calendar months before the month the store is created in
    /// the agreement's term began. The term begins at the first instant of that
    /// month, so a term is a whole number of billing periods.
    term_began_months_ago: i32,
    /// How many whole calendar months the term runs from that instant.
    term_months: i32,
    /// The legal entities named on the agreement document, as
    /// [`PrivatePricingContract::legal_entities`] holds them — the names printed
    /// on the paper the agreement was signed on, handed over outside this API
    /// the way [`Self::document_id`] is.
    legal_entities: &'static [&'static str],
}

/// The private pricing agreements this emulator's account is an eligible payer
/// account of, which it holds before its first call.
///
/// Amazon Web Services publishes no agreement an account holds by default — an
/// agreement is negotiated — so these rows are this emulator's own
/// provisioning, not a published catalog: one agreement per classification the
/// modeled `ContractType` declares, each in a term of its own width that covers
/// the instant the store was created. A read therefore reports a contract of
/// every classification the model admits, in the stable ARN order the store is
/// keyed in, and more than one page of them.
const PROVISIONED_CONTRACTS: &[ProvisionedContract] = &[
    ProvisionedContract {
        contract_id: PROVISIONED_CROSS_SERVICE_CONTRACT_ID,
        document_id: "CTR-1750318",
        contract_type: CONTRACT_TYPE_CROSS_SERVICE,
        term_began_months_ago: 12,
        term_months: 36,
        legal_entities: &["Example Holdings Pte. Ltd.", "Example Holdings K.K."],
    },
    ProvisionedContract {
        contract_id: PROVISIONED_SERVICE_SPECIFIC_CONTRACT_ID,
        document_id: "CTR-1750319",
        contract_type: CONTRACT_TYPE_SERVICE_SPECIFIC,
        term_began_months_ago: 0,
        term_months: 12,
        legal_entities: &["Example Holdings Pte. Ltd."],
    },
    ProvisionedContract {
        contract_id: PROVISIONED_OTHER_ARRANGEMENT_CONTRACT_ID,
        document_id: "CTR-1750320",
        contract_type: CONTRACT_TYPE_OTHER,
        term_began_months_ago: 6,
        term_months: 24,
        legal_entities: &["Example Holdings Pte. Ltd.", "Example Logistics GmbH"],
    },
];

/// How far before the first instant of the month after a term that term's own
/// end falls: the modeled `Interval$endDateInclusive` is an INCLUSIVE end, so a
/// term running to the end of a month ends at the last whole second inside it,
/// never at the instant the next month begins.
const TERM_END_INCLUSIVE_MARGIN: Duration = Duration::from_secs(1);

/// The first instant of the calendar month `months` whole calendar months from
/// the month `at` falls in, or `None` for a shift off the calendar the modeled
/// `Timestamp` covers.
///
/// The month arithmetic is the `billing_month` module's own
/// ([`super::month_index`] and its inverse), so a term's bounds sit on the same
/// UTC civil calendar every billing period of this service does.
fn month_start_from(at: SystemTime, months: i32) -> Option<SystemTime> {
    let (year, month) = super::month_of_index(
        super::month_index(super::billing_period(at)?).saturating_add(months),
    );
    let first_instant = super::first_instant_of(year, month)?;
    UNIX_EPOCH.checked_add(Duration::from_secs(
        u64::try_from(first_instant.secs()).ok()?,
    ))
}

/// The private pricing agreements the account is provisioned with when its
/// store is created at `created_at`, keyed by ARN exactly as the store is.
///
/// Each row of [`PROVISIONED_CONTRACTS`] becomes one record whose term is read
/// off the civil calendar around `created_at`, so every agreement's term covers
/// the emulator's own present. A row whose term falls off the calendar the
/// modeled `Timestamp` covers is provisioned as nothing rather than as a
/// contract whose term no read can render.
pub fn provisioned_private_pricing_contracts(
    created_at: SystemTime,
) -> BTreeMap<String, PrivatePricingContract> {
    PROVISIONED_CONTRACTS
        .iter()
        .filter_map(|provisioned| {
            let term_start = month_start_from(created_at, -provisioned.term_began_months_ago)?;
            let term_end = month_start_from(
                created_at,
                provisioned
                    .term_months
                    .saturating_sub(provisioned.term_began_months_ago),
            )?
            .checked_sub(TERM_END_INCLUSIVE_MARGIN)?;
            let contract = PrivatePricingContract {
                arn: contract_arn(provisioned.contract_id),
                term_start,
                term_end,
                contract_type: Some(provisioned.contract_type.to_string()),
                // An eligible payer account associates an agreement itself
                // ("This operation associates a private pricing contract with
                // the caller's Amazon Web Services account"), so a provisioned
                // one is held by the account and associated by nobody yet.
                associated: false,
                last_associated_at: None,
                contract_document_id: provisioned.document_id.to_string(),
                // The accounts eligible to receive an investment under the
                // agreement are accounts of the payer's own consolidated
                // billing family, of which this emulator serves one.
                investment_accounts: vec![super::caller_account_id().to_string()],
                // "An empty or absent value indicates that no restrictions
                // apply": a provisioned agreement blocks no self-service
                // action on itself.
                contract_restrictions: Vec::new(),
                // The names printed on the agreement document, which the
                // agreement carries from the moment the account holds it.
                legal_entities: provisioned
                    .legal_entities
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect(),
            };
            Some((contract.arn.clone(), contract))
        })
        .collect()
}

/// What the record showed the account had done with a private pricing contract
/// when a request asked for the account's association with it to be removed.
///
/// The three cases are what tells a repeat of a removal that DID happen apart
/// from a request against a contract the account never associated: whether the
/// account holds the association now is [`PrivatePricingContract::associated`],
/// and whether it ever took one is
/// [`PrivatePricingContract::last_associated_at`], which survives a removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractDisassociation {
    /// The account held the association, and this call cleared it.
    Removed,
    /// The account took the association at some instant and no longer holds it,
    /// so the removal this call asks for already happened and the record is
    /// left exactly as it was.
    AlreadyRemoved,
    /// The account has NEVER associated the contract, so there is no
    /// association for this call to remove and none it could be a retry of. The
    /// record is left exactly as it was.
    NeverAssociated,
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

    /// Record the account's association with the private pricing contract
    /// stored under `arn`, dated `at`, answering the association the record
    /// HELD — `Some(false)` for one the account had not associated and
    /// `Some(true)` for one it already held — or `None` when this store holds no
    /// contract under that ARN.
    ///
    /// Writes nothing for an ARN no contract is stored under, so a caller
    /// refuses that ARN as the resource it could not resolve rather than
    /// reporting an association nothing backs: an agreement is negotiated
    /// outside this API, so associating one never mints the record it is about.
    /// A contract the account ALREADY holds associated is left exactly as it
    /// was, instant included — "retrying a request that already succeeded is
    /// safe" performs no further action, so the instant the account took the
    /// association keeps dating that association rather than the retry.
    pub fn set_contract_association(&mut self, arn: &str, at: SystemTime) -> Option<bool> {
        let contract = self.private_pricing_contracts.get_mut(arn)?;
        if contract.associated {
            return Some(true);
        }
        contract.associated = true;
        contract.last_associated_at = Some(at);
        Some(false)
    }

    /// Clear the account's association with the private pricing contract stored
    /// under `arn`, answering what the record showed the account had done with
    /// it ([`ContractDisassociation`]) — or `None` when this store holds no
    /// contract under that ARN.
    ///
    /// Writes nothing for an ARN no contract is stored under, so a caller refuses
    /// that ARN as the resource it could not resolve rather than reporting a
    /// removal nothing backs. The instant the account last associated the
    /// contract ([`PrivatePricingContract::last_associated_at`]) SURVIVES the
    /// removal, because the association it dates did happen; only whether the
    /// account holds one now moves. Clearing an association the account took and
    /// has already given up leaves the record exactly as it was, which is what
    /// makes repeating the removal safe — while a contract the account NEVER
    /// associated is reported as such and left untouched, there being no
    /// association such a call could remove and none it could be a retry of.
    pub fn clear_contract_association(&mut self, arn: &str) -> Option<ContractDisassociation> {
        let contract = self.private_pricing_contracts.get_mut(arn)?;
        if std::mem::replace(&mut contract.associated, false) {
            return Some(ContractDisassociation::Removed);
        }
        Some(if contract.last_associated_at.is_some() {
            ContractDisassociation::AlreadyRemoved
        } else {
            ContractDisassociation::NeverAssociated
        })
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

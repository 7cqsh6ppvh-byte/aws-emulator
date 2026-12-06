// SPDX-License-Identifier: CC0-1.0

//! The investments a private pricing contract awards, and the attestations an
//! account has submitted to claim one of them.
//!
//! An investment is a TERM of a private pricing contract: which outcomes the
//! contract awards an investment for, over which window they can be attested,
//! and by which multipliers an attested quantity becomes a monetary value are
//! negotiated with Amazon Web Services outside this API — exactly like the
//! contract itself, so nothing in this service mints an investment and the
//! awards of the account's own agreements are provisioned with the store (see
//! the `private_pricing_contracts` and `provisioned_investments` modules, and
//! [`ComAmazonawsBillingAwsbillingState::record_contractual_investment_summary`]
//! for the recording seam a summary recorded after that is written through).
//!
//! What an API call DOES mint is an attestation:
//! `CreateContractualInvestmentAttestation` submits one against an investment
//! recorded here, and every value it carries — the attested monetary value, the
//! distribution of it across the contract's investment accounts, the submission
//! instants and the status — is computed from the recorded terms and the
//! request, never from the request alone. The attestations of one contract are a
//! contiguous key range ([`ContractualInvestmentAttestation::key`]) ascending by
//! attestation id, so a paginated read of them has stable page boundaries.
//!
//! Money is held the way every other amount in this service is: in minor units
//! of the record's own currency (see the `money` module), so a multiplier
//! applied to an attested quantity is exact integer arithmetic and a stored
//! value round-trips to the modeled decimal string unchanged.

use std::time::{Duration, SystemTime};

use super::{apply_rate, prorate, ComAmazonawsBillingAwsbillingState, MINOR_UNITS_PER_UNIT};

/// `OUTCOME_BASED`, the `InvestmentType` of an investment awarded on completion
/// of an outcome: "`OUTCOME_BASED` investments can be attested to, upon
/// completion of outcomes" (the modeled `InvestmentSummary$investmentType`
/// doc). One of `INVESTMENT_TYPE_VALUES` in `crate::ops::types`.
pub const INVESTMENT_TYPE_OUTCOME_BASED: &str = "OUTCOME_BASED";

/// `MILESTONE_BASED`, the `InvestmentType` of an investment with a fixed value
/// disbursed on a schedule: "`MILESTONE_BASED` are automatically triggered by
/// Amazon Web Services, based on the time schedule in the contract" (same doc),
/// so no caller attests one.
pub const INVESTMENT_TYPE_MILESTONE_BASED: &str = "MILESTONE_BASED";

/// `PENDING_C_LEVEL_APPROVAL`, the `InvestmentAttestationStatus` of an
/// attestation waiting for the executive named on it to confirm it — "The
/// executive receives a click-to-accept email to confirm the attestation"
/// (the modeled `CreateContractualInvestmentAttestationRequest$approverDetails`
/// doc). One of `INVESTMENT_ATTESTATION_STATUS_VALUES` in `crate::ops::types`.
pub const ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL: &str = "PENDING_C_LEVEL_APPROVAL";

/// `PENDING_REVIEW`, the status of an attestation under review by Amazon Web
/// Services.
pub const ATTESTATION_STATUS_PENDING_REVIEW: &str = "PENDING_REVIEW";

/// `PENDING_CANCELLATION`, the status of an attestation whose cancellation has
/// been requested.
pub const ATTESTATION_STATUS_PENDING_CANCELLATION: &str = "PENDING_CANCELLATION";

/// `CANCELLED`, a terminal status: "The values `DISBURSED`, `REJECTED`, and
/// `CANCELLED` are terminal" (the modeled `InvestmentAttestationStatus` doc).
pub const ATTESTATION_STATUS_CANCELLED: &str = "CANCELLED";

/// `REJECTED`, a terminal status (same doc).
pub const ATTESTATION_STATUS_REJECTED: &str = "REJECTED";

/// `DISBURSED`, a terminal status (same doc).
pub const ATTESTATION_STATUS_DISBURSED: &str = "DISBURSED";

/// How long a requested cancellation takes to take effect, i.e. how long an
/// attestation carries `PENDING_CANCELLATION` before it reaches the terminal
/// `CANCELLED`.
///
/// A span this emulator chooses — AWS publishes none for it — kept short enough
/// that a caller can watch a cancellation settle and long enough that a caller
/// reading the attestation straight after the call still observes the
/// `PENDING_CANCELLATION` the modeled `InvestmentAttestationStatus` declares,
/// the reading [`super::SOURCE_VIEW_PROPAGATION`] takes for the one other span
/// of this service's clock. The instant the cancellation falls due is stored on
/// the record ([`ContractualInvestmentAttestation::cancellation_completes_at`]),
/// so nothing waits for the clock to pass.
pub const CANCELLATION_SETTLEMENT: Duration = Duration::from_secs(3);

/// The `resourceType` an error reports for an investment summary of a contract.
pub const INVESTMENT_SUMMARY_RESOURCE_TYPE: &str = "investmentsummary";

/// The `resourceType` an error reports for one investment inside such a
/// summary.
pub const INVESTMENT_RESOURCE_TYPE: &str = "investment";

/// The `resourceType` an error reports for a submitted attestation.
pub const ATTESTATION_RESOURCE_TYPE: &str = "attestation";

/// The sentence the modeled `ResourceNotFoundException` carries for one of
/// these identifiers resolving to nothing: "The specified `<kind>` in the
/// request doesn't exist.", where `kind` names what did not resolve (an
/// investment summary, an investment, an attestation).
///
/// Stated once, beside the resource types the same error reports, so the
/// operations that resolve the same identifier cannot word its refusal two
/// ways — the reason [`super::ARN_NOT_FOUND_MESSAGE`] is stated once for a
/// contract ARN.
pub fn not_found_message(kind: &str) -> String {
    format!("The specified {kind} in the request doesn't exist.")
}

/// The sentence stating that a value does not fit under a ceiling the contract
/// records, or `None` when it fits.
///
/// Every ceiling an attested value is weighed against — the attested
/// investment's own restriction cap and the one its investment summary records —
/// is measured the same way: what `claimed_minor` already takes of `cap_minor`
/// leaves the room an attested value has to fit in, and `capped` names the
/// resource the cap belongs to as the message states it
/// ([`investment_cap_subject`], [`summary_cap_subject`]).
///
/// Stated once, for the same reason [`not_found_message`] is: the submission
/// that is refused for exceeding a cap and the review that rejects an
/// attestation for the same reason cannot word it two ways.
pub fn cap_exceeded_message(
    currency_code: &str,
    attested_value_minor: i64,
    cap_minor: i64,
    claimed_minor: i64,
    capped: &str,
) -> Option<String> {
    let available_minor = cap_minor.saturating_sub(claimed_minor).max(0);
    if attested_value_minor <= available_minor {
        return None;
    }
    Some(format!(
        "The attested value of {} exceeds the {} still available under the {} cap on {capped}.",
        money_text(currency_code, attested_value_minor),
        money_text(currency_code, available_minor),
        money_text(currency_code, cap_minor)
    ))
}

/// How a message names the investment whose restriction cap a value is weighed
/// against: "The cap applies for each attestation window", so the window is
/// named with the investment.
pub fn investment_cap_subject(investment_id: &str) -> String {
    format!("investment {investment_id} for this attestation window")
}

/// How a message names the investment summary whose recorded ceiling a value is
/// weighed against.
pub fn summary_cap_subject(investment_summary_id: &str) -> String {
    format!("investment summary {investment_summary_id}")
}

/// An amount in minor units as this service's messages state it: the currency
/// code followed by the decimal string the modeled money members carry, so a
/// refusal and a recorded reason state one amount the one way.
pub fn money_text(currency_code: &str, minor: i64) -> String {
    format!("{currency_code} {}", super::amount(minor))
}

/// What a recorded multiplier does to the attested quantity it applies to — the
/// modeled `MultiplierType`, whose two values the
/// `InvestmentMultiplier$multiplierType` doc defines: "A value of `PERCENTAGE`
/// applies a percentage of a value. A value of `CURRENCY_AMOUNT` applies a
/// currency amount per unit of attestation input."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplierKind {
    /// `CURRENCY_AMOUNT`: the multiplier is money per unit of attested input,
    /// so the attested volume is a COUNT of units.
    CurrencyAmountPerUnit,
    /// `PERCENTAGE`: the multiplier is a percentage of the attested input, so
    /// the attested volume is itself a monetary value.
    Percentage,
}

impl MultiplierKind {
    /// The `MultiplierType` value this kind carries on the wire, one of
    /// `MULTIPLIER_TYPE_VALUES` in `crate::ops::types`.
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::CurrencyAmountPerUnit => "CURRENCY_AMOUNT",
            Self::Percentage => "PERCENTAGE",
        }
    }
}

/// One multiplier of an outcome-based investment: "A multiplier used to convert
/// attestation input into an investment value", derived from the terms of the
/// private pricing contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvestmentMultiplierTerm {
    /// The unit of attestation input the multiplier applies to, such as
    /// `workloads migrated` — the modeled
    /// `InvestmentMultiplier$investmentAttestationInputUnit`, matched against
    /// the `attestationUnit` of each attested quantity.
    pub attestation_input_unit: String,
    /// Which of the two readings of [`Self::value_minor`] this multiplier is.
    pub kind: MultiplierKind,
    /// The multiplier's own value, on the hundredths scale every amount in this
    /// service is held on ([`MINOR_UNITS_PER_UNIT`]): minor units of money per
    /// unit of input for [`MultiplierKind::CurrencyAmountPerUnit`], and basis
    /// points — hundredths of one percent, so the 12 of "12%" is 1200 — for
    /// [`MultiplierKind::Percentage`].
    pub value_minor: i64,
}

impl InvestmentMultiplierTerm {
    /// The monetary value, in minor units, that an attested volume of
    /// `volume_minor` works out to under this multiplier.
    ///
    /// `volume_minor` is the attested `attestationVolume` on the same
    /// hundredths scale: a count of input units for a per-unit multiplier
    /// (so the value is the count times the money per unit), and a monetary
    /// value for a percentage one (so the value is that share of it). Both are
    /// integer computations rounded half up, taken from the `money` module every
    /// other money arithmetic in this service shares.
    pub fn applied_to(&self, volume_minor: i64) -> i64 {
        match self.kind {
            MultiplierKind::CurrencyAmountPerUnit => {
                prorate(volume_minor, self.value_minor, MINOR_UNITS_PER_UNIT)
            }
            MultiplierKind::Percentage => apply_rate(volume_minor, self.value_minor),
        }
    }
}

/// The terms of an investment that is "awarded upon completion of a defined
/// outcome … claimed through `CreateContractualInvestmentAttestation`" — the
/// modeled `OutcomeBasedInvestment`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeBasedTerms {
    /// "The description of what must be completed to attest the outcome", which
    /// a read of a submitted attestation reports as its `outcomeDescription`.
    pub outcome_description: String,
    /// The first instant of the modeled `attestationWindow`, "the time window …
    /// during which outcomes can be attested to". Inclusive.
    pub attestation_window_start: SystemTime,
    /// The last instant of that window. Inclusive, the reading the modeled
    /// `Interval$endDateInclusive` carries.
    pub attestation_window_end: SystemTime,
    /// The multipliers that convert attested quantities into a monetary value.
    /// An investment with none is attested as a monetary amount directly: "The
    /// value attested as a monetary amount. This form is valid only when the
    /// investment has no multiplier" (the modeled
    /// `AttestationValue$attestationAmount` doc).
    pub multipliers: Vec<InvestmentMultiplierTerm>,
    /// The caps the contract puts on the investment, in minor units: "A
    /// restriction that caps the value that can be disbursed for an investment.
    /// The cap applies for each attestation window." The binding cap is the
    /// smallest of them; a term with no restriction caps nothing.
    pub restriction_caps_minor: Vec<i64>,
    /// "The total value already disbursed against the investment", in minor
    /// units — what the attestations recorded here add to.
    pub disbursed_value_minor: i64,
}

impl OutcomeBasedTerms {
    /// Whether `at` falls inside the attestation window, both bounds included.
    pub fn window_contains(&self, at: SystemTime) -> bool {
        at >= self.attestation_window_start && at <= self.attestation_window_end
    }

    /// The smallest cap the investment's restrictions put on the value that can
    /// be disbursed for it, or `None` when the terms carry no restriction.
    pub fn binding_cap_minor(&self) -> Option<i64> {
        self.restriction_caps_minor.iter().copied().min()
    }

    /// The multiplier recorded for the attestation input unit `unit`, or `None`
    /// when the terms carry none for it — a quantity in a unit the contract
    /// defines no multiplier for cannot be converted into a value.
    pub fn multiplier_for(&self, unit: &str) -> Option<&InvestmentMultiplierTerm> {
        self.multipliers
            .iter()
            .find(|multiplier| multiplier.attestation_input_unit == unit)
    }
}

/// The terms of an investment "with a fixed value that is disbursed on a
/// schedule" — the modeled `MilestoneBasedInvestment`, which Amazon Web
/// Services triggers itself, so it is recorded but never attested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneBasedTerms {
    /// "The total value of the investment", in minor units of the investment's
    /// currency.
    pub investment_value_minor: i64,
    /// "The date on which the investment is disbursed to the investment
    /// accounts."
    pub disbursed_at: SystemTime,
}

/// One investment of a contract, under the terms of its own type — the two
/// members of the modeled `Investment` union.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractualInvestmentTerms {
    /// An investment Amazon Web Services disburses on the contract's schedule.
    MilestoneBased(MilestoneBasedTerms),
    /// An investment an account claims by attesting the outcome.
    OutcomeBased(OutcomeBasedTerms),
}

/// One investment inside an investment summary of a contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractualInvestment {
    /// The investment's identifier, as the modeled `IdentifierString`
    /// (`^[a-zA-Z0-9_\-]+$`, 1..36) — the value `investmentId` names.
    pub investment_id: String,
    /// The ISO-4217 currency the investment's value is denominated in, which
    /// every amount attested against it and every distribution of it is in.
    pub currency_code: String,
    /// The investment's own terms.
    pub terms: ContractualInvestmentTerms,
}

impl ContractualInvestment {
    /// The `InvestmentType` this investment's terms are, one of
    /// [`INVESTMENT_TYPE_OUTCOME_BASED`] and
    /// [`INVESTMENT_TYPE_MILESTONE_BASED`].
    pub fn investment_type(&self) -> &'static str {
        match self.terms {
            ContractualInvestmentTerms::MilestoneBased(_) => INVESTMENT_TYPE_MILESTONE_BASED,
            ContractualInvestmentTerms::OutcomeBased(_) => INVESTMENT_TYPE_OUTCOME_BASED,
        }
    }

    /// The outcome terms this investment is attested under, or `None` for an
    /// investment that is not attested at all.
    pub fn outcome_terms(&self) -> Option<&OutcomeBasedTerms> {
        match &self.terms {
            ContractualInvestmentTerms::OutcomeBased(terms) => Some(terms),
            ContractualInvestmentTerms::MilestoneBased(_) => None,
        }
    }
}

/// The ceiling a contract puts on one investment summary — "the maximum
/// monetary value that can be disbursed against the investment summary,
/// inclusive of all outcomes combined under the summary" (the modeled
/// `InvestmentSummary$maxAllowedInvestmentDisbursementValue`).
///
/// A monetary fact of the negotiated contract, so it is held the way every
/// other amount in this service is: minor units of its own currency (see the
/// `money` module), with the currency beside them, because the modeled `Amount`
/// that reports it carries both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvestmentDisbursementCeiling {
    /// The ISO 4217 currency code the ceiling is denominated in, as the modeled
    /// `Amount$currencyCode` (`^[A-Z]{3}$`).
    pub currency_code: String,
    /// The ceiling itself, in minor units of [`Self::currency_code`].
    pub value_minor: i64,
}

/// One investment summary of a contract — "detailed information about an
/// investment summary within a contract or a private pricing addendum", holding
/// the investments it is the parent of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractualInvestmentSummary {
    /// The ARN of the contract the summary belongs to, in the form
    /// [`super::contract_arn`] builds. The account it names is the account
    /// whose summary this is, the reading every ARN-addressed operation of this
    /// service makes.
    pub contract_arn: String,
    /// The summary's identifier, the value `investmentSummaryId` names.
    pub investment_summary_id: String,
    /// "The name of the investment summary, used to reference the investment
    /// against a term in the physical contract" — what a read of an attestation
    /// reports as its `investmentName`.
    pub investment_name: String,
    /// "The type of the investment summary", one of
    /// [`INVESTMENT_TYPE_OUTCOME_BASED`] and
    /// [`INVESTMENT_TYPE_MILESTONE_BASED`] — a term of the contract, like the
    /// summary's name, so it is recorded with the summary rather than guessed
    /// from what the summary happens to hold.
    pub investment_type: String,
    /// The ceiling the contract puts on what the summary can disburse, or
    /// `None` for a summary it states none for — which the optional modeled
    /// member reports as absent rather than as a ceiling of zero.
    pub max_allowed_disbursement: Option<InvestmentDisbursementCeiling>,
    /// The investments the summary is the parent of, in the order the contract
    /// lists them.
    pub investments: Vec<ContractualInvestment>,
}

impl ContractualInvestmentSummary {
    /// The most investment summaries this emulator keeps resident.
    ///
    /// The store grows with every recorded summary, so it needs a ceiling for
    /// the same reason `private_pricing_contracts` does. An emulator resource
    /// bound, not a published AWS quota.
    pub const MAX_RESIDENT: usize = 1024;

    /// The key this summary is stored under: its contract's ARN, then the
    /// summary id.
    ///
    /// The parts are joined with the ASCII unit separator (`0x1f`), which sorts
    /// below every character either part can carry, so one contract's summaries
    /// occupy a contiguous range of the store ascending by summary id.
    pub fn key(&self) -> String {
        Self::key_of(&self.contract_arn, &self.investment_summary_id)
    }

    /// The key the summary `investment_summary_id` of the contract
    /// `contract_arn` is stored under, for a caller holding the two parts
    /// rather than the record.
    pub fn key_of(contract_arn: &str, investment_summary_id: &str) -> String {
        format!("{contract_arn}\u{1f}{investment_summary_id}")
    }

    /// The range of store keys one contract's summaries occupy: the ARN itself
    /// sorts below every key under it, since the unit separator (`0x1f`)
    /// [`Self::key_of`] joins the parts with sorts below every character a
    /// summary id can carry, and the ARN followed by a space (`0x20`) sorts
    /// above them all — the bounds
    /// [`ContractualInvestmentAttestation::contract_key_bounds`] takes for the
    /// same key layout.
    pub fn contract_key_bounds(contract_arn: &str) -> (String, String) {
        (contract_arn.to_string(), format!("{contract_arn}\u{20}"))
    }

    /// The investment `investment_id` names inside this summary, or `None` when
    /// the summary holds none under that id.
    pub fn investment(&self, investment_id: &str) -> Option<&ContractualInvestment> {
        self.investments
            .iter()
            .find(|investment| investment.investment_id == investment_id)
    }

    /// The value, in minor units of `currency_code`, that the contract records
    /// as already disbursed against the investments of this summary, as of
    /// `now`.
    ///
    /// The ceiling a summary carries is "inclusive of all outcomes combined
    /// under the summary", so every investment the summary is the parent of
    /// counts towards it, not only the one a submission attests: an
    /// outcome-based investment counts the value its terms record as disbursed,
    /// and a milestone-based one — which Amazon Web Services disburses "on a
    /// schedule" of its own rather than on an attestation — counts its whole
    /// value once the date the contract schedules it for has passed. Only the
    /// investments denominated in `currency_code` count: this service records
    /// no rate between currencies, so a value held in another one cannot be
    /// weighed against a ceiling in this one.
    pub fn disbursed_value_minor(&self, currency_code: &str, now: SystemTime) -> i64 {
        self.investments
            .iter()
            .filter(|investment| investment.currency_code == currency_code)
            .map(|investment| match &investment.terms {
                ContractualInvestmentTerms::OutcomeBased(terms) => terms.disbursed_value_minor,
                ContractualInvestmentTerms::MilestoneBased(terms) => {
                    if terms.disbursed_at <= now {
                        terms.investment_value_minor
                    } else {
                        0
                    }
                }
            })
            // Folded with a saturating add for the same reason
            // [`ComAmazonawsBillingAwsbillingState::attested_value_claimed_minor`]
            // is: the terms are the contract's own values, so their sum must
            // not be able to overflow the scale they are held on.
            .fold(0_i64, i64::saturating_add)
    }
}

/// The executive who authorized an attestation, as the request's
/// `approverDetails` named them.
///
/// Every member of the modeled `ApproverDetails` is `@sensitive`: this record is
/// what the click-to-accept approval the attestation waits for is addressed to,
/// so it is held beside the attestation and is never reported by a read or
/// written to a log.
#[derive(Clone, PartialEq, Eq)]
pub struct AttestationApprover {
    /// "The name of the approver as it appears on the contract."
    pub name: String,
    /// "The title of the approver, such as `Chief Financial Officer`."
    pub title: String,
    /// "The email address of the approver."
    pub email: String,
}

/// Renders nothing of the approver: every member of the modeled
/// `ApproverDetails` is `@sensitive`, and a derived `Debug` is how such a value
/// reaches a log nobody meant to put it in, so each place carries
/// [`super::REDACTED_VALUE`].
impl std::fmt::Debug for AttestationApprover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttestationApprover")
            .field("name", &super::REDACTED_VALUE)
            .field("title", &super::REDACTED_VALUE)
            .field("email", &super::REDACTED_VALUE)
            .finish()
    }
}

/// One account's share of an attested investment — the modeled
/// `InvestmentDistribution`, "an allocation of an investment disbursement to a
/// specific recipient account".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttestedDistribution {
    /// "The recipient Amazon Web Services account ID that receives this portion
    /// of the investment", which must be one of the contract's eligible
    /// investment accounts.
    pub account_id: String,
    /// "The monetary value allocated to the recipient account", in minor units
    /// of the attestation's currency.
    pub amount_minor: i64,
}

/// One submitted investment attestation, as the store holds it.
#[derive(Clone, PartialEq, Eq)]
pub struct ContractualInvestmentAttestation {
    /// The identifier `CreateContractualInvestmentAttestation` returned for the
    /// attestation and `CancelContractualInvestmentAttestation` cancels it by.
    pub attestation_id: String,
    /// The ARN of the contract the attested investment belongs to.
    pub contract_arn: String,
    /// The investment summary the attested investment is under.
    pub investment_summary_id: String,
    /// The investment that was attested.
    pub investment_id: String,
    /// "The date on which the attestation was submitted."
    pub attested_at: SystemTime,
    /// "The date on which the attestation was last updated" — the submission
    /// instant until something moves the record.
    pub updated_at: SystemTime,
    /// The attestation's `InvestmentAttestationStatus`, one of the
    /// `ATTESTATION_STATUS_*` values above.
    pub status: String,
    /// The disbursement date the submission asked for, when it named one: "the
    /// date you submitted with the attestation", which the model leaves
    /// optional.
    pub investment_disbursed_at: Option<SystemTime>,
    /// The ISO-4217 currency of [`Self::attested_value_minor`] and of every
    /// distribution — the attested investment's own.
    pub currency_code: String,
    /// "The monetary value attested", in minor units: the attested amount, or
    /// the value the attested quantities work out to under the investment's
    /// multipliers.
    pub attested_value_minor: i64,
    /// How that value is distributed across the contract's investment
    /// accounts. Never empty: a submission that names no distribution
    /// allocates the whole value to the contract's single eligible investment
    /// account.
    pub distributions: Vec<AttestedDistribution>,
    /// "The reasons the attestation was rejected. This value is present only
    /// when `attestationStatus` is `REJECTED`" — so empty for every other
    /// status.
    pub rejection_reasons: Vec<String>,
    /// The executive whose approval the attestation waits for. Its own `Debug`
    /// renders nothing of it, so this record's derived one carries nothing of
    /// it either.
    pub approver: AttestationApprover,
    /// "The email addresses to copy as viewers on the executive approval
    /// request", in the order the submission listed them.
    pub additional_recipients: Vec<String>,
    /// The `clientToken` the submission carried, when it carried one: the value
    /// a safe retry repeats, which answers with this attestation instead of
    /// submitting a second one.
    pub client_token: Option<String>,
    /// "The reason for the cancellation", as the call that asked for it carried
    /// it — `None` while nobody has asked. No modeled member reports it, so it
    /// is kept for the record of why the attestation ended rather than to be
    /// read back out.
    pub cancellation_reason: Option<String>,
    /// The instant a requested cancellation takes effect, while one is on its
    /// way: the record carries `PENDING_CANCELLATION` until then and the
    /// terminal `CANCELLED` from then
    /// ([`ComAmazonawsBillingAwsbillingState::settle_due_cancellations`]), one
    /// [`CANCELLATION_SETTLEMENT`] after the call that asked. `None` for an
    /// attestation with no cancellation on its way, settled ones included.
    pub cancellation_completes_at: Option<SystemTime>,
    /// The instant the status this record carries is owed its next move, while
    /// one is owed: the approval the submission waits for falls due one
    /// [`EXECUTIVE_APPROVAL`] after it was submitted, and the review that
    /// approval starts one [`ATTESTATION_REVIEW`] after it began — see the
    /// `attestation_lifecycle` module, which materialises each of them
    /// ([`ComAmazonawsBillingAwsbillingState::settle_due_attestations`]).
    ///
    /// `None` for a record the clock owes nothing: one that has reached a
    /// terminal status, one whose cancellation is what it now waits for, and a
    /// record put in the store directly rather than by a submission.
    pub lifecycle_due_at: Option<SystemTime>,
}

impl std::fmt::Debug for ContractualInvestmentAttestation {
    /// Renders every fact of the attestation except the email addresses copied
    /// on the approval request, which the modeled `SensitiveEmail` marks
    /// `@sensitive`: only HOW MANY were copied is rendered, for the same reason
    /// [`AttestationApprover`]'s own `Debug` renders nothing of the approver.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContractualInvestmentAttestation")
            .field("attestation_id", &self.attestation_id)
            .field("contract_arn", &self.contract_arn)
            .field("investment_summary_id", &self.investment_summary_id)
            .field("investment_id", &self.investment_id)
            .field("attested_at", &self.attested_at)
            .field("updated_at", &self.updated_at)
            .field("status", &self.status)
            .field("investment_disbursed_at", &self.investment_disbursed_at)
            .field("currency_code", &self.currency_code)
            .field("attested_value_minor", &self.attested_value_minor)
            .field("distributions", &self.distributions)
            .field("rejection_reasons", &self.rejection_reasons)
            .field("approver", &self.approver)
            .field(
                "additional_recipients",
                &self.additional_recipients.len(),
            )
            .field("client_token", &self.client_token)
            .field("cancellation_reason", &self.cancellation_reason)
            .field("cancellation_completes_at", &self.cancellation_completes_at)
            .field("lifecycle_due_at", &self.lifecycle_due_at)
            .finish()
    }
}

impl ContractualInvestmentAttestation {
    /// The most attestations this emulator keeps resident, for the same reason
    /// [`ContractualInvestmentSummary::MAX_RESIDENT`] exists. An emulator
    /// resource bound, not a published AWS quota.
    pub const MAX_RESIDENT: usize = 4096;

    /// The key this attestation is stored under: its contract's ARN, then the
    /// attestation id — joined by the ASCII unit separator (`0x1f`) the way
    /// [`ContractualInvestmentSummary::key`] joins its parts, so one contract's
    /// attestations occupy a contiguous range of the store ascending by id.
    pub fn key(&self) -> String {
        Self::key_of(&self.contract_arn, &self.attestation_id)
    }

    /// The key the attestation `attestation_id` of the contract `contract_arn`
    /// is stored under.
    pub fn key_of(contract_arn: &str, attestation_id: &str) -> String {
        format!("{contract_arn}\u{1f}{attestation_id}")
    }

    /// The inclusive lower and exclusive upper bound of one contract's
    /// attestations in the store: every key of this contract is the ARN
    /// followed by the separator (`0x1f`), so the ARN itself sorts below them
    /// all and the ARN followed by a space (`0x20`) above them all — the bounds
    /// [`super::BillingViewSegment::arn_key_bounds`] takes for the same key
    /// layout.
    pub fn contract_key_bounds(contract_arn: &str) -> (String, String) {
        (contract_arn.to_string(), format!("{contract_arn}\u{20}"))
    }

    /// Whether the attestation has reached one of the statuses the model calls
    /// terminal (`DISBURSED`, `REJECTED`, `CANCELLED`).
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status.as_str(),
            ATTESTATION_STATUS_DISBURSED
                | ATTESTATION_STATUS_REJECTED
                | ATTESTATION_STATUS_CANCELLED
        )
    }

    /// Whether the attestation is still in progress, i.e. its value is still
    /// claimed against the investment: the complement of [`Self::is_terminal`]
    /// for every status except `DISBURSED`, whose value HAS been disbursed and
    /// is counted by the investment's own disbursed value instead.
    pub fn claims_value(&self) -> bool {
        !matches!(
            self.status.as_str(),
            ATTESTATION_STATUS_REJECTED | ATTESTATION_STATUS_CANCELLED
        )
    }

    /// Whether the attestation can still be cancelled — the modeled
    /// `isCancellable`: "You can cancel an attestation only while it is still
    /// pending", before the executive approval or the review it waits for has
    /// concluded and before a cancellation is already pending.
    pub fn is_cancellable(&self) -> bool {
        matches!(
            self.status.as_str(),
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL | ATTESTATION_STATUS_PENDING_REVIEW
        )
    }

    /// Whether a cancellation of this attestation has already been asked for,
    /// so asking again performs nothing further: the record either waits for
    /// the cancellation to take effect or has reached the `CANCELLED` it takes
    /// the attestation to.
    pub fn cancellation_requested(&self) -> bool {
        matches!(
            self.status.as_str(),
            ATTESTATION_STATUS_PENDING_CANCELLATION | ATTESTATION_STATUS_CANCELLED
        )
    }

    /// Record that the cancellation of this attestation was asked for at `now`,
    /// for the reason `reason`.
    ///
    /// The attestation moves to `PENDING_CANCELLATION` and its cancellation
    /// falls due one [`CANCELLATION_SETTLEMENT`] later, which is when it
    /// reaches the terminal `CANCELLED` — so the value it claims against its
    /// investment is released then, not at the instant it was asked for.
    ///
    /// What the attestation waits for from here is the cancellation: the
    /// approval or the review it was waiting for is not owed it any more, so
    /// the instant that step was due is dropped.
    pub fn request_cancellation(&mut self, reason: &str, now: SystemTime) {
        self.status = ATTESTATION_STATUS_PENDING_CANCELLATION.to_string();
        self.updated_at = now;
        self.cancellation_reason = Some(reason.to_string());
        self.cancellation_completes_at = Some(now + CANCELLATION_SETTLEMENT);
        self.lifecycle_due_at = None;
    }
}

impl ComAmazonawsBillingAwsbillingState {
    /// Persist one investment summary of a contract under its own key,
    /// replacing the record stored for that contract and summary id rather than
    /// duplicating it.
    ///
    /// Answers `false` without writing when the store is already at
    /// [`ContractualInvestmentSummary::MAX_RESIDENT`], so the caller refuses
    /// rather than growing the store without a bound.
    pub fn record_contractual_investment_summary(
        &mut self,
        summary: ContractualInvestmentSummary,
    ) -> bool {
        let key = summary.key();
        if !self.contractual_investments.contains_key(&key)
            && self.contractual_investments.len() >= ContractualInvestmentSummary::MAX_RESIDENT
        {
            return false;
        }
        self.contractual_investments.insert(key, summary);
        true
    }

    /// The investment summary `investment_summary_id` of the contract
    /// `contract_arn`, or `None` when the contract records none under that id.
    pub fn contractual_investment_summary(
        &self,
        contract_arn: &str,
        investment_summary_id: &str,
    ) -> Option<&ContractualInvestmentSummary> {
        self.contractual_investments
            .get(&ContractualInvestmentSummary::key_of(
                contract_arn,
                investment_summary_id,
            ))
    }

    /// The attestation `attestation_id` submitted under the contract
    /// `contract_arn`, or `None` when that contract records none under that id.
    pub fn investment_attestation(
        &self,
        contract_arn: &str,
        attestation_id: &str,
    ) -> Option<&ContractualInvestmentAttestation> {
        self.investment_attestations
            .get(&ContractualInvestmentAttestation::key_of(
                contract_arn,
                attestation_id,
            ))
    }

    /// Take every attestation whose requested cancellation has fallen due by
    /// `now` to the terminal `CANCELLED`, dating the record at the instant the
    /// cancellation took effect rather than at this reading of the clock.
    ///
    /// What the clock already owed, materialised before the store is read: a
    /// cancellation asked for one [`CANCELLATION_SETTLEMENT`] ago has taken
    /// effect whether or not anybody asked about it, so every read reports it
    /// and the value a cancelled attestation no longer claims
    /// ([`Self::attested_value_claimed_minor`]) is free for another submission.
    /// Convergent: an attestation whose cancellation has taken effect carries
    /// no due instant any more, so a second pass moves nothing.
    pub fn settle_due_cancellations(&mut self, now: SystemTime) {
        let due: Vec<String> = self
            .investment_attestations
            .iter()
            .filter(|(_, held)| {
                held.cancellation_completes_at
                    .is_some_and(|completes_at| completes_at <= now)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in due {
            let Some(held) = self.investment_attestations.get_mut(&key) else {
                continue;
            };
            let Some(completed_at) = held.cancellation_completes_at.take() else {
                continue;
            };
            held.status = ATTESTATION_STATUS_CANCELLED.to_string();
            held.updated_at = completed_at;
        }
    }

    /// The investment summaries recorded under the contract `contract_arn`,
    /// ascending by investment summary id — the contiguous key range
    /// [`ContractualInvestmentSummary::contract_key_bounds`] bounds, so a
    /// paginated read of them has stable page boundaries.
    pub fn contractual_investment_summaries_of(
        &self,
        contract_arn: &str,
    ) -> impl Iterator<Item = (&String, &ContractualInvestmentSummary)> {
        let (low, high) = ContractualInvestmentSummary::contract_key_bounds(contract_arn);
        self.contractual_investments.range(low..high)
    }

    /// The attestations submitted under the contract `contract_arn`, ascending
    /// by attestation id — the contiguous key range
    /// [`ContractualInvestmentAttestation::contract_key_bounds`] bounds.
    pub fn investment_attestations_of(
        &self,
        contract_arn: &str,
    ) -> impl Iterator<Item = (&String, &ContractualInvestmentAttestation)> {
        let (low, high) = ContractualInvestmentAttestation::contract_key_bounds(contract_arn);
        self.investment_attestations.range(low..high)
    }

    /// The attestation a previous call recorded under the `clientToken`
    /// `client_token` against the contract `contract_arn`, or `None` when no
    /// call has used that token against that contract.
    ///
    /// A `clientToken` names a submission of the contract it was presented for,
    /// so the lookup is over THAT contract's attestations — the contiguous key
    /// range [`Self::investment_attestations_of`] reads, the way every other
    /// accessor of this store resolves an identifier the request supplies. A
    /// contract's ARN names the account whose contract it is, so a token read
    /// across contracts would answer a request addressed to one contract with
    /// another's record.
    pub fn attestation_of_client_token(
        &self,
        contract_arn: &str,
        client_token: &str,
    ) -> Option<&ContractualInvestmentAttestation> {
        self.investment_attestations_of(contract_arn)
            .map(|(_, attestation)| attestation)
            .find(|attestation| attestation.client_token.as_deref() == Some(client_token))
    }

    /// The value, in minor units, that the attestations this store holds still
    /// claim against the investment `investment_id` of the summary
    /// `investment_summary_id` under the contract `contract_arn`.
    ///
    /// A rejected or cancelled attestation claims nothing — its value was never
    /// awarded — and a disbursed one is already counted by the investment's own
    /// recorded disbursed value, so the sum covers the attestations still on
    /// their way to a disbursement. It is what an investment's restriction cap
    /// is measured against, so two submissions cannot each fit under a cap that
    /// only one of them does.
    pub fn attested_value_claimed_minor(
        &self,
        contract_arn: &str,
        investment_summary_id: &str,
        investment_id: &str,
    ) -> i64 {
        self.claimed_value_minor(contract_arn, investment_summary_id, |attestation| {
            attestation.investment_id == investment_id
        })
    }

    /// The value, in minor units of `currency_code`, that the attestations this
    /// store holds still claim against the summary `investment_summary_id` of
    /// the contract `contract_arn`, taken over every investment the summary is
    /// the parent of.
    ///
    /// What an investment's own cap is measured against
    /// ([`Self::attested_value_claimed_minor`]), widened to the summary: the
    /// ceiling a summary carries is "inclusive of all outcomes combined under
    /// the summary", so the claims of all its investments are summed together.
    /// Only the attestations denominated in `currency_code` count, for the same
    /// reason [`ContractualInvestmentSummary::disbursed_value_minor`] counts
    /// only those investments.
    pub fn summary_attested_value_claimed_minor(
        &self,
        contract_arn: &str,
        investment_summary_id: &str,
        currency_code: &str,
    ) -> i64 {
        self.claimed_value_minor(contract_arn, investment_summary_id, |attestation| {
            attestation.currency_code == currency_code
        })
    }

    /// The value, in minor units, that the attestations of the summary
    /// `investment_summary_id` under the contract `contract_arn` that `keep`
    /// admits still claim — the one accumulation both ceilings a submission is
    /// weighed against are measured from.
    ///
    /// A rejected or cancelled attestation claims nothing — its value was never
    /// awarded — and a disbursed one is already counted by the recorded
    /// disbursed value of its investment, so the sum covers the attestations
    /// still on their way to a disbursement.
    fn claimed_value_minor(
        &self,
        contract_arn: &str,
        investment_summary_id: &str,
        keep: impl Fn(&ContractualInvestmentAttestation) -> bool,
    ) -> i64 {
        self.investment_attestations_of(contract_arn)
            .map(|(_, attestation)| attestation)
            .filter(|attestation| {
                attestation.investment_summary_id == investment_summary_id
                    && attestation.claims_value()
                    && attestation.status != ATTESTATION_STATUS_DISBURSED
                    && keep(attestation)
            })
            .map(|attestation| attestation.attested_value_minor)
            // Folded with a saturating add: the values are the callers' own, so
            // their sum must not be able to overflow the scale they are held
            // on.
            .fold(0_i64, i64::saturating_add)
    }

    /// Whether another attestation fits in the store, i.e. whether
    /// [`Self::record_investment_attestation`] would store one rather than
    /// refuse it. Read-only, so a handler can refuse before it mints an id.
    pub fn has_room_for_an_attestation(&self) -> bool {
        self.investment_attestations.len() < ContractualInvestmentAttestation::MAX_RESIDENT
    }

    /// Mint an `attestationId` no stored attestation is using, and advance the
    /// id source.
    ///
    /// The modeled `IdentifierString` admits `^[a-zA-Z0-9_\-]+$` of 1..36
    /// characters, so the id is the resource name followed by the number of the
    /// submission — the form [`Self::mint_view_arn`] mints a billing view's
    /// resource id in. The returned id is not stored by this call: the caller
    /// inserts the attestation it belongs to.
    pub fn mint_attestation_id(&mut self) -> String {
        loop {
            let attestation_id = format!("attestation-{}", self.next_attestation_id);
            self.next_attestation_id += 1;
            if !self
                .investment_attestations
                .values()
                .any(|held| held.attestation_id == attestation_id)
            {
                return attestation_id;
            }
        }
    }

    /// Store `attestation` under its own key, replacing the record held for
    /// that contract and attestation id. Answers `false` — storing nothing —
    /// when the store is already at
    /// [`ContractualInvestmentAttestation::MAX_RESIDENT`].
    pub fn record_investment_attestation(
        &mut self,
        attestation: ContractualInvestmentAttestation,
    ) -> bool {
        let key = attestation.key();
        if !self.investment_attestations.contains_key(&key)
            && self.investment_attestations.len() >= ContractualInvestmentAttestation::MAX_RESIDENT
        {
            return false;
        }
        self.investment_attestations.insert(key, attestation);
        true
    }
}

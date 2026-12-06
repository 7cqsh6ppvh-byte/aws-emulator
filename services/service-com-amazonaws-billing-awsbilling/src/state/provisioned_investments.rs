// SPDX-License-Identifier: CC0-1.0

//! The investment terms the private pricing agreements this emulator's account
//! holds award — the records `ListContractualInvestmentSummaries` and
//! `ListContractualInvestments` report, and the terms an attestation is
//! submitted against.
//!
//! An investment is a TERM of a private pricing agreement, negotiated with
//! Amazon Web Services outside this API exactly as the agreement itself is: no
//! operation of this service mints one, so an account whose agreement awards an
//! investment holds that award before its first call. The agreements are
//! therefore PROVISIONED with the store (see the `private_pricing_contracts`
//! module), and so are the investment terms written into them — the way the
//! account's PRIMARY billing view and the Enterprise Support price schedule are
//! — rather than left for a call that cannot exist. A summary recorded after
//! that goes through
//! [`ComAmazonawsBillingAwsbillingState::record_contractual_investment_summary`],
//! which bounds the store.
//!
//! Each provisioned summary hangs off ONE provisioned agreement, by that
//! agreement's own ARN, so every read already keyed on the agreement
//! ([`ContractualInvestmentSummary::key`]) reports it for exactly that contract
//! and the account its ARN names. Its instants are read off the agreement's own
//! term, so the window an outcome can be attested in, and the schedule a
//! milestone is disbursed on, fall inside the term they are a term OF and cover
//! the emulator's own present.
//!
//! Nothing has been attested or disbursed yet: an outcome-based award is
//! disbursed by the review of an attestation submitted against it (the
//! `attestation_lifecycle` module), and a fresh store holds no attestation, so
//! each provisioned outcome records a disbursed value of nothing.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{
    contract_arn, ContractualInvestment, ContractualInvestmentSummary, ContractualInvestmentTerms,
    InvestmentDisbursementCeiling, InvestmentMultiplierTerm, MilestoneBasedTerms, MultiplierKind,
    OutcomeBasedTerms, PrivatePricingContract, BASIS_POINTS_PER_UNIT,
    INVESTMENT_TYPE_MILESTONE_BASED, INVESTMENT_TYPE_OUTCOME_BASED, MINOR_UNITS_PER_UNIT,
    PROVISIONED_CROSS_SERVICE_CONTRACT_ID, PROVISIONED_SERVICE_SPECIFIC_CONTRACT_ID,
};

/// An amount of whole currency units on the minor-unit scale this service holds
/// every amount on ([`MINOR_UNITS_PER_UNIT`]), so a provisioned term below
/// states the money the agreement document does.
const fn units(whole: i64) -> i64 {
    whole * MINOR_UNITS_PER_UNIT
}

/// A whole percentage as the basis points a [`MultiplierKind::Percentage`]
/// multiplier is held in, so a provisioned term states the percentage the
/// agreement document does: one percent is a hundredth of the whole, which is a
/// hundredth of [`BASIS_POINTS_PER_UNIT`].
const fn percent(whole: i64) -> i64 {
    whole * (BASIS_POINTS_PER_UNIT / 100)
}

/// Which bound of the agreement's own term a provisioned instant is read off.
///
/// Both bounds are facts of the negotiated agreement
/// ([`PrivatePricingContract::term_start`] and
/// [`PrivatePricingContract::term_end`]), so a window or a disbursement date
/// taken from one needs no arithmetic of its own and cannot fall outside the
/// term it is a term of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TermBound {
    /// The first instant of the term, which the agreement's term began at.
    Start,
    /// The last instant inside the term, the inclusive end the modeled
    /// `Interval$endDateInclusive` carries.
    End,
}

impl TermBound {
    /// The instant this bound names on `contract`'s own term.
    fn of(self, contract: &PrivatePricingContract) -> SystemTime {
        match self {
            Self::Start => contract.term_start,
            Self::End => contract.term_end,
        }
    }
}

/// One multiplier an agreement writes into an outcome-based award, as the
/// agreement document states it.
struct ProvisionedMultiplier {
    /// The unit of attestation input the multiplier applies to, as
    /// [`InvestmentMultiplierTerm::attestation_input_unit`] holds it.
    attestation_input_unit: &'static str,
    /// Which reading of [`Self::value_minor`] the multiplier is.
    kind: MultiplierKind,
    /// The multiplier's value, on the scale
    /// [`InvestmentMultiplierTerm::value_minor`] holds it on.
    value_minor: i64,
}

/// The terms one provisioned award is granted under — the two kinds of
/// investment the model declares.
enum ProvisionedTerms {
    /// An award claimed by attesting an outcome.
    Outcome {
        /// "The description of what must be completed to attest the outcome."
        outcome_description: &'static str,
        /// The multipliers that convert attested quantities into a value. An
        /// award with none is attested as a monetary amount directly.
        multipliers: &'static [ProvisionedMultiplier],
        /// The caps the agreement puts on what the award can disburse, in minor
        /// units of the award's currency. An award the agreement states none for
        /// is capped by nothing but its summary's ceiling.
        restriction_caps_minor: &'static [i64],
    },
    /// An award Amazon Web Services disburses on the agreement's own schedule.
    Milestone {
        /// "The total value of the investment", in minor units of the award's
        /// currency.
        investment_value_minor: i64,
        /// Which bound of the agreement's term the schedule disburses the award
        /// on.
        disbursed_at: TermBound,
    },
}

/// One investment a provisioned agreement awards, as its document states it.
struct ProvisionedInvestment {
    /// The award's identifier, as the modeled `IdentifierString` admits it
    /// (`^[a-zA-Z0-9_\-]+$`, 1..36).
    investment_id: &'static str,
    /// The ISO 4217 currency the award's value is denominated in.
    currency_code: &'static str,
    /// The terms the award is granted under.
    terms: ProvisionedTerms,
}

impl ProvisionedInvestment {
    /// This award as the store holds it, with its instants read off
    /// `contract`'s own term.
    fn recorded(&self, contract: &PrivatePricingContract) -> ContractualInvestment {
        ContractualInvestment {
            investment_id: self.investment_id.to_string(),
            currency_code: self.currency_code.to_string(),
            terms: match &self.terms {
                ProvisionedTerms::Outcome {
                    outcome_description,
                    multipliers,
                    restriction_caps_minor,
                } => ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
                    outcome_description: (*outcome_description).to_string(),
                    // "The time window … during which outcomes can be attested
                    // to": the term of the agreement the outcome is written
                    // into, so the award can be attested for as long as the
                    // agreement runs.
                    attestation_window_start: TermBound::Start.of(contract),
                    attestation_window_end: TermBound::End.of(contract),
                    multipliers: multipliers
                        .iter()
                        .map(|multiplier| InvestmentMultiplierTerm {
                            attestation_input_unit: multiplier.attestation_input_unit.to_string(),
                            kind: multiplier.kind,
                            value_minor: multiplier.value_minor,
                        })
                        .collect(),
                    restriction_caps_minor: restriction_caps_minor.to_vec(),
                    // Nothing has been attested against the award, and an
                    // outcome is disbursed by the review of an attestation, so
                    // nothing has been disbursed against it either.
                    disbursed_value_minor: 0,
                }),
                ProvisionedTerms::Milestone {
                    investment_value_minor,
                    disbursed_at,
                } => ContractualInvestmentTerms::MilestoneBased(MilestoneBasedTerms {
                    investment_value_minor: *investment_value_minor,
                    disbursed_at: disbursed_at.of(contract),
                }),
            },
        }
    }
}

/// One investment summary a provisioned agreement awards, as its document
/// states it.
struct ProvisionedInvestmentSummary {
    /// The resource id of the agreement the summary is a term of
    /// ([`contract_arn`]) — the row of the provisioned agreements this summary
    /// hangs off.
    contract_id: &'static str,
    /// The summary's identifier, as the modeled `IdentifierString` admits it.
    investment_summary_id: &'static str,
    /// "The name of the investment summary, used to reference the investment
    /// against a term in the physical contract."
    investment_name: &'static str,
    /// The summary's type, one of [`INVESTMENT_TYPE_OUTCOME_BASED`] and
    /// [`INVESTMENT_TYPE_MILESTONE_BASED`].
    investment_type: &'static str,
    /// The ceiling the agreement puts on what the summary can disburse, as a
    /// currency code and minor units of it — `None` for a summary the agreement
    /// states none for.
    max_allowed_disbursement: Option<(&'static str, i64)>,
    /// The awards the summary is the parent of, in the order the agreement
    /// lists them.
    investments: &'static [ProvisionedInvestment],
}

/// The investment terms the provisioned agreements award, which the account
/// holds before its first call.
///
/// Amazon Web Services publishes no investment an account holds by default — an
/// investment is negotiated into an agreement — so these rows are this
/// emulator's own provisioning, not a published catalog: they span what the
/// model admits of an investment term, so no part of the surface is one a client
/// can never observe. Both values of `InvestmentType`; a summary with a
/// disbursement ceiling and one with none; two currencies; both values of
/// `MultiplierType`; an award attested through multipliers and one attested as a
/// monetary amount, which has none; an award the agreement caps and one it does
/// not; a summary of several awards and one of a single award. One agreement
/// here awards several summaries, so a read of them has a page boundary, and the
/// agreement this table names no row for awards none at all — not every
/// negotiated agreement writes an investment into itself.
const PROVISIONED_INVESTMENT_SUMMARIES: &[ProvisionedInvestmentSummary] = &[
    ProvisionedInvestmentSummary {
        contract_id: PROVISIONED_CROSS_SERVICE_CONTRACT_ID,
        investment_summary_id: "summary-migration-outcomes",
        investment_name: "Workload migration outcomes",
        investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
        max_allowed_disbursement: Some(("USD", units(1_200_000))),
        investments: &[
            ProvisionedInvestment {
                investment_id: "investment-workloads-migrated",
                currency_code: "USD",
                terms: ProvisionedTerms::Outcome {
                    outcome_description: "Migrate a production workload to Amazon Web Services \
                                          and record its completion.",
                    multipliers: &[ProvisionedMultiplier {
                        attestation_input_unit: "workloads migrated",
                        kind: MultiplierKind::CurrencyAmountPerUnit,
                        value_minor: units(2_500),
                    }],
                    restriction_caps_minor: &[units(500_000)],
                },
            },
            ProvisionedInvestment {
                investment_id: "investment-qualified-spend",
                currency_code: "USD",
                terms: ProvisionedTerms::Outcome {
                    outcome_description: "Record qualified spend on the services the agreement \
                                          names.",
                    multipliers: &[ProvisionedMultiplier {
                        attestation_input_unit: "qualified spend",
                        kind: MultiplierKind::Percentage,
                        value_minor: percent(12),
                    }],
                    restriction_caps_minor: &[units(250_000)],
                },
            },
        ],
    },
    ProvisionedInvestmentSummary {
        contract_id: PROVISIONED_CROSS_SERVICE_CONTRACT_ID,
        investment_summary_id: "summary-training-outcomes",
        investment_name: "Skills and training outcomes",
        investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
        // The agreement states no ceiling on this summary, which the optional
        // modeled member reports as absent rather than as a ceiling of zero.
        max_allowed_disbursement: None,
        investments: &[ProvisionedInvestment {
            investment_id: "investment-certifications",
            currency_code: "USD",
            terms: ProvisionedTerms::Outcome {
                outcome_description: "Certify engineers on the Amazon Web Services curriculum the \
                                      agreement names.",
                // No multiplier, so the outcome is attested as a monetary
                // amount directly, and no restriction, so the agreement caps
                // this award by nothing of its own.
                multipliers: &[],
                restriction_caps_minor: &[],
            },
        }],
    },
    ProvisionedInvestmentSummary {
        contract_id: PROVISIONED_CROSS_SERVICE_CONTRACT_ID,
        investment_summary_id: "summary-scheduled-credits",
        investment_name: "Scheduled investment credits",
        investment_type: INVESTMENT_TYPE_MILESTONE_BASED,
        max_allowed_disbursement: Some(("EUR", units(500_000))),
        investments: &[
            ProvisionedInvestment {
                investment_id: "investment-credit-tranche-1",
                currency_code: "EUR",
                terms: ProvisionedTerms::Milestone {
                    investment_value_minor: units(100_000),
                    disbursed_at: TermBound::Start,
                },
            },
            ProvisionedInvestment {
                investment_id: "investment-credit-tranche-2",
                currency_code: "EUR",
                terms: ProvisionedTerms::Milestone {
                    investment_value_minor: units(150_000),
                    disbursed_at: TermBound::End,
                },
            },
        ],
    },
    ProvisionedInvestmentSummary {
        contract_id: PROVISIONED_SERVICE_SPECIFIC_CONTRACT_ID,
        investment_summary_id: "summary-storage-outcomes",
        investment_name: "Storage tiering outcomes",
        investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
        max_allowed_disbursement: Some(("USD", units(300_000))),
        investments: &[ProvisionedInvestment {
            investment_id: "investment-data-migrated",
            currency_code: "USD",
            terms: ProvisionedTerms::Outcome {
                outcome_description: "Migrate data into the storage class the agreement names.",
                multipliers: &[ProvisionedMultiplier {
                    attestation_input_unit: "terabytes migrated",
                    kind: MultiplierKind::CurrencyAmountPerUnit,
                    value_minor: units(15),
                }],
                restriction_caps_minor: &[units(150_000)],
            },
        }],
    },
];

/// The investment summaries the account's provisioned agreements award, keyed by
/// [`ContractualInvestmentSummary::key`] exactly as the store is.
///
/// Each row of [`PROVISIONED_INVESTMENT_SUMMARIES`] becomes one record hung off
/// the agreement it is a term of, with its instants read off that agreement's
/// own term. A row naming an agreement `contracts` does not hold is provisioned
/// as nothing rather than as a term of a contract no read can resolve, so the
/// awards in the store are exactly the awards of the agreements in it.
pub fn provisioned_contractual_investments(
    contracts: &BTreeMap<String, PrivatePricingContract>,
) -> BTreeMap<String, ContractualInvestmentSummary> {
    PROVISIONED_INVESTMENT_SUMMARIES
        .iter()
        .filter_map(|provisioned| {
            let contract = contracts.get(&contract_arn(provisioned.contract_id))?;
            let summary = ContractualInvestmentSummary {
                contract_arn: contract.arn.clone(),
                investment_summary_id: provisioned.investment_summary_id.to_string(),
                investment_name: provisioned.investment_name.to_string(),
                investment_type: provisioned.investment_type.to_string(),
                max_allowed_disbursement: provisioned.max_allowed_disbursement.map(
                    |(currency_code, value_minor)| InvestmentDisbursementCeiling {
                        currency_code: currency_code.to_string(),
                        value_minor,
                    },
                ),
                investments: provisioned
                    .investments
                    .iter()
                    .map(|investment| investment.recorded(contract))
                    .collect(),
            };
            Some((summary.key(), summary))
        })
        .collect()
}

// SPDX-License-Identifier: CC0-1.0

//! The lifecycle a submitted investment attestation runs through on the clock,
//! and what the end of it does to the investment the attestation claims.
//!
//! `CreateContractualInvestmentAttestation` "starts an asynchronous review and
//! returns an `attestationId` while the attestation is pending", and the modeled
//! `InvestmentAttestationStatus` states where that leads: `PENDING_REVIEW`,
//! `PENDING_C_LEVEL_APPROVAL` and `PENDING_CANCELLATION` "indicate the
//! attestation is still in progress", and `DISBURSED`, `REJECTED` and
//! `CANCELLED` "are terminal". So a submission STARTS a lifecycle no further
//! call of this API drives: nobody asks for the executive's click-to-accept, and
//! nobody asks Amazon Web Services for the review's verdict. Both are owed by
//! the clock, exactly as a requested cancellation is
//! ([`ComAmazonawsBillingAwsbillingState::settle_due_cancellations`]), and
//! [`ComAmazonawsBillingAwsbillingState::settle_due_attestations`] materialises
//! what the clock already owed before any handler reads the store:
//!
//! * a submitted attestation waits [`EXECUTIVE_APPROVAL`] for the approval the
//!   submission addressed to the executive, then carries `PENDING_REVIEW`;
//! * an attestation under review waits [`ATTESTATION_REVIEW`] for the verdict,
//!   which is `DISBURSED` when the ceilings the contract records still leave
//!   room to disburse the attested value and `REJECTED` — carrying the reasons,
//!   which the model reports "only when `attestationStatus` is `REJECTED`" —
//!   when they do not;
//! * a disbursement grows the recorded disbursed value of the investment it was
//!   awarded against, which `ListContractualInvestments` reports as that
//!   investment's `disbursedValue` and every later ceiling is measured from.
//!
//! The instant each step falls due is stored on the record
//! ([`ContractualInvestmentAttestation::lifecycle_due_at`]), so nothing waits
//! for the clock to pass and a record the clock owes nothing — one already
//! terminal, one waiting for a cancellation instead, one put in the store
//! directly — is never moved. Convergent in the same way the cancellation
//! settler is: a step takes the record either to a status whose own step falls
//! due later or to a terminal status with no step owed at all, so a pass over a
//! settled store moves nothing.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::{Duration, SystemTime};

use super::{
    cap_exceeded_message, investment_cap_subject, summary_cap_subject,
    ComAmazonawsBillingAwsbillingState, ContractualInvestmentAttestation,
    ContractualInvestmentSummary, ContractualInvestmentTerms,
    ATTESTATION_STATUS_DISBURSED, ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
    ATTESTATION_STATUS_PENDING_REVIEW, ATTESTATION_STATUS_REJECTED,
};

/// How long an attestation waits for the executive's click-to-accept, i.e. how
/// long it carries `PENDING_C_LEVEL_APPROVAL` before the review that approval
/// starts begins.
///
/// A span this emulator chooses — AWS publishes none for it — kept short enough
/// that a caller can watch an attestation run its lifecycle and long enough that
/// a caller reading the attestation straight after the submission still observes
/// the `PENDING_C_LEVEL_APPROVAL` it was submitted in, the reading
/// [`super::CANCELLATION_SETTLEMENT`] takes for the span of a cancellation.
pub const EXECUTIVE_APPROVAL: Duration = Duration::from_secs(3);

/// How long the review the submission starts takes, i.e. how long an attestation
/// carries `PENDING_REVIEW` before it reaches one of the terminal `DISBURSED`
/// and `REJECTED`.
///
/// A span this emulator chooses, for the same reason and with the same reading
/// as [`EXECUTIVE_APPROVAL`].
pub const ATTESTATION_REVIEW: Duration = Duration::from_secs(3);

/// The reason a review records for an attestation whose attested investment the
/// contract no longer records, so there is no term left to disburse it under.
///
/// A modeled `RejectionReason` is free text of 1..300 characters, so the reason
/// is a sentence stating what the review could not do, the way the reason a cap
/// gives is ([`cap_exceeded_message`]).
pub const WITHDRAWN_INVESTMENT_REJECTION: &str =
    "The investment the attestation was submitted against is no longer recorded on the contract.";

/// What a review concludes about an attestation under it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReviewVerdict {
    /// The attested value can be disbursed against the investment, so the
    /// attestation reaches the terminal `DISBURSED` and the investment's
    /// recorded disbursed value grows by it.
    Disburse,
    /// The attested value cannot be disbursed, so the attestation reaches the
    /// terminal `REJECTED` carrying these reasons.
    Reject(Vec<String>),
}

impl ComAmazonawsBillingAwsbillingState {
    /// Materialise everything the clock already owed this store's attestations
    /// by `now`: the cancellations that have taken effect
    /// ([`Self::settle_due_cancellations`]) and every lifecycle step that has
    /// fallen due, in the order the steps were due.
    ///
    /// What every handler that reads an attestation, or anything an attestation
    /// writes, calls before it reads: a step owed an hour ago happened whether
    /// or not anybody asked about it, so a read reports it and a submission is
    /// weighed against the room there is now. Nothing here depends on being
    /// called — a step is settled at the instant it fell due, not at this
    /// reading of the clock — so two callers see one store.
    pub fn settle_due_attestations(&mut self, now: SystemTime) {
        self.settle_due_cancellations(now);
        // Settled in due order, because one step can decide the next: an
        // attestation disbursed earlier has grown its investment's recorded
        // disbursed value, which is what the review of a later one is measured
        // against. Ties are broken by the store key, so the order two steps due
        // at the same instant are settled in is the same for every caller.
        let mut due: BinaryHeap<Reverse<(SystemTime, String)>> = self
            .investment_attestations
            .iter()
            .filter_map(|(key, held)| {
                held.lifecycle_due_at
                    .filter(|due_at| *due_at <= now)
                    .map(|due_at| Reverse((due_at, key.clone())))
            })
            .collect();
        while let Some(Reverse((due_at, key))) = due.pop() {
            self.settle_lifecycle_step(&key, due_at);
            // A step that leaves the NEXT one already due settles in this same
            // pass, in its own place in the due order. Each record has a finite
            // lifecycle, so each contributes finitely many steps.
            if let Some(next_due) = self
                .investment_attestations
                .get(&key)
                .and_then(|held| held.lifecycle_due_at)
                .filter(|next_due| *next_due <= now)
            {
                due.push(Reverse((next_due, key)));
            }
        }
    }

    /// Take the attestation stored under `key` through the lifecycle step that
    /// fell due at `due_at`, dating the record at that instant rather than at
    /// this reading of the clock.
    fn settle_lifecycle_step(&mut self, key: &str, due_at: SystemTime) {
        let Some(held) = self.investment_attestations.get(key).cloned() else {
            return;
        };
        match held.status.as_str() {
            // The approval the submission asked the executive for has arrived,
            // so what the attestation waits for now is the review it starts.
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL => {
                let Some(stored) = self.investment_attestations.get_mut(key) else {
                    return;
                };
                stored.status = ATTESTATION_STATUS_PENDING_REVIEW.to_string();
                stored.updated_at = due_at;
                stored.lifecycle_due_at = Some(due_at + ATTESTATION_REVIEW);
            }
            ATTESTATION_STATUS_PENDING_REVIEW => {
                let verdict = self.review_verdict(&held, due_at);
                if matches!(verdict, ReviewVerdict::Disburse) {
                    // Recorded against the investment in the same step that
                    // marks the attestation disbursed, so the value is counted
                    // by the investment's own disbursed value from the instant
                    // it stops being counted as claimed by the attestation.
                    self.record_investment_disbursement(&held);
                }
                let Some(stored) = self.investment_attestations.get_mut(key) else {
                    return;
                };
                match verdict {
                    ReviewVerdict::Disburse => {
                        stored.status = ATTESTATION_STATUS_DISBURSED.to_string();
                    }
                    ReviewVerdict::Reject(reasons) => {
                        stored.status = ATTESTATION_STATUS_REJECTED.to_string();
                        // "The reasons the attestation was rejected. This value
                        // is present only when `attestationStatus` is
                        // `REJECTED`" — so they are recorded by the one step
                        // that writes that status.
                        stored.rejection_reasons = reasons;
                    }
                }
                stored.updated_at = due_at;
                stored.lifecycle_due_at = None;
            }
            // A status the clock owes nothing — a terminal one, or a
            // cancellation's own — keeps no step: whatever moved the record
            // there ended the lifecycle this settles.
            _ => {
                if let Some(stored) = self.investment_attestations.get_mut(key) {
                    stored.lifecycle_due_at = None;
                }
            }
        }
    }

    /// What the review of `held` concludes at `at`.
    ///
    /// An attestation is disbursed only if the contract's recorded terms admit
    /// the disbursement at that instant: the value already disbursed against the
    /// investment plus this attestation's value must fit under the investment's
    /// own restriction cap ("a restriction that caps the value that can be
    /// disbursed for an investment"), and under the ceiling the contract records
    /// on its investment summary ("the maximum monetary value that can be
    /// disbursed against the investment summary, inclusive of all outcomes
    /// combined under the summary"), measured over every investment that summary
    /// is the parent of. The attestations still on their way to a disbursement
    /// are NOT counted: what a ceiling bounds is what has been disbursed, and
    /// each of them is weighed against the ceiling by its own review.
    ///
    /// A ceiling denominated in another currency than the attested investment
    /// states no rate to convert one into the other, so it bounds nothing this
    /// attestation claims — the reading the submission that minted it took.
    fn review_verdict(
        &self,
        held: &ContractualInvestmentAttestation,
        at: SystemTime,
    ) -> ReviewVerdict {
        let Some(summary) =
            self.contractual_investment_summary(&held.contract_arn, &held.investment_summary_id)
        else {
            return ReviewVerdict::Reject(vec![WITHDRAWN_INVESTMENT_REJECTION.to_string()]);
        };
        let Some(terms) = summary
            .investment(&held.investment_id)
            .filter(|investment| investment.currency_code == held.currency_code)
            .and_then(|investment| investment.outcome_terms())
        else {
            return ReviewVerdict::Reject(vec![WITHDRAWN_INVESTMENT_REJECTION.to_string()]);
        };
        if let Some(cap_minor) = terms.binding_cap_minor() {
            if let Some(reason) = cap_exceeded_message(
                &held.currency_code,
                held.attested_value_minor,
                cap_minor,
                terms.disbursed_value_minor,
                &investment_cap_subject(&held.investment_id),
            ) {
                return ReviewVerdict::Reject(vec![reason]);
            }
        }
        if let Some(ceiling) = summary
            .max_allowed_disbursement
            .as_ref()
            .filter(|ceiling| ceiling.currency_code == held.currency_code)
        {
            if let Some(reason) = cap_exceeded_message(
                &ceiling.currency_code,
                held.attested_value_minor,
                ceiling.value_minor,
                summary.disbursed_value_minor(&ceiling.currency_code, at),
                &summary_cap_subject(&summary.investment_summary_id),
            ) {
                return ReviewVerdict::Reject(vec![reason]);
            }
        }
        ReviewVerdict::Disburse
    }

    /// Grow the recorded disbursed value of the investment `held` was awarded
    /// against by the value it attested — "the total value already disbursed
    /// against the investment", which `ListContractualInvestments` reports as
    /// that investment's `disbursedValue`.
    ///
    /// Only an outcome-based investment is ever attested, so only its terms
    /// carry a disbursed value this grows; an investment the contract no longer
    /// records is never disbursed against at all
    /// ([`Self::review_verdict`] rejects the attestation instead). Added with a
    /// saturating add, for the same reason the sums measured against a ceiling
    /// are.
    fn record_investment_disbursement(&mut self, held: &ContractualInvestmentAttestation) {
        let key = ContractualInvestmentSummary::key_of(
            &held.contract_arn,
            &held.investment_summary_id,
        );
        let Some(summary) = self.contractual_investments.get_mut(&key) else {
            return;
        };
        let Some(investment) = summary
            .investments
            .iter_mut()
            .find(|investment| investment.investment_id == held.investment_id)
        else {
            return;
        };
        if let ContractualInvestmentTerms::OutcomeBased(terms) = &mut investment.terms {
            terms.disbursed_value_minor = terms
                .disbursed_value_minor
                .saturating_add(held.attested_value_minor);
        }
    }
}

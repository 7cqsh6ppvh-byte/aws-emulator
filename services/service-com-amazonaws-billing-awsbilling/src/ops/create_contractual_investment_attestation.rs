// SPDX-License-Identifier: CC0-1.0

//! @op CreateContractualInvestmentAttestation
//! IMPLEMENTED: the attestation this submits is computed from the investment
//! TERMS the contract records
//! ([`crate::state::ComAmazonawsBillingAwsbillingState::contractual_investments`])
//! and persisted in
//! [`crate::state::ComAmazonawsBillingAwsbillingState::investment_attestations`],
//! where a read of the contract's attestations reports it.
//!
//! What this handler decides, in order, and what each decision is made from:
//!
//! * the contract. An ARN outside the caller's account is refused before any
//!   existence lookup (the account boundary every ARN-addressed operation of
//!   this service draws, [`crate::state::is_caller_account_arn`]); an ARN of
//!   the caller's own account that no stored contract answers to is the modeled
//!   404. A contract whose recorded restrictions block self-service
//!   attestations refuses every submission, and the `contractDocumentId` the
//!   request presents must be the one the contract document carries — "this
//!   value confirms that you have access to the contract" — so a caller
//!   without the document is refused with the modeled 403.
//! * the investment. `investmentSummaryId` and `investmentId` must resolve to
//!   an investment the contract awards, and only an `OUTCOME_BASED` one can be
//!   attested at all: a `MILESTONE_BASED` investment "is automatically
//!   triggered by Amazon Web Services, based on the time schedule in the
//!   contract".
//! * the attested value. An investment with no multiplier is attested as a
//!   monetary amount ("this form is valid only when the investment has no
//!   multiplier"); one WITH multipliers is attested as quantities, each in a
//!   unit the contract defines a multiplier for, and the value is what those
//!   multipliers work the quantities out to. Nothing of the value is taken
//!   from the request alone.
//! * the distribution. Every `investmentDistribution` must target one of the
//!   contract's eligible investment accounts and the distributions must sum to
//!   the attested value; a submission that names none allocates the whole
//!   value to the contract's single eligible investment account, and is
//!   refused when several are eligible.
//! * idempotency. A `clientToken` a previous submission used against the same
//!   contract answers with THAT attestation and submits nothing further; the
//!   same token presented with a different submission is the modeled 409.
//! * the attestation window and the ceilings the contract records. An outcome
//!   can be attested only inside its recorded window; the value an
//!   investment's restrictions cap it at counts what has already been disbursed
//!   against it and what the attestations still on their way to a disbursement
//!   claim; and the ceiling the contract records on the investment SUMMARY is
//!   counted the same way over every investment the summary is the parent of,
//!   "inclusive of all outcomes combined under the summary".
//!
//! The attestation is stored `PENDING_C_LEVEL_APPROVAL`: "the executive
//! receives a click-to-accept email to confirm the attestation", so what the
//! record waits for first is that approval. Nothing of its lifecycle is driven
//! by a later call of this API, so each step of it is owed by the CLOCK and
//! materialised by the settler every handler runs before it reads the store
//! ([`crate::state::ComAmazonawsBillingAwsbillingState::settle_due_attestations`],
//! and the `attestation_lifecycle` module for what each step is): the approval,
//! then the review it starts, then the disbursement or the rejection that review
//! concludes with. `isCancellable` is true while the attestation is still
//! waiting, which is what makes `CancelContractualInvestmentAttestation` the one
//! thing a caller can do to it.
//!
//! An investment is a term of a contract negotiated with Amazon Web Services
//! outside this API, so the awards of the account's own agreements are
//! provisioned with the store and a submission against one is served from a
//! fresh emulator with no prior call; a summary or an investment that resolves
//! to nothing is refused with the modeled 404 — the same reading the contract
//! store takes of a negotiated record.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `CreateContractualInvestmentAttestation::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `CreateContractualInvestmentAttestation`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-billing-awsbilling/smithy-model/com-amazonaws-billing-awsbilling.json")
//! ```
//!
//! Creates an attestation that claims an investment award for a completed milestone or
//! outcome within a private pricing contract. Supply a clientToken to make the request
//! idempotent so a safe retry does not create a duplicate attestation. This operation
//! starts an asynchronous review and returns an attestationId while the attestation is
//! pending.
//!
//! ## Input
//!
//! * `additionalRecipients` (AdditionalRecipients, len ..10) — The email addresses to copy as
//!   viewers on the executive approval request.
//! * `approverDetails` (ApproverDetails) **required** — The details of the executive who
//!   authorized the attestation, under the terms of the private pricing contract. The
//!   executive receives a click-to-accept email to confirm the attestation.
//! * `attestationDetails` (AttestationDetails) **required** — The details of the attestation,
//!   including the value being claimed and how the resulting investment is distributed across
//!   investment accounts.
//! * `clientToken` (AttestationClientToken, len 1..64, pattern ^[!-~]+$, @idempotencyToken) —
//!   A unique, case-sensitive identifier that you provide to ensure the idempotency of the
//!   request. If you retry a request that completed successfully using the same client token
//!   and parameters, the retry completes without performing any further actions.
//! * `contractArn` (ArnString, len 1..500, pattern
//!   ^arn:aws[a-z-]*:billing::[0-9]{12}:contract/[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]$)
//!   **required** — The Amazon Resource Name (ARN) of the contract that contains the
//!   investment being attested.
//! * `contractDocumentId` (ContractDocumentId, len 1..36) **required** — The contract ID from
//!   the contract document, located in the top-right corner of the private pricing contract
//!   pages. This value confirms that you have access to the contract.
//! * `investmentDisbursedAt` (Timestamp) — The date on which the investment is disbursed to
//!   the investment accounts. The disbursement date is subject to review timelines.
//! * `investmentId` (IdentifierString, len 1..36, pattern ^[a-zA-Z0-9_\-]+$) **required** —
//!   The identifier of the investment (outcome) being attested.
//! * `investmentSummaryId` (IdentifierString, len 1..36, pattern ^[a-zA-Z0-9_\-]+$)
//!   **required** — The identifier of the investment summary being attested. This is the
//!   parent to the investmentId.
//!
//! ## Output
//!
//! * `attestationId` (IdentifierString, len 1..36, pattern ^[a-zA-Z0-9_\-]+$) **required** —
//!   The identifier of the submitted attestation.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You don't have sufficient access to perform this
//!   action.
//! * `ConflictException` (HTTP 409) — The requested operation would cause a conflict with the
//!   current state of a service resource associated with the request. Resolve the conflict
//!   before retrying this request.
//! * `InternalServerException` (HTTP 500) — The request processing failed because of an
//!   unknown error, exception, or failure.
//! * `ResourceNotFoundException` (HTTP 404) — The specified ARN in the request doesn't exist.
//! * `ThrottlingException` (HTTP 429) — The request was denied due to request throttling.
//! * `ValidationException` (HTTP 400) — The input fails to satisfy the constraints specified
//!   by an Amazon Web Services service.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `CreateContractualInvestmentAttestationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-billing-awsbilling.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `CreateContractualInvestmentAttestationError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.billing#CreateContractualInvestmentAttestation")]
#[derive(Debug)]
pub enum CreateContractualInvestmentAttestationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::create_contractual_investment_attestation::CreateContractualInvestmentAttestationError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CreateContractualInvestmentAttestationError = crate::scaffolded::Scaffolded<CreateContractualInvestmentAttestationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CreateContractualInvestmentAttestationErrorModeled> for CreateContractualInvestmentAttestationError {
    fn from(modeled: CreateContractualInvestmentAttestationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The member a refusal about the attested value or its distribution names, as
/// the modeled `ValidationExceptionField` reports it: both arrive inside
/// `attestationDetails`.
const ATTESTATION_DETAILS_FIELD: &str = "attestationDetails";

/// The member a refusal about the attested investment names.
const INVESTMENT_ID_FIELD: &str = "investmentId";

/// The `CreateContractualInvestmentAttestation` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CreateContractualInvestmentAttestation<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CreateContractualInvestmentAttestation<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CreateContractualInvestmentAttestation<Eng>
{
    type Input = CreateContractualInvestmentAttestationInput;
    type Output = CreateContractualInvestmentAttestationOutput;
    type Error = CreateContractualInvestmentAttestationError;

    const NAME: &'static str = "CreateContractualInvestmentAttestation";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_CONTRACTUAL_INVESTMENT_ATTESTATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CREATE_CONTRACTUAL_INVESTMENT_ATTESTATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // Every modeled constraint (the ARN and identifier patterns, the
        // `clientToken` pattern and length, the list bounds) is refused by the
        // request boundary before this runs, so reaching here means the input
        // satisfies all of them.
        //
        // ONE instant for the whole call: the same `now` decides whether the
        // attestation window is open and dates the submission.
        let now = std::time::SystemTime::now();

        // The account boundary, drawn before any existence lookup, so the
        // answer to a foreign-account ARN never depends on whether a contract
        // exists there.
        if !crate::state::is_caller_account_arn(&input.contract_arn) {
            return Err(CreateContractualInvestmentAttestationErrorModeled::AccessDeniedException(
                crate::state::cross_account_access_denied(
                    Self::NAME,
                    &input.contract_arn,
                    &*self.engine,
                    ctx,
                ),
            )
            .into());
        }

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            unavailable_store("the private pricing contract store is unavailable")
        })?;

        // What the contract itself admits from this caller, decided before the
        // store is locked for the submission below: a contract carrying the
        // restriction admits no self-service attestation at all, and "this
        // value confirms that you have access to the contract", so a submission
        // presenting another `contractDocumentId` than the contract document's
        // is refused — the refusal echoing neither value, both being
        // `@sensitive`. The facts are read under a guard that is RELEASED again
        // before either refusal is composed
        // ([`crate::state::contract_access`]), because composing one resolves
        // the caller's identity, which reaches another service's store: that
        // never happens inside this service's critical section. An ARN this
        // account holds no contract under decides nothing here — that is the
        // modeled 404 the lookup under the guard below answers.
        if let Some(access) =
            crate::state::contract_access(&state, &input.contract_arn, &input.contract_document_id)
        {
            if access.blocks_self_service_attestation {
                return Err(not_authorized(
                    &format!(
                        "the contract restriction {} blocks self-service attestations on it",
                        crate::state::CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED
                    ),
                    &input.contract_arn,
                    &*self.engine,
                    ctx,
                ));
            }
            if !access.confirms_access {
                return Err(not_authorized(
                    "the contractDocumentId in the request does not match the contract document",
                    &input.contract_arn,
                    &*self.engine,
                    ctx,
                ));
            }
        }

        let mut state = state.lock();
        // What the clock already owed the store, materialised before anything
        // is read off it: an attestation whose cancellation has taken effect
        // claims none of its investment's capped value any more, and one whose
        // review has concluded has either been disbursed into its investment's
        // recorded disbursed value or rejected and released, so the room this
        // submission is weighed against is the room there is now.
        state.settle_due_attestations(now);

        // The contract the attested investment belongs to. Taken by value: the
        // record is read for its investment accounts, and the store is written
        // further down. What the contract admits from this caller was decided
        // above, with no guard of this service held.
        let contract = state
            .private_pricing_contracts
            .get(&input.contract_arn)
            .cloned()
            .ok_or_else(|| {
                CreateContractualInvestmentAttestationErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: crate::state::ARN_NOT_FOUND_MESSAGE.to_string(),
                        resource_id: input.contract_arn.clone(),
                        resource_type: crate::state::CONTRACT_RESOURCE_TYPE.to_string(),
                    },
                )
            })?;

        // The investment being attested, and the summary that is its parent.
        // The summary record is kept rather than just the investment: the
        // ceiling the contract records on it covers every investment under it,
        // so the submission is weighed against all of them. Cloned for the same
        // reason the contract is — the store is written further down.
        let summary = state
            .contractual_investment_summary(&input.contract_arn, &input.investment_summary_id)
            .cloned()
            .ok_or_else(|| {
                resource_not_found(
                    "investment summary",
                    &input.investment_summary_id,
                    crate::state::INVESTMENT_SUMMARY_RESOURCE_TYPE,
                )
            })?;
        let investment = summary
            .investment(&input.investment_id)
            .cloned()
            .ok_or_else(|| {
                resource_not_found(
                    "investment",
                    &input.investment_id,
                    crate::state::INVESTMENT_RESOURCE_TYPE,
                )
            })?;
        // Only an outcome-based investment is claimed by an attestation; a
        // milestone-based one is disbursed on the contract's own schedule.
        let terms = investment.outcome_terms().ok_or_else(|| {
            field_validation_failed(
                INVESTMENT_ID_FIELD,
                &format!(
                    "Investment {} is {} and is disbursed on the schedule in the contract; only \
                     {} investments can be attested.",
                    investment.investment_id,
                    investment.investment_type(),
                    crate::state::INVESTMENT_TYPE_OUTCOME_BASED
                ),
            )
        })?;

        // The monetary value the submission claims, worked out from the
        // investment's own terms, and how it is distributed across the
        // contract's investment accounts. Both are rules about the request and
        // the recorded terms, so they are decided before anything in the store
        // is consulted about other submissions.
        let attested_value_minor = attested_value_minor(
            &input.attestation_details.attestation_value,
            &investment,
            terms,
        )?;
        let distributions = attested_distributions(
            input.attestation_details.investment_distributions.as_deref(),
            &contract,
            &investment.currency_code,
            attested_value_minor,
        )?;
        let additional_recipients: Vec<String> = input
            .additional_recipients
            .iter()
            .flatten()
            .map(|recipient| recipient.email.clone())
            .collect();
        let approver = crate::state::AttestationApprover {
            name: input.approver_details.name.clone(),
            title: input.approver_details.title.clone(),
            email: input.approver_details.email.clone(),
        };

        // "If you retry a request that completed successfully using the same
        // client token and parameters, the retry completes without performing
        // any further actions": the token names the submission it first made
        // against THIS contract, so a replay answers with that attestation.
        // Decided BEFORE the window and the investment's caps are weighed, so a
        // safe retry is never refused by the very attestation it already made.
        if let Some(token) = input.client_token.as_deref() {
            if let Some(held) = state.attestation_of_client_token(&input.contract_arn, token) {
                let same_submission = held.investment_summary_id == input.investment_summary_id
                    && held.investment_id == input.investment_id
                    && held.currency_code == investment.currency_code
                    && held.attested_value_minor == attested_value_minor
                    && held.distributions == distributions
                    && held.investment_disbursed_at
                        == input.investment_disbursed_at.as_ref().map(disbursement_date)
                    && held.approver == approver
                    && held.additional_recipients == additional_recipients;
                if !same_submission {
                    return Err(
                        CreateContractualInvestmentAttestationErrorModeled::ConflictException(
                            ConflictException {
                                message: "The clientToken in the request was already used to \
                                          submit a different attestation."
                                    .to_string(),
                                resource_id: held.attestation_id.clone(),
                                resource_type: crate::state::ATTESTATION_RESOURCE_TYPE.to_string(),
                            },
                        )
                        .into(),
                    );
                }
                return Ok(CreateContractualInvestmentAttestationOutput {
                    attestation_id: held.attestation_id.clone(),
                });
            }
        }

        // "The time window … during which outcomes can be attested to."
        if !terms.window_contains(now) {
            return Err(outside_attestation_window(&investment.investment_id, terms));
        }

        // "A restriction that caps the value that can be disbursed for an
        // investment. The cap applies for each attestation window." What the
        // cap is measured against is the value already disbursed against the
        // investment plus the value the attestations still on their way to a
        // disbursement claim, so two submissions cannot each fit under a cap
        // only one of them does.
        if let Some(cap_minor) = terms.binding_cap_minor() {
            let claimed_minor = terms.disbursed_value_minor.saturating_add(
                state.attested_value_claimed_minor(
                    &input.contract_arn,
                    &input.investment_summary_id,
                    &input.investment_id,
                ),
            );
            if let Some(refusal) = cap_refusal(
                &investment.currency_code,
                attested_value_minor,
                cap_minor,
                claimed_minor,
                &crate::state::investment_cap_subject(&investment.investment_id),
                &investment.investment_id,
                crate::state::INVESTMENT_RESOURCE_TYPE,
            ) {
                return Err(refusal);
            }
        }

        // "The maximum monetary value that can be disbursed against the
        // investment summary, inclusive of all outcomes combined under the
        // summary." The ceiling the contract records on the SUMMARY is measured
        // the way an investment's own cap is, but over every investment the
        // summary is the parent of: what has already been disbursed against
        // each of them, plus what the summary's attestations still on their way
        // to a disbursement claim. So the outcomes of one summary cannot each
        // fit under a ceiling that only some of them together do. A ceiling
        // denominated in another currency than the attested investment states
        // no rate to convert one into the other, so it bounds nothing this
        // investment claims.
        if let Some(ceiling) = summary
            .max_allowed_disbursement
            .as_ref()
            .filter(|ceiling| ceiling.currency_code == investment.currency_code)
        {
            let claimed_minor = summary
                .disbursed_value_minor(&ceiling.currency_code, now)
                .saturating_add(state.summary_attested_value_claimed_minor(
                    &input.contract_arn,
                    &input.investment_summary_id,
                    &ceiling.currency_code,
                ));
            if let Some(refusal) = cap_refusal(
                &ceiling.currency_code,
                attested_value_minor,
                ceiling.value_minor,
                claimed_minor,
                &crate::state::summary_cap_subject(&summary.investment_summary_id),
                &summary.investment_summary_id,
                crate::state::INVESTMENT_SUMMARY_RESOURCE_TYPE,
            ) {
                return Err(refusal);
            }
        }

        // The store grows with every submission, so it carries an explicit
        // ceiling; past it the request is refused rather than letting a
        // caller's request rate size the process. Asked before an id is
        // minted, so a refused submission advances nothing.
        if !state.has_room_for_an_attestation() {
            return Err(unavailable_store(&format!(
                "this emulator stores at most {} investment attestations and already holds that \
                 many",
                crate::state::ContractualInvestmentAttestation::MAX_RESIDENT
            )));
        }

        let attestation_id = state.mint_attestation_id();
        let attestation = crate::state::ContractualInvestmentAttestation {
            attestation_id: attestation_id.clone(),
            contract_arn: input.contract_arn.clone(),
            investment_summary_id: input.investment_summary_id.clone(),
            investment_id: input.investment_id.clone(),
            attested_at: now,
            // Nothing has moved the record since it was submitted, so it was
            // last updated when it was submitted.
            updated_at: now,
            // "This operation starts an asynchronous review and returns an
            // attestationId while the attestation is pending": what the
            // attestation waits for first is the executive's click-to-accept.
            status: crate::state::ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL.to_string(),            investment_disbursed_at: input.investment_disbursed_at.as_ref().map(disbursement_date),
            currency_code: investment.currency_code.clone(),
            attested_value_minor,
            distributions,
            // Nothing has rejected the attestation, and the reasons are
            // reported "only when attestationStatus is REJECTED".
            rejection_reasons: Vec::new(),
            approver,
            additional_recipients,
            client_token: input.client_token.clone(),
            // Nobody has asked for this attestation to be cancelled, so there
            // is no reason to record and no cancellation on its way.
            cancellation_reason: None,
            cancellation_completes_at: None,
            // What the attestation waits for, and when it is owed: the
            // executive's click-to-accept, one `EXECUTIVE_APPROVAL` from this
            // submission — the first step of the lifecycle the submission
            // starts (the `attestation_lifecycle` module).
            lifecycle_due_at: Some(now + crate::state::EXECUTIVE_APPROVAL),
        };
        let stored = state.record_investment_attestation(attestation);
        // The insert cannot report `false` here: it decides the same predicate
        // the capacity guard above decided, under the same lock, so nothing can
        // have filled the store in between.
        debug_assert!(
            stored,
            "a store with room for an attestation must take the one this submission minted"
        );

        // The record of a state-changing call: which attestation was submitted,
        // against which investment of which contract. Neither the contract
        // document id nor the approver's details are recorded — both are
        // `@sensitive`.
        tracing::info!(
            operation = Self::NAME,
            account_id = %crate::state::caller_account_id(),
            contract_arn = %input.contract_arn,
            investment_summary_id = %input.investment_summary_id,
            investment_id = %input.investment_id,
            attestation_id = %attestation_id,
            outcome = "submitted",
            "submitted an investment attestation against a private pricing contract"
        );

        Ok(CreateContractualInvestmentAttestationOutput { attestation_id })
    }
}

/// The monetary value, in minor units of the investment's currency, that
/// `value` claims under the investment's recorded terms.
///
/// The two forms of the modeled `AttestationValue` are not interchangeable:
/// `attestationAmount` "is valid only when the investment has no multiplier",
/// and `attestationQuantities` are "converted to a value using the investment's
/// multipliers", so an investment with none has nothing to convert them with.
/// Every amount is read on the scale this service holds money on, and a value
/// finer than a minor unit is refused rather than rounded to one.
fn attested_value_minor(
    value: &AttestationValue,
    investment: &crate::state::ContractualInvestment,
    terms: &crate::state::OutcomeBasedTerms,
) -> Result<i64, CreateContractualInvestmentAttestationError> {
    let attested = match value {
        AttestationValue::attestationAmount(amount) => {
            if !terms.multipliers.is_empty() {
                return Err(field_validation_failed(
                    ATTESTATION_DETAILS_FIELD,
                    &format!(
                        "attestationAmount is valid only when the investment has no multiplier; \
                         attest investment {} as the quantities its multipliers apply to.",
                        investment.investment_id
                    ),
                ));
            }
            if amount.currency_code != investment.currency_code {
                return Err(field_validation_failed(
                    ATTESTATION_DETAILS_FIELD,
                    &format!(
                        "The attested amount is in {}, but investment {} is denominated in {}.",
                        amount.currency_code, investment.investment_id, investment.currency_code
                    ),
                ));
            }
            readable_amount(&amount.currency_amount, "attested amount")?
        }
        AttestationValue::attestationQuantities(quantities) => {
            if terms.multipliers.is_empty() {
                return Err(field_validation_failed(
                    ATTESTATION_DETAILS_FIELD,
                    &format!(
                        "Investment {} has no multiplier, so its value is attested as an \
                         attestationAmount rather than as quantities.",
                        investment.investment_id
                    ),
                ));
            }
            let mut total: i64 = 0;
            for quantity in quantities {
                let multiplier = terms.multiplier_for(&quantity.attestation_unit).ok_or_else(
                    || {
                        field_validation_failed(
                            ATTESTATION_DETAILS_FIELD,
                            &format!(
                                "Investment {} has no multiplier for the attestation unit {}.",
                                investment.investment_id, quantity.attestation_unit
                            ),
                        )
                    },
                )?;
                let volume = readable_amount(&quantity.attestation_volume, "attestation volume")?;
                total = total.saturating_add(multiplier.applied_to(volume));
            }
            total
        }
    };
    if attested <= 0 {
        return Err(field_validation_failed(
            ATTESTATION_DETAILS_FIELD,
            "The attested value must work out to more than zero.",
        ));
    }
    Ok(attested)
}

/// How the attested value is distributed across the contract's investment
/// accounts, from the distributions the submission named — or the one
/// distribution it implies when it named none.
///
/// "The distribution of the resulting investment across the eligible investment
/// accounts on the contract. If you omit this value, the full investment is
/// allocated to the single eligible investment account on the contract. This
/// value is required when multiple investment accounts are eligible. When you
/// provide this value, the sum of all distributions must equal the resulting
/// monetary investment value" — and each distribution's account "must be one of
/// these accounts", the contract's eligible investment accounts.
fn attested_distributions(
    requested: Option<&[InvestmentDistribution]>,
    contract: &crate::state::PrivatePricingContract,
    currency_code: &str,
    value_minor: i64,
) -> Result<Vec<crate::state::AttestedDistribution>, CreateContractualInvestmentAttestationError> {
    let Some(requested) = requested else {
        let Some(only) = contract.single_investment_account() else {
            return Err(field_validation_failed(
                ATTESTATION_DETAILS_FIELD,
                &format!(
                    "investmentDistributions is required when multiple investment accounts are \
                     eligible on contract {}.",
                    contract.arn
                ),
            ));
        };
        return Ok(vec![crate::state::AttestedDistribution {
            account_id: only.to_string(),
            amount_minor: value_minor,
        }]);
    };

    let mut distributions: Vec<crate::state::AttestedDistribution> =
        Vec::with_capacity(requested.len());
    let mut total: i64 = 0;
    for distribution in requested {
        if !contract.is_investment_account(&distribution.account_id) {
            return Err(field_validation_failed(
                ATTESTATION_DETAILS_FIELD,
                &format!(
                    "Account {} is not an eligible investment account on contract {}.",
                    distribution.account_id, contract.arn
                ),
            ));
        }
        if distribution.investment_amount.currency_code != currency_code {
            return Err(field_validation_failed(
                ATTESTATION_DETAILS_FIELD,
                &format!(
                    "The investment distributed to account {} is in {}, but the investment is \
                     denominated in {}.",
                    distribution.account_id,
                    distribution.investment_amount.currency_code,
                    currency_code
                ),
            ));
        }
        let amount_minor = readable_amount(
            &distribution.investment_amount.currency_amount,
            "distributed investment amount",
        )?;
        total = total.saturating_add(amount_minor);
        distributions.push(crate::state::AttestedDistribution {
            account_id: distribution.account_id.clone(),
            amount_minor,
        });
    }
    if total != value_minor {
        return Err(field_validation_failed(
            ATTESTATION_DETAILS_FIELD,
            &format!(
                "The sum of investmentDistributions is {}, which must equal the attested \
                 investment value of {}.",
                crate::state::money_text(currency_code, total),
                crate::state::money_text(currency_code, value_minor)
            ),
        ));
    }
    Ok(distributions)
}

/// `text` as the minor units it states, or the refusal of a value this service
/// cannot compute money on: one with no digits, one finer than a minor unit, or
/// one too large for the scale (see [`crate::state::amount_minor`]). `member`
/// names what the value was, so the caller can tell which of the amounts in a
/// submission was refused.
fn readable_amount(
    text: &str,
    member: &str,
) -> Result<i64, CreateContractualInvestmentAttestationError> {
    crate::state::amount_minor(text).ok_or_else(|| {
        field_validation_failed(
            ATTESTATION_DETAILS_FIELD,
            &format!(
                "The {member} {text} must be a decimal value with at most two fraction digits."
            ),
        )
    })
}

/// The modeled 409 `ConflictException` for a submission that does not fit under
/// a ceiling the contract records, or `None` when it fits.
///
/// Both ceilings a submission is weighed against — the attested investment's
/// own restriction cap and the one its investment summary records — are
/// measured the same way: the value already disbursed and the value the
/// attestations still on their way to a disbursement claim
/// (`claimed_minor` together) leave what is left of `cap_minor`, and a claim
/// past that room is refused naming the resource it is capped by. The sentence
/// is the crate's one wording for a value past a cap
/// ([`crate::state::cap_exceeded_message`], which the review that rejects an
/// attestation for the same reason gives as its reason), and
/// `resource_id`/`resource_type` name the capped resource in the error's own
/// members.
fn cap_refusal(
    currency_code: &str,
    attested_value_minor: i64,
    cap_minor: i64,
    claimed_minor: i64,
    capped: &str,
    resource_id: &str,
    resource_type: &str,
) -> Option<CreateContractualInvestmentAttestationError> {
    let message = crate::state::cap_exceeded_message(
        currency_code,
        attested_value_minor,
        cap_minor,
        claimed_minor,
        capped,
    )?;
    Some(
        CreateContractualInvestmentAttestationErrorModeled::ConflictException(ConflictException {
            message,
            resource_id: resource_id.to_string(),
            resource_type: resource_type.to_string(),
        })
        .into(),
    )
}

/// The requested disbursement date as the store holds instants.
///
/// "The date on which the investment is disbursed to the investment accounts" —
/// the submission's own value, reported back as submitted ("this … reflects the
/// date you submitted with the attestation").
fn disbursement_date(at: &::aws_smithy_types::DateTime) -> std::time::SystemTime {
    crate::state::instant_from_millis(at.to_millis().unwrap_or_default())
}

/// The refusal of a submission outside the investment's attestation window,
/// naming the window the recorded terms give it.
fn outside_attestation_window(
    investment_id: &str,
    terms: &crate::state::OutcomeBasedTerms,
) -> CreateContractualInvestmentAttestationError {
    CreateContractualInvestmentAttestationErrorModeled::ValidationException(ValidationException {
        message: format!(
            "Investment {investment_id} can be attested only between {} and {}.",
            instant_text(terms.attestation_window_start),
            instant_text(terms.attestation_window_end)
        ),
        reason: crate::state::VALIDATION_REASON_OTHER.to_string(),
        field_list: None,
    })
    .into()
}

/// An instant as a refusal states it: the RFC 3339 form the modeled
/// `Timestamp` members carry on the wire.
fn instant_text(at: std::time::SystemTime) -> String {
    crate::state::timestamp(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default()
}

/// The modeled 403 `AccessDeniedException` for a submission the contract does
/// not admit from this caller, in the form this service's other access refusals
/// take ([`crate::state::cross_account_access_denied`]): the principal the
/// request authenticates as, the action it asked for, the resource it named and
/// `because` the reason.
fn not_authorized<Eng: Send + Sync + 'static>(
    because: &str,
    contract_arn: &str,
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> CreateContractualInvestmentAttestationError {
    CreateContractualInvestmentAttestationErrorModeled::AccessDeniedException(
        AccessDeniedException {
            message: format!(
                "User: {} is not authorized to perform: {}:CreateContractualInvestmentAttestation \
                 on resource: {contract_arn} because {because}",
                crate::state::caller_identity_arn(engine, ctx),
                crate::state::BILLING_SERVICE_CODE
            ),
        },
    )
    .into()
}

/// The modeled 404 `ResourceNotFoundException` for an identifier the contract
/// records nothing under, naming what kind of resource did not resolve in the
/// sentence ([`crate::state::not_found_message`], the crate's one wording for
/// it) and which one in the error's own members.
fn resource_not_found(
    kind: &str,
    resource_id: &str,
    resource_type: &str,
) -> CreateContractualInvestmentAttestationError {
    CreateContractualInvestmentAttestationErrorModeled::ResourceNotFoundException(
        ResourceNotFoundException {
            message: crate::state::not_found_message(kind),
            resource_id: resource_id.to_string(),
            resource_type: resource_type.to_string(),
        },
    )
    .into()
}

/// Refuse the submission with the modeled 400 `ValidationException`, naming the
/// member that failed and why, so a caller can fix the request from the error
/// alone — the form this service's other field refusals take.
fn field_validation_failed(
    field: &str,
    message: &str,
) -> CreateContractualInvestmentAttestationError {
    CreateContractualInvestmentAttestationErrorModeled::ValidationException(ValidationException {
        message: message.to_string(),
        reason: crate::state::VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: field.to_string(),
            message: message.to_string(),
        }]),
    })
    .into()
}

/// The modeled 500 `InternalServerException` for a store this process cannot
/// reach or has no room in, so no attestation is reported for a submission
/// nothing could persist.
fn unavailable_store(message: &str) -> CreateContractualInvestmentAttestationError {
    CreateContractualInvestmentAttestationErrorModeled::InternalServerException(
        InternalServerException {
            message: message.to_string(),
        },
    )
    .into()
}

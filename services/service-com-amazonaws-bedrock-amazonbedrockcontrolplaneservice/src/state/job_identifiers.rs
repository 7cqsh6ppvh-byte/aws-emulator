// SPDX-License-Identifier: CC0-1.0

//! How an identifier submitted to a JOB operation that names no job of this account is
//! refused: which values this service reads as the job's own ARN, and the fixed sentences
//! it answers for one it cannot read as a job of the account and Region the request
//! addresses.
//!
//! Every job identifier member of this service admits TWO spellings of one job — the job's
//! ARN, and the bare id or name the same `@pattern` carries beside it
//! (`smithy_query(query="operation",operation="StopModelInvocationJob,GetModelCustomizationJob")`)
//! — and the two are not answered alike when neither names a stored job. An ARN names a
//! resource directly, so one that resolves to nothing is a resource that is not there (the
//! modelled `ResourceNotFoundException`, 404). A bare id or name has to be RESOLVED to an
//! ARN first, against the account and Region the request addresses, and what a family
//! answers for one that resolves to NONE is recorded per resource in
//! `simparity-wire-aws-v1`, so it is a catalog here rather than one rule over every job:
//!
//! * the batch inference and model customization jobs report an identifier this service
//!   could not use — the modelled `ValidationException` (400), [`JOB_ARN_INVALID`] and
//!   [`JOB_IDENTIFIER_INVALID`], each worded about what its own member documents. That is
//!   the same split this service's other two-spelling identifiers are read with
//!   ([`super::CUSTOM_MODEL_DEPLOYMENT_IDENTIFIER_INVALID`] for a custom model deployment);
//! * the advanced prompt optimization job reports the job as MISSING instead — 404 with
//!   [`advanced_prompt_optimization_job_not_found_message`] — which is what the corpus
//!   records for a bare id of that family naming no job, and what its member documents by
//!   naming both spellings ("The ARN or ID of the advanced prompt optimization job to
//!   stop").
//!
//! The sentence an ARN that resolves to nothing is reported MISSING with is recorded per
//! OPERATION, not per family: the corpus records one sentence for both operations of the
//! model customization job ([`MODEL_CUSTOMIZATION_JOB_NOT_FOUND`]) and two different ones
//! for the read and the stop of the batch inference job
//! ([`MODEL_INVOCATION_JOB_NOT_FOUND_ON_READ`],
//! [`MODEL_INVOCATION_JOB_NOT_FOUND_ON_STOP`]), so each sentence is held here rather than
//! one standing for the others — and every one of them is fixed text, carrying neither the
//! identifier the request submitted nor the account or Region looked in.
//!
//! An ARN is read for the Region it names as well: an ARN of this service's namespace
//! whose Region field is not the one the request addresses names no job this endpoint
//! serves, so it is refused as an invalid ARN rather than resolved
//! ([`arn_names_region_other_than`]). For the resource types in
//! [`super::SELF_VALIDATED_RESOURCE_TYPES`] that refusal is answered one layer earlier, in
//! `src/service.rs`, with the sentence recorded for them.

use super::*;

/// The ARN resource type a batch inference job is named by, as
/// `ModelInvocationJobArn`
/// (`^arn:aws…:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:model-invocation-job/[a-z0-9]{12}$`)
/// spells it before the job's own id (see [`super::model_invocation_job_arn`]).
pub const MODEL_INVOCATION_JOB_RESOURCE_TYPE: &str = "model-invocation-job";

/// The ARN resource type a model customization job is named by, as
/// `ModelCustomizationJobArn` spells it before the base model and the job's own id (see
/// [`super::model_customization_job_arn`]).
pub const MODEL_CUSTOMIZATION_JOB_RESOURCE_TYPE: &str = "model-customization-job";

/// The ARN resource type an advanced prompt optimization job is named by, as
/// `AdvancedPromptOptimizationJobArn` spells it before the job's own id (see
/// [`super::advanced_prompt_optimization_job_arn`]).
pub const ADVANCED_PROMPT_OPTIMIZATION_JOB_RESOURCE_TYPE: &str =
    "advanced-prompt-optimization-job";

/// What this service answers as its `ValidationException` message for a value submitted to
/// a job identifier member that it cannot read as the job's ARN: one that is no ARN of this
/// service naming that job family at all and resolves to no stored job, and one whose ARN
/// names another Region.
///
/// RECORDED behaviour, not a modelled rule: `simparity-wire-aws-v1` records Amazon Bedrock
/// answering 400 `ValidationException` with exactly this sentence for a bare batch
/// inference job id that names no job and for an advanced prompt optimization job ARN
/// naming a Region other than the endpoint's. A CONSTANT, interpolating no part of the
/// request: it reports that the ARN could not be read and names neither the value nor the
/// member that carried it, so the message discloses nothing about the store.
///
/// The members this sentence covers are the ones whose documentation names the job's ARN as
/// what they carry — "The Amazon Resource Name (ARN) of the batch inference job to stop"
/// (`smithy_query(query="doc",shape="StopModelInvocationJobRequest",member="jobIdentifier")`).
/// A member documented as a job IDENTIFIER rather than as an ARN answers
/// [`JOB_IDENTIFIER_INVALID`] instead, which is the sentence the corpus records for it.
pub const JOB_ARN_INVALID: &str = "The provided ARN is invalid.";

/// What this service answers as its `ValidationException` message for a value submitted to
/// a model customization job's `jobIdentifier` that is not the ARN of a job and resolves to
/// no job of this account in the Region the request addresses.
///
/// RECORDED behaviour: the corpus records Amazon Bedrock answering 400
/// `ValidationException` with exactly this sentence for a bare customization job name no job
/// of the account carries. A CONSTANT, interpolating no part of the request, and worded
/// about the IDENTIFIER rather than about an ARN because that is what the member documents —
/// "Identifier for the customization job"
/// (`smithy_query(query="doc",shape="GetModelCustomizationJobRequest",member="jobIdentifier")`).
pub const JOB_IDENTIFIER_INVALID: &str = "The provided job identifier is invalid.";

/// What a read or a stop of a MODEL CUSTOMIZATION job answers as its
/// `ResourceNotFoundException` message for a `jobIdentifier` spelled as a job ARN that names
/// no job of this account in the Region the request addresses.
///
/// RECORDED behaviour, and wholly FIXED text: Amazon Bedrock names neither the identifier
/// the request carried, nor the account, nor the Region looked in, so the wording is the
/// whole requirement and the message discloses nothing about the store. ONE sentence for
/// both operations of the family — the corpus records the read and the stop answering alike
/// — unlike the batch inference job, whose two operations each word this class their own way
/// ([`MODEL_INVOCATION_JOB_NOT_FOUND_ON_READ`],
/// [`MODEL_INVOCATION_JOB_NOT_FOUND_ON_STOP`]).
pub const MODEL_CUSTOMIZATION_JOB_NOT_FOUND: &str = "Model-Customization job not found.";

/// What `GetModelInvocationJob` answers as its `ResourceNotFoundException` message for a
/// `jobIdentifier` spelled as a job ARN that names no batch inference job of this account in
/// the Region the request addresses.
///
/// RECORDED behaviour, and wholly FIXED text like its siblings: Amazon Bedrock names the
/// resource in the words its own API spells it with and carries no part of the request. It
/// is deliberately NOT the sentence the STOP of the same job answers
/// ([`MODEL_INVOCATION_JOB_NOT_FOUND_ON_STOP`]): the corpus records two different sentences
/// for the two operations, so each is held here rather than one standing for both.
pub const MODEL_INVOCATION_JOB_NOT_FOUND_ON_READ: &str = "InvokeModel-Job not found.";

/// What `StopModelInvocationJob` answers as its `ResourceNotFoundException` message for a
/// `jobIdentifier` spelled as a job ARN that names no batch inference job of this account in
/// the Region the request addresses.
///
/// RECORDED behaviour, and wholly FIXED text: the STOP's own sentence, worded about the
/// batch inference job as the operation's own documentation names it, beside the different
/// one the read answers ([`MODEL_INVOCATION_JOB_NOT_FOUND_ON_READ`]).
pub const MODEL_INVOCATION_JOB_NOT_FOUND_ON_STOP: &str =
    "The provided batch inference job was not found.";

/// What a read or a stop of an advanced prompt optimization job answers as its
/// `ResourceNotFoundException` message for an `identifier` no stored job of the account and
/// Region the request addresses answers to.
///
/// RECORDED behaviour: fixed text — "Cannot find advanced prompt optimization job " and the
/// full stop — around the identifier the request carried, which is its only variable part.
/// Both spellings the member admits are reported this way, the identifier echoed as
/// submitted, so the sentence names what the caller addressed and nothing else about the
/// store, the account or the Region looked in.
#[must_use]
pub fn advanced_prompt_optimization_job_not_found_message(identifier: &str) -> String {
    format!("Cannot find advanced prompt optimization job {identifier}.")
}

/// Whether `value` is an ARN of this service's own namespace naming a resource of
/// `resource_type` whose Region field is neither empty nor `region`.
///
/// The question an ARN-valued member has to answer before any lookup: whether the ARN names
/// a resource of the Region this request addresses at all, as
/// [`super::request_region`] reads that Region off the request's SigV4 credential scope. An
/// empty Region field names none to disagree with, which is how a partition-global resource
/// is written, and a value that is no ARN of this service naming `resource_type` is one this
/// check has nothing to say about.
///
/// Keyed on ONE resource type rather than on the catalog
/// [`super::arn_names_another_region`] reads, because the sentence a cross-Region ARN is
/// refused with differs by resource family and the families in that catalog are refused
/// ahead of every handler.
#[must_use]
pub fn arn_names_region_other_than(value: &str, resource_type: &str, region: &str) -> bool {
    ::service_common::arn::parse_of(value, ARN_NAMESPACE).is_some_and(|arn| {
        arn.resource_type() == resource_type && !arn.region.is_empty() && arn.region != region
    })
}

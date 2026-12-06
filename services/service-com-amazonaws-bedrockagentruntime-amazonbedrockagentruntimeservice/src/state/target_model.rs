// SPDX-License-Identifier: CC0-1.0

//! The MODEL a prompt optimization is asked to optimize for, and what this emulator can
//! honestly answer about it.
//!
//! `OptimizePrompt` is an inference surface: AWS runs a model over the submitted prompt and
//! streams back a rewritten one. NO LANGUAGE MODEL RUNS IN THIS EMULATOR, so this module
//! does the two things that CAN be done faithfully and nothing else:
//!
//! * it resolves `targetModelId` against the base-model catalogue the Bedrock Runtime data
//!   plane of this same emulator serves inference from, so the model a prompt is optimized
//!   for is one this emulator really publishes and an identifier naming no such model is
//!   refused. The catalogue is not copied here: it is read in the plane that owns it, so
//!   the two planes cannot disagree about which models exist;
//! * it words the text the stream carries, which SAYS that no model ran — the same
//!   sentence that plane answers every inference call with, so one emulator states it once
//!   — extended with facts about the request that was actually served. Nothing here
//!   rewrites, echoes or synthesises a prompt.

use ::service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state as runtime_state;

/// Why a target model cannot be optimized for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRefusal {
    /// The catalogue is not on this engine, so nothing can be said about the model —
    /// answered with a modelled server error, never with a client fault.
    StoreUnavailable,
    /// The identifier names no model this emulator can optimize a prompt for, stated in the
    /// data plane's own words for that same identifier.
    Unusable(String),
}

/// The model `target_model_id` names, as the Bedrock Runtime data plane's catalogue holds
/// it.
///
/// A reference identifies a BASE MODEL this emulator publishes, spelled one of the two ways
/// AWS names one: the model id exactly as the catalogue spells it, or that model's own
/// published ARN in the region the request was signed for
/// (`arn:<partition>:bedrock:<region>::foundation-model/<id>` — a foundation model is
/// published by the service, so its ARN carries no account). Anything else names no model a
/// prompt can be optimized for and is [`ModelRefusal::Unusable`], in one of three classes,
/// because what is wrong with the reference is what a caller fixes:
///
/// * a reference whose ARN names another partition or region is refused in AWS's own words for
///   that class ([`INCORRECT_ARN_REGION_OR_PARTITION`]), an ARN identifying one resource in one
///   place while this call reaches the models of the region it was signed for;
/// * a reference that reads as no model identifier at all — a bare value naming no vendor
///   ([`names_a_model`]), a malformed ARN, an ARN of another service or of a resource type that
///   is no model's — is an invalid model identifier, stated in the fixed words AWS refuses one
///   with ([`invalid_identifier_message`]), which echo none of the identifier back;
/// * a reference that DOES read as a model's and names no model this plane can optimize a
///   prompt for — a model id the catalogue holds no entry for, one it holds past its model's end
///   of life, or a cross-region inference-profile id, which names a routing profile rather than
///   a base model — is refused as the model it could not find, naming the identifier the request
///   asked for the optimization for ([`model_not_found_message`]).
///
/// Every rejection is `Unusable` here, because `OptimizePrompt` declares no
/// `ResourceNotFoundException` — its only client-fault error for a model reference it cannot
/// use is `ValidationException`.
///
/// READ-ONLY: the catalogue is published, not stored per account, so nothing is written.
pub fn resolve<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    target_model_id: &str,
) -> Result<String, ModelRefusal> {
    let Some(runtime) = runtime_state::service_state(engine) else {
        return Err(ModelRefusal::StoreUnavailable);
    };
    let invalid = || ModelRefusal::Unusable(invalid_identifier_message());
    let named = if target_model_id.starts_with("arn:") {
        match model_arn_resource(region, target_model_id) {
            Ok(model_id) if !model_id.is_empty() => model_id,
            Ok(_) => return Err(invalid()),
            Err(ArnProblem::RegionOrPartition) => {
                return Err(ModelRefusal::Unusable(
                    INCORRECT_ARN_REGION_OR_PARTITION.to_string(),
                ))
            }
            Err(ArnProblem::Unreadable) => return Err(invalid()),
        }
    } else {
        target_model_id
    };
    let guard = runtime.lock();
    // The catalogue spells the model the way the reference named it, so the reference names
    // that base model — and a prompt is optimized for a model that is still there to read it,
    // which a model past its end of life is not.
    if let Ok(entry) = guard.resolve_model_for_inference(named) {
        if entry.model_id == named {
            return Ok(entry.model_id.clone());
        }
    }
    // The reference names no model this plane can optimize a prompt for. WHICH refusal that
    // earns follows from the reference itself: one that reads as a model's names a model that
    // is not there, while one that reads as no model's is an identifier the caller has to
    // correct before any model could be looked up for it.
    if names_a_model(named) {
        return Err(ModelRefusal::Unusable(model_not_found_message(
            target_model_id,
        )));
    }
    Err(invalid())
}

/// Whether `reference` reads as the identifier OF A MODEL at all.
///
/// AWS names a published model by its vendor and the model's own name, separated by a `.` —
/// `amazon.nova-lite-v1:0`, and the same behind the geography a cross-region inference profile
/// routes through — which is the form the modelled `targetModelId` pattern spells for a value
/// that is no ARN (`smithy_query(query="operation",operation="OptimizePrompt")`). A value that
/// names no vendor is the OTHER bare alternative that pattern admits, a plain word, and reads as
/// no model reference: nothing could be looked up for it, so it is an invalid model identifier
/// rather than a model that could not be found.
fn names_a_model(reference: &str) -> bool {
    reference
        .split_once('.')
        .is_some_and(|(vendor, named)| !vendor.is_empty() && !named.is_empty())
}

/// Why an ARN names no model this call can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArnProblem {
    /// The ARN names another partition, or another region than the request was made in —
    /// an ARN identifies one resource in one place, and this call reaches the models of the
    /// region it was signed for.
    RegionOrPartition,
    /// The ARN is not one of a model published by this service at all: another service's,
    /// an account's own resource, or not a foundation model.
    Unreadable,
}

/// The sentence a model ARN of another region or partition is refused with, as AWS words it
/// for this error class.
const INCORRECT_ARN_REGION_OR_PARTITION: &str = "Invalid ARN format: Incorrect region/partition.";

/// The model id a `foundation-model` ARN names, when that ARN names a model of THIS service
/// in `region`.
///
/// Read through the ONE ARN parse this tree has (`service_common::arn`), so this service
/// cannot disagree with any other about what an ARN is. A foundation model is published by
/// the service rather than created in an account, so its ARN carries an EMPTY account
/// segment — `arn:<partition>:bedrock:<region>::foundation-model/<id>`, exactly as the
/// modelled `targetModelId` pattern spells it. The partition and the region are told apart
/// from the other fields because AWS words their refusal its own way
/// ([`INCORRECT_ARN_REGION_OR_PARTITION`]).
fn model_arn_resource<'reference>(
    region: &str,
    reference: &'reference str,
) -> Result<&'reference str, ArnProblem> {
    let parsed = ::service_common::arn::parse(reference).ok_or(ArnProblem::Unreadable)?;
    if parsed.partition != emulator_partition() || parsed.region != region {
        return Err(ArnProblem::RegionOrPartition);
    }
    if parsed.vendor != crate::state::ARN_NAMESPACE || !parsed.account.is_empty() {
        return Err(ArnProblem::Unreadable);
    }
    ::service_common::arn::resource_id_of_type(reference, FOUNDATION_MODEL_RESOURCE_TYPE)
        .ok_or(ArnProblem::Unreadable)
}

/// The resource type a foundation model's ARN addresses.
const FOUNDATION_MODEL_RESOURCE_TYPE: &str = "foundation-model";

/// The partition every ARN this emulator mints carries, read off one it mints — through the
/// same parse — rather than spelled here, so this check and the ARNs the emulator hands out
/// cannot disagree.
fn emulator_partition() -> String {
    let minted = ::engine::emulator_arn(
        crate::state::ARN_NAMESPACE,
        crate::state::DEFAULT_REGION,
        "x",
    );
    ::service_common::arn::parse(&minted)
        .map(|arn| arn.partition.to_string())
        .unwrap_or_default()
}

/// The sentence a reference the catalogue names no model for is refused with, as AWS words it
/// for this error class: that the model id supplied is invalid, stated after the sentence the
/// model documents for this operation's `ValidationException` ([`VALIDATION_FAILED`]).
///
/// The clause is the one this emulator states once for a model identifier it cannot read
/// (`runtime_state::INVALID_MODEL_IDENTIFIER_MESSAGE`), and it is FIXED text: the identifier
/// the request carried is not echoed into it.
fn invalid_identifier_message() -> String {
    format!(
        "{VALIDATION_FAILED} Invalid model ID: {}",
        runtime_state::INVALID_MODEL_IDENTIFIER_MESSAGE
    )
}

/// The sentence a reference naming a model this service can serve no optimization from is
/// refused with, as AWS words it for this error class: the model that could not be found,
/// stated after the sentence the model documents for this operation's `ValidationException`
/// ([`VALIDATION_FAILED`]).
///
/// The VARIABLE part is the identifier the request named, echoed exactly as it spelled it:
/// a prompt is optimized for one model per call, and the model the caller asked for is the one
/// that was not there.
fn model_not_found_message(target_model_id: &str) -> String {
    format!("{VALIDATION_FAILED} Model not found: {target_model_id}")
}

/// The clause a prompt that carries no text to optimize is refused with, as AWS words it for
/// this error class. ENTIRELY fixed text — the submitted prompt is not echoed.
const MALFORMED_INPUT_PROMPT: &str = "Input Prompt is malformed/empty";

/// How long a prompt submitted for optimization may be, in TOKENS.
///
/// Source: the bound this service states in its own refusal of a prompt past it
/// ([`prompt_refusal`] quotes the figure), which is how a caller learns it — the model
/// bounds `TextPrompt$text` by CHARACTERS (1..200000) and says nothing about tokens.
const MAX_PROMPT_TOKENS: u32 = 10_000;

/// How many CHARACTERS of a submitted prompt one token of the prompt budget counts.
///
/// The budget [`MAX_PROMPT_TOKENS`] states is in tokens, and the length this surface reports
/// for a prompt past it is the prompt's characters over this figure — the approximation
/// published for prompt text, which is what a prompt is measured against BEFORE any model
/// reads it. It is deliberately not a byte-pair encode of the prompt
/// (`runtime_state::count_text_tokens`, which this emulator counts the tokens a model
/// actually consumed with): an encode of one text answers a different question — how many
/// tokens a model charged for it — and the recorded refusal of an over-long prompt reports
/// the approximation's count rather than the encode's (corpus `simparity-wire-aws-v1`,
/// fixture `bedrock-agent-runtime-optimize-prompt-text-refused-before-stream`, step
/// `task#3`, whose prompt an encode makes about a fifth shorter than the refusal states).
const PROMPT_CHARACTERS_PER_TOKEN: usize = 4;

/// How long `prompt` is in the tokens the prompt budget is counted in
/// ([`PROMPT_CHARACTERS_PER_TOKEN`]).
///
/// Measured in CHARACTERS, the unit `TextPrompt$text` is itself bounded in, so one prompt has
/// one length however many bytes its characters take. The division rounds UP: a prompt with
/// any character in it is at least one token, and a part of a token still occupies one.
#[must_use]
pub fn prompt_tokens(prompt: &str) -> u32 {
    let tokens = prompt.chars().count().div_ceil(PROMPT_CHARACTERS_PER_TOKEN);
    u32::try_from(tokens).unwrap_or(u32::MAX)
}

/// The refusal the prompt `prompt` earns before any optimization is attempted, or `None` for
/// a prompt this operation may be asked to optimize.
///
/// Two rules the modelled `@length` on `TextPrompt$text` cannot express, both about the
/// prompt a model would be handed:
///
/// * a prompt with no character a reader would see carries no prompt at all, so there is
///   nothing to rewrite;
/// * a prompt is read by a model one TOKEN at a time, so the length one may be asked to
///   optimize is a budget of TOKENS ([`MAX_PROMPT_TOKENS`]) rather than of characters, and a
///   prompt whose length against that budget ([`prompt_tokens`]) is past it is refused.
///
/// Each sentence states the documented `ValidationException` text ([`VALIDATION_FAILED`])
/// and then what was wrong, which is how AWS words a refusal of this class; the token
/// sentence carries the length of the prompt the request actually sent and the budget it is
/// read against, so a caller learns both the length it submitted and the one that is served,
/// and closes with what to do about it ([`SHORTEN_INPUT`]).
#[must_use]
pub fn prompt_refusal(prompt: &str) -> Option<String> {
    if prompt.trim().is_empty() {
        return Some(format!("{VALIDATION_FAILED} {MALFORMED_INPUT_PROMPT}"));
    }
    let tokens = prompt_tokens(prompt);
    if tokens > MAX_PROMPT_TOKENS {
        return Some(format!(
            "{VALIDATION_FAILED} The input you've provided is {tokens} tokens, which exceeds \
             the maximum prompt length of {MAX_PROMPT_TOKENS} tokens. {SHORTEN_INPUT}"
        ));
    }
    None
}

/// The sentence a refusal of an over-long prompt closes with, as AWS words the remedy for
/// this error class. FIXED text — nothing of the request is in it.
const SHORTEN_INPUT: &str = "Shorten your input and try again.";

/// The sentence the model documents for this operation's `ValidationException`
/// (`smithy_query(query="shape",shape="ValidationException")`), which AWS states first and
/// then says what was invalid.
const VALIDATION_FAILED: &str =
    "Input validation failed. Check your request parameters and retry the request.";

/// The resource an identity-based policy for a `bedrock:` action on a MODEL names: the
/// model the call is made against — the model a prompt is optimized for
/// (`bedrock:OptimizePrompt`), and the model an inline agent orchestrates with
/// (`bedrock:InvokeInlineAgent`, `crate::ops::invoke_inline_agent`).
///
/// An identifier that is already an ARN IS that resource; a bare model id names the
/// foundation model of that id in the region the caller signed for, built by the data
/// plane's own ARN helper so both planes name a model the same way. Built without reading
/// the catalogue, so a decision made with it is made before — and independently of —
/// whether the model exists.
pub fn model_resource_arn(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    target_model_id: &str,
) -> String {
    if target_model_id.starts_with("arn:") {
        return target_model_id.to_string();
    }
    runtime_state::foundation_model_arn(&crate::state::request_region(ctx), target_model_id)
}

/// The message the `analyzePromptEvent` of a served optimization carries: that the prompt
/// was not analysed by a model, because none ran.
pub fn analysis_notice(model_id: &str) -> String {
    format!(
        "{} {model_id} analyzed no prompt.",
        runtime_state::generation::EMULATED_COMPLETION_FLOOR
    )
}

/// The text the `optimizedPromptEvent` of a served optimization carries.
///
/// It states that no model ran, which model the prompt was submitted against, and how long
/// the submitted prompt was — facts about the request that was really served. The
/// submitted prompt itself is NOT part of it: a prompt handed back unchanged would read as
/// an optimization that had happened.
pub fn optimized_prompt_notice(model_id: &str, submitted_prompt: &str) -> String {
    format!(
        "{} {model_id} optimized no prompt: the prompt submitted for optimization carried \
         {} character(s), and no rewriting of it was generated.",
        runtime_state::generation::EMULATED_COMPLETION_FLOOR,
        submitted_prompt.chars().count()
    )
}

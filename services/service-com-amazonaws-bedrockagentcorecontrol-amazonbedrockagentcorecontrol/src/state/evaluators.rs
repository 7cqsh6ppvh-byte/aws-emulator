// SPDX-License-Identifier: CC0-1.0

//! The custom evaluator (`/evaluators/`): one [`EvaluatorRecord`] per `evaluatorId`, holding
//! everything `CreateEvaluator` persisted, the `UPDATING` -> `ACTIVE` transition the clock
//! owes a modified one, the removal an accepted deletion owes it, and the refusals a missing,
//! busy, in-use or unusably configured evaluator is reported with.
//!
//! Lives beside the stores in [`super`] rather than in any one `ops/` file, so the create,
//! the read, the update and the delete of an evaluator cannot drift from each other.
//!
//! An evaluator this account created is addressed by the `evaluatorId` the create minted —
//! `EvaluatorId` also admits the `Builtin.…` and `ThirdParty.…` forms of the evaluators the
//! SERVICE provides (`smithy_query shape=EvaluatorId`), which no create of this account
//! mints — so the store is keyed by that id and the name index only answers whether the
//! account already holds that name.

use super::*;

use crate::ops::types::{
    CodeBasedEvaluatorConfig, CreateEvaluatorInput, CreateEvaluatorOutput, DeleteEvaluatorOutput,
    EvaluatorConfig, EvaluatorReference, EvaluatorSummary, GetEvaluatorOutput,
    LlmAsAJudgeEvaluatorConfig, RatingScale, UpdateEvaluatorInput, UpdateEvaluatorOutput,
    ValidationException, ValidationExceptionField,
};

/// The ARN resource type an evaluator carries: `CustomEvaluatorArn` ends in
/// `…:evaluator/{evaluatorId}` (`smithy_query shape=CustomEvaluatorArn`).
const ARN_TYPE_EVALUATOR: &str = "evaluator";

/// `arn:aws:bedrock-agentcore:{region}:{account}:evaluator/{evaluatorId}` —
/// `CustomEvaluatorArn`'s form.
pub fn evaluator_arn(region: &str, evaluator_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{ARN_TYPE_EVALUATOR}/{evaluator_id}"),
    )
}

/// `EvaluatorStatus` members this service drives. The enum's full value list is
/// `ACTIVE | CREATING | CREATE_FAILED | UPDATING | UPDATE_FAILED | DELETING`
/// (`smithy_query shape=EvaluatorStatus`); the two failed members belong to a provisioning
/// or a modification that failed, which nothing here makes happen, and `CREATING` belongs to
/// a provisioning step a custom evaluator has none of — the create itself settles it
/// ([`EvaluatorRecord::created`]).
pub const EVALUATOR_STATUS_ACTIVE: &str = "ACTIVE";
pub const EVALUATOR_STATUS_UPDATING: &str = "UPDATING";
pub const EVALUATOR_STATUS_DELETING: &str = "DELETING";

/// `EvaluatorType` members a create of THIS account can produce: "`Custom` – A
/// customer-created evaluator", "`CustomCode` – A customer-created code-based evaluator",
/// "`CustomDerived` – A customer-created evaluator derived from an existing base evaluator"
/// (`smithy_query doc shape=GetEvaluatorResponse member=evaluatorType`). The `Builtin` and
/// `ThirdParty` members name the evaluators the service itself provides, which no create
/// mints.
pub const EVALUATOR_TYPE_CUSTOM: &str = "Custom";
pub const EVALUATOR_TYPE_CUSTOM_CODE: &str = "CustomCode";
pub const EVALUATOR_TYPE_CUSTOM_DERIVED: &str = "CustomDerived";

/// The `Provider` an evaluator this account created carries: "The source of the evaluator's
/// logic: Amazon Web Services, a third-party library, or you"
/// (`smithy_query doc shape=GetEvaluatorResponse member=provider`), and the logic of an
/// evaluator a caller created is the caller's own. The other members (`AWS`, `DeepEval`,
/// `AutoEval`) belong to the evaluators the service provides.
pub const EVALUATOR_PROVIDER_CUSTOM: &str = "Custom";

/// `IncludedData`'s member that withholds an evaluator's sensitive data:
/// "`METADATA_ONLY` returns evaluator metadata and model configuration without instructions
/// or rating scale" (`smithy_query doc shape=GetEvaluatorRequest member=includedData`); the
/// other member, `ALL_DATA`, is the default and returns the whole configuration.
pub const INCLUDED_DATA_METADATA_ONLY: &str = "METADATA_ONLY";

/// How long an updated evaluator stays in its transient status before the clock owes it
/// `ACTIVE`, and how long one whose deletion was accepted stays readable in `DELETING` before
/// the clock owes its removal.
///
/// The update and the delete are each accepted with HTTP 202 and report a transient status
/// (`smithy_query operation=UpdateEvaluator,DeleteEvaluator`), and AWS documents no duration
/// for either transition, so the span is chosen: the same one the sibling resources'
/// transitions take ([`super::REGISTRY_SETTLE_DELAY`]), long enough that a caller acting
/// straight after the call still observes the transient status.
pub const EVALUATOR_SETTLE_DELAY: Duration = super::REGISTRY_SETTLE_DELAY;

/// How many evaluators this emulator will hold.
///
/// `CreateEvaluator` models `ServiceQuotaExceededException` (HTTP 402) for exceeding the real
/// service's quota; this number is not a fidelity claim about that quota but the emulator's
/// own ceiling, set generously so no realistic workflow meets it, so a caller looping on
/// create cannot grow this process's memory without bound.
pub const MAX_EVALUATORS: usize = 1_000;

/// How this control plane spells the evaluator in a refusal that names it: the subject of the
/// duplicate-name sentence this plane shares, and of the sentences this family words itself,
/// so one plane does not name its resource two ways.
const EVALUATOR_LABEL: &str = "Evaluator";

/// The modelled conflict for an evaluator `name` this account already holds.
///
/// `CreateEvaluator`'s `evaluatorName` "Must be unique within your account"
/// (`smithy_query doc shape=CreateEvaluatorRequest member=evaluatorName`), and the refusal is
/// this control plane's fixed sentence ([`super::name_conflict`]) around the name the request
/// carried.
pub fn evaluator_name_conflict(name: &str) -> ConflictException {
    super::name_conflict(EVALUATOR_LABEL, name)
}

/// The modelled not-found error for an evaluator this account does not hold: the one fixed
/// sentence this family words a missing evaluator with.
///
/// The identifier the request named is NOT echoed — it is the caller's own value, and the
/// remedy does not depend on it — so every operation that resolves an evaluator reports a
/// missing one in exactly these words.
pub fn evaluator_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(format!("{EVALUATOR_LABEL} does not exist")),
    }
}

/// The modelled conflict for a change asked of an evaluator whose deletion has already been
/// accepted: the resource is on its way out, so the change collides with the removal the
/// clock owes it rather than being taken on a record that is about to go.
///
/// The sentence is fixed and tells the caller what the evaluator is doing instead; its
/// variable parts are the id the request carried and the status the evaluator is in right
/// now, as the enum spells it — the same token every response reports it in.
pub fn evaluator_status_conflict(evaluator_id: &str, status: &str) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "{EVALUATOR_LABEL} {evaluator_id} is in {status} status and cannot be modified."
        )),
    }
}

/// The modelled conflict for a change asked of an evaluator an online evaluation
/// configuration is evaluating with: the evaluator is "locked for modification due to being
/// referenced by active online evaluation configurations"
/// (`smithy_query doc shape=GetEvaluatorResponse member=lockedForModification`), which is the
/// same condition a read of it reports, so what the read says and what a write is refused
/// with cannot disagree.
pub fn evaluator_locked_conflict(evaluator_id: &str) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "{EVALUATOR_LABEL} {evaluator_id} is referenced by an active online evaluation \
             configuration and cannot be modified."
        )),
    }
}

/// The member of a code-based configuration a refusal over the function it names points at,
/// both in the `fieldList` entry the refusal carries and in the sentence that names it:
/// `lambdaArn` is the member of `LambdaEvaluatorConfig` that holds the function
/// (`smithy_query shape=CodeBasedEvaluatorConfig,LambdaEvaluatorConfig`), reached through the
/// `evaluatorConfig` member of the request.
const EVALUATOR_LAMBDA_ARN_MEMBER: &str = "evaluatorConfig.codeBased.lambdaConfig.lambdaArn";

/// The modelled validation error for a code-based evaluator whose configuration names a
/// function Lambda does not hold.
///
/// The sentence is this tree's one wording for a reference to a function of another service
/// that resolves to nothing ([`super::lambda_function_not_found`]): it identifies the missing
/// resource, quotes the identifier the request supplied verbatim, and states the one remedy
/// the caller has. What differs is the member it is reported over, which is where THIS
/// request carries the function.
pub fn evaluator_lambda_not_found(lambda_arn: &str) -> ValidationException {
    ValidationException {
        field_list: Some(vec![ValidationExceptionField {
            name: EVALUATOR_LAMBDA_ARN_MEMBER.to_string(),
            message: super::LAMBDA_FUNCTION_ABSENT.to_string(),
        }]),
        ..super::lambda_function_not_found(lambda_arn)
    }
}

/// The function a code-based evaluator configuration evaluates with, or `None` for a
/// configuration that names no function (an LLM-as-a-Judge or a derived evaluator).
///
/// An evaluator the service has to INVOKE a function for is unusable if that function is not
/// there, so the function is resolved wherever such a configuration is written.
pub fn configured_evaluator_lambda(config: &EvaluatorConfig) -> Option<&str> {
    match config {
        EvaluatorConfig::codeBased(CodeBasedEvaluatorConfig::lambdaConfig(configured)) => {
            Some(configured.lambda_arn.as_str())
        }
        EvaluatorConfig::llmAsAJudge(_) | EvaluatorConfig::Derived(_) => None,
    }
}

/// The member of an LLM-as-a-Judge configuration a refusal of its instructions names, both in
/// the `fieldList` entry it carries and in the sentence that names it: `instructions` is the
/// member of `LlmAsAJudgeEvaluatorConfig` that holds the prompt
/// (`smithy_query shape=LlmAsAJudgeEvaluatorConfig`).
const EVALUATOR_INSTRUCTIONS_MEMBER: &str = "instructions";

/// The placeholders an LLM-as-a-Judge evaluator's `instructions` may reference whatever scope
/// the evaluator evaluates at: the evaluated agent's own data the service substitutes into the
/// prompt before the judge model reads it, which is what makes instructions "evaluation
/// instructions that guide the language model in assessing agent performance"
/// (`smithy_query doc shape=LlmAsAJudgeEvaluatorConfig member=instructions`).
///
/// These names, and the order a refusal lists them in, are the set the service itself publishes
/// when it refuses instructions submitted for an evaluation of a whole conversation session —
/// the widest scope, which is why every narrower one has this data too.
const SESSION_WIDE_INSTRUCTION_PLACEHOLDERS: &[&str] = &[
    "available_tools",
    "context",
    "actual_tool_trajectory",
    "expected_tool_trajectory",
    "assertions",
];

/// The placeholders that name ONE turn of the evaluated interaction: the request the user sent
/// and the answer the agent gave back.
///
/// A scope that evaluates a single interaction has exactly one of each, so instructions
/// evaluated at such a level may be written about the turn itself; a whole conversation session
/// has many turns and no single one of them to substitute, so these names belong only to the
/// narrower scopes ([`level_evaluates_one_interaction`]).
///
/// `assistant_turn` is the name the service is on record accepting at a single-interaction
/// level; `user_turn` is the other half of the same request-response pair. No refusal of a
/// single-interaction level is on record, so the names such a refusal lists — unlike the
/// session-wide sentence — are this emulator's reading of the scope rather than a set the
/// service has been seen to publish.
const PER_TURN_INSTRUCTION_PLACEHOLDERS: &[&str] = &["user_turn", "assistant_turn"];

/// Whether `level` evaluates a SINGLE interaction of the agent rather than a whole
/// conversation: `TOOL_CALL` is "for individual tool invocations", `TRACE` "for single
/// request-response interactions" and `SESSION` "for entire conversation sessions"
/// (`smithy_query doc shape=CreateEvaluatorRequest member=level`).
///
/// A level this enum does not name evaluates nothing this service can place, so it is held to
/// the session-wide set alone and instructions are never accepted unchecked.
fn level_evaluates_one_interaction(level: &str) -> bool {
    matches!(level, "TOOL_CALL" | "TRACE")
}

/// The placeholders `level` allows an evaluator's instructions to reference: the data its scope
/// has, which is the session-wide set every level shares plus, for a level scoped to one
/// interaction, that interaction's per-turn names.
///
/// Listed session-wide names first, the order the service publishes them in, so a refusal names
/// the set in a stable order.
fn allowed_instruction_placeholders(level: &str) -> Vec<&'static str> {
    let mut allowed = SESSION_WIDE_INSTRUCTION_PLACEHOLDERS.to_vec();
    if level_evaluates_one_interaction(level) {
        allowed.extend_from_slice(PER_TURN_INSTRUCTION_PLACEHOLDERS);
    }
    allowed
}

/// Whether `config`'s instructions can be evaluated at `level`: an LLM-as-a-Judge evaluator's
/// instructions must reference at least one of the placeholders that level allows, or the
/// judge model is handed a prompt with none of the evaluated agent's data in it.
///
/// A placeholder is referenced by its name occurring in the instructions — the service
/// substitutes the data wherever the name is written — so the instructions are searched for
/// each allowed name. Every other `EvaluatorConfig` member carries no instructions
/// (`smithy_query shape=EvaluatorConfig`), so there is nothing to check for it.
///
/// Shared by the create and the update rather than written in either, so one request body
/// cannot be accepted by one and refused by the other.
pub fn validate_evaluator_instructions(
    config: &EvaluatorConfig,
    level: &str,
) -> Result<(), ValidationException> {
    let EvaluatorConfig::llmAsAJudge(judge) = config else {
        return Ok(());
    };
    let allowed = allowed_instruction_placeholders(level);
    if allowed
        .iter()
        .any(|placeholder| judge.instructions.contains(placeholder))
    {
        return Ok(());
    }
    Err(instructions_without_a_placeholder(level, &allowed))
}

/// The modelled validation error for instructions that reference none of the placeholders the
/// requested level allows: what the instructions must contain, the level they were submitted
/// for and the names that level allows.
///
/// The sentence is fixed; its variable parts are the level the request evaluates at, as the
/// enum spells it, and the placeholder names that level allows, listed in the order the
/// service publishes them. The same sentence is carried on the error and on the single
/// `fieldList` entry that names the offending member, which is what lets a caller point at the
/// field rather than parse the message. `reason` says a field of the request failed
/// validation.
fn instructions_without_a_placeholder(level: &str, allowed: &[&str]) -> ValidationException {
    let message = format!(
        "Instructions must contain at least one of the allowed placeholders for {level} \
         level: {}",
        allowed.join(", ")
    );
    ValidationException {
        reason: VALIDATION_REASON_FIELD_VALIDATION_FAILED.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: EVALUATOR_INSTRUCTIONS_MEMBER.to_string(),
            message: message.clone(),
        }]),
        message,
    }
}

/// One evaluator: everything `CreateEvaluator` persisted for it and the transitions the clock
/// owes it.
///
/// Every read of the evaluator reports this record, so a create, an update and a later read
/// cannot disagree about its configuration or its status.
#[derive(Debug, Clone)]
pub struct EvaluatorRecord {
    pub evaluator_id: String,
    pub evaluator_arn: String,
    pub name: String,
    pub description: Option<String>,
    pub evaluator_config: EvaluatorConfig,
    pub level: String,
    pub kms_key_arn: Option<String>,
    /// The tags the create carried. Held with the evaluator — it is what the request
    /// persisted — though no operation of this service reports its tags yet
    /// (`ListTagsForResource` is still scaffolded).
    pub tags: BTreeMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// The status until [`settles_at`](Self::settles_at) passes.
    pub transient_status: String,
    /// The status from [`settles_at`](Self::settles_at) onwards.
    pub settled_status: String,
    /// The instant the transient status is owed its transition. Stored, never slept on: a
    /// read materialises the transition the clock already made due.
    pub settles_at: SystemTime,
    /// The instant an accepted deletion removes this record, once `DeleteEvaluator` has
    /// accepted one; `None` for an evaluator nobody has deleted. Stored, never slept on: the
    /// removal is the clock's, materialised by
    /// [`expire_deleted_evaluators`](ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState::expire_deleted_evaluators)
    /// on the next call that reads this store.
    pub removal_due_at: Option<SystemTime>,
}

impl EvaluatorRecord {
    /// The evaluator a create stores for the request `requested` in `region`, under the id
    /// that create minted: `ACTIVE`, the terminal status, from the create on — a custom
    /// evaluator is a configuration this control plane holds, not a provisioned resource, so
    /// the create leaves no work for the clock to finish.
    pub fn created(
        region: &str,
        evaluator_id: String,
        requested: CreateEvaluatorInput,
        now: SystemTime,
    ) -> Self {
        Self {
            evaluator_arn: evaluator_arn(region, &evaluator_id),
            evaluator_id,
            name: requested.evaluator_name,
            description: requested.description,
            evaluator_config: requested.evaluator_config,
            level: requested.level,
            kms_key_arn: requested.kms_key_arn,
            tags: sorted_map(requested.tags),
            created_at: now,
            updated_at: now,
            transient_status: EVALUATOR_STATUS_ACTIVE.to_string(),
            settled_status: EVALUATOR_STATUS_ACTIVE.to_string(),
            settles_at: now,
            removal_due_at: None,
        }
    }

    /// The status this evaluator reports at `now`: the transient one until the transition the
    /// clock owes comes due, the settled one afterwards. No read performs it — it is due at
    /// that instant whether or not anybody looks.
    pub fn status_at(&self, now: SystemTime) -> &str {
        if now < self.settles_at {
            &self.transient_status
        } else {
            &self.settled_status
        }
    }

    /// Whether a deletion has been accepted for this evaluator: it reports `DELETING` and the
    /// clock owes its removal.
    pub fn is_deleting(&self) -> bool {
        self.removal_due_at.is_some()
    }

    /// The `EvaluatorType` this evaluator reports, read off the `EvaluatorConfig` member it
    /// was configured with: an LLM-as-a-Judge evaluator is a customer-created evaluator, one
    /// configured with a Lambda function is a code-based one, and one configured from a base
    /// evaluator is a derived one.
    ///
    /// Derived from the stored configuration rather than recorded beside it, so an update
    /// that replaces the configuration cannot leave the reported type behind.
    pub fn evaluator_type(&self) -> &'static str {
        match &self.evaluator_config {
            EvaluatorConfig::llmAsAJudge(_) => EVALUATOR_TYPE_CUSTOM,
            EvaluatorConfig::codeBased(_) => EVALUATOR_TYPE_CUSTOM_CODE,
            EvaluatorConfig::Derived(_) => EVALUATOR_TYPE_CUSTOM_DERIVED,
        }
    }

    /// Apply an accepted modification at `now`, with the PATCH semantics
    /// `UpdateEvaluatorRequest` states by declaring each editable member optional: a member
    /// the request carries replaces the stored one, a member it leaves out leaves the stored
    /// one alone. The evaluator's name, its tags, its id and its ARN are not modifiable by
    /// this operation — the request carries no member for them — so they stay as the create
    /// stored them.
    ///
    /// The evaluator reports `UPDATING` until the clock owes it `ACTIVE` one settle span
    /// later.
    pub fn accept_update(&mut self, requested: UpdateEvaluatorInput, now: SystemTime) {
        if let Some(description) = requested.description {
            self.description = Some(description);
        }
        if let Some(evaluator_config) = requested.evaluator_config {
            self.evaluator_config = evaluator_config;
        }
        if let Some(level) = requested.level {
            self.level = level;
        }
        if let Some(kms_key_arn) = requested.kms_key_arn {
            self.kms_key_arn = Some(kms_key_arn);
        }
        self.transient_status = EVALUATOR_STATUS_UPDATING.to_string();
        self.settled_status = EVALUATOR_STATUS_ACTIVE.to_string();
        self.settles_at = now + EVALUATOR_SETTLE_DELAY;
        self.updated_at = now;
    }

    /// Accept a deletion at `now`: the evaluator reports `DELETING` from this instant on and
    /// the clock owes its removal one settle span later.
    ///
    /// Accepted whatever the evaluator was doing — a create still settling is removed too,
    /// the resource is on its way out either way — and idempotent, as `DeleteEvaluator` is
    /// (`@idempotent`): a repeat while the deletion is still under way leaves the record and
    /// the instant it is owed alone rather than re-arming the clock.
    pub fn accept_deletion(&mut self, now: SystemTime) {
        if self.is_deleting() {
            return;
        }
        self.transient_status = EVALUATOR_STATUS_DELETING.to_string();
        self.settled_status = EVALUATOR_STATUS_DELETING.to_string();
        self.settles_at = now;
        self.removal_due_at = Some(now + EVALUATOR_SETTLE_DELAY);
        self.updated_at = now;
    }

    /// This evaluator as `CreateEvaluator`'s response envelope: every member
    /// `CreateEvaluatorResponse` declares, read off the record just written.
    pub fn create_output(&self, now: SystemTime) -> CreateEvaluatorOutput {
        CreateEvaluatorOutput {
            evaluator_arn: self.evaluator_arn.clone(),
            evaluator_id: self.evaluator_id.clone(),
            created_at: timestamp(self.created_at),
            status: self.status_at(now).to_string(),
        }
    }

    /// This evaluator as `GetEvaluator`'s response envelope — the whole configuration the
    /// create and every accepted update left on the record, the type that configuration makes
    /// it, the provider a customer-created evaluator carries, and whether an online
    /// evaluation configuration has it locked for modification.
    ///
    /// `included_data` is what the request asked to be reported: `METADATA_ONLY` withholds
    /// the evaluator's instructions and rating scale, which are the sensitive members of an
    /// LLM-as-a-Judge configuration; every other configuration carries neither, so it is
    /// reported whole either way.
    pub fn get_output(
        &self,
        now: SystemTime,
        included_data: Option<&str>,
        locked_for_modification: bool,
    ) -> GetEvaluatorOutput {
        GetEvaluatorOutput {
            evaluator_arn: self.evaluator_arn.clone(),
            evaluator_id: self.evaluator_id.clone(),
            evaluator_name: self.name.clone(),
            description: self.description.clone(),
            evaluator_config: self.reported_config(included_data),
            evaluator_type: Some(self.evaluator_type().to_string()),
            provider: Some(EVALUATOR_PROVIDER_CUSTOM.to_string()),
            level: self.level.clone(),
            status: self.status_at(now).to_string(),
            created_at: timestamp(self.created_at),
            updated_at: timestamp(self.updated_at),
            locked_for_modification: Some(locked_for_modification),
            kms_key_arn: self.kms_key_arn.clone(),
        }
    }

    /// This evaluator as `ListEvaluators` reports it: the members `EvaluatorSummary` declares,
    /// every one of them off the same record [`Self::get_output`] renders, so the listing and a
    /// read report one evaluator alike — the status included, which is the clock's and so is
    /// computed at `now` rather than frozen into the record.
    ///
    /// The summary declares no configuration member at all, so the instructions and the rating
    /// scale a read can be asked to withhold are never reported by a listing.
    pub fn summary(&self, now: SystemTime, locked_for_modification: bool) -> EvaluatorSummary {
        EvaluatorSummary {
            evaluator_arn: self.evaluator_arn.clone(),
            evaluator_id: self.evaluator_id.clone(),
            evaluator_name: self.name.clone(),
            description: self.description.clone(),
            evaluator_type: self.evaluator_type().to_string(),
            provider: Some(EVALUATOR_PROVIDER_CUSTOM.to_string()),
            level: Some(self.level.clone()),
            status: self.status_at(now).to_string(),
            created_at: timestamp(self.created_at),
            updated_at: timestamp(self.updated_at),
            locked_for_modification: Some(locked_for_modification),
            kms_key_arn: self.kms_key_arn.clone(),
        }
    }

    /// This evaluator as `UpdateEvaluator`'s response envelope — read off the record the
    /// accepted change left, with the status it now reports and the instant of that change.
    pub fn update_output(&self, now: SystemTime) -> UpdateEvaluatorOutput {
        UpdateEvaluatorOutput {
            evaluator_arn: self.evaluator_arn.clone(),
            evaluator_id: self.evaluator_id.clone(),
            updated_at: timestamp(self.updated_at),
            status: self.status_at(now).to_string(),
        }
    }

    /// This evaluator as `DeleteEvaluator`'s response envelope: the evaluator the deletion
    /// was accepted for and the status it reports from that acceptance on.
    pub fn delete_output(&self, now: SystemTime) -> DeleteEvaluatorOutput {
        DeleteEvaluatorOutput {
            evaluator_arn: self.evaluator_arn.clone(),
            evaluator_id: self.evaluator_id.clone(),
            status: self.status_at(now).to_string(),
        }
    }

    /// The configuration a read reports for `included_data`.
    ///
    /// `ALL_DATA` — the default — "returns the full evaluator including decrypted instructions
    /// and rating scale", while `METADATA_ONLY` "returns evaluator metadata and model
    /// configuration without instructions or rating scale"
    /// (`smithy_query doc shape=GetEvaluatorRequest member=includedData`).
    /// `LlmAsAJudgeEvaluatorConfig` declares both of those members required, so a withheld
    /// one is reported empty rather than left out: the model configuration beside them is
    /// reported in full, and the stored record keeps what the create persisted.
    fn reported_config(&self, included_data: Option<&str>) -> EvaluatorConfig {
        match (&self.evaluator_config, included_data) {
            (EvaluatorConfig::llmAsAJudge(config), Some(INCLUDED_DATA_METADATA_ONLY)) => {
                EvaluatorConfig::llmAsAJudge(LlmAsAJudgeEvaluatorConfig {
                    instructions: String::new(),
                    rating_scale: withheld_rating_scale(&config.rating_scale),
                    model_config: config.model_config.clone(),
                })
            }
            _ => self.evaluator_config.clone(),
        }
    }
}

/// A rating scale with its definitions withheld, keeping the `RatingScale` member the stored
/// scale is carried in: the kind of scale is metadata, the definitions on it are the data
/// `METADATA_ONLY` asks not to be returned.
fn withheld_rating_scale(scale: &RatingScale) -> RatingScale {
    match scale {
        RatingScale::Numerical(_) => RatingScale::Numerical(Vec::new()),
        RatingScale::Categorical(_) => RatingScale::Categorical(Vec::new()),
        RatingScale::multiDimensional(_) => RatingScale::multiDimensional(Vec::new()),
    }
}

impl ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState {
    /// Mint an `evaluatorId` for `name` that no stored evaluator holds: the name + `-` + 10
    /// alphanumerics, the only form of `EvaluatorId` a create of this account mints
    /// (`^[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10}$`).
    ///
    /// The stem is the name as sent: `CustomEvaluatorName` is `^[a-zA-Z][a-zA-Z0-9_]{0,47}$`,
    /// a subset of the stem that pattern admits, and its 48 characters with the 11 of the
    /// suffix land inside the id's own 111.
    pub fn mint_evaluator_id(&mut self, name: &str, at: SystemTime) -> String {
        loop {
            self.mint_counter = self.mint_counter.wrapping_add(1);
            let candidate = format!("{name}-{}", suffix_for(name, self.mint_counter, at));
            if !self.evaluators.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// The evaluator a previous request to `operation` carrying this `clientToken` produced,
    /// if the record is still held and the evaluator still exists.
    pub fn replayed_evaluator_result(
        &self,
        operation: &str,
        client_token: Option<&str>,
    ) -> Option<String> {
        let evaluator_id = self
            .evaluator_idempotency
            .get(&token_key(operation, client_token?))?;
        self.evaluators
            .contains_key(evaluator_id)
            .then(|| evaluator_id.clone())
    }

    /// Record what a `clientToken` produced for `operation`, evicting the oldest record once
    /// [`MAX_REMEMBERED_CLIENT_TOKENS`] are held, for the same reason every other
    /// `remember_*_client_token` of this store does.
    pub fn remember_evaluator_client_token(
        &mut self,
        operation: &str,
        client_token: Option<String>,
        evaluator_id: &str,
    ) {
        let Some(token) = client_token else {
            return;
        };
        remember_token(
            &mut self.evaluator_idempotency,
            &mut self.evaluator_idempotency_order,
            token_key(operation, &token),
            evaluator_id.to_string(),
        );
    }

    /// Remove every evaluator whose deletion the clock has already made due, with the name it
    /// reserved.
    ///
    /// `DeleteEvaluator` ACCEPTS the deletion (202) and the evaluator reports `DELETING`
    /// until then; the record itself goes when the span it owes passes, so a caller polling it
    /// sees `DELETING` and then the modelled 404, and the name it held is free again. The
    /// removal is owed by the CLOCK — it was due at this instant whether or not anybody called
    /// — so every operation that reads this store materialises it first, and nothing ever
    /// sleeps for it.
    pub fn expire_deleted_evaluators(&mut self, now: SystemTime) {
        let expired: Vec<String> = self
            .evaluators
            .iter()
            .filter(|(_, record)| record.removal_due_at.is_some_and(|at| now >= at))
            .map(|(id, _)| id.clone())
            .collect();
        for evaluator_id in expired {
            if let Some(record) = self.evaluators.remove(&evaluator_id) {
                self.evaluator_names.remove(&record.name);
            }
        }
    }

    /// Whether `evaluator_id` is locked for modification: whether any online evaluation
    /// configuration this account holds names it among the evaluators it evaluates with AND
    /// has its evaluation running ([`ONLINE_EVALUATION_EXECUTION_ENABLED`]) — the evaluator is
    /// in use by that evaluation, which is what the lock is about.
    ///
    /// Answered from the configuration store rather than recorded on the evaluator, so a
    /// configuration created, changed or removed after the evaluator cannot leave a stale lock
    /// behind.
    pub fn evaluator_locked_for_modification(&self, evaluator_id: &str) -> bool {
        self.online_evaluation_configs.values().any(|config| {
            config.execution_status == ONLINE_EVALUATION_EXECUTION_ENABLED
                && config.evaluators.iter().any(|reference| match reference {
                    EvaluatorReference::evaluatorId(referenced) => referenced == evaluator_id,
                })
        })
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The retrieval-instruction slice of this service's state: the record
//! `CreateRetrievalInstruction` stores and `GetRetrievalInstruction` reports, the immutable
//! numbered versions cut from it, and the projections off both.
//!
//! A retrieval instruction's DRAFT version IS the stored record: `GetRetrievalInstruction`
//! is documented to resolve `DRAFT` to "the retrieval instruction's current reviewed
//! content" and to default to it permanently, so the working draft is the record itself and
//! nothing copies it beside it. A NUMBERED version is an immutable snapshot of that reviewed
//! content, held apart, so a later change to the draft never moves one.
//!
//! The content a create or an update supplies is a CANDIDATE: both operations are
//! asynchronous ("the stored content is a candidate until content review passes, and the
//! served content does not change while the update is in flight"), so the candidate and the
//! instant its review comes due are stored on the record and the served content only becomes
//! the candidate once the clock has made that review due.
//!
//! The tags a retrieval instruction holds live on this record too, so the tagging surface
//! (`tagged_resources` beside this module) reports the tags `CreateRetrievalInstruction`
//! stored rather than a second copy of them.

use super::*;

use crate::ops::types::{
    CreateRetrievalInstructionOutput, CreateRetrievalInstructionVersionOutput,
    GetRetrievalInstructionOutput, RetrievalInstructionContent, RetrievalInstructionVersionSummary,
    UpdateRetrievalInstructionOutput,
};

/// The most retrieval instructions this store holds; past it `CreateRetrievalInstruction`
/// answers the modelled `ServiceQuotaExceededException` instead of growing.
///
/// Amazon Bedrock publishes an adjustable quota on retrieval instructions per account per
/// Region, and this emulator models neither Service Quotas nor an account's adjustments — so
/// this is the emulator's OWN bound on the store, set far above any workflow an emulator
/// serves, and it is what stops the retrieval-instruction state growing without end.
pub const RETRIEVAL_INSTRUCTION_QUOTA: usize = 1_000;

/// The most numbered versions this store holds for one retrieval instruction; past it
/// `CreateRetrievalInstructionVersion` answers the modelled `ServiceQuotaExceededException`
/// instead of growing.
///
/// The emulator's own bound, for the same reason as [`RETRIEVAL_INSTRUCTION_QUOTA`]: it is
/// what stops one retrieval instruction's version state growing without end.
pub const RETRIEVAL_INSTRUCTION_VERSION_QUOTA: usize = 1_000;

/// The highest number a retrieval instruction version can carry: the widest value the
/// modelled `RetrievalInstructionNumericalVersion` token admits (`^[1-9][0-9]{0,8}$`), so a
/// version past it could not be reported on the wire at all.
pub const MAX_RETRIEVAL_INSTRUCTION_VERSION: u32 = 999_999_999;

/// How long after a create or an update the content review it started comes due, after which
/// the candidate content is the content the retrieval instruction serves.
///
/// CHOSEN, not documented: AWS publishes no duration for the review. It is deliberately
/// non-zero so a caller that reads the retrieval instruction back immediately still observes
/// the transient `CREATING` or `UPDATING` state the modelled
/// `RetrievalInstructionLastTransitionStatus` declares — and the refusals those states carry
/// — and short enough that a client polling `GetRetrievalInstruction` converges promptly.
pub const RETRIEVAL_INSTRUCTION_REVIEW_SPAN: Duration = Duration::from_secs(3);

/// The resource-type field a retrieval instruction's ARN carries, as the modelled
/// `RetrievalInstructionArn` spells it (`…:retrieval-instruction/<id>`).
const RETRIEVAL_INSTRUCTION_ARN_RESOURCE_TYPE: &str = "retrieval-instruction";

/// Whether a retrieval instruction can be USED, as the modelled
/// `RetrievalInstructionStatus` enum names it on the wire.
///
/// Monotone, as the shape documents: `INACTIVE` to `ACTIVE` once and never back, which is
/// why nothing here moves it the other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalInstructionStatus {
    /// The content review has not passed yet, so nothing can resolve the instruction.
    Inactive,
    /// The reviewed content is served.
    Active,
}

impl RetrievalInstructionStatus {
    /// This status as the modelled `RetrievalInstructionStatus` value.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Inactive => "INACTIVE",
            Self::Active => "ACTIVE",
        }
    }
}

/// The outcome or in-progress state of the most recent create or update, as the modelled
/// `RetrievalInstructionLastTransitionStatus` enum names it on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalInstructionTransition {
    Creating,
    Updating,
    CreateSuccessful,
    UpdateSuccessful,
}

impl RetrievalInstructionTransition {
    /// This transition as the modelled `RetrievalInstructionLastTransitionStatus` value.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Creating => "CREATING",
            Self::Updating => "UPDATING",
            Self::CreateSuccessful => "CREATE_SUCCESSFUL",
            Self::UpdateSuccessful => "UPDATE_SUCCESSFUL",
        }
    }

    /// Whether a create or an update is still RUNNING, which is the state the model
    /// documents as "the operation is still running" — and the one an update, a version cut
    /// or a delete of the whole retrieval instruction is refused in.
    pub fn is_in_flight(self) -> bool {
        matches!(self, Self::Creating | Self::Updating)
    }
}

/// The content a create or an update put under review, and the instant that review comes
/// due.
///
/// Held on the record rather than applied at once because both operations are asynchronous:
/// until the clock makes the review due, the served content is still the previous one.
#[derive(Debug, Clone)]
pub struct PendingReview {
    /// The instant the CLOCK owes this review's outcome.
    pub due: SystemTime,
    /// The candidate content, which becomes the served content when the review passes.
    pub instruction: RetrievalInstructionContent,
    /// The description the same call supplied, applied together with the content.
    pub description: Option<String>,
    /// The outcome this review reports once it is due: the success of the create or of the
    /// update that started it.
    pub outcome: RetrievalInstructionTransition,
}

/// One stored retrieval instruction: the single source of truth for every operation that
/// reports its working draft.
#[derive(Debug, Clone)]
pub struct RetrievalInstructionRecord {
    /// The instruction's own identifier, as the modelled `RetrievalInstructionId`
    /// (`^[a-z0-9]{10}$`) carries it.
    pub retrieval_instruction_id: String,
    /// The ARN of the retrieval instruction, as the modelled `RetrievalInstructionArn`
    /// spells it (`…:retrieval-instruction/<id>`). A version has none of its own.
    pub arn: String,
    pub name: String,
    pub status: RetrievalInstructionStatus,
    pub last_transition_status: RetrievalInstructionTransition,
    /// The REVIEWED content this instruction serves, and `None` until the first create
    /// review passes — which is what `GetRetrievalInstruction$instruction` documents
    /// ("Absent until the first create review passes").
    pub instruction: Option<RetrievalInstructionContent>,
    /// The description that came with the reviewed content, applied with it.
    pub description: Option<String>,
    /// The customer managed KMS key the content is encrypted at rest with, fixed at create.
    pub customer_encryption_key_arn: Option<String>,
    /// The review a create or an update put in flight, and `None` while none is.
    pub pending_review: Option<PendingReview>,
    pub tags: HashMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// The highest number any version cut from this instruction has ever carried: a
    /// high-water mark, so the next cut takes the next number even if the version that held
    /// the last one has since been deleted. Zero until something cuts one.
    pub versions_cut: u32,
}

impl PendingReview {
    /// The review a CREATE puts in flight: its outcome is the create's success, which is
    /// also what first makes the instruction usable.
    pub fn of_create(
        instruction: RetrievalInstructionContent,
        description: Option<String>,
        now: SystemTime,
    ) -> Self {
        Self {
            due: now + RETRIEVAL_INSTRUCTION_REVIEW_SPAN,
            instruction,
            description,
            outcome: RetrievalInstructionTransition::CreateSuccessful,
        }
    }

    /// The review an UPDATE puts in flight: its outcome is the update's success, and it
    /// moves no status.
    pub fn of_update(
        instruction: RetrievalInstructionContent,
        description: Option<String>,
        now: SystemTime,
    ) -> Self {
        Self {
            due: now + RETRIEVAL_INSTRUCTION_REVIEW_SPAN,
            instruction,
            description,
            outcome: RetrievalInstructionTransition::UpdateSuccessful,
        }
    }
}

impl RetrievalInstructionRecord {
    /// Put the content an `UpdateRetrievalInstruction` carried under review: it replaces the
    /// served content only once the review is due, so the instruction keeps serving what it
    /// serves and reports the update in flight.
    ///
    /// An update never lowers `status`, which the operation's own contract states, so the
    /// status is left exactly as it stands.
    pub fn accept_update(
        &mut self,
        instruction: RetrievalInstructionContent,
        description: Option<String>,
        now: SystemTime,
    ) {
        self.last_transition_status = RetrievalInstructionTransition::Updating;
        self.pending_review = Some(PendingReview::of_update(instruction, description, now));
        self.updated_at = now;
    }

    /// Apply the review the CLOCK has already made due, if one is: from here on the
    /// candidate content is the content this instruction serves, and the outcome is what the
    /// transition reports.
    ///
    /// A create's review is also what first makes the instruction usable, which is the one
    /// move `RetrievalInstructionStatus` admits; an update's review leaves the status alone.
    fn materialise_due_review(&mut self, now: SystemTime) {
        let Some(review) = self.pending_review.take() else {
            return;
        };
        if now < review.due {
            self.pending_review = Some(review);
            return;
        }
        self.instruction = Some(review.instruction);
        self.description = review.description;
        self.last_transition_status = review.outcome;
        if review.outcome == RetrievalInstructionTransition::CreateSuccessful {
            self.status = RetrievalInstructionStatus::Active;
        }
        // The instruction changed when the clock made the change due, not when it was
        // noticed.
        self.updated_at = review.due;
    }

    /// This record as the `CreateRetrievalInstruction` response: the ids and the name come
    /// from the record just stored, never from the request being served.
    ///
    /// The two status members are the ones the create's own contract FIXES — `status` is
    /// documented "Always INACTIVE on this response" and `lastTransitionStatus` "Always
    /// CREATING on this response" — so this projection states the instruction as the accepted
    /// create left it rather than as it stands now, and both instants are the create's. That
    /// is what makes an `@idempotencyToken` replay answer the response the first call gave,
    /// however far the review has since got; a caller that wants the state as it stands reads
    /// it with `GetRetrievalInstruction`, which is what the member docs send it to.
    pub fn to_create_output(&self) -> CreateRetrievalInstructionOutput {
        CreateRetrievalInstructionOutput {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            name: self.name.clone(),
            status: RetrievalInstructionStatus::Inactive.as_wire().to_string(),
            last_transition_status: RetrievalInstructionTransition::Creating
                .as_wire()
                .to_string(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.created_at),
        }
    }

    /// This record as the `UpdateRetrievalInstruction` response: every member comes from the
    /// record as the update left it, never from the request being served.
    pub fn to_update_output(&self) -> UpdateRetrievalInstructionOutput {
        UpdateRetrievalInstructionOutput {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            name: self.name.clone(),
            status: self.status.as_wire().to_string(),
            last_transition_status: self.last_transition_status.as_wire().to_string(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
        }
    }

    /// This record as the `GetRetrievalInstruction` response for its DRAFT: the reviewed
    /// content it serves, which is absent while no review has passed, and the newest version
    /// that currently exists.
    ///
    /// `latest_version` is documented "Present only on a DRAFT read, and only when at least
    /// one version exists", and it is the newest EXISTING version rather than a count or the
    /// highest number ever handed out — so the caller passes in what the store holds.
    pub fn to_draft_output(&self, latest_version: Option<u32>) -> GetRetrievalInstructionOutput {
        GetRetrievalInstructionOutput {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            name: self.name.clone(),
            status: self.status.as_wire().to_string(),
            last_transition_status: self.last_transition_status.as_wire().to_string(),
            instruction: self.instruction.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
            description: self.description.clone(),
            customer_encryption_key_arn: self.customer_encryption_key_arn.clone(),
            // Reported only when the most recent create or update was REJECTED, and no
            // review this emulator runs rejects one.
            last_transition_status_reasons: None,
            version: Some(DRAFT_VERSION.to_string()),
            latest_version: latest_version.map(|version| version.to_string()),
        }
    }
}

/// One stored numbered version of a retrieval instruction: the single source of truth for
/// every operation that reports a version cut from the instruction's reviewed content.
///
/// A version is IMMUTABLE ("a version is created once, from reviewed content, and is
/// immutable"), so the content that made it up is stored here rather than read back off the
/// instruction: a later update of the draft moves the draft alone.
///
/// The version number is held as the integer it counts rather than as the wire token, so one
/// instruction's versions order by the sequence they were cut in instead of lexically, which
/// would put `10` before `9`. The modelled `RetrievalInstructionNumericalVersion` token is
/// that integer rendered.
#[derive(Debug, Clone)]
pub struct RetrievalInstructionVersionRecord {
    /// The retrieval instruction this version was cut from.
    pub retrieval_instruction_id: String,
    /// The ARN of the RETRIEVAL INSTRUCTION: "Versions do not have their own ARN".
    pub arn: String,
    pub version: u32,
    /// The name the instruction carried when this version was cut.
    pub name: String,
    /// The reviewed content this version froze.
    pub instruction: RetrievalInstructionContent,
    /// The description of this version: "Independent of the retrieval instruction's own
    /// description", so it is the one the cut supplied and nothing else.
    pub description: Option<String>,
    pub customer_encryption_key_arn: Option<String>,
    pub created_at: SystemTime,
}

impl RetrievalInstructionVersionRecord {
    /// A version cut from `instruction` as version `version` at `now`: the snapshot
    /// `CreateRetrievalInstructionVersion` stores, from the content the instruction serves.
    pub fn snapshot_of(
        instruction: &RetrievalInstructionRecord,
        reviewed: RetrievalInstructionContent,
        version: u32,
        description: Option<String>,
        now: SystemTime,
    ) -> Self {
        Self {
            retrieval_instruction_id: instruction.retrieval_instruction_id.clone(),
            arn: instruction.arn.clone(),
            version,
            name: instruction.name.clone(),
            instruction: reviewed,
            description,
            customer_encryption_key_arn: instruction.customer_encryption_key_arn.clone(),
            created_at: now,
        }
    }

    /// This record as the `CreateRetrievalInstructionVersion` response: every member comes
    /// from the snapshot just stored, never from the request being served.
    pub fn to_create_output(&self) -> CreateRetrievalInstructionVersionOutput {
        CreateRetrievalInstructionVersionOutput {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            version: self.version.to_string(),
            created_at: to_date_time(self.created_at),
            description: self.description.clone(),
        }
    }

    /// This record as the `GetRetrievalInstruction` response for the version it is: the
    /// snapshot as it was cut, reported from the store rather than read back off the
    /// instruction, so a later update of the draft never moves what a version reports.
    ///
    /// A numbered version is always `ACTIVE` and always `CREATE_SUCCESSFUL`, its content is
    /// always present, and `updatedAt` equals `createdAt` because it is immutable — all four
    /// stated by `GetRetrievalInstruction`'s own contract. `latestVersion` is a DRAFT-only
    /// member, so a version read reports none.
    pub fn to_get_output(&self) -> GetRetrievalInstructionOutput {
        GetRetrievalInstructionOutput {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            name: self.name.clone(),
            status: RetrievalInstructionStatus::Active.as_wire().to_string(),
            last_transition_status: RetrievalInstructionTransition::CreateSuccessful
                .as_wire()
                .to_string(),
            instruction: Some(self.instruction.clone()),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.created_at),
            description: self.description.clone(),
            customer_encryption_key_arn: self.customer_encryption_key_arn.clone(),
            last_transition_status_reasons: None,
            version: Some(self.version.to_string()),
            latest_version: None,
        }
    }

    /// This record as the modelled `RetrievalInstructionVersionSummary`, which is what
    /// `ListRetrievalInstructionVersions` reports: "A summary of one numbered version of a
    /// retrieval instruction, without the content."
    pub fn to_summary(&self) -> RetrievalInstructionVersionSummary {
        RetrievalInstructionVersionSummary {
            version: self.version.to_string(),
            created_at: to_date_time(self.created_at),
        }
    }
}

/// The most versions one `ListRetrievalInstructionVersions` page reports when the request
/// names no `maxResults`.
///
/// CHOSEN, not documented: the modelled `RetrievalInstructionMaxResults` publishes only
/// `range 1..` and states that "the effective upper bound is enforced service-side", so
/// nothing in the model fixes a page size. It is set to the number of versions one
/// instruction can hold ([`RETRIEVAL_INSTRUCTION_VERSION_QUOTA`]), so `maxResults` alone
/// decides how short a page is.
pub const MAX_RETRIEVAL_INSTRUCTION_VERSIONS_PER_PAGE: usize =
    RETRIEVAL_INSTRUCTION_VERSION_QUOTA;

/// Whether a `RetrievalInstructionContent` carries any content at all.
///
/// The shape is documented "Every field is optional; at least one must be present", so a
/// content object with no field set states no instruction and is a bad request rather than
/// something to store. The rule is over the shape, so every operation that takes one asks
/// this.
pub fn retrieval_instruction_content_is_present(content: &RetrievalInstructionContent) -> bool {
    content.retrieval_guidance.is_some()
        || content.persona.is_some()
        || content.answer_format.is_some()
        || content.answer_policy.is_some()
}

/// The modelled `RetrievalInstructionContent` members, in the order the model declares them:
/// the fields a content object may carry, which is what a refusal of an empty one lists.
///
/// Source: the `RetrievalInstructionContent` structure of this service's Smithy model
/// (`smithy_query(query="shape",shape="RetrievalInstructionContent")`).
pub const RETRIEVAL_INSTRUCTION_CONTENT_MEMBERS: [&str; 4] =
    ["retrievalGuidance", "persona", "answerFormat", "answerPolicy"];

/// The `ValidationException` message an operation answers when the `instruction` it was
/// given carries none of the fields that make up an instruction.
///
/// The per-member constraint envelope this service states a failed constraint in, with the
/// VALUE half dropped: `RetrievalInstructionContent` and every member of it is `@sensitive`,
/// and this service does not echo back what the model says not to disclose.
pub fn retrieval_instruction_content_empty_message() -> String {
    format!(
        "Value at 'instruction' failed to satisfy constraint: Member must carry at \
         least one of {}",
        RETRIEVAL_INSTRUCTION_CONTENT_MEMBERS.join(", ")
    )
}

/// The ARN of a retrieval instruction of this Region, as the modelled
/// `RetrievalInstructionArn` spells it (`…:retrieval-instruction/<id>`).
pub fn retrieval_instruction_arn(region: &str, retrieval_instruction_id: &str) -> String {
    ::engine::emulator_arn(
        ::service_common::bedrock::ARN_NAMESPACE,
        region,
        &format!("{RETRIEVAL_INSTRUCTION_ARN_RESOURCE_TYPE}/{retrieval_instruction_id}"),
    )
}

/// The `ResourceNotFoundException` message a retrieval-instruction operation answers when the
/// instruction the request names is not stored.
///
/// The retrieval-instruction surface states a missing resource in its OWN sentence rather than
/// the resource-type envelope the flow and prompt families answer through
/// ([`resource_not_found_message`]): it names the resource that was looked for by the
/// identifier the request carried, and it exposes no internal resource-type name. The only
/// variable part is that identifier, which the modelled `RetrievalInstructionId`
/// (`^[a-z0-9]{10}$`) has already been validated into.
pub fn retrieval_instruction_not_found_message(retrieval_instruction_id: &str) -> String {
    format!("Retrieval instruction {retrieval_instruction_id} was not found in this account.")
}

/// The `ResourceNotFoundException` message a retrieval-instruction operation answers when the
/// VERSION it was asked to resolve is not one the addressed instruction holds.
///
/// The same sentence family as [`retrieval_instruction_not_found_message`], naming BOTH the
/// version selector the request asked for and the instruction it addressed: a version the
/// instruction holds no cut under is a missing resource of its own, refused apart from a
/// missing instruction and said apart from one too, so a caller can tell "this version is
/// gone" from "the instruction is gone". Version numbers are never reused, so a number a
/// deleted version held stays missing.
pub fn retrieval_instruction_version_not_found_message(
    retrieval_instruction_id: &str,
    version: &str,
) -> String {
    format!(
        "Version {version} of retrieval instruction {retrieval_instruction_id} was not found \
         in this account."
    )
}

/// The `ConflictException` message a create answers when the name it asks for is one this
/// account's retrieval instructions already hold.
///
/// FIXED text end to end: the sentence states the scope the name is taken in and the two ways
/// out of the conflict (a different name, or the listing that finds the instruction holding
/// it), and interpolates nothing — neither the name, which `RetrievalInstructionName` marks
/// `@sensitive`, nor the identifier of the instruction already holding it.
pub fn retrieval_instruction_name_conflict_message() -> String {
    "A retrieval instruction with the requested name already exists in this account. Retry \
     with a different name, or call ListRetrievalInstructions to find the existing one."
        .to_string()
}

/// The `ConflictException` message `DeleteRetrievalInstruction` answers when the instruction
/// it was asked to delete still has versions.
///
/// The operation documents the rule ("you can do only when it has no versions; while any
/// version exists the service rejects the request with ConflictException"), and the sentence
/// states it the way this surface states its refusals: it names the instruction that blocked
/// the delete by the identifier the request carried, how many versions stand in the way, and
/// the input member that removes them. Its variable parts are that identifier and that count,
/// read from the store.
pub fn retrieval_instruction_has_versions_conflict_message(
    retrieval_instruction_id: &str,
    versions: usize,
) -> String {
    format!(
        "Retrieval instruction {retrieval_instruction_id} cannot be deleted while it has \
         versions. Delete its {versions} version first by calling DeleteRetrievalInstruction \
         with the retrievalInstructionVersion parameter, then retry the delete."
    )
}

impl ComAmazonawsBedrockagentAmazonbedrockagentbuildtimelambdaState {
    /// Mint an unused `retrievalInstructionId`. `None` when every one of [`MINT_ATTEMPTS`]
    /// draws collided.
    ///
    /// The modelled `RetrievalInstructionId` is `^[a-z0-9]{10}$` — LOWERCASE, unlike the
    /// `^[0-9a-zA-Z]{10}$` the rest of this plane's identifiers take — so the candidate this
    /// store draws (ten characters of that same alphabet) is lowered into it.
    pub fn mint_retrieval_instruction_id(&mut self, now: SystemTime) -> Option<String> {
        for _ in 0..MINT_ATTEMPTS {
            let id = self.next_id_candidate(now).to_ascii_lowercase();
            if !self.retrieval_instructions.contains_key(&id) {
                return Some(id);
            }
        }
        None
    }

    /// The retrieval instruction of this account that holds `name`, or `None` when the name
    /// is free. A create under a name one of them already holds is the modelled
    /// `ConflictException`.
    pub fn retrieval_instruction_named(&self, name: &str) -> Option<&RetrievalInstructionRecord> {
        self.retrieval_instructions
            .values()
            .find(|record| record.name == name)
    }

    /// The numbered version the modelled `RetrievalInstructionNumericalVersion` token names
    /// on this instruction, or `None` when it holds no version cut under that number.
    ///
    /// A version is identified by the pair, so one instruction never reports another's.
    pub fn retrieval_instruction_version_of(
        &self,
        retrieval_instruction_id: &str,
        version: &str,
    ) -> Option<&RetrievalInstructionVersionRecord> {
        let version = numerical_version(version)?;
        self.retrieval_instruction_versions
            .get(&(retrieval_instruction_id.to_string(), version))
    }

    /// The numbered versions this instruction currently holds.
    pub fn retrieval_instruction_version_count(&self, retrieval_instruction_id: &str) -> usize {
        self.retrieval_instruction_versions
            .values()
            .filter(|record| record.retrieval_instruction_id == retrieval_instruction_id)
            .count()
    }

    /// The NEWEST version this instruction still holds — the largest number that currently
    /// exists — which is what a DRAFT read reports as `latestVersion`, and `None` while it
    /// holds none.
    ///
    /// Because numbers are never reused, deleting versions can leave gaps, so this is read
    /// off the versions that exist rather than from the high-water mark.
    pub fn latest_retrieval_instruction_version(
        &self,
        retrieval_instruction_id: &str,
    ) -> Option<u32> {
        self.retrieval_instruction_versions
            .values()
            .filter(|record| record.retrieval_instruction_id == retrieval_instruction_id)
            .map(|record| record.version)
            .max()
    }

    /// The number `CreateRetrievalInstructionVersion` cuts this instruction's next version
    /// as: one past the highest number it has ever reached
    /// ([`RetrievalInstructionRecord::versions_cut`]), so a number a deleted version held is
    /// never handed out again and versions are numbered from 1.
    pub fn next_retrieval_instruction_version(&self, retrieval_instruction_id: &str) -> u32 {
        self.retrieval_instructions
            .get(retrieval_instruction_id)
            .map_or(1, |record| record.versions_cut.saturating_add(1))
    }

    /// Forget a retrieval instruction and the indexes that let a repeated create replay it;
    /// `None` when no instruction is stored under that id, which is the one thing that makes
    /// a delete of it a missing resource.
    ///
    /// Only an instruction with no versions reaches here (the delete refuses one that has
    /// any), so nothing of a version survives it; the tags it holds live on this record, so
    /// no tag of a removed instruction survives it either.
    pub fn remove_retrieval_instruction(
        &mut self,
        retrieval_instruction_id: &str,
    ) -> Option<RetrievalInstructionRecord> {
        let record = self.retrieval_instructions.remove(retrieval_instruction_id)?;
        self.retrieval_instruction_version_client_tokens
            .retain(|(versioned_id, _), _| versioned_id != retrieval_instruction_id);
        self.retrieval_instruction_client_tokens
            .retain(|_, id| id != retrieval_instruction_id);
        Some(record)
    }

    /// Forget the numbered version the modelled token names on this instruction, and the
    /// index that let a repeated cut replay it; `None` when it holds no version under that
    /// number, which is the one thing that makes a delete of it a missing resource.
    ///
    /// The instruction's draft and the versions cut either side of this one are left exactly
    /// as they were, and so is its numbering:
    /// [`RetrievalInstructionRecord::versions_cut`] is a high-water mark, so the next cut
    /// takes the next number rather than the one the removed version held.
    pub fn remove_retrieval_instruction_version(
        &mut self,
        retrieval_instruction_id: &str,
        version: &str,
    ) -> Option<RetrievalInstructionVersionRecord> {
        let version = numerical_version(version)?;
        let record = self
            .retrieval_instruction_versions
            .remove(&(retrieval_instruction_id.to_string(), version))?;
        self.retrieval_instruction_version_client_tokens
            .retain(|(versioned_id, _), cut| {
                versioned_id != retrieval_instruction_id || *cut != version
            });
        Some(record)
    }

    /// Apply every content review the CLOCK has already made due, across every stored
    /// retrieval instruction: part of the one pass
    /// [`Self::materialise_due_transitions`] makes, so a read and a write see the same
    /// state.
    pub(super) fn materialise_due_retrieval_instruction_reviews(&mut self, now: SystemTime) {
        for record in self.retrieval_instructions.values_mut() {
            record.materialise_due_review(now);
        }
    }

    /// One `ListRetrievalInstructionVersions` page of ONE instruction's numbered versions:
    /// the versions below `after` in listing order, at most `page_size` of them, plus the
    /// token to resume from when more remain.
    ///
    /// The order is the one the operation documents — "the numbered versions of a retrieval
    /// instruction, newest first. DRAFT is not listed" — so the instruction's own draft is
    /// no part of this listing, and an instruction holding no version reports an empty one.
    /// An unknown instruction has nothing to enumerate: the caller refuses it as a missing
    /// resource before asking.
    ///
    /// `after` is the version a previous page stopped at, as this plane's shared
    /// [`VersionCursor`] carries a numbered position; the listing is newest first, so the
    /// next page resumes BELOW it — stable even if that version has since been deleted.
    pub fn page_of_retrieval_instruction_versions(
        &self,
        retrieval_instruction_id: &str,
        after: Option<u32>,
        page_size: usize,
    ) -> (Vec<RetrievalInstructionVersionSummary>, Option<String>) {
        let mut ordered: Vec<&RetrievalInstructionVersionRecord> = self
            .retrieval_instruction_versions
            .values()
            .filter(|record| record.retrieval_instruction_id == retrieval_instruction_id)
            .filter(|record| after.is_none_or(|after| record.version < after))
            .collect();
        // Newest first: the highest version number leads the listing.
        ordered.sort_by_key(|record| ::std::cmp::Reverse(record.version));

        let page: Vec<&RetrievalInstructionVersionRecord> =
            ordered.iter().take(page_size.max(1)).copied().collect();
        let next_token = (ordered.len() > page.len())
            .then(|| {
                page.last()
                    .map(|record| VersionCursor::Numbered(record.version).token())
            })
            .flatten();
        (
            page.iter().map(|record| record.to_summary()).collect(),
            next_token,
        )
    }
}

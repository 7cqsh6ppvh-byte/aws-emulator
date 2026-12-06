// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-devopsagent-devopsagent service.
//!
//! The records here are the single home for every resource this service persists:
//! an AgentSpace (the control-plane resource `CreateAgentSpace` mints) and the
//! backlog tasks, Triggers and assets that live inside one. Handlers read and write
//! them through [`service_state`]; the `to_api` methods are the one place a record is
//! rendered into the modelled wire shape, so `Create`, `Get` and `List` cannot
//! disagree about what a stored resource looks like.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::ops::types::{
    AgentSpace, Asset, AssetContent, AssetFile, AssetFileBody, AssetFileSummary, AssetIdentity,
    AssetVersionMetadata, ChatExecution, IamAuthConfiguration, IdcAuthConfiguration,
    IdpAuthConfiguration, Recommendation, RecommendationContent, Recurrence, ReferenceOutput,
    ScheduleCondition, ScheduleSpec, Task, Trigger, TriggerCondition,
};

/// What an execution's journal holds, and how one page of it is selected: the
/// records this service writes about an execution, kept with that execution.
mod journal;

/// What a bundle an asset's content arrives as says about the asset itself.
mod bundle;

/// The assets an agent space is created holding: this service's own built-in
/// skills.
mod builtin_assets;

/// The goals one agent space holds: what a goal is, and the goal a space is
/// created with.
mod goals;

/// The tag plane: which resource an ARN names, where its tags live, and the keys
/// a caller may not set.
mod tags;

pub use bundle::*;
pub use builtin_assets::*;
pub use goals::*;
pub use journal::*;
pub use tags::*;

/// The most AgentSpaces this emulator stores for the account before
/// `CreateAgentSpace` answers its modelled `ServiceQuotaExceededException`.
///
/// The real service's AgentSpace quota is not stated in the model, so this bound is
/// CHOSEN, not cited: far above any plausible client's count, so normal use never
/// meets it, while the store a caller can grow stays bounded.
pub const MAX_AGENT_SPACES: usize = 1_000;

/// The most backlog tasks one AgentSpace holds before `CreateBacklogTask` answers
/// `ServiceQuotaExceededException`. CHOSEN for the same reason as
/// [`MAX_AGENT_SPACES`]: the model states no task quota.
pub const MAX_TASKS_PER_AGENT_SPACE: usize = 1_000;

/// The most Triggers one AgentSpace holds before `CreateTrigger` answers
/// `ServiceQuotaExceededException`. CHOSEN for the same reason as
/// [`MAX_AGENT_SPACES`]: the model states no Trigger quota.
pub const MAX_TRIGGERS_PER_AGENT_SPACE: usize = 1_000;

/// The most assets one AgentSpace holds before `CreateAsset` answers
/// `ServiceQuotaExceededException`. CHOSEN for the same reason as
/// [`MAX_AGENT_SPACES`]: the model states no asset quota.
pub const MAX_ASSETS_PER_AGENT_SPACE: usize = 1_000;

/// The most files one asset's content materialises.
///
/// CHOSEN: the model bounds the SIZE of a content bundle but not the number of
/// entries in it, so this caps how many records one archive can turn into.
pub const MAX_ASSET_FILES: usize = 1_000;

/// The most bytes of file content one asset's content may carry in total.
///
/// Cited: the model bounds every content blob and text body this service accepts —
/// `AssetZipBytes`, `AssetFileBytes` and `AssetFileText` — at `@length(max:
/// 6291456)`, so that is the largest content one request can carry. A zip bundle's
/// entries are held to the same total once decompressed, which is also what stops a
/// small archive from expanding without bound inside this process.
pub const MAX_ASSET_CONTENT_BYTES: usize = 6_291_456;

/// The version a freshly created asset, and each file created with it, carries.
///
/// `Asset$version` and `AssetFile$version` are the resource's revision counter, so
/// the first stored revision is 1 and an update mints the next one.
pub const INITIAL_ASSET_VERSION: i32 = 1;

/// How many revisions of one asset's content this service keeps readable behind the
/// revision the asset is at.
///
/// CHOSEN: the model reports an asset's revisions (`AssetVersionMetadata`) and lets a
/// read name one (`assetVersion`), but bounds neither how many an asset has nor how
/// many are kept, so this is how far back this emulator serves. Once a further
/// revision is minted the oldest retained one is dropped, which is what keeps one
/// asset's history bounded however many updates arrive.
pub const MAX_ASSET_VERSIONS_RETAINED: usize = 10;

/// What one asset type requires of an asset, and how a refusal names items of it.
///
/// `AssetType` is an open string in the model, so the metadata an asset must carry
/// is not expressed there: it belongs to the type. This table is the one place that
/// knowledge lives, so every asset operation enforces and words it the same way.
#[derive(Debug)]
pub struct AssetTypeRule {
    /// The `assetType` value this rule applies to.
    pub asset_type: &'static str,
    /// How the service names an item of this type when it refuses one.
    pub display_name: &'static str,
    /// What an item of this type IS, in one sentence: the text the catalogue of
    /// supported asset types reports for it (`AssetTypeSummary$description`, "A
    /// description of the asset type").
    ///
    /// CHOSEN wording, like the catalogue itself: the model leaves `AssetType` an
    /// open string and documents no description for any value, so each sentence
    /// states what this service's own rule for the type already says about it — how
    /// many files an item of it holds and what it is entered through.
    pub description: &'static str,
    /// The metadata fields an asset of this type must carry.
    pub required_metadata: &'static [&'static str],
    /// The metadata fields an item of this type DESCRIBES, i.e. the members the
    /// service's schema for the type defines and therefore persists.
    ///
    /// An item of a type the service models is a typed document, so only these
    /// members survive being stored: a member the schema does not define describes
    /// nothing about an item of this type and is dropped rather than kept
    /// ([`stored_asset_metadata`]).
    pub described_metadata: &'static [&'static str],
    /// Whether an item of this type is ONE file, so the asset holds exactly the
    /// file it was created with and no further file can be created in it.
    ///
    /// A type whose item is a single document (one named by its title, or by the
    /// name of the file it carries) holds one file; a type whose item is a set of
    /// files — a skill, which is an entry point beside the references it reads —
    /// holds as many as the service stores for one asset. Which of the two a type
    /// is belongs to the TYPE, which is what the refusal of a further file
    /// reports ([`asset_type_holds_one_file_message`]).
    pub holds_one_file: bool,
    /// The path an item of this type is ENTERED through, for a type whose item is
    /// a bundle: the document that describes the item and points at the files
    /// beside it ([`SKILL_BUNDLE_ENTRY_POINT`]).
    ///
    /// A type whose item is a single document is entered nowhere in particular —
    /// the one file it holds IS the item — so it names no entry point. Which path
    /// an item is entered through belongs to the TYPE, which is why a refusal that
    /// speaks about that file names the type's own item
    /// ([`asset_file_exists_message`]).
    pub bundle_entry_point: Option<&'static str>,
}

/// The asset types whose requirements this service enforces, each with the
/// metadata field an item of that type is identified by.
///
/// The model leaves `AssetType` an open string and names its values only by
/// example — `AssetType` is documented as "The type of asset (e.g. skill,
/// artifact)" — and states no metadata requirement for any of them, so what each
/// type requires is the service's own behaviour: every knowledge item of a type
/// must carry the member that type names it by, which is what a refusal of a
/// create without it reports. A type with no entry here imposes no metadata
/// requirement of its own, so a create of one is not refused for a field this
/// table does not know about.
pub const ASSET_TYPE_RULES: &[AssetTypeRule] = &[
    AssetTypeRule {
        asset_type: ASSET_TYPE_SKILL,
        display_name: "Skill knowledge",
        description: "A set of instructions an agent follows, entered through its \
                      manifest and held beside the files it references.",
        required_metadata: &["name"],
        // What a recorded create of a skill describes it with: the name the skill
        // is known by and the kinds of agent it is offered to.
        described_metadata: &["name", "agent_types"],
        holds_one_file: false,
        bundle_entry_point: Some(SKILL_BUNDLE_ENTRY_POINT),
    },
    AssetTypeRule {
        asset_type: "artifact",
        display_name: "Artifact knowledge",
        description: "A single document an agent reads, listed under the title it \
                      is known by.",
        required_metadata: &["title"],
        // What a recorded create of an artifact describes it with: the title it is
        // listed under. A description the caller sends with one is not stored.
        described_metadata: &["title"],
        holds_one_file: true,
        bundle_entry_point: None,
    },
    AssetTypeRule {
        asset_type: "attachment",
        display_name: "Attachment knowledge",
        description: "A single file attached to the work of an agent space, named \
                      by the file it carries.",
        required_metadata: &["filename"],
        // What a recorded create of an attachment describes it with: the name of
        // the file attached.
        described_metadata: &["filename"],
        holds_one_file: true,
        bundle_entry_point: None,
    },
];

/// The rule for `asset_type`, when this service enforces one for it.
pub fn asset_type_rule(asset_type: &str) -> Option<&'static AssetTypeRule> {
    ASSET_TYPE_RULES
        .iter()
        .find(|rule| rule.asset_type == asset_type)
}

/// Whether `asset_type` names an asset type this service RECOGNISES, i.e. one of
/// the types its own catalogue defines ([`ASSET_TYPE_RULES`]).
///
/// A request that SELECTS by asset type names a type out of that catalogue, so a
/// value no entry of it names selects nothing this service could report and is
/// refused ([`unrecognized_asset_type_message`]) rather than answered with an empty
/// result that would read as "no asset of that type".
pub fn is_recognized_asset_type(asset_type: &str) -> bool {
    asset_type_rule(asset_type).is_some()
}

/// The refusal message a request naming an asset type this service does not
/// recognise answers with.
///
/// The fixed text is "Unknown asset type: " and the variable part is the value the
/// request carried, read from the request itself.
pub fn unrecognized_asset_type_message(asset_type: &str) -> String {
    format!("Unknown asset type: {asset_type}")
}

/// The metadata this service PERSISTS for an asset of `asset_type`, given the
/// document the caller described it with.
///
/// An item of a type the service models is a typed document
/// ([`AssetTypeRule::described_metadata`]), so storing it keeps the members that
/// schema defines and drops every other one: a member the schema does not define
/// describes nothing about an item of that type, so a read of the asset does not
/// report it back. A type the service models no item schema for has nothing to
/// reduce the document to, so what the caller described is stored as it arrived.
///
/// The one place this reduction lives, so a create and an update cannot disagree
/// about which members an asset keeps.
pub fn stored_asset_metadata(
    metadata: ::aws_smithy_types::Document,
    asset_type: &str,
) -> ::aws_smithy_types::Document {
    let Some(rule) = asset_type_rule(asset_type) else {
        return metadata;
    };
    let ::aws_smithy_types::Document::Object(members) = metadata else {
        return metadata;
    };
    ::aws_smithy_types::Document::Object(
        members
            .into_iter()
            .filter(|(field, _)| rule.described_metadata.contains(&field.as_str()))
            .collect(),
    )
}

/// The refusal message a reused `@idempotencyToken` answers with.
///
/// Wholly FIXED text, with no variable part: the sentence states that the token
/// already stands for another request, and names nothing of either one — the token
/// is the caller's own, and what it already stands for is not disclosed by a
/// refusal of a request that was never applied. One wording for every operation
/// that takes a token, so a client reads the same refusal wherever it reuses one.
pub const CLIENT_TOKEN_REUSED_MESSAGE: &str =
    "A different request was already submitted with this clientToken.";

/// Whether an asset of `asset_type` holds exactly one file
/// ([`AssetTypeRule::holds_one_file`]).
///
/// A type this table knows nothing about bounds the files of its assets no
/// further than the service does, so nothing is refused for a limit this service
/// cannot know an open `AssetType` value has.
pub fn asset_type_holds_one_file(asset_type: &str) -> bool {
    asset_type_rule(asset_type).is_some_and(|rule| rule.holds_one_file)
}

/// The path an item of `asset_type` is entered through
/// ([`AssetTypeRule::bundle_entry_point`]), for a type whose item is a bundle.
///
/// A type this table knows nothing about has no entry point this service can know
/// about, so no path of its assets is treated as one.
pub fn asset_type_entry_point(asset_type: &str) -> Option<&'static str> {
    asset_type_rule(asset_type).and_then(|rule| rule.bundle_entry_point)
}

/// The refusal message for an asset whose metadata omits a field its type requires.
///
/// The fixed text is "<field> is required for <type> items": the field is the
/// member of `metadata` that is missing and the type is how the service names items
/// of that asset type ([`AssetTypeRule::display_name`]).
pub fn missing_metadata_field_message(field: &str, display_name: &str) -> String {
    format!("{field} is required for {display_name} items")
}

/// Whether `metadata` carries a value for `field`.
///
/// A member that is absent, null or an empty string carries no value, so it does
/// not satisfy a requirement that the field be provided.
pub fn metadata_field_is_provided(metadata: &::aws_smithy_types::Document, field: &str) -> bool {
    let ::aws_smithy_types::Document::Object(members) = metadata else {
        return false;
    };
    match members.get(field) {
        None | Some(::aws_smithy_types::Document::Null) => false,
        Some(::aws_smithy_types::Document::String(value)) => !value.is_empty(),
        Some(_) => true,
    }
}

/// How long a recorded `@idempotencyToken` replays the result of the create that
/// first used it.
///
/// Cited: `CreateAgentSpaceInput$clientToken`'s own documentation — "Client-provided
/// token to ensure request idempotency. When the same token is provided in
/// subsequent calls, the same response is returned within a 8-hour window." Past
/// the window the entry is expired and pruned, so the token map does not grow for
/// the life of the process.
pub const CLIENT_TOKEN_TTL: Duration = Duration::from_secs(8 * 60 * 60);

/// The most idempotency-token entries kept at once. CHOSEN (the model states no
/// such limit) as a hard ceiling on top of [`CLIENT_TOKEN_TTL`]: a create prunes
/// expired entries first and evicts the oldest remaining one if the cap is still
/// met, so a caller cannot grow the map without end inside one TTL window.
pub const MAX_CLIENT_TOKENS: usize = 10_000;

/// The recognised agent-space preference keys.
///
/// Source: the value set of the model's `AgentSpacePreferenceKey` enum —
/// `smithy_query(query="shape", shape="AgentSpacePreferenceKey")`. The
/// `AgentSpacePreferences` map documents that "each key must be a recognized
/// preference key; unrecognized keys are rejected", and the framework's
/// constraint walk does not validate map KEYS, so the handler enforces it.
pub const AGENT_SPACE_PREFERENCE_KEYS: &[&str] = &["elevatedActionsEnabled"];

/// The keys of `preferences` this service does not recognise, in a stable order.
///
/// `AgentSpacePreferences` documents that "each key must be a recognized preference
/// key; unrecognized keys are rejected", and the framework's constraint walk does not
/// validate map KEYS, so every operation that accepts a preference map refuses the
/// unrecognised ones itself — through this one reading of what is recognised, so a
/// create and an update cannot disagree about it.
pub fn unknown_preference_keys(preferences: &HashMap<String, bool>) -> Vec<&str> {
    let mut unknown: Vec<&str> = preferences
        .keys()
        .map(String::as_str)
        .filter(|key| !AGENT_SPACE_PREFERENCE_KEYS.contains(key))
        .collect();
    unknown.sort_unstable();
    unknown
}

/// The `AwsSourceMode` value an AgentSpace takes when its create names none: the mode
/// whose source configuration targets one account, rather than an Organization.
///
/// Source: the value set of the model's `AwsSourceMode` enum —
/// `smithy_query(query="shape", shape="AwsSourceMode")` reports `standalone` and
/// `organization` — and AWS's own behaviour, which reports the single-account mode for a
/// space created without one.
pub const AWS_SOURCE_MODE_STANDALONE: &str = "standalone";

/// The `AuthFlow` value set: the authentication flows an Operator App can have
/// enabled, each configured and reported independently of the others.
///
/// Source: the value set of the model's `AuthFlow` enum —
/// `smithy_query(query="shape", shape="AuthFlow")`.
pub const AUTH_FLOW_IAM: &str = "iam";
pub const AUTH_FLOW_IDC: &str = "idc";
pub const AUTH_FLOW_IDP: &str = "idp";

/// This service's own endpoint and ARN namespace (`aidevops`), from the model's
/// `aws.api#service` trait — `smithy_query(query="service_info")`.
pub const ARN_NAMESPACE: &str = "aidevops";

/// The prefix every goal identifier carries.
///
/// A Trigger is the schedule of one goal in its agent space, so the identifier
/// that names a Trigger IS that goal's identifier. The model constrains
/// `triggerId` no further than `ResourceId` (`^[a-zA-Z0-9_.-]+$`, 1..128), so the
/// narrower form a goal identifier takes is enforced here.
pub const GOAL_ID_PREFIX: &str = "goal-";

/// The form a goal identifier takes: [`GOAL_ID_PREFIX`] followed by a UUID.
/// Rendered into the refusal a malformed identifier gets, so the caller reads the
/// requirement it missed.
pub const GOAL_ID_PATTERN: &str =
    "^goal-[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";

/// The member a request naming a goal is validated as, as a JSON pointer: the
/// goal identifier the service resolves, whatever the wire member it arrived on is
/// called. Rendered into the refusal's message and into its
/// `ValidationExceptionField` path.
pub const GOAL_ID_PATH: &str = "/goalId";

/// Whether `value` has the form of a goal identifier, i.e. satisfies
/// [`GOAL_ID_PATTERN`].
///
/// An identifier that does not is refused as invalid rather than looked up: it
/// names no goal, so it can name no Trigger in any agent space.
pub fn is_goal_id(value: &str) -> bool {
    value.strip_prefix(GOAL_ID_PREFIX).is_some_and(is_uuid)
}

/// Whether `value` is a UUID in its canonical 8-4-4-4-12 hexadecimal form, which
/// is what [`GOAL_ID_PATTERN`] states after the prefix.
fn is_uuid(value: &str) -> bool {
    /// The hexadecimal digits each dash-separated group of a UUID carries.
    const GROUP_LENGTHS: [usize; 5] = [8, 4, 4, 4, 12];

    let mut groups = value.split('-');
    for length in GROUP_LENGTHS {
        let Some(group) = groups.next() else {
            return false;
        };
        if group.len() != length || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
    }
    groups.next().is_none()
}

/// The refusal message a member whose value fails a regular-expression constraint
/// this service enforces itself carries.
///
/// The fixed text of the class is "1 validation error detected. Value at
/// '<path>' failed to satisfy constraint: Member must satisfy regular expression
/// pattern: <pattern>" — one sentence, with no echo of the rejected value. Its
/// variable parts are the JSON-pointer path of the validated member and the
/// pattern that member must satisfy.
pub fn pattern_validation_message(path: &str, pattern: &str) -> String {
    format!(
        "1 validation error detected. Value at '{path}' failed to satisfy constraint: {}",
        pattern_constraint_message(pattern)
    )
}

/// The constraint clause a `ValidationExceptionField` carries for a member whose
/// value fails a regular-expression constraint: the same clause the message states.
pub fn pattern_constraint_message(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// The refusal message a member whose value is longer than the modelled `@length`
/// maximum carries, when this service enforces that maximum itself.
///
/// The same envelope [`pattern_validation_message`] states, over the clause the
/// length class states ([`length_constraint_message`]): one sentence, with no echo
/// of the rejected value — a value past a length bound is reported by its LENGTH,
/// which is the one thing about it a caller cannot read off the request.
pub fn length_validation_message(path: &str, length: usize, max: usize) -> String {
    format!(
        "1 validation error detected. {}",
        length_constraint_message(path, length, max)
    )
}

/// The constraint clause a `ValidationExceptionField` carries for a member whose
/// value is longer than a modelled `@length` maximum: the same clause the message
/// states.
///
/// The member is bounded on ONE side only — the models this states are
/// `@length(max: …)` with no minimum — so the requirement names that bound, the way
/// this service's boundary refusal words a one-sided bound
/// (`crate::service::validation`).
pub fn length_constraint_message(path: &str, length: usize, max: usize) -> String {
    format!(
        "Value with length {length} at '{path}' failed to satisfy constraint: \
         Member must have length less than or equal to {max}"
    )
}

/// The modelled-length violation one file body carries, when it carries one: the
/// JSON pointer of the member the body arrived in and the length that member's
/// value has.
///
/// `AssetFileBody`'s own members are bounded by the model — `AssetFileText` and
/// `AssetFileBytes` at `@length(max: 6291456)`, [`MAX_ASSET_CONTENT_BYTES`] — but a
/// member of a UNION is not reached by the constraint walk that refuses a request
/// before a handler runs, so every operation that stores a body holds it to that
/// bound itself, through this one reading of it. `@length` counts a string's
/// characters and a blob's bytes, which is what each arm measures.
///
/// `member` is the JSON pointer of the member the BODY arrived in, so the pointer
/// this answers names the union arm inside it.
pub fn body_length_violation(body: &AssetFileBody, member: &str) -> Option<(String, usize)> {
    let (arm, length) = match body {
        AssetFileBody::Text(text) => ("text", text.chars().count()),
        AssetFileBody::Bytes(bytes) => ("bytes", bytes.len()),
    };
    (length > MAX_ASSET_CONTENT_BYTES).then(|| (format!("{member}/{arm}"), length))
}

/// The modelled-length violation one `AssetContent` carries, when it carries one;
/// see [`body_length_violation`], whose bound the content's own members share
/// (`AssetZipBytes` is bounded at the same `@length(max: 6291456)`).
///
/// A source URL names content outside this emulator and carries none of it, so it
/// has no length to bound.
pub fn content_length_violation(content: &AssetContent, member: &str) -> Option<(String, usize)> {
    match content {
        AssetContent::File(file) => {
            body_length_violation(&file.body, &format!("{member}/file/body"))
        }
        AssetContent::Zip(zip) => (zip.zip_file.len() > MAX_ASSET_CONTENT_BYTES)
            .then(|| (format!("{member}/zip/zipFile"), zip.zip_file.len())),
        AssetContent::sourceUrl(_) => None,
    }
}

/// The refusal message an operation in the goal plane answers with when the
/// identifier it was given is well formed but names no goal in the agent space
/// the caller reached.
///
/// A Trigger is the schedule of a goal, so the goal is the resource actually
/// resolved and the one the refusal names. The fixed text is "Goal not found: ";
/// the identifier is taken verbatim from the request.
///
/// An operation addressed to the GOAL itself resolves the goal as its own target and
/// words its refusal after it ([`goal_resource_not_found_message`]), so the two
/// wordings belong to the two planes and neither stands in for the other.
pub fn goal_not_found_message(goal_id: &str) -> String {
    format!("Goal not found: {goal_id}")
}

/// The refusal message an operation in the backlog plane answers with when the
/// identifier it was given names no task in the agent space the caller reached.
///
/// The fixed text names the kind of resource that was resolved and the identifier
/// the request carried, taken verbatim from it; the parent space is already known
/// to the caller, so it is not repeated — the same form as
/// [`goal_not_found_message`] and [`asset_not_found_message`].
pub fn task_not_found_message(task_id: &str) -> String {
    format!("Task not found: {task_id}")
}

/// The kind of resource a backlog `taskId` is minted for, which is also the prefix
/// [`mint_id`](ComAmazonawsDevopsagentDevopsagentState::mint_id) puts in front of
/// its sequence — so it is what [`decode_task_token`] reads a pagination cursor
/// back as.
const TASK_ID_KIND: &str = "task";

/// The backlog task a pagination token this service issued over one space's tasks
/// resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a task by the identifier this service minted for
/// it, so it is read back through [`decode_minted_token`].
pub fn decode_task_token(token: &str) -> Option<String> {
    decode_minted_token(token, TASK_ID_KIND)
}

/// The UUID a minted goal identifier carries, rendered from `sequence`.
///
/// The 16 bytes are the store's monotonic sequence and its complement, so no two
/// mints agree; the version and variant bits and the `8-4-4-4-12` text form come
/// from [`service_common::uuid_from_random_bytes`], this tree's one rendering of
/// them.
fn goal_uuid(sequence: u64) -> String {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&(!sequence).to_be_bytes());
    bytes[8..].copy_from_slice(&sequence.to_be_bytes());
    ::service_common::uuid_from_random_bytes(bytes)
}

/// The prefix every recommendation identifier carries.
///
/// A recommendation is named by its own identifier, which the model constrains no
/// further than `ResourceId` (`^[a-zA-Z0-9_.-]+$`, 1..128), so the narrower form
/// the identifier takes is enforced here — the same way a goal identifier's is
/// ([`GOAL_ID_PREFIX`]).
pub const RECOMMENDATION_ID_PREFIX: &str = "rec-";

/// The form a recommendation identifier takes: [`RECOMMENDATION_ID_PREFIX`]
/// followed by a UUID. Rendered into the refusal a malformed identifier gets, so
/// the caller reads the requirement it missed.
pub const RECOMMENDATION_ID_PATTERN: &str =
    "^rec-[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";

/// The member a request naming a recommendation is validated as, as a JSON
/// pointer. Rendered into the refusal's message and into its
/// `ValidationExceptionField` path.
pub const RECOMMENDATION_ID_PATH: &str = "/recommendationId";

/// Whether `value` has the form of a recommendation identifier, i.e. satisfies
/// [`RECOMMENDATION_ID_PATTERN`].
///
/// An identifier that does not is refused as invalid rather than looked up: it
/// names no recommendation in any agent space.
pub fn is_recommendation_id(value: &str) -> bool {
    value
        .strip_prefix(RECOMMENDATION_ID_PREFIX)
        .is_some_and(is_uuid)
}

/// The refusal message a recommendation operation answers with when the identifier
/// it was given is well formed but names no recommendation in the agent space the
/// caller reached.
///
/// The same form as every other missing-resource refusal of this service
/// ([`asset_not_found_message`], [`goal_not_found_message`]): the kind of resource
/// and the identifier the request carried, taken verbatim from the request. The
/// parent space is already known to the caller, so it is not repeated.
pub fn recommendation_not_found_message(recommendation_id: &str) -> String {
    format!("Recommendation not found: {recommendation_id}")
}

/// The refusal message a recommendation read answers with when the version it names
/// is not one the recommendation has: the same form as
/// [`recommendation_not_found_message`], naming the version that was asked for.
pub fn recommendation_version_not_found_message(recommendation_id: &str, version: i64) -> String {
    format!("Recommendation not found: {recommendation_id} version {version}")
}

/// The ARN of one AgentSpace, in the partition and region the request was signed
/// for and the account the request is served in.
///
/// This service's ARN namespace is [`ARN_NAMESPACE`] and the resource type an
/// AgentSpace is named by is [`AGENT_SPACE_ARN_RESOURCE_TYPE`] — the one spelling
/// the model states (`AgentSpaceArn`'s own pattern ends
/// `:agentspace/[a-z0-9-]+$`), read from the same constant the tag plane resolves a
/// `resourceArn` against, so an ARN this service REPORTS is an ARN it accepts back
/// as input.
pub fn agent_space_arn(region: &str, agent_space_id: &str) -> String {
    let account_id = caller_account_id();
    format!(
        "arn:{ARN_PARTITION}:{ARN_NAMESPACE}:{region}:{account_id}:{AGENT_SPACE_ARN_RESOURCE_TYPE}/{agent_space_id}"
    )
}

/// The partition every ARN this emulator mints names: this emulator presents one
/// commercial-partition account, so every resource it reports lives in `aws`.
const ARN_PARTITION: &str = "aws";

/// The region a request whose SigV4 credential scope names none is served in.
pub const DEFAULT_REGION: &str = "us-east-1";

/// The longest credential-scope region field this service reads off a request.
///
/// Every region code AWS publishes is far shorter; the bound exists because the
/// field is caller-controlled, so without it one request could put a host label of
/// arbitrary size into a minted URL.
const MAX_REGION_LEN: usize = 32;

/// The region this request was signed for, or [`DEFAULT_REGION`] when it names
/// none.
///
/// Constrained to the `[a-z0-9-]` segment a region code is made of and to
/// [`MAX_REGION_LEN`], so a request signed for a nonsense region cannot mint a URL
/// that fails its own modelled pattern.
pub fn region_of(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
    ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .filter(|region| {
            !region.is_empty()
                && region.len() <= MAX_REGION_LEN
                && region
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// The AWS account whose credentials every request this emulator serves is signed
/// with, which is the account scope an AgentSpace lookup is performed in.
///
/// This emulator presents exactly one account, so the lookup scope of every request
/// is this id.
pub fn caller_account_id() -> &'static str {
    ::emulator_server::emulator_account_id()
}

/// The refusal message an operation whose target resource IS the AgentSpace
/// answers with when the `agentSpaceId` it was given names none.
///
/// A not-found refusal is worded after the resource the operation resolved: this
/// one names the resource type, the member the identifier arrived on and the
/// value itself — "AgentSpace with agentSpaceId <agentSpaceId> not found." The
/// fixed text is "AgentSpace with agentSpaceId " + " not found."; the single
/// variable part is the identifier, taken verbatim from the request, unquoted and
/// followed by the terminal period, with no account clause. The model states no
/// message text, so the wording is the service's own.
///
/// The Operator App plane resolves a resource INSIDE the space and words its own
/// missing-space refusal differently: see
/// [`operator_app_space_not_found_message`].
pub fn agent_space_not_found_message(agent_space_id: &str) -> String {
    format!("AgentSpace with agentSpaceId {agent_space_id} not found.")
}

/// The refusal message an Operator App operation answers with when the
/// `agentSpaceId` it was given names no AgentSpace in the caller's account.
///
/// The Operator App is a resource inside an AgentSpace, and the lookup that
/// resolves its parent names BOTH the identifier the request carried and the
/// account the lookup ran in, each double-quoted, so an operator can tell an
/// AgentSpace that was deleted from a lookup performed against a different
/// account than they expected. The id is taken verbatim from the request and the
/// account from the calling identity ([`caller_account_id`]).
///
/// This is NOT the wording of a refusal from an operation addressed to the
/// AgentSpace itself, which names the resource it resolved
/// ([`agent_space_not_found_message`]).
pub fn operator_app_space_not_found_message(agent_space_id: &str) -> String {
    let account_id = caller_account_id();
    format!(
        "Could not find Agent Space with provided agentSpaceId \"{agent_space_id}\" in accountId \"{account_id}\""
    )
}

/// The message a refusal of an AgentSpace the caller cannot reach carries.
///
/// An operation addressed to a resource INSIDE an AgentSpace — an asset, a
/// Trigger — authorises the caller against that space before it can know whether
/// anything inside it exists, so a space it cannot see fails closed: the refusal
/// names no identifier at all, because naming one would tell a caller which spaces
/// exist outside their authorization. The text is wholly fixed, with no variable
/// part.
pub const ACCESS_DENIED_MESSAGE: &str = "Access denied";

/// The refusal message a chat operation answers with when the `executionId` it
/// was given names no chat execution in an AgentSpace the caller can reach.
///
/// The same form as [`asset_not_found_message`]: the kind of resource the
/// operation resolved and the identifier the request carried, taken verbatim from
/// it; the parent space is already known to the caller, so it is not repeated.
pub fn chat_not_found_message(execution_id: &str) -> String {
    format!("Chat execution not found: {execution_id}")
}

/// The refusal message `UpdateChat` answers with when the chat execution it names
/// is archived and the request would change anything other than that.
///
/// Archiving hides a chat execution from the default chat list, and the only
/// change an archived one still accepts is being restored to that list, so any
/// other update conflicts with the state the chat is in. The fixed text names that
/// state and the one change that resolves it; the single variable part is the
/// identifier, taken verbatim from the request. The machine-readable half of the
/// same refusal is [`CONFLICT_REASON_CHAT_ARCHIVED`].
pub fn chat_archived_message(execution_id: &str) -> String {
    format!(
        "Chat execution {execution_id} is archived. Set archiveStatus to {CHAT_ARCHIVE_STATUS_ACTIVE} to unarchive it before updating it."
    )
}

/// The `ConflictExceptionReason` a refusal of an update to an archived chat
/// execution carries (`smithy_query(query="shape",
/// shape="ConflictExceptionReason")` — the one value the enum declares, documented
/// as "the request acted on a chat that is archived").
pub const CONFLICT_REASON_CHAT_ARCHIVED: &str = "CHAT_ARCHIVED";

/// The `ChatArchiveStatus` values, from the model's enum
/// (`smithy_query(query="shape", shape="ChatArchiveStatus")`): a chat execution is
/// in the default chat list while it is `ACTIVE`, and hidden from it once
/// `ARCHIVED`.
pub const CHAT_ARCHIVE_STATUS_ACTIVE: &str = "ACTIVE";
pub const CHAT_ARCHIVE_STATUS_ARCHIVED: &str = "ARCHIVED";

/// The most chat executions one AgentSpace holds before `CreateChat` answers
/// `ServiceQuotaExceededException`. CHOSEN for the same reason as
/// [`MAX_AGENT_SPACES`]: the model states no chat quota.
pub const MAX_CHATS_PER_AGENT_SPACE: usize = 1_000;

/// The kind of resource a chat `executionId` is minted for, which is also the
/// prefix [`mint_id`](ComAmazonawsDevopsagentDevopsagentState::mint_id) puts in
/// front of its sequence — so it is what [`decode_chat_token`] reads a pagination
/// cursor back as.
const CHAT_EXECUTION_ID_KIND: &str = "chat";

/// The chat execution a pagination token this service issued over one space's chat
/// list resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a chat execution by the identifier this service
/// minted for it, so it is read back through [`decode_minted_token`].
pub fn decode_chat_token(token: &str) -> Option<String> {
    decode_minted_token(token, CHAT_EXECUTION_ID_KIND)
}

/// The refusal message an asset operation answers with when the `assetId` it was
/// given names no asset in an AgentSpace the caller can reach, or names one at a
/// revision it does not have.
///
/// The fixed text names the kind of resource and the identifier the request
/// carried, taken verbatim from the request; the parent space is already known to
/// the caller, so it is not repeated. A read that asks for a revision the asset
/// never reached, or one no longer retained, asks for an asset that does not exist,
/// so it is refused in these same words and states no version.
///
/// A refusal of a missing asset is worded ONE way per operation, whichever lookup
/// came up empty, and this is the wording of every asset operation but the file
/// LISTING, which states its own sentence ([`ASSET_DOES_NOT_EXIST_MESSAGE`]).
pub fn asset_not_found_message(asset_id: &str) -> String {
    format!("Asset not found: {asset_id}")
}

/// The refusal message a file listing answers with when it has no asset to list the
/// files of — the `assetId` names none in the space the caller reached, or the
/// revision asked for is one the asset does not have.
///
/// Wholly FIXED text, with no variable part: a listing reports what one revision of
/// an asset holds, and an identifier that resolves to nothing — like a revision the
/// asset never reached, or one no longer retained — is no asset to list the files
/// of, which is what these words say without naming either the asset or the version
/// asked for. Both ways of coming up empty are the same missing resource, so the
/// listing states them in the same sentence rather than one of them in the wording
/// another operation uses ([`asset_not_found_message`]).
pub const ASSET_DOES_NOT_EXIST_MESSAGE: &str = "Asset does not exist";

/// The refusal message a file READ answers with when the asset holds no file at the
/// path the request names.
///
/// The fixed text is "Resource not found: " and the only variable part is the path
/// taken verbatim from the request: a file of an asset is named by its path, so the
/// path is the resource the refusal names and the asset that holds it — already
/// known to the caller — is not repeated.
pub fn asset_file_not_found_message(path: &str) -> String {
    format!("Resource not found: {path}")
}

/// The refusal message a file DELETE answers with when the asset holds no file at
/// the path the request names.
///
/// The file plane words a path it cannot act ON as the path it was given and the
/// operation it was given for: the sentence opens with the path in quotes, states
/// what is wrong with it, and closes with the operation that named it. Its only
/// variable part is the path, taken verbatim from the request; the asset is already
/// known to the caller, so it is not named.
pub fn asset_file_path_absent_message(path: &str) -> String {
    format!("Path '{path}' not found in the asset for DELETE")
}

/// The refusal message a create answers with when a value cannot name a file of
/// the asset ([`names_a_file_of_the_asset`]).
pub fn not_a_file_of_the_asset_message(path: &str) -> String {
    format!("{path} does not name a file of the asset")
}

/// The refusal message a file create answers with when an asset of a type that
/// holds one file already holds it.
///
/// How many files an asset holds is a property of its TYPE, so that is what the
/// refusal reports: the fixed text is "Assets of type '<assetType>' support only
/// one file. Use UpdateAssetFile to replace the existing file.", whose only
/// variable part is the asset's own `assetType`, read from the stored asset. It
/// names neither the asset nor the path it already holds, and it points the caller
/// at the operation that replaces a stored file.
pub fn asset_type_holds_one_file_message(asset_type: &str) -> String {
    format!(
        "Assets of type '{asset_type}' support only one file. Use UpdateAssetFile to replace the existing file."
    )
}

/// The refusal message a file create answers with when the asset already holds a
/// file at the path the request names.
///
/// The sentence states the file the request named, in quotes, that it is already
/// there, and the operation that replaces the contents of a stored file — the
/// remedy, because a create never replaces content. `on_item_type` is the asset's
/// own type when the occupied path is the file an item of that type is ENTERED
/// through ([`asset_type_entry_point`]), in which case the sentence says which item
/// the file already exists ON; otherwise it states the file alone. Its variable
/// parts are the path, taken verbatim from the request, and that type, read off the
/// stored asset: neither the asset's identifier nor the content either side holds is
/// named.
pub fn asset_file_exists_message(path: &str, on_item_type: Option<&str>) -> String {
    match on_item_type {
        Some(item) => format!(
            "File '{path}' already exists on this {item}. Use UpdateAssetFile to replace its contents."
        ),
        None => {
            format!("File '{path}' already exists. Use UpdateAssetFile to replace its contents.")
        }
    }
}

/// The refusal message an asset operation answers with when the content it would
/// store exceeds [`MAX_ASSET_CONTENT_BYTES`].
pub fn asset_content_size_exceeded_message() -> String {
    format!("The content exceeds the maximum size of {MAX_ASSET_CONTENT_BYTES} bytes for one asset")
}

/// The refusal message an asset operation answers with when one asset would hold
/// more than [`MAX_ASSET_FILES`] files.
pub fn asset_file_quota_message() -> String {
    format!("The request would exceed the maximum number of files ({MAX_ASSET_FILES}) for one asset")
}

/// The most metadata fields one stored asset holds.
///
/// CHOSEN for the same reason as [`MAX_ASSET_FILE_METADATA_FIELDS`]: the model types
/// an asset's `metadata` as an open `Document` and bounds neither its fields nor its
/// size, while an update MERGES the fields it names into the ones the asset already
/// carries, so this is what keeps the metadata of one asset from growing across
/// updates without end.
pub const MAX_ASSET_METADATA_FIELDS: usize = 100;

/// The refusal message an asset operation answers with when one asset's metadata
/// would hold more than [`MAX_ASSET_METADATA_FIELDS`] fields.
pub fn asset_metadata_quota_message() -> String {
    format!(
        "The request would exceed the maximum number of metadata fields ({MAX_ASSET_METADATA_FIELDS}) for one asset"
    )
}

/// The most metadata fields one stored asset file holds.
///
/// CHOSEN: the model types a file's `metadata` as an open `Document` and bounds
/// neither its fields nor its size, while an update MERGES the fields it names into
/// the ones the file already carries — so this is what keeps the metadata of one
/// file from growing across updates without end.
pub const MAX_ASSET_FILE_METADATA_FIELDS: usize = 100;

/// The refusal message a file operation answers with when one file's metadata would
/// hold more than [`MAX_ASSET_FILE_METADATA_FIELDS`] fields.
pub fn asset_file_metadata_quota_message() -> String {
    format!(
        "The request would exceed the maximum number of metadata fields ({MAX_ASSET_FILE_METADATA_FIELDS}) for one asset file"
    )
}

/// The longest `AssetFilePath` this service stores, from the model's own
/// `@length(min: 1, max: 512)` (`smithy_query(query="shape",
/// shape="AssetFilePath")`).
pub const MAX_ASSET_FILE_PATH_LEN: usize = 512;

/// Whether `path` names a file OF an asset: an `AssetFilePath` (the model's
/// `^[a-zA-Z0-9_./ ()-]+$` and its length bound, [`MAX_ASSET_FILE_PATH_LEN`]) that
/// is relative to the asset's own root.
///
/// The modelled pattern admits `.` and `/`, so it also admits a path that walks out
/// of the asset (`..`) or starts at a root (`/`). Such a path names no file of the
/// asset, so it is refused for a path a request names and for an entry an archive
/// carries alike.
pub fn names_a_file_of_the_asset(path: &str) -> bool {
    is_asset_file_path(path)
        && !path.starts_with('/')
        && !path.split('/').any(|segment| segment == "..")
}

/// Whether `path` is an `AssetFilePath`: the model's `^[a-zA-Z0-9_./ ()-]+$`
/// pattern and its length bound ([`MAX_ASSET_FILE_PATH_LEN`]).
///
/// The framework already refuses a modelled member that violates either, before a
/// handler runs; what needs the check here is a name an ARCHIVE carries, which
/// reaches no modelled member on the way in and so is held to the same requirement
/// as the path a request names.
fn is_asset_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_ASSET_FILE_PATH_LEN
        && path.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b' ' | b'(' | b')' | b'-')
        })
}

/// The URL operators use to reach the Operator App of one AgentSpace.
///
/// One host per AgentSpace in the region the enabling request was signed for,
/// under this service's own namespace. It satisfies `OperatorAppUrl`'s
/// `^https://[a-zA-Z0-9.-]+(/.*)?$` for every `AgentSpaceId` (`^[a-zA-Z0-9-]{1,64}$`)
/// and region [`region_of`] admits.
pub fn operator_app_url(agent_space_id: &str, region: &str) -> String {
    format!("https://{agent_space_id}.operator.{ARN_NAMESPACE}.{region}.on.aws")
}

/// The partition and account id of an IAM role ARN
/// (`arn:<partition>:iam::<account>:role/<name>`).
///
/// `RoleArn`'s modelled pattern already holds for any value that reaches a
/// handler, so this only splits what the pattern guarantees is there.
pub fn role_arn_partition_and_account(role_arn: &str) -> Option<(&str, &str)> {
    let mut fields = role_arn.split(':');
    let (Some("arn"), Some(partition), Some("iam"), Some(_), Some(account)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    (!partition.is_empty() && !account.is_empty()).then_some((partition, account))
}

/// The instance id of an AWS Identity Center instance ARN
/// (`arn:<partition>:sso:::instance/<instance id>`), or `None` when the value names
/// no IdC instance.
pub fn idc_instance_id(instance_arn: &str) -> Option<&str> {
    let mut fields = instance_arn.split(':');
    let (Some("arn"), Some(_), Some("sso"), Some(_), Some(_), Some(resource)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    let id = resource.strip_prefix("instance/")?;
    (!id.is_empty() && !id.contains('/')).then_some(id)
}

/// The ARN of the IdC application an `idc` enablement creates.
///
/// AWS Identity Center names an application
/// `arn:<partition>:sso::<account>:application/<instance id>/<application id>`: the
/// partition and account are the ones the caller's `operatorAppRoleArn` names, the
/// instance the one its `idcInstanceArn` names, and the application id comes from
/// this service's monotonic sequence, so no two enablements share one.
pub fn idc_application_arn(
    partition: &str,
    account: &str,
    instance_id: &str,
    application_id: &str,
) -> String {
    format!("arn:{partition}:sso::{account}:application/{instance_id}/{application_id}")
}

/// Convert a stored instant into the modelled `Timestamp` representation.
///
/// Every timestamp a response carries is derived from the stored instant, so two
/// reads of one resource render byte-identical values. The FORM it crosses the wire in
/// belongs to the member: one whose model declares `@timestampFormat("date-time")` is
/// written as that string at the protocol seam `crate::service` owns, and one that
/// declares no format keeps the protocol's epoch-seconds default (see
/// [`to_epoch_seconds`] for the resolution the asset plane reports it at).
pub fn to_date_time(at: SystemTime) -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from(at)
}

/// Convert a stored instant into the modelled `Timestamp` at the resolution the asset
/// plane reports one in: whole epoch seconds, as
/// [`crate::ops::types::date_time_wire`] states that form.
pub use crate::ops::types::date_time_wire::to_epoch_seconds;

/// How this service names the KIND of identity a request signed with AWS credentials
/// speaks for.
///
/// ONE value, because one kind is what the recorded responses carry: every recorded asset
/// this service attributes names `IAM role user` and no other kind
/// (`issues/things-that-now-work/20261127T212020Z-devops-agent-asset-and-assetfile-projections-omit-creator.md`
/// records the expected `creator`/`editor` of the recorded step). That follows from how
/// the plane is reached: every call on it is signed with the credentials of an IAM
/// identity, and this service operates in the caller's account through the IAM role it is
/// given to assume there (`AWSConfiguration$assumableRoleArn` — "Role ARN to be assumed by
/// AIDevOps to operate on behalf of customer"), so the user it attributes a call to is
/// that IAM role's user whichever credential presented it: the two kinds
/// [`::service_common::management_events::recorded_caller`] can tell apart from a
/// credential scope — a long-term key and a session key — are both that one identity
/// reaching the service the same way. Nothing this service serves is reachable unsigned,
/// or through an identity provider this emulator stands in for, so no other kind arises.
pub const IAM_IDENTITY_DISPLAY_NAME: &str = "IAM role user";

/// The identity a request speaks for, as an asset's attribution records it.
///
/// The `uid` names the principal the request was signed as. It is the canonical UUID text
/// of a digest of the credential the request presented, rendered through this tree's one
/// rendering of 16 opaque bytes as a UUID
/// ([`::service_common::uuid_from_random_bytes`]), so two calls by one principal
/// attribute to one uid, two principals practically never share one, and nothing of it
/// depends on when the call arrived. A request that presented no credential this emulator
/// can read an identity from speaks for the principal its own long-term credential names,
/// which is the account's ambient IAM user.
pub fn caller_identity(parts: &::http::request::Parts) -> AssetIdentity {
    let caller = ::service_common::management_events::recorded_caller(parts);
    let seed = caller
        .access_key_id
        .unwrap_or_else(::service_common::caller_principal::ambient_user_arn);
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    AssetIdentity {
        uid: ::service_common::uuid_from_random_bytes(bytes),
        display_name: IAM_IDENTITY_DISPLAY_NAME.to_string(),
    }
}

/// A persisted AgentSpace and the backlog tasks it owns.
#[derive(Debug, Clone)]
pub struct AgentSpaceRecord {
    pub agent_space_id: String,
    pub name: String,
    pub description: Option<String>,
    pub locale: Option<String>,
    pub kms_key_arn: Option<String>,
    /// Only the preferences the caller configured; an unset preference takes its
    /// documented default and is not materialised here.
    pub preferences: HashMap<String, bool>,
    pub tags: HashMap<String, String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub tasks: HashMap<String, TaskRecord>,
    /// The Triggers created in this AgentSpace, keyed by `triggerId`. Bounded by
    /// [`MAX_TRIGGERS_PER_AGENT_SPACE`].
    pub triggers: HashMap<String, TriggerRecord>,
    /// The assets created in this AgentSpace, keyed by their minted `assetId`.
    /// Bounded by [`MAX_ASSETS_PER_AGENT_SPACE`]. An asset is reachable only
    /// through its space, so deleting the space takes its assets with it.
    pub assets: HashMap<String, AssetRecord>,
    /// The recommendations this AgentSpace holds, keyed by `recommendationId`.
    /// Nothing mints one yet, so nothing grows this map;
    /// [`MAX_RECOMMENDATIONS_PER_AGENT_SPACE`] is the ceiling the path that mints
    /// one holds it to. A
    /// recommendation is reachable only through the space it belongs to, so an
    /// identifier belonging to another space is as absent as one that never
    /// existed.
    pub recommendations: HashMap<String, RecommendationRecord>,
    /// The chat executions created in this AgentSpace, keyed by their minted
    /// `executionId`. Bounded by [`MAX_CHATS_PER_AGENT_SPACE`]. A chat is
    /// reachable only through its space, so deleting the space takes its chats
    /// with it. Held in a `BTreeMap` because the identifiers are drawn from a
    /// fixed-width monotonic sequence, so their order IS creation order, which is
    /// what a page cursor names a position in.
    pub chats: BTreeMap<String, ChatRecord>,
    /// The goals this AgentSpace holds, keyed by `goalId`. A space is created
    /// holding the service's own on-call report goal and no operation of this
    /// service creates a further one, so this map is bounded by what the service
    /// itself puts in it. Held in a `BTreeMap` because the identifiers ARE the
    /// order a listing reports the goals in, which is what a page cursor names a
    /// position in.
    pub goals: BTreeMap<String, GoalRecord>,
    /// The Operator App configured for this AgentSpace, absent until an
    /// authentication flow is enabled for it.
    pub operator_app: Option<OperatorAppRecord>,
    /// Whether this AgentSpace's AWS source configuration targets one account or
    /// an Organization. Always held: a create that names no mode configures the
    /// single-account one ([`AWS_SOURCE_MODE_STANDALONE`]), which is what the
    /// service reports for such a space.
    pub aws_source_mode: String,
}

impl AgentSpaceRecord {
    /// The modelled `AgentSpace` for this record.
    pub fn to_api(&self) -> AgentSpace {
        AgentSpace {
            name: self.name.clone(),
            description: self.description.clone(),
            locale: self.locale.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
            kms_key_arn: self.kms_key_arn.clone(),
            agent_space_id: self.agent_space_id.clone(),
            preferences: (!self.preferences.is_empty()).then(|| self.preferences.clone()),
            aws_source_mode: Some(self.aws_source_mode.clone()),
        }
    }

    /// The stored tags, omitted entirely when the resource carries none.
    pub fn tags_to_api(&self) -> Option<HashMap<String, String>> {
        (!self.tags.is_empty()).then(|| self.tags.clone())
    }

    /// The Triggers of this AgentSpace in a stable order: by `triggerId`.
    ///
    /// A Trigger identifier is opaque (a goal identifier, whose body is a UUID), so
    /// this order is not creation order — the model promises none for
    /// `ListTriggers` — but it IS a total order over the Triggers the space holds
    /// that no later create or delete reshuffles, which is what lets an opaque
    /// pagination token resume at a position in it by naming the identifier it
    /// stopped after.
    pub fn triggers_ordered(&self) -> Vec<&TriggerRecord> {
        let mut ordered: Vec<&TriggerRecord> = self.triggers.values().collect();
        ordered.sort_by(|a, b| a.trigger_id.cmp(&b.trigger_id));
        ordered
    }

    /// The assets of this AgentSpace in a stable order: by `assetId`.
    ///
    /// An `assetId` is opaque ([`ASSET_ID_PREFIX`] and a UUID body), so this order is
    /// not creation order — the model promises none for `ListAssets` — but it IS a
    /// total order over the assets the space holds that no later create or delete
    /// reshuffles, which is what lets an opaque pagination token resume at a position
    /// in it by naming the identifier it stopped after.
    pub fn assets_ordered(&self) -> Vec<&AssetRecord> {
        let mut ordered: Vec<&AssetRecord> = self.assets.values().collect();
        ordered.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
        ordered
    }

    /// The goals of this AgentSpace in a stable order: by `goalId`.
    ///
    /// A goal identifier is opaque (a UUID body), so this order is not creation
    /// order — the model promises none for `ListGoals` — but it IS a total order
    /// over the goals the space holds that nothing later reshuffles, which is what
    /// lets an opaque pagination token resume at a position in it by naming the
    /// identifier it stopped after.
    pub fn goals_ordered(&self) -> Vec<&GoalRecord> {
        self.goals.values().collect()
    }

    /// Record that this AgentSpace changed at `now`.
    ///
    /// `AgentSpace$updatedAt` is "the timestamp when the resource was last updated",
    /// so every path that changes a stored space stamps it here rather than each
    /// writing its own — which is what keeps a read's `updatedAt` later than its
    /// `createdAt` exactly when something has changed the space.
    pub fn touch(&mut self, now: SystemTime) {
        self.updated_at = now;
    }
}

/// A persisted chat execution of one AgentSpace: when it was created, what it is
/// summarised as, and whether it is in the default chat list.
///
/// A chat execution is created empty — `CreateChat` carries no summary — and both
/// of the things that can change about it afterwards (`summary` and
/// `archiveStatus`) are what `UpdateChat` sets, which is why `updated_at` is held
/// beside `created_at` rather than derived from it.
#[derive(Debug, Clone)]
pub struct ChatRecord {
    pub execution_id: String,
    /// The summary of the chat execution, absent until one is set.
    pub summary: Option<String>,
    /// Whether this chat execution is in the default chat list: one of
    /// [`CHAT_ARCHIVE_STATUS_ACTIVE`] / [`CHAT_ARCHIVE_STATUS_ARCHIVED`].
    pub archive_status: String,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// What this service has recorded about this execution, oldest first. An
    /// execution's journal is reachable only through the execution it belongs to,
    /// so deleting the chat — or the space that owns it — takes its journal with
    /// it. Bounded by [`MAX_JOURNAL_RECORDS_PER_EXECUTION`].
    pub journal: ExecutionJournal,
}

impl ChatRecord {
    /// A chat execution as `CreateChat` mints it: in the default chat list, with
    /// no summary yet, created and last updated at the same instant, and nothing
    /// recorded about it yet.
    pub fn new(execution_id: String, now: SystemTime) -> Self {
        Self {
            execution_id,
            summary: None,
            archive_status: CHAT_ARCHIVE_STATUS_ACTIVE.to_string(),
            created_at: now,
            updated_at: now,
            journal: ExecutionJournal::default(),
        }
    }

    /// Whether this chat execution is hidden from the default chat list.
    pub fn is_archived(&self) -> bool {
        self.archive_status == CHAT_ARCHIVE_STATUS_ARCHIVED
    }

    /// The modelled `ChatExecution` summary this record is listed as.
    pub fn to_summary(&self) -> ChatExecution {
        ChatExecution {
            execution_id: self.execution_id.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: Some(to_date_time(self.updated_at)),
            summary: self.summary.clone(),
            archive_status: Some(self.archive_status.clone()),
        }
    }
}

/// The persisted Operator App of one AgentSpace: the URL operators reach it at,
/// and every authentication flow currently enabled on it.
///
/// The flows are independent — the model reports each one in its own output member
/// and lets a disable name a single flow — so enabling one leaves the others as
/// they were.
#[derive(Debug, Clone)]
pub struct OperatorAppRecord {
    pub operator_app_url: String,
    pub iam: Option<IamFlowRecord>,
    pub idc: Option<IdcFlowRecord>,
    pub idp: Option<IdpFlowRecord>,
}

impl OperatorAppRecord {
    /// An Operator App reachable at `operator_app_url` with no flow enabled yet.
    pub fn new(operator_app_url: String) -> Self {
        Self {
            operator_app_url,
            iam: None,
            idc: None,
            idp: None,
        }
    }

    /// Whether any authentication flow is enabled, which is what makes the
    /// Operator App reachable at all.
    pub fn is_enabled(&self) -> bool {
        self.iam.is_some() || self.idc.is_some() || self.idp.is_some()
    }

    /// The URL to report, which exists only while a flow is enabled.
    pub fn url_to_api(&self) -> Option<String> {
        self.is_enabled().then(|| self.operator_app_url.clone())
    }

    /// The modelled `IamAuthConfiguration`, when the `iam` flow is enabled.
    pub fn iam_to_api(&self) -> Option<IamAuthConfiguration> {
        self.iam.as_ref().map(IamFlowRecord::to_api)
    }

    /// The modelled `IdcAuthConfiguration`, when the `idc` flow is enabled.
    pub fn idc_to_api(&self) -> Option<IdcAuthConfiguration> {
        self.idc.as_ref().map(IdcFlowRecord::to_api)
    }

    /// The modelled `IdpAuthConfiguration`, when the `idp` flow is enabled.
    pub fn idp_to_api(&self) -> Option<IdpAuthConfiguration> {
        self.idp.as_ref().map(IdpFlowRecord::to_api)
    }
}

/// The enabled `iam` authentication flow of one Operator App.
#[derive(Debug, Clone)]
pub struct IamFlowRecord {
    pub operator_app_role_arn: String,
    pub created_at: SystemTime,
    /// Set when a later enablement reconfigured this flow; absent while the flow
    /// still holds what the first enablement stored.
    pub updated_at: Option<SystemTime>,
}

impl IamFlowRecord {
    pub fn to_api(&self) -> IamAuthConfiguration {
        IamAuthConfiguration {
            operator_app_role_arn: self.operator_app_role_arn.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: self.updated_at.map(to_date_time),
        }
    }
}

/// The enabled `idc` authentication flow of one Operator App.
#[derive(Debug, Clone)]
pub struct IdcFlowRecord {
    pub operator_app_role_arn: String,
    pub idc_instance_arn: String,
    /// The IdC application this enablement created in the named instance.
    pub idc_application_arn: Option<String>,
    pub created_at: SystemTime,
    pub updated_at: Option<SystemTime>,
}

impl IdcFlowRecord {
    pub fn to_api(&self) -> IdcAuthConfiguration {
        IdcAuthConfiguration {
            operator_app_role_arn: self.operator_app_role_arn.clone(),
            idc_instance_arn: self.idc_instance_arn.clone(),
            idc_application_arn: self.idc_application_arn.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: self.updated_at.map(to_date_time),
        }
    }
}

/// The enabled `idp` authentication flow of one Operator App.
#[derive(Clone)]
pub struct IdpFlowRecord {
    pub operator_app_role_arn: String,
    pub issuer_url: String,
    pub client_id: String,
    /// The OIDC client secret. `@sensitive` in the model and reported by no
    /// operation: it is held only so a later update can replace it.
    pub client_secret: String,
    pub provider: String,
    pub created_at: SystemTime,
    pub updated_at: Option<SystemTime>,
}

/// `Debug` is written by hand rather than derived so the client secret is never
/// rendered: this record reaches a formatter through the state struct's own
/// `Debug`, and the secret is `@sensitive` in the model.
impl ::std::fmt::Debug for IdpFlowRecord {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("IdpFlowRecord")
            .field("operator_app_role_arn", &self.operator_app_role_arn)
            .field("issuer_url", &self.issuer_url)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("provider", &self.provider)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl IdpFlowRecord {
    pub fn to_api(&self) -> IdpAuthConfiguration {
        IdpAuthConfiguration {
            issuer_url: self.issuer_url.clone(),
            client_id: self.client_id.clone(),
            operator_app_role_arn: self.operator_app_role_arn.clone(),
            provider: self.provider.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: self.updated_at.map(to_date_time),
        }
    }
}

/// A persisted backlog task.
#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub task_id: String,
    pub agent_space_id: String,
    /// The task this one is linked to, absent while it is linked to none.
    ///
    /// `Task$primaryTaskId` is "the task ID of the primary investigation this task
    /// is linked to", and nothing in this service links one task to another yet, so
    /// every stored task carries `None` here — which is what makes a listing
    /// filtered by a primary task select no task.
    pub primary_task_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub task_type: String,
    pub priority: String,
    pub status: String,
    pub reference: Option<ReferenceOutput>,
    pub execution_id: Option<String>,
    pub metadata: Option<::aws_smithy_types::Document>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub version: i32,
}

impl TaskRecord {
    /// The modelled `Task` for this record.
    pub fn to_api(&self) -> Task {
        Task {
            agent_space_id: self.agent_space_id.clone(),
            task_id: self.task_id.clone(),
            execution_id: self.execution_id.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            reference: self.reference.clone(),
            task_type: self.task_type.clone(),
            priority: self.priority.clone(),
            status: self.status.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
            version: self.version,
            support_metadata: None,
            metadata: self.metadata.clone(),
            primary_task_id: self.primary_task_id.clone(),
            status_reason: None,
            has_linked_tasks: false,
        }
    }
}

/// A persisted asset: what it is, the metadata describing it, and the files its
/// content materialised into.
///
/// The files are keyed by path in sorted order, so a read of one asset renders its
/// content in the same order however it was created.
#[derive(Debug, Clone)]
pub struct AssetRecord {
    pub asset_id: String,
    pub agent_space_id: String,
    pub asset_type: String,
    /// The metadata the CALLER described this asset with. `Asset$metadata` is
    /// required on the wire, so an asset created without any is stored with an
    /// empty set of members rather than nothing; what the SERVICE maintains in
    /// that document is added where the asset is served ([`AssetRecord::to_api`]).
    pub metadata: ::aws_smithy_types::Document,
    /// The lifecycle state of this asset, reported as the `status` member of the
    /// metadata document every read of it serves.
    pub status: String,
    pub version: i32,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// When the asset reached the revision [`Self::version`] names.
    ///
    /// A revision is created when the asset moves to it, which for the asset's
    /// first revision is the asset's own creation, so when each revision came into
    /// being is tracked per revision rather than read off the asset.
    pub version_created_at: SystemTime,
    /// The files this asset holds, by path: the content of the revision
    /// [`Self::version`] names.
    pub files: BTreeMap<String, AssetFileRecord>,
    /// Every earlier revision of this asset, by that revision's version number.
    ///
    /// A revision of an asset is a snapshot of its content, so the content a
    /// revision was read with stays readable at that version once a later one
    /// supersedes it. Bounded by [`MAX_ASSET_VERSIONS_RETAINED`].
    pub prior_versions: BTreeMap<i32, AssetRevisionRecord>,
    /// The external source the asset's content is imported from, when the create
    /// named one instead of supplying the content inline. Held so a read reports
    /// where the content comes from; nothing is fetched, because this emulator
    /// makes no outbound connections, so the import materialises no files.
    pub source_url: Option<String>,
    /// Whether this asset's content IS one file.
    ///
    /// `AssetContent` is "a single file, a zip bundle, or a source URL to import
    /// from", so an asset either holds the ONE file its content named or the SET
    /// of files a bundle or an import materialises. Which of the two an asset is,
    /// is settled by the content the create carried, so it is persisted with the
    /// asset rather than guessed at later from how many files it happens to hold.
    /// Whether the asset holds exactly one file follows from that AND from its
    /// type ([`AssetRecord::holds_one_file`]).
    pub content_is_one_file: bool,
    /// The identity that created this asset, recorded from the request that did.
    pub creator: AssetIdentity,
    /// The identity that last changed this asset, absent while nothing has changed
    /// it since it was created.
    pub editor: Option<AssetIdentity>,
}

impl AssetRecord {
    /// The modelled `Asset` for this record.
    pub fn to_api(&self) -> Asset {
        Asset {
            asset_id: self.asset_id.clone(),
            asset_type: self.asset_type.clone(),
            metadata: metadata_with_maintained(
                Some(&self.metadata),
                &[(METADATA_STATUS_FIELD, &self.status)],
            ),
            version: self.version,
            created_at: to_epoch_seconds(self.created_at),
            updated_at: to_epoch_seconds(self.updated_at),
            // Who the asset is attributed to: the identity that created it always,
            // and the identity that last changed it once anything has.
            creator: Some(self.creator.clone()),
            editor: self.editor.clone(),
        }
    }

    /// Record that `editor` changed this asset at `now`.
    ///
    /// One place for what a change to an asset records about itself, so every
    /// operation that changes one reports the same thing: the instant the asset was
    /// last changed, and the identity that changed it.
    pub fn mark_edited_by(&mut self, editor: AssetIdentity, now: SystemTime) {
        self.updated_at = now;
        self.editor = Some(editor);
    }

    /// Whether this asset holds exactly ONE file, so no further file can be
    /// created in it, and a write or a delete under a path it holds no file at
    /// lands on the file it has.
    ///
    /// Two things settle it, and both must hold: the content the create carried IS
    /// one file ([`Self::content_is_one_file`]), and the asset's TYPE is one whose
    /// item is a single document ([`asset_type_holds_one_file`]). The one reading
    /// of that, so every operation of the file plane answers the same question the
    /// same way.
    pub fn holds_one_file(&self) -> bool {
        self.content_is_one_file && asset_type_holds_one_file(&self.asset_type)
    }

    /// Whether `path` is the file this asset is ENTERED through: the entry point of
    /// an item of its type ([`asset_type_entry_point`]).
    ///
    /// Which path that is belongs to the asset's type, so this is the one reading of
    /// it: a refusal about the entry point of an item names the item itself, rather
    /// than the file alone ([`asset_file_exists_message`]).
    pub fn is_entry_point(&self, path: &str) -> bool {
        asset_type_entry_point(&self.asset_type) == Some(path)
    }

    /// The bytes of content this asset currently holds, across all of its files.
    pub fn content_bytes(&self) -> usize {
        self.files
            .values()
            .map(AssetFileRecord::content_bytes)
            .fold(0usize, |total, size| total.saturating_add(size))
    }

    /// The files this asset's content held as of `version`, or `None` when that is
    /// no revision this asset has (one it never reached, or one no longer retained
    /// — [`MAX_ASSET_VERSIONS_RETAINED`]).
    pub fn files_at(&self, version: i32) -> Option<&BTreeMap<String, AssetFileRecord>> {
        if version == self.version {
            Some(&self.files)
        } else {
            self.prior_versions
                .get(&version)
                .map(|revision| &revision.files)
        }
    }

    /// The modelled metadata of every revision this asset still has, oldest first.
    ///
    /// One entry per revision the asset holds: the earlier ones it retains, then
    /// the revision it is at. A revision's `createdAt` is the instant the asset
    /// reached it and its `updatedAt` the instant of the last change made while it
    /// was the asset's current revision — so the revision the asset is at reports
    /// the asset's own `updatedAt`, and a superseded one keeps the instant it was
    /// last changed. A revision no longer retained
    /// ([`MAX_ASSET_VERSIONS_RETAINED`]) is not reported, because nothing of it is
    /// readable any more.
    pub fn versions_to_api(&self) -> Vec<AssetVersionMetadata> {
        self.prior_versions
            .iter()
            .map(|(version, revision)| AssetVersionMetadata {
                version: *version,
                created_at: to_epoch_seconds(revision.created_at),
                updated_at: to_epoch_seconds(revision.updated_at),
            })
            .chain(::std::iter::once(AssetVersionMetadata {
                version: self.version,
                created_at: to_epoch_seconds(self.version_created_at),
                updated_at: to_epoch_seconds(self.updated_at),
            }))
            .collect()
    }

    /// Move this asset to its next revision, freezing the content it holds now as
    /// the revision it is leaving, and answer the version the asset is now at.
    ///
    /// Every file of the content belongs to the revision the asset is at —
    /// `AssetFile$version` is "the asset version this file belongs to" — so the
    /// files carried into the new revision report it, while the frozen snapshot
    /// keeps reporting the one it was read with. The oldest retained revision is
    /// dropped once the history is longer than [`MAX_ASSET_VERSIONS_RETAINED`].
    pub fn begin_next_version(&mut self, now: SystemTime) -> i32 {
        self.prior_versions.insert(
            self.version,
            AssetRevisionRecord {
                created_at: self.version_created_at,
                // The revision being left was last changed when the asset was, so
                // its `updatedAt` is the one the asset carries before this change
                // moves on to the next revision.
                updated_at: self.updated_at,
                files: self.files.clone(),
            },
        );
        while self.prior_versions.len() > MAX_ASSET_VERSIONS_RETAINED {
            let oldest = self.prior_versions.keys().next().copied();
            match oldest {
                Some(version) => {
                    self.prior_versions.remove(&version);
                }
                None => break,
            }
        }
        self.version = self.version.saturating_add(1);
        self.version_created_at = now;
        self.updated_at = now;
        for file in self.files.values_mut() {
            file.version = self.version;
        }
        self.version
    }
}

/// One superseded revision of an asset: the content it held, and when that
/// revision came into being and was last changed.
///
/// A revision is frozen once the asset moves past it, so both instants and the
/// files stay as they were for as long as the revision is retained.
#[derive(Debug, Clone)]
pub struct AssetRevisionRecord {
    /// When the asset reached this revision.
    pub created_at: SystemTime,
    /// The last change made to the asset while this was the revision it was at.
    pub updated_at: SystemTime,
    /// The files this asset's content held as of this revision, by path.
    pub files: BTreeMap<String, AssetFileRecord>,
}

/// One persisted file of an asset's content.
#[derive(Debug, Clone)]
pub struct AssetFileRecord {
    pub path: String,
    pub body: AssetFileBody,
    pub metadata: Option<::aws_smithy_types::Document>,
    pub version: i32,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
}

impl AssetFileRecord {
    /// The modelled `AssetFile` for this record.
    pub fn to_api(&self) -> AssetFile {
        AssetFile {
            path: self.path.clone(),
            content: self.body.clone(),
            metadata: self.metadata_to_api(),
            version: self.version,
            created_at: to_epoch_seconds(self.created_at),
            updated_at: to_epoch_seconds(self.updated_at),
        }
    }

    /// The modelled `AssetFileSummary` for this record: every member of
    /// [`AssetFileRecord::to_api`] except the content itself, which a listing does
    /// not carry. Rendered here so a listing and a read of one file cannot
    /// disagree about the file's path, metadata, revision or timestamps.
    pub fn to_summary(&self) -> AssetFileSummary {
        AssetFileSummary {
            path: self.path.clone(),
            metadata: self.metadata_to_api(),
            version: self.version,
            created_at: to_epoch_seconds(self.created_at),
            updated_at: to_epoch_seconds(self.updated_at),
        }
    }

    /// The metadata document served for this file: the members the caller
    /// described it with, completed with the media type of the file the service
    /// holds — the type its own PATH identifies ([`file_media_type`]) — through
    /// [`metadata_with_maintained`].
    fn metadata_to_api(&self) -> Option<::aws_smithy_types::Document> {
        Some(metadata_with_maintained(
            self.metadata.as_ref(),
            &[(
                METADATA_MIME_TYPE_FIELD,
                file_media_type(&self.path, &self.body),
            )],
        ))
    }

    /// The size of this file's content, in bytes: the bytes themselves, or the
    /// encoded length of the text.
    pub fn content_bytes(&self) -> usize {
        body_bytes(&self.body)
    }
}

/// The CONTENT of one file body as the bytes a file of that content holds: the
/// bytes themselves, or the encoding of the text.
///
/// The model types a file's content as either TEXT or BYTES, but a file IS a
/// stream of bytes whichever member it was written through, so this is the one
/// place that correspondence lives — what the bytes of a stored file are, for
/// anything that has to hand the file's content on as bytes.
pub fn body_content(body: &AssetFileBody) -> &[u8] {
    match body {
        AssetFileBody::Bytes(bytes) => bytes.as_slice(),
        AssetFileBody::Text(text) => text.as_bytes(),
    }
}

/// The size of one file body, in bytes: the bytes themselves, or the encoded length
/// of the text.
///
/// Taken off the body rather than off a stored record, so the content a request
/// carries is measured against what an asset holds before anything is persisted.
pub fn body_bytes(body: &AssetFileBody) -> usize {
    body_content(body).len()
}

/// The digest of caller content: the maintained `sha2` crate's SHA-256, hex-encoded.
///
/// What tells two bodies of content apart without keeping either, which is what the
/// digest of a request that carries content is built from
/// ([`content_fingerprint_parts`]).
pub fn content_digest(bytes: &[u8]) -> String {
    ::hex::encode(Sha256::digest(bytes))
}

/// The digest of one file body: the variant it arrived in and the digest of the
/// bytes it carries, so text and the same bytes written as bytes are told apart.
pub fn body_fingerprint(body: &AssetFileBody) -> String {
    let variant = match body {
        AssetFileBody::Text(_) => "text",
        AssetFileBody::Bytes(_) => "bytes",
    };
    format!("{variant}:{}", content_digest(body_content(body)))
}

/// What one `AssetContent` contributes to the digest of the request carrying it: the
/// variant it arrived in and everything that variant says about the content.
///
/// The one reading of that, so the asset plane's creates and updates all recognise
/// the same two requests as the same request and any other as a different one
/// ([`ClientTokenRecord::request`]). Content reaches it as the digest of its bytes,
/// and a document through this tree's one document digest, which is a function of a
/// document's VALUE rather than of the order its members arrived in.
pub fn content_fingerprint_parts(content: &AssetContent) -> Vec<String> {
    match content {
        AssetContent::File(file) => vec![
            "file".to_string(),
            file.path.clone(),
            body_fingerprint(&file.body),
            match &file.metadata {
                Some(metadata) => {
                    ::service_common::document_fingerprint::document_fingerprint(&[], metadata)
                }
                None => "no-file-metadata".to_string(),
            },
        ],
        AssetContent::Zip(zip) => vec!["zip".to_string(), content_digest(&zip.zip_file)],
        AssetContent::sourceUrl(source) => {
            vec!["source-url".to_string(), source.url.clone()]
        }
    }
}

/// Why one `AssetContent` cannot be stored as the content of an asset.
///
/// An asset's content arrives on the create and on the update alike, so what can be
/// wrong with it is decided in ONE place; each operation answers a rejection with
/// the error its own model declares for it.
#[derive(Debug)]
pub enum AssetContentRejection {
    /// The content is not something this service can store as files of an asset:
    /// the message says what is wrong with it, for a refusal naming the member the
    /// content arrived in.
    Invalid(String),
    /// The content carries more files than one asset holds ([`MAX_ASSET_FILES`]).
    TooManyFiles,
    /// The content carries more bytes than one asset holds
    /// ([`MAX_ASSET_CONTENT_BYTES`]).
    TooLarge,
}

/// Every file a zip bundle materialises, by the path it is stored at, each belonging
/// to revision `version` of the asset.
///
/// Reading the archive format is the `zip` crate's job; what this function owns is
/// the BOUNDS, because the archive is caller content: no more entries than one asset
/// holds ([`MAX_ASSET_FILES`]) and no more decompressed content than one asset
/// carries ([`MAX_ASSET_CONTENT_BYTES`]), so a small compressed stream cannot expand
/// into this process. A directory entry names no file; an entry whose name is no
/// file of the asset ([`names_a_file_of_the_asset`]) is refused rather than stored
/// under a name no read can name. `member` is the request member the bundle arrived
/// in, so a refusal of an unreadable one names it.
pub fn archive_files(
    bytes: &[u8],
    member: &str,
    version: i32,
    now: SystemTime,
) -> Result<BTreeMap<String, AssetFileRecord>, AssetContentRejection> {
    let mut archive =
        ::zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|err| {
            AssetContentRejection::Invalid(format!(
                "{member} is not a zip archive this service can read: {err}"
            ))
        })?;
    if archive.len() > MAX_ASSET_FILES {
        return Err(AssetContentRejection::TooManyFiles);
    }
    let mut files: BTreeMap<String, AssetFileRecord> = BTreeMap::new();
    let mut total = 0usize;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|err| {
            AssetContentRejection::Invalid(format!("an entry could not be read: {err}"))
        })?;
        // zip reports an entry's name as a `Result`, because a name that is not valid
        // UTF-8 can be no file path at all.
        let name = entry
            .name()
            .map_err(|err| {
                AssetContentRejection::Invalid(format!(
                    "an entry's name could not be read: {err}"
                ))
            })?
            .to_string();
        if name.ends_with('/') {
            continue;
        }
        if !names_a_file_of_the_asset(&name) {
            return Err(AssetContentRejection::Invalid(format!(
                "the entry {name} does not name a file of the asset"
            )));
        }
        // The bound is applied to what is DECOMPRESSED, one byte past the budget at
        // most: `take` is what stops a stream that claims to be small and is not.
        let budget = MAX_ASSET_CONTENT_BYTES.saturating_sub(total);
        let mut content: Vec<u8> = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(&mut entry, u64::try_from(budget).unwrap_or(u64::MAX) + 1),
            &mut content,
        )
        .map_err(|err| {
            AssetContentRejection::Invalid(format!("the entry {name} could not be read: {err}"))
        })?;
        if content.len() > budget {
            return Err(AssetContentRejection::TooLarge);
        }
        total = total.saturating_add(content.len());
        files.insert(
            name.clone(),
            AssetFileRecord {
                path: name,
                // The archive carries bytes and records nothing about how a caller
                // meant them to be read, so each entry is stored as the bytes it
                // holds rather than guessed at.
                body: AssetFileBody::Bytes(content),
                metadata: None,
                version,
                created_at: now,
                updated_at: now,
            },
        );
    }
    Ok(files)
}

/// What a document node IS, for a refusal that has to tell the caller what they
/// sent instead of a set of members.
pub fn document_kind(document: &::aws_smithy_types::Document) -> &'static str {
    match document {
        ::aws_smithy_types::Document::Object(_) => "a set of members",
        ::aws_smithy_types::Document::Array(_) => "a list",
        ::aws_smithy_types::Document::Number(_) => "a number",
        ::aws_smithy_types::Document::String(_) => "a string",
        ::aws_smithy_types::Document::Bool(_) => "a boolean",
        ::aws_smithy_types::Document::Null => "nothing",
    }
}

/// An empty set of document members: what an asset's required `metadata` holds
/// when the create named none.
pub fn empty_metadata() -> ::aws_smithy_types::Document {
    ::aws_smithy_types::Document::Object(HashMap::new())
}

/// The `status` member of an asset's metadata: the lifecycle state the service
/// keeps for the asset itself.
pub const METADATA_STATUS_FIELD: &str = "status";

/// The lifecycle state of an asset that exists and is readable.
///
/// The model leaves `Asset$metadata` an open `Document` and names no lifecycle
/// member, so this is the service's own behaviour: an asset is created ready —
/// `CreateAsset` answers with it already readable — so there is no transient state
/// to pass through and no later state but gone, which `DeleteAsset` reaches by
/// removing the asset.
pub const ASSET_STATUS_ACTIVE: &str = "ACTIVE";

/// The `mimeType` member of an asset file's metadata: the media type of the
/// content the service holds for that file.
pub const METADATA_MIME_TYPE_FIELD: &str = "mimeType";

/// The media type of one stored file's content.
///
/// A file is typed by its NAME: the media type its path's extension identifies, looked up
/// in the shared extension-to-media-type table `mime_guess` carries (the Apache/IANA
/// registry), so a file stored at a `.json` path is reported as a JSON document and one at
/// a `.md` path as markdown, whatever form its content arrived in. Neither the SYNTAX the
/// bytes happen to parse as nor the transport member they travelled in types the file: a
/// text file holding a JSON document is still named what it is named.
///
/// A path whose extension the table does not name — one with no extension at all, or one
/// whose suffix is not a registered type — identifies nothing, so the file falls back to
/// the FORM it was stored in: text is the markdown this service's assets are authored in,
/// and bytes are an opaque stream, because nothing else about them says what they are.
///
/// This is only what the service maintains for a file nobody declared a type for: a
/// media type the caller wrote into the file's own metadata document, on the create or on
/// a later update, is the file's declared type and is reported instead
/// ([`metadata_with_maintained`]).
#[must_use]
pub fn file_media_type(path: &str, body: &AssetFileBody) -> &'static str {
    if let Some(identified) = ::mime_guess::from_path(path).first_raw() {
        return identified;
    }
    match body {
        AssetFileBody::Text(_) => MEDIA_TYPE_MARKDOWN,
        AssetFileBody::Bytes(_) => MEDIA_TYPE_OCTET_STREAM,
    }
}

/// The media type of text content an asset holds.
pub const MEDIA_TYPE_MARKDOWN: &str = "text/markdown";

/// The media type of binary content an asset holds: a stream of bytes whose
/// meaning the service is told nothing about.
pub const MEDIA_TYPE_OCTET_STREAM: &str = "application/octet-stream";

/// The metadata document this service SERVES for a resource, given the document
/// the caller described it with.
///
/// A `metadata` document describes its resource, and part of that description is
/// the service's own rather than the caller's: the lifecycle state of an asset, the
/// media type of a file's content. Those members are reported alongside the ones
/// the caller described and never replace one of them, so a document a caller
/// round-trips through this service comes back carrying exactly the members they
/// wrote, plus what the service knows about the resource itself.
///
/// A described document that is not a set of members has no members to complete, so
/// it is reported as it was stored.
pub fn metadata_with_maintained(
    described: Option<&::aws_smithy_types::Document>,
    maintained: &[(&str, &str)],
) -> ::aws_smithy_types::Document {
    let mut members = match described {
        Some(::aws_smithy_types::Document::Object(described)) => described.clone(),
        Some(other) => return other.clone(),
        None => HashMap::new(),
    };
    for (field, value) in maintained {
        members
            .entry((*field).to_string())
            .or_insert_with(|| ::aws_smithy_types::Document::String((*value).to_string()));
    }
    ::aws_smithy_types::Document::Object(members)
}

/// A persisted Trigger: the schedule it fires on, the action it performs, and the
/// status it is in.
///
/// The schedule is held as the structured specification the caller supplied, when
/// they supplied one, plus the EventBridge expression the Trigger fires on — the
/// caller's own expression, or the one derived from the specification. That is
/// exactly what `ScheduleCondition` reports: "Trigger responses always use this
/// condition, include the persisted or derived expression, and also include spec
/// when the trigger was created from a structured schedule".
#[derive(Debug, Clone)]
pub struct TriggerRecord {
    pub trigger_id: String,
    pub agent_space_id: String,
    pub trigger_type: String,
    /// The EventBridge expression this Trigger fires on; always present, because
    /// a structured schedule derives one.
    pub schedule_expression: String,
    /// The structured schedule this Trigger was created from, when it was.
    pub schedule_spec: Option<ScheduleSpec>,
    pub action: ::aws_smithy_types::Document,
    pub status: String,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
}

impl TriggerRecord {
    /// The modelled `Trigger` for this record.
    pub fn to_api(&self) -> Trigger {
        Trigger {
            trigger_id: self.trigger_id.clone(),
            agent_space_id: self.agent_space_id.clone(),
            r#type: self.trigger_type.clone(),
            condition: TriggerCondition::Schedule(ScheduleCondition {
                expression: Some(self.schedule_expression.clone()),
                spec: self.schedule_spec.clone(),
            }),
            action: self.action.clone(),
            status: self.status.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
        }
    }
}

/// The most recommendations one AgentSpace holds.
///
/// CHOSEN for the same reason as [`MAX_AGENT_SPACES`]: the model states no
/// recommendation quota. No operation of this service mints a recommendation yet,
/// so this is the ceiling a path that mints one holds the space's map to —
/// answering the service's `ServiceQuotaExceededException` past it, as the task,
/// Trigger and asset planes do — which is what keeps the map a caller can grow
/// bounded.
pub const MAX_RECOMMENDATIONS_PER_AGENT_SPACE: usize = 1_000;

/// The most revisions of one recommendation this service keeps readable behind the
/// revision it is at.
///
/// CHOSEN for the same reason as [`MAX_ASSET_VERSIONS_RETAINED`], and bounding the
/// same thing: the model lets a read name a version
/// (`GetRecommendationRequest$recommendationVersion`) but bounds neither how many
/// revisions a recommendation has nor how many are kept, so this is how far back
/// this emulator serves. [`RecommendationRecord::record_revision`] drops the oldest
/// retained revision past it, which is what keeps one recommendation's history
/// bounded however many updates arrive.
pub const MAX_RECOMMENDATION_REVISIONS_RETAINED: usize = 10;

/// A persisted recommendation and every revision of it this service still serves.
///
/// What a recommendation IS stays fixed once it exists — the task that generated
/// it, the goal it was generated against and when it was created — while its
/// content, status, priority and ranking are what a revision carries, because
/// `Recommendation$version` is the resource's "version number for optimistic
/// locking" and a read may name one (`GetRecommendationRequest$recommendationVersion`
/// — "Specific version of the recommendation to retrieve. If not specified,
/// returns the latest version"). So a version stays readable once a later one
/// supersedes it, and the revisions are the one home of everything that changes.
#[derive(Debug, Clone)]
pub struct RecommendationRecord {
    pub recommendation_id: String,
    pub agent_space_id: String,
    /// The task that generated this recommendation.
    pub task_id: String,
    /// The goal it was generated against, when it was generated against one.
    pub goal_id: Option<String>,
    /// The version that goal was at when this recommendation was generated.
    pub goal_version: Option<i64>,
    pub created_at: SystemTime,
    /// The revisions of this recommendation this service still serves, by the
    /// `version` that names each. The highest is the one it is at; the earlier ones
    /// are what a read naming a version still resolves. Bounded by
    /// [`MAX_RECOMMENDATION_REVISIONS_RETAINED`], which
    /// [`RecommendationRecord::record_revision`] — the one path a revision enters a
    /// record by — holds it to.
    pub revisions: BTreeMap<i64, RecommendationRevision>,
}

/// What one revision of a recommendation holds: everything about it that a later
/// revision can change.
#[derive(Debug, Clone)]
pub struct RecommendationRevision {
    pub title: String,
    /// `RecommendationContent$summary`: the brief summary, required on the wire.
    pub summary: String,
    /// `RecommendationContent$spec`: the agent-ready specification, when the
    /// revision carries one.
    pub spec: Option<String>,
    pub status: String,
    pub priority: String,
    pub additional_context: Option<String>,
    /// Position in the ranked list, when this revision has been ranked.
    pub rank_position: Option<i32>,
    /// When this revision was last ranked, which only a ranked revision has.
    pub ranked_at: Option<SystemTime>,
    pub updated_at: SystemTime,
}

impl RecommendationRecord {
    /// Record `revision` as this recommendation's version `version`, dropping the
    /// oldest retained revision while the record holds more than
    /// [`MAX_RECOMMENDATION_REVISIONS_RETAINED`].
    ///
    /// The one path a revision enters a record by, so one recommendation's history
    /// is bounded however many updates arrive and what it drops is always the
    /// furthest back — exactly how an asset's content history is bounded
    /// ([`AssetRecord::begin_next_version`]). A read naming a dropped version
    /// resolves to no revision, which is already the not-found refusal
    /// ([`recommendation_version_not_found_message`]).
    pub fn record_revision(&mut self, version: i64, revision: RecommendationRevision) {
        self.revisions.insert(version, revision);
        while self.revisions.len() > MAX_RECOMMENDATION_REVISIONS_RETAINED {
            let oldest = match self.revisions.keys().next() {
                Some(version) => *version,
                None => break,
            };
            self.revisions.remove(&oldest);
        }
    }

    /// The version of the latest revision this recommendation has, or `None` for a
    /// record holding no revision at all.
    pub fn latest_version(&self) -> Option<i64> {
        self.revisions.keys().next_back().copied()
    }

    /// The revision `version` names, or the latest one when `version` is `None`;
    /// `None` when that is no revision this recommendation has.
    pub fn revision(&self, version: Option<i64>) -> Option<(i64, &RecommendationRevision)> {
        let version = match version {
            Some(version) => version,
            None => self.latest_version()?,
        };
        self.revisions
            .get(&version)
            .map(|revision| (version, revision))
    }

    /// The modelled `Recommendation` for one revision of this record: the revision
    /// `version` names, or the latest when it names none. `None` when the record
    /// has no such revision, which is what makes a read of an absent version a
    /// not-found rather than a different recommendation.
    pub fn to_api(&self, agent_space_arn: &str, version: Option<i64>) -> Option<Recommendation> {
        let (version, revision) = self.revision(version)?;
        Some(Recommendation {
            agent_space_arn: agent_space_arn.to_string(),
            recommendation_id: self.recommendation_id.clone(),
            task_id: self.task_id.clone(),
            goal_id: self.goal_id.clone(),
            title: revision.title.clone(),
            content: RecommendationContent {
                summary: revision.summary.clone(),
                spec: revision.spec.clone(),
            },
            status: revision.status.clone(),
            priority: revision.priority.clone(),
            goal_version: self.goal_version,
            additional_context: revision.additional_context.clone(),
            rank_position: revision.rank_position,
            ranked_at: revision.ranked_at.map(to_date_time),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(revision.updated_at),
            version,
        })
    }
}

/// The EventBridge expression a structured schedule derives.
///
/// Cited: `ScheduleCondition$expression` — "For a structured schedule response,
/// this is the expression derived by Backlog" — and `TimeRangeSchedule` — "The
/// service derives an EventBridge expression anchored at startAfter and a
/// flexible-window width from the interval to startBefore". A `cron`
/// specification already carries the expression that anchors its window, so that
/// expression IS the derived one. A `timeRange` is anchored at its `startAfter`
/// time of day, and its recurrence chooses the day fields of the six-field
/// EventBridge cron expression (minute, hour, day-of-month, month, day-of-week,
/// year), exactly one of whose two day fields is `?`.
///
/// `None` only when `startAfter` is not a time of day, which `TimeOfDay`'s own
/// `^([01]\d|2[0-3]):[0-5]\d$` pattern already rules out for any value that
/// reaches a handler.
///
/// The flexible-window WIDTH the same sentence describes — the interval from
/// `startAfter` to `startBefore` — has no output member in this model and no place
/// in a cron expression, so it is persisted as part of the specification and
/// reported back there rather than rendered into the derived expression.
pub fn derived_schedule_expression(spec: &ScheduleSpec) -> Option<String> {
    match spec {
        ScheduleSpec::Cron(cron) => Some(cron.expression.clone()),
        ScheduleSpec::timeRange(range) => {
            let (hour, minute) = time_of_day(&range.start_after)?;
            Some(match &range.recurrence {
                Recurrence::Daily(_) => format!("cron({minute} {hour} * * ? *)"),
                Recurrence::Weekly(weekly) => format!(
                    "cron({minute} {hour} ? * {} *)",
                    day_of_week_field(&weekly.day_of_week)
                ),
                Recurrence::Monthly(monthly) => {
                    format!("cron({minute} {hour} {} * ? *)", monthly.day_of_month)
                }
            })
        }
    }
}

/// The hour and minute of a `TimeOfDay` (`HH:MM`, UTC).
fn time_of_day(value: &str) -> Option<(u32, u32)> {
    let (hour, minute) = value.split_once(':')?;
    Some((hour.parse().ok()?, minute.parse().ok()?))
}

/// The day-of-week field an EventBridge cron expression names a `DayOfWeek` with:
/// the first three letters of the model's enum value
/// (`smithy_query(query="shape", shape="DayOfWeek")` — MONDAY..SUNDAY), which is
/// the three-letter day name EventBridge cron takes.
fn day_of_week_field(day_of_week: &str) -> String {
    day_of_week.chars().take(3).collect()
}

/// What one recorded idempotency token remembers: the resource the first create
/// made, the request it was first presented with (where the operation that recorded
/// it tells one request from another), and when that happened (so the entry can
/// expire).
#[derive(Debug, Clone)]
pub struct ClientTokenRecord {
    pub resource_id: String,
    /// The digest of the request this token was first presented with, absent for an
    /// operation that records the resource alone.
    ///
    /// A token identifies the REQUEST it was first presented with, so an operation
    /// that keeps this can tell a repeat of that request — which replays its first
    /// result — from any other request under an identifier that is already taken,
    /// which conflicts with what the token already names
    /// ([`CLIENT_TOKEN_REUSED_MESSAGE`]). The digest IS the record, so nothing of
    /// the request itself is kept.
    pub request: Option<String>,
    pub recorded_at: SystemTime,
}

/// Per-service state for com-amazonaws-devopsagent-devopsagent. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsDevopsagentDevopsagentState {
    /// Every AgentSpace, keyed by its minted `agentSpaceId`. Bounded by
    /// [`MAX_AGENT_SPACES`].
    pub agent_spaces: HashMap<String, AgentSpaceRecord>,
    /// `clientToken` -> the resource the first call with that token created, so an
    /// `@idempotent` create replays its first result. Entries expire after
    /// [`CLIENT_TOKEN_TTL`] and the map is capped at [`MAX_CLIENT_TOKENS`].
    pub client_tokens: HashMap<String, ClientTokenRecord>,
    /// Source of minted resource ids: one monotonic sequence per KIND of resource,
    /// keyed by the prefix that names the kind, so what numbers one kind's ids
    /// never counts another's. Monotonic within a kind, so no id is handed out
    /// twice.
    pub next_ids: BTreeMap<String, u64>,
    /// Source of this store's opaque resource identifiers; see
    /// [`OpaqueIdentifierMint`].
    pub identifiers: OpaqueIdentifierMint,
}

/// Where an opaque resource identifier comes from.
///
/// A resource whose identifier AWS mints as a bare UUID — an asset, an AgentSpace —
/// draws it HERE rather than from the store's per-kind sequences: what names one
/// resource must not carry how many resources were created before it, or the store's
/// creation order can be read off any one identifier.
pub struct OpaqueIdentifierMint {
    /// Tells the identifiers of one store from another's, so an identifier is not
    /// the ordinal of the call that asked for it. Drawn once per mint from entropy
    /// this process did not choose.
    namespace: u64,
    /// How many identifiers this mint has handed out. Never reused, which is what
    /// makes every identifier of one store different from every other.
    minted: u64,
}

/// Renders nothing of the mint's draw: what it holds is of no interest to a reader
/// of the store, and an identifier is reported through the resource that carries it.
impl ::std::fmt::Debug for OpaqueIdentifierMint {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("OpaqueIdentifierMint").finish_non_exhaustive()
    }
}

/// A mint with a fresh namespace and nothing handed out yet.
impl Default for OpaqueIdentifierMint {
    fn default() -> Self {
        Self {
            namespace: system_entropy(),
            minted: 0,
        }
    }
}

impl OpaqueIdentifierMint {
    /// The next identifier of `context`: the canonical hyphenated lowercase UUID
    /// text, over 16 bytes of this mint's own.
    ///
    /// The bytes are the SHA-256 of `context`, this mint's namespace and this draw's
    /// never-reused number, so the identifier is unique per draw (the number), is not
    /// the ordinal of the call that asked for it nor a function of anything else the
    /// store holds (the namespace, inside the digest), carries nothing the request
    /// supplied, and cannot coincide with an identifier minted for another kind of
    /// resource (the context). The UUID LAYOUT — its version and variant bits and its
    /// `8-4-4-4-12` groups — comes from [`::service_common::uuid_from_random_bytes`],
    /// this tree's one rendering of 16 opaque bytes, so it is not spelled out here.
    fn next(&mut self, context: &str) -> String {
        self.minted += 1;
        let mut digest = Sha256::new();
        digest.update(context.as_bytes());
        digest.update(self.namespace.to_be_bytes());
        digest.update(self.minted.to_be_bytes());
        let digest = digest.finalize();
        let mut bytes = [0u8; OPAQUE_ID_BYTES];
        bytes.copy_from_slice(&digest[..OPAQUE_ID_BYTES]);
        ::service_common::uuid_from_random_bytes(bytes)
    }
}

/// What an asset identifier's digest is taken over, so a draw for an asset cannot
/// coincide with a draw of the same namespace and number for anything else.
const ASSET_IDENTIFIER_CONTEXT: &str = "devopsagent/asset-identifier";

/// What an AgentSpace identifier's digest is taken over; see
/// [`ASSET_IDENTIFIER_CONTEXT`].
const AGENT_SPACE_IDENTIFIER_CONTEXT: &str = "devopsagent/agent-space-identifier";

/// What a goal identifier's digest is taken over; see [`ASSET_IDENTIFIER_CONTEXT`].
const GOAL_IDENTIFIER_CONTEXT: &str = "devopsagent/goal-identifier";

/// The bytes an opaque identifier is rendered from: a UUID's own width.
const OPAQUE_ID_BYTES: usize = 16;

/// What the asset plane's identifiers begin with: the fixed text every `assetId`
/// carries ahead of its opaque body, which is what tells an asset identifier apart
/// from the identifier of the AgentSpace that holds the asset.
pub const ASSET_ID_PREFIX: &str = "ki-";

/// The characters a minted `assetId` carries: [`ASSET_ID_PREFIX`] followed by the
/// canonical UUID text's `8-4-4-4-12` hexadecimal digits and its four hyphens.
/// Inside `ResourceId`'s published 1..128 bound, and its `^[a-zA-Z0-9_.-]+$`
/// charset, by construction — as is a minted `agentSpaceId` inside `AgentSpaceId`'s
/// `^[a-zA-Z0-9-]{1,64}$`, which carries the UUID text alone.
pub const ASSET_ID_LEN: usize = ASSET_ID_PREFIX.len() + 36;

/// 64 bits of entropy this process did not choose, telling one
/// [`OpaqueIdentifierMint`] apart from another.
///
/// `std::collections::hash_map::RandomState::new` "is initialized with random keys"
/// (its own documentation) — the system seeds them — and a fresh one per call carries
/// fresh keys, so what it yields cannot be derived from a request or from an earlier
/// draw. EMULATOR-GRADE by design: it only keeps minted identifiers from reading as a
/// counter, it is never a key, a secret or a signature, and the UNIQUENESS of a minted
/// identifier comes from the mint's own never-reused number rather than from here.
fn system_entropy() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    RandomState::new().build_hasher().finish()
}

impl ComAmazonawsDevopsagentDevopsagentState {
    /// The next value of the sequence that numbers the resources of `kind`.
    ///
    /// The one place that advances one, so every minted id — whatever form it
    /// takes — comes out of its own kind's sequence and no value of that kind is
    /// handed out twice. A kind's sequence counts nothing but that kind, so one
    /// resource's id carries no count of the resources of any other.
    fn next_sequence(&mut self, kind: &str) -> u64 {
        let next = self.next_ids.entry(kind.to_string()).or_insert(0);
        *next += 1;
        *next
    }

    /// Mint a fresh resource id of the form `<prefix>-<hex sequence>`.
    ///
    /// The sequence is the one belonging to `prefix`, monotonic within this
    /// emulator, so an id is never handed out twice. `prefix` must be alphanumeric
    /// so the result satisfies both `AgentSpaceId` (`^[a-zA-Z0-9-]{1,64}$`) and
    /// `ResourceId` (`^[a-zA-Z0-9_.-]+$`, max 128).
    pub fn mint_id(&mut self, prefix: &str) -> String {
        format!("{prefix}-{:016x}", self.next_sequence(prefix))
    }

    /// Mint a fresh `assetId`: the opaque per-asset identifier the asset plane
    /// issues, from this store's own [`OpaqueIdentifierMint`] rather than from the
    /// sequences that number the control plane's resources.
    ///
    /// The model pins no form for `Asset$assetId` beyond `ResourceId`
    /// (`^[a-zA-Z0-9_.-]+$`, 1..128), and what it promises is "the unique identifier
    /// for this asset", so the form comes from the asset plane's own behaviour: the
    /// fixed [`ASSET_ID_PREFIX`] the plane names its own resources with, followed by
    /// an opaque lowercase UUID body — no counter, and nothing of the request.
    pub fn mint_asset_id(&mut self) -> String {
        format!(
            "{ASSET_ID_PREFIX}{}",
            self.identifiers.next(ASSET_IDENTIFIER_CONTEXT)
        )
    }

    /// Mint a fresh `agentSpaceId`.
    ///
    /// AWS names an AgentSpace by a bare lowercase UUID — `AgentSpaceId` itself is
    /// permissive (`^[a-zA-Z0-9-]{1,64}$`), so the form comes from the service's own
    /// behaviour — so one is drawn from this store's [`OpaqueIdentifierMint`], which
    /// renders exactly that and hands no value out twice.
    pub fn mint_agent_space_id(&mut self) -> String {
        self.identifiers.next(AGENT_SPACE_IDENTIFIER_CONTEXT)
    }

    /// Mint a fresh goal identifier: [`GOAL_ID_PREFIX`] and an opaque UUID body, so
    /// it satisfies [`is_goal_id`] by construction.
    ///
    /// Drawn from this store's [`OpaqueIdentifierMint`] under the goal plane's own
    /// context, for the reason that mint states: what names one goal must not carry
    /// how many resources the store holds, and a draw for a goal cannot coincide
    /// with a draw for anything else.
    pub fn mint_goal_id(&mut self) -> String {
        format!(
            "{GOAL_ID_PREFIX}{}",
            self.identifiers.next(GOAL_IDENTIFIER_CONTEXT)
        )
    }

    /// Mint a fresh Trigger identifier.
    ///
    /// A Trigger is the schedule of a goal, so the identifier is a goal
    /// identifier: [`GOAL_ID_PREFIX`] and a UUID minted from the goal plane's own
    /// monotonic sequence, so it satisfies [`is_goal_id`] by construction and no
    /// two mints agree.
    pub fn mint_trigger_id(&mut self) -> String {
        format!(
            "{GOAL_ID_PREFIX}{}",
            goal_uuid(self.next_sequence(GOAL_ID_PREFIX))
        )
    }

    /// Mint a fresh chat `executionId`.
    ///
    /// Drawn from the chat plane's own monotonic sequence
    /// ([`CHAT_EXECUTION_ID_KIND`]), so no two chats of one store share an
    /// identifier and the identifiers of one space sort in creation order — which
    /// is what [`decode_chat_token`] resumes a page of the chat list at.
    pub fn mint_chat_execution_id(&mut self) -> String {
        self.mint_id(CHAT_EXECUTION_ID_KIND)
    }

    /// Mint a fresh backlog `taskId`.
    ///
    /// Drawn from the backlog plane's own monotonic sequence ([`TASK_ID_KIND`]), so
    /// no two tasks of one store share an identifier and the identifiers of one
    /// space sort in creation order — which is what [`decode_task_token`] resumes a
    /// page of the task list at.
    pub fn mint_task_id(&mut self) -> String {
        self.mint_id(TASK_ID_KIND)
    }

    /// Mint a fresh journal `recordId`.
    ///
    /// Drawn from the journal plane's own monotonic sequence
    /// ([`JOURNAL_RECORD_ID_KIND`]), so no two records of one store share an
    /// identifier and the records of one execution sort in the order they were
    /// written — which is what [`decode_journal_token`] resumes a page of a
    /// journal at.
    pub fn mint_journal_record_id(&mut self) -> String {
        self.mint_id(JOURNAL_RECORD_ID_KIND)
    }

    /// The id a previous `@idempotent` create recorded for `client_token`, when
    /// the entry is still inside [`CLIENT_TOKEN_TTL`] at `now`.
    pub fn replayed_id(&self, scope: &str, client_token: &str, now: SystemTime) -> Option<String> {
        self.replayed_token(scope, client_token, now)
            .map(|record| record.resource_id.clone())
    }

    /// What a previous `@idempotent` call recorded for `client_token`, when the
    /// entry is still inside [`CLIENT_TOKEN_TTL`] at `now`.
    ///
    /// The whole record, for an operation that tells a repeat of the request the
    /// token was first presented with from any other request under it
    /// ([`ClientTokenRecord::request`]).
    pub fn replayed_token(
        &self,
        scope: &str,
        client_token: &str,
        now: SystemTime,
    ) -> Option<&ClientTokenRecord> {
        let record = self.client_tokens.get(&token_key(scope, client_token))?;
        (now < record.recorded_at + CLIENT_TOKEN_TTL).then_some(record)
    }

    /// Record that `client_token` created `resource_id`.
    ///
    /// Prunes the entries whose TTL the clock has already run out before
    /// inserting, and evicts the oldest remaining entry while the map is still at
    /// [`MAX_CLIENT_TOKENS`], so this map is bounded however many creates arrive.
    pub fn record_client_token(
        &mut self,
        scope: &str,
        client_token: &str,
        resource_id: &str,
        now: SystemTime,
    ) {
        self.insert_client_token(scope, client_token, resource_id, None, now);
    }

    /// Record that `client_token` created `resource_id` for the request `request`
    /// digests, so a later call under that token is told apart from a repeat of it.
    pub fn record_client_token_for_request(
        &mut self,
        scope: &str,
        client_token: &str,
        resource_id: &str,
        request: &str,
        now: SystemTime,
    ) {
        self.insert_client_token(
            scope,
            client_token,
            resource_id,
            Some(request.to_string()),
            now,
        );
    }

    /// The one place an idempotency-token entry is written, so every operation that
    /// records one prunes and caps the map the same way.
    fn insert_client_token(
        &mut self,
        scope: &str,
        client_token: &str,
        resource_id: &str,
        request: Option<String>,
        now: SystemTime,
    ) {
        self.client_tokens
            .retain(|_, record| now < record.recorded_at + CLIENT_TOKEN_TTL);
        while self.client_tokens.len() >= MAX_CLIENT_TOKENS {
            let oldest = self
                .client_tokens
                .iter()
                .min_by_key(|(_, record)| record.recorded_at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.client_tokens.remove(&key);
                }
                None => break,
            }
        }
        self.client_tokens.insert(
            token_key(scope, client_token),
            ClientTokenRecord {
                resource_id: resource_id.to_string(),
                request,
                recorded_at: now,
            },
        );
    }

    /// Drop the idempotency-token entries that name any of `resource_ids`.
    ///
    /// Called when those resources are deleted: a token whose resource is gone can
    /// never replay anything, so the entry is reclaimed with the resource instead
    /// of waiting out its TTL.
    pub fn forget_client_tokens_for(&mut self, resource_ids: &[String]) {
        self.client_tokens
            .retain(|_, record| !resource_ids.contains(&record.resource_id));
    }

    /// The stored AgentSpaces in a stable order: by `agentSpaceId`.
    ///
    /// An identifier is opaque (a minted UUID), so this order is not creation order
    /// — the model promises none for `ListAgentSpaces` — but it IS a total order over
    /// the stored spaces that no later create or delete reshuffles, which is what
    /// lets an opaque pagination token resume at a position in it by naming the
    /// identifier it stopped after.
    pub fn agent_spaces_ordered(&self) -> Vec<&AgentSpaceRecord> {
        let mut ordered: Vec<&AgentSpaceRecord> = self.agent_spaces.values().collect();
        ordered.sort_by(|a, b| a.agent_space_id.cmp(&b.agent_space_id));
        ordered
    }
}

/// Idempotency tokens are scoped per create operation, so the same token used on
/// two different creates names two different resources.
fn token_key(scope: &str, client_token: &str) -> String {
    format!("{scope}#{client_token}")
}

/// The prefix every pagination token this service issues carries, so a token it
/// did not issue is rejected instead of being read as a resume point.
const PAGE_TOKEN_PREFIX: &str = "v1:";

/// The refusal message the listing of one asset's REVISIONS answers with when the
/// `nextToken` it was given is not one it issued.
///
/// Wholly FIXED text, with no variable part: it states that the token the request
/// carried cannot be read, and echoes neither the token nor the member it arrived
/// in. The asset plane words this refusal its own way — the file listing's is
/// [`INVALID_ASSET_FILE_TOKEN_MESSAGE`] and the listing of a space's assets answers
/// in these same words ([`INVALID_ASSET_TOKEN_MESSAGE`]) — while every other listing
/// of this service answers in the words [`INVALID_PAGINATION_TOKEN_MESSAGE`]
/// carries, so each is stated where it belongs rather than shared across all of them.
pub const INVALID_ASSET_VERSION_TOKEN_MESSAGE: &str =
    "The provided NextToken is invalid or corrupted.";

/// The refusal message the listing of one agent space's ASSETS answers with when the
/// `nextToken` it was given is not one it issued: the words the listing of one
/// asset's revisions answers in ([`INVALID_ASSET_VERSION_TOKEN_MESSAGE`]), stated
/// once rather than written out twice.
pub const INVALID_ASSET_TOKEN_MESSAGE: &str = INVALID_ASSET_VERSION_TOKEN_MESSAGE;

/// The refusal message the listing of the supported ASSET TYPES answers with when
/// the `nextToken` it was given is not one it issued: the words the listing of one
/// asset's FILES answers in ([`INVALID_ASSET_FILE_TOKEN_MESSAGE`]), stated once
/// rather than written out again.
pub const INVALID_ASSET_TYPE_TOKEN_MESSAGE: &str = INVALID_ASSET_FILE_TOKEN_MESSAGE;

/// The asset type a pagination token this service issued over the catalogue of
/// supported asset types resumes after, or `None` when the token is not one it
/// issued.
///
/// A cursor in that listing names an entry of the catalogue by its `assetType`
/// ([`is_recognized_asset_type`]), so a token that decodes to anything else is
/// rejected rather than read as a resume point past every supported type.
pub fn decode_asset_type_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    is_recognized_asset_type(&cursor).then_some(cursor)
}

/// The refusal message the listing of one asset's FILES answers with when the
/// `nextToken` it was given is not one it issued; see
/// [`INVALID_ASSET_VERSION_TOKEN_MESSAGE`].
pub const INVALID_ASSET_FILE_TOKEN_MESSAGE: &str = "Invalid pagination token";

/// The refusal message every OTHER listing of this service answers with when the
/// `nextToken` it was given is not one this service issued.
///
/// Wholly FIXED text, with no variable part: it is how this service words this
/// class of refusal outside the asset plane, so the token is not echoed back and no
/// member is named. The recorded refusal of a made-up token on those listings
/// carries exactly these words; the asset plane's own are recorded with the
/// words their constants above carry.
pub const INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token format";

/// The hex width of the sequence a minted id carries, which is what tells a
/// minted id from a value that merely starts with the same prefix.
const MINTED_SEQUENCE_WIDTH: usize = 16;

/// Encode an opaque pagination token that resumes AFTER `last_id`.
///
/// Opaque to the client (a version marker plus hex of the cursor), and it
/// round-trips through [`decode_next_token`].
pub fn encode_next_token(last_id: &str) -> String {
    format!("{PAGE_TOKEN_PREFIX}{}", hex::encode(last_id.as_bytes()))
}

/// The asset revision a pagination token this service issued over one asset's
/// version history resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a revision by its version number, which is what
/// makes a token that decodes to anything else a token this service did not issue
/// rather than a resume point past every revision.
pub fn decode_version_token(token: &str) -> Option<i32> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    cursor.parse().ok()
}

/// The file of an asset a pagination token this service issued over one asset's
/// files resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a file of the asset by its path, so a token that
/// decodes to anything that cannot name one ([`names_a_file_of_the_asset`]) is a
/// token this service did not issue rather than a resume point past every file.
pub fn decode_asset_file_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    names_a_file_of_the_asset(&cursor).then_some(cursor)
}

/// Whether `value` has the form of a minted `assetId`: [`ASSET_ID_PREFIX`] followed
/// by a UUID body, as [`mint_asset_id`](ComAmazonawsDevopsagentDevopsagentState::mint_asset_id)
/// renders one.
///
/// A value that does not names no asset this service minted, which is what makes a
/// pagination cursor carrying one a cursor this service never issued.
pub fn is_asset_id(value: &str) -> bool {
    value.strip_prefix(ASSET_ID_PREFIX).is_some_and(is_uuid)
}

/// The asset a pagination token this service issued over one agent space's assets
/// resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names an asset by its minted `assetId` ([`is_asset_id`]),
/// so a token that decodes to anything else is rejected rather than read as a resume
/// point past every stored asset.
pub fn decode_asset_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    is_asset_id(&cursor).then_some(cursor)
}

/// The cursor a token carries, or `None` when the token is not one this service
/// issued over the resources of `kind`.
///
/// Every listing whose cursor names a MINTED id resumes through here: the token
/// carries [`PAGE_TOKEN_PREFIX`] and the hex of the cursor, and the cursor itself
/// must be an id [`mint_id`](ComAmazonawsDevopsagentDevopsagentState::mint_id)
/// drew for that kind — so a token that decodes to anything else is rejected
/// rather than read as a resume point past every stored resource.
fn decode_minted_token(token: &str, kind: &str) -> Option<String> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    let sequence = cursor.strip_prefix(&format!("{kind}-"))?;
    let names_a_minted_id =
        sequence.len() == MINTED_SEQUENCE_WIDTH && sequence.chars().all(|c| c.is_ascii_hexdigit());
    names_a_minted_id.then_some(cursor)
}

/// The Trigger a pagination token this service issued over one agent space's
/// Triggers resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a Trigger by the identifier that names it, which
/// is a goal identifier ([`is_goal_id`]), so a token that decodes to anything else
/// is rejected rather than read as a resume point past every stored Trigger.
pub fn decode_trigger_token(token: &str) -> Option<String> {
    decode_goal_token(token)
}

/// The agent space a pagination token this service issued over the account's
/// spaces resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a space by its minted `agentSpaceId`, which is a
/// UUID, so a token that decodes to anything else is rejected rather than read as a
/// resume point past every stored space.
pub fn decode_next_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    is_uuid(&cursor).then_some(cursor)
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsDevopsagentDevopsagentState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsDevopsagentDevopsagentState>)
}

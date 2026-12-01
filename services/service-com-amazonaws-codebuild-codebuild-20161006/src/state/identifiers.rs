// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of the identifiers CodeBuild takes as plain strings.
//!
//! Most identifiers a request carries are constrained by the model — a fleet's own
//! `CreateFleetInput$name` targets `FleetName`, which carries the `@pattern` — so the
//! boundary validator refuses a malformed one before any handler runs. The batch and
//! per-sandbox operations do NOT: their identifier members target `NonEmptyString`
//! (`BatchGetFleetsInput$names`, `ListCommandExecutionsForSandboxInput$sandboxId`), so
//! the constraint walk passes anything non-empty and the rule belongs to the service.
//!
//! Each rule below is the SYNTAX question only — whether the value can name a resource
//! of that kind at all — which is what keeps the two absent-input classes apart: a
//! value that is not an identifier is refused with the modelled `InvalidInputException`
//! before any lookup, while a well-formed identifier this account holds nothing for is
//! answered from the store (an empty listing, or an entry in the not-found half of a
//! batch read).

use super::{
    is_arn, project_name_from_arn, project_name_from_resource_id, resource_from_arn,
    INVALID_BUILD_BATCH_ID_MESSAGE, INVALID_BUILD_ID_MESSAGE,
};

/// The characters a RESOURCE NAME of this service is written with, from the `@pattern`
/// the model puts on each of them — `FleetName`
/// (`^[A-Za-z0-9][A-Za-z0-9\-_]{1,127}$`) and `ProjectName`
/// (`^[A-Za-z0-9][A-Za-z0-9\-_]{1,149}$`) allow the same set and differ only in how long
/// a name may be: ASCII letters and digits, dash and underscore.
///
/// One predicate for both, so the set a refusal names ([`INVALID_FLEET_NAME_MESSAGE`],
/// [`INVALID_PROJECT_NAME_MESSAGE`]) and the set that is checked cannot drift apart.
pub fn is_supported_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '-' || character == '_'
}

/// What CodeBuild states as the reason a value handed to a fleet-addressing operation
/// cannot be a fleet name, carried by the modelled `InvalidInputException`.
///
/// Wholly fixed text — recorded behaviour, as the model states no message for the error:
/// the sentence names the character set that IS supported rather than quoting the
/// rejected value, so every malformed name is refused with the same words and a client
/// can key on them.
pub const INVALID_FLEET_NAME_MESSAGE: &str =
    "Invalid characters in fleet name. Only alphanumeric characters, dash, and underscore \
     are supported";

/// Why `identifier` cannot name a compute fleet, as the message the modelled
/// `InvalidInputException` carries — or `None` when it can.
///
/// `BatchGetFleetsInput$names` takes "the names or ARNs of the compute fleets", so an
/// identifier is one of two things: an ARN, whose own fields are checked by the resolver
/// that looks it up ([`super::ComAmazonawsCodebuildCodebuild20161006State::fleet_key`]),
/// or a fleet NAME, which has to be written with the characters a fleet name is written
/// with ([`is_supported_name_character`]). A name carrying anything else is no fleet name,
/// so there is nothing to look up and the request is refused rather than answered with
/// an empty result that would read as "this account holds no such fleet".
///
/// The CHARACTER SET is the whole of the rule stated here, because it is the whole of
/// what CodeBuild's recorded sentence for this refusal states
/// ([`INVALID_FLEET_NAME_MESSAGE`]). `FleetName`'s other two clauses — its 2..=128 length
/// and its leading character — are not refused here: a name that satisfies the character
/// set but not those simply names no fleet this account holds, which is the store's
/// answer, and nothing records CodeBuild stating this sentence for them.
pub fn fleet_identifier_violation(identifier: &str) -> Option<&'static str> {
    if is_arn(identifier) {
        return None;
    }
    (!identifier.chars().all(is_supported_name_character)).then_some(INVALID_FLEET_NAME_MESSAGE)
}

/// What CodeBuild states as the reason a value cannot be a build project name, carried by
/// the modelled `InvalidInputException`.
///
/// Wholly fixed text, under [`INVALID_FLEET_NAME_MESSAGE`]'s rule and the sibling of it
/// for the other resource this service addresses by name: the sentence names the
/// character set that IS supported, so it quotes neither the rejected value, the member
/// it came in on nor the model's pattern, and every malformed name is refused with the
/// same words.
pub const INVALID_PROJECT_NAME_MESSAGE: &str =
    "Invalid characters in project name. Only alphanumeric characters, dash, and \
     underscore are supported";

/// Why `identifier` cannot name a build project on the BATCH READ of projects, as the
/// message the modelled `InvalidInputException` carries — or `None` when it can.
///
/// `BatchGetProjectsInput$names` takes "the names or ARNs of the build projects", so an
/// identifier names a project through one of two things: this service's own project ARN,
/// which names it through the ARN's RESOURCE NAME, or a project NAME itself. Either way
/// the name has to be written with the characters a project name is written with
/// ([`is_supported_name_character`]) — the ARN's own punctuation is not part of the name
/// it carries, and a name that cannot be written as one is no more a project name for
/// arriving inside an ARN. A name carrying anything else is no project name, so there is
/// nothing to look up and the request is refused rather than answered with a not-found
/// entry that would read as "this account holds no such project".
///
/// A value that is an ARN of something ELSE — another service, another resource kind of
/// this one, a project ARN carrying no resource name — names a project through no ARN, so
/// it is the NAME it is, punctuation and all, and an ARN's separators are not characters a
/// project name is written with. That is the reading `super::ProjectReference` already
/// takes of such a value (it resolves on the value itself), so the two agree on what the
/// name is; this rule decides whether that name can be one at all.
///
/// The BATCH READ is the one project-addressing operation that applies this, because it
/// is the one whose refusal is recorded; the operations that RESOLVE a project by name to
/// act on it (`StartBuild`, `UpdateProject`, the webhook operations) keep their own
/// recorded answer for a name this account holds nothing under. Where the MODEL constrains
/// the member instead — `CreateProject$name` targets `ProjectName`, which carries the
/// `@pattern` — the boundary validator refuses the name before any handler runs and
/// `crate::service` words that refusal with [`INVALID_PROJECT_NAME_MESSAGE`], so one
/// unwritable name is refused with one sentence either way.
///
/// The CHARACTER SET is the whole of the rule stated here, for the reason
/// [`fleet_identifier_violation`] states for the other resource kind: it is the whole of
/// what CodeBuild's recorded sentence for this refusal states
/// ([`INVALID_PROJECT_NAME_MESSAGE`]). `ProjectName`'s other two clauses — its 2..=150
/// length and its leading character — are not refused here: a name that satisfies the
/// character set but not those simply names no project this account holds, which is the
/// store's answer.
pub fn project_identifier_violation(identifier: &str) -> Option<&'static str> {
    let name = project_name_from_arn(identifier).unwrap_or(identifier);
    (!name.chars().all(is_supported_name_character)).then_some(INVALID_PROJECT_NAME_MESSAGE)
}

/// What CodeBuild states as the reason a value handed to a sandbox-addressing operation
/// cannot be a sandbox id, carried by the modelled `InvalidInputException`.
///
/// Fixed text, under [`INVALID_FLEET_NAME_MESSAGE`]'s rule: the sentence names the
/// member at fault and never quotes the value the request sent.
pub const INVALID_SANDBOX_ID_MESSAGE: &str = "Invalid sandbox ID provided";

/// Why `identifier` cannot name a sandbox, as the message the modelled
/// `InvalidInputException` carries — or `None` when it can.
///
/// Every sandbox-addressing member takes "a sandboxId or sandboxArn", and a sandbox id
/// is STRUCTURED: it is the `<projectName>:<id>` pair [`super::sandbox_uuid`] mints,
/// which is what lets an id name the project the sandbox belongs to as well as the
/// sandbox itself. So an identifier is either a sandbox ARN, whose resource segment
/// carries that pair, or the pair itself; a bare, unstructured value is neither, and
/// carries no sandbox to look up.
///
/// The SHAPE question only — whether the value is a sandbox id at all — so a well-formed
/// id this account holds no sandbox for stays the store's answer rather than this
/// refusal.
pub fn sandbox_identifier_violation(identifier: &str) -> Option<&'static str> {
    let id = if identifier.starts_with("arn:") {
        // An ARN names a sandbox only through this service's `sandbox/` resource
        // segment; any other ARN carries no sandbox id at all.
        match resource_from_arn(identifier, "sandbox/") {
            Some(resource) => resource,
            None => return Some(INVALID_SANDBOX_ID_MESSAGE),
        }
    } else {
        identifier
    };
    let structured = id
        .split_once(':')
        .is_some_and(|(project, rest)| !project.is_empty() && !rest.is_empty());
    (!structured).then_some(INVALID_SANDBOX_ID_MESSAGE)
}

/// Why `identifier` cannot name a build of the Region the request was signed for, as the
/// message the modelled `InvalidInputException` carries — or `None` when it can.
///
/// Every build-addressing member takes a build ID or the build's ARN, so an identifier is
/// one of two things: the `<projectName>:<uuid>` id every build of this service is keyed
/// by, or the ARN whose resource segment is such an id
/// ([`super::addresses_a_build`] is the one reading of both). A value of neither form
/// addresses no build that could ever exist, so there is nothing to look up.
///
/// An ARN names a build of ONE Region, so the fields of an ARN are read in the order this
/// crate reads them for every operation addressed by one ([`super::arn_region_violation`]):
/// a region field that is no Region at all is refused with that sentence, then a Region other
/// than the one this call was signed for — which addresses no build this call could reach —
/// with [`BUILD_ARN_REGION_MISMATCH_MESSAGE`], and only then is the resource segment behind
/// the region judged.
///
/// The SHAPE question only, under [`sandbox_identifier_violation`]'s rule: a well-formed id
/// this account holds no build for stays the store's answer — the modelled
/// `ResourceNotFoundException` on the operations that act on one build, an entry in the
/// not-found half of a batch read — while a value that is no build id at all is refused
/// before any lookup. The ACCOUNT field is the same: an ARN of another account names a build
/// this account does not hold, which is the store's answer and not a malformed value.
pub fn build_identifier_violation(identifier: &str, caller_region: &str) -> Option<String> {
    if let Some(stated) = super::arn_region_violation(identifier) {
        return Some(stated);
    }
    if names_another_region(identifier, caller_region) {
        return Some(BUILD_ARN_REGION_MISMATCH_MESSAGE.to_string());
    }
    (!super::addresses_a_build(identifier)).then(|| INVALID_BUILD_ID_MESSAGE.to_string())
}

/// Whether `identifier` is an ARN of THIS service whose region field is not the Region the
/// request was signed for.
///
/// A value that is not an ARN of this service names no Region at all, so it never mismatches:
/// another service's ARN is the NAME it is, and is judged by the form rules above. The region
/// field is read by the one reader of an ARN's fields ([`super::arn_region`]), and the service
/// field is the third of the six.
fn names_another_region(identifier: &str, caller_region: &str) -> bool {
    let Some(region) = super::arn_region(identifier) else {
        return false;
    };
    identifier.split(':').nth(2) == Some(super::ARN_NAMESPACE) && region != caller_region
}

/// What CodeBuild states as the reason a build ARN names another Region than the caller's,
/// carried by the modelled `InvalidInputException`.
///
/// Fixed text whose two halves are the RESOURCE KIND the ARN was handed in place of — spelled
/// the way [`INVALID_BUILD_ID_MESSAGE`] spells it — and the field at fault. Recorded
/// behaviour; neither the ARN nor either Region is quoted back, so the sentence is the same
/// for every such ARN.
pub const BUILD_ARN_REGION_MISMATCH_MESSAGE: &str =
    "Invalid build ARN: ARN region does not match caller's region";

/// The batch build id an `arn:<partition>:codebuild:<region>:<account>:build-batch/<id>`
/// ARN of this service names, or `None` when the value is not one.
///
/// The sibling of [`super::build_id_from_arn`] for the other kind of work a project runs:
/// the batch registry is keyed by id, while a batch build is NAMED by its ARN wherever this
/// service reports one (`BuildBatch$arn`, and the `buildBatchArn` a build of the batch
/// carries), so the ARN of a batch build names the same record its id does. It answers the
/// SYNTAX question only; whether this account holds that batch build is a lookup in the
/// store.
pub fn build_batch_id_from_arn(arn: &str) -> Option<&str> {
    resource_from_arn(arn, "build-batch/")
}

/// Whether `value` ADDRESSES a batch build at all: it has the `<projectName>:<uuid>` shape
/// every batch build this service mints is keyed by
/// ([`super::project_name_from_resource_id`]), or it is a batch build ARN of this service,
/// whose resource segment is such an id ([`build_batch_id_from_arn`]).
///
/// [`super::addresses_a_build`]'s rule for the other kind of work a project runs: an ARN of
/// another resource kind — a build's, a project's — carries no batch build id, so it
/// addresses no batch build either.
pub fn addresses_a_build_batch(value: &str) -> bool {
    project_name_from_resource_id(value).is_some() || build_batch_id_from_arn(value).is_some()
}

/// Why `identifier` cannot name a batch build of the Region the request was signed for, as
/// the message the modelled `InvalidInputException` carries — or `None` when it can.
///
/// [`build_identifier_violation`]'s rule for the batch build, in the same order: an ARN whose
/// region field is no Region at all is refused with this crate's one sentence for that field
/// ([`super::arn_region_violation`]), then an ARN of this service naming another Region with
/// [`BUILD_BATCH_ARN_REGION_MISMATCH_MESSAGE`], and only then is the form judged — before any
/// lookup, so a well-formed id this account holds no batch build under stays the store's
/// answer.
pub fn build_batch_identifier_violation(
    identifier: &str,
    caller_region: &str,
) -> Option<String> {
    if let Some(stated) = super::arn_region_violation(identifier) {
        return Some(stated);
    }
    if names_another_region(identifier, caller_region) {
        return Some(BUILD_BATCH_ARN_REGION_MISMATCH_MESSAGE.to_string());
    }
    (!addresses_a_build_batch(identifier)).then(|| INVALID_BUILD_BATCH_ID_MESSAGE.to_string())
}

/// What CodeBuild states as the reason a batch build ARN names another Region than the
/// caller's, carried by the modelled `InvalidInputException`.
///
/// [`BUILD_ARN_REGION_MISMATCH_MESSAGE`]'s rule for the other kind of work a project runs,
/// with the resource kind spelled the way [`INVALID_BUILD_BATCH_ID_MESSAGE`] spells it.
pub const BUILD_BATCH_ARN_REGION_MISMATCH_MESSAGE: &str =
    "Invalid BuildBatch ARN: ARN region does not match caller's region";

/// The store key for one batch build a request names.
///
/// [`super::build_store_id`]'s rule for the batch registry: a value given in ARN form is
/// rewritten to the id that ARN carries ([`build_batch_id_from_arn`]), and every other value
/// is looked up as it stands.
pub fn build_batch_store_id(entry: &str) -> &str {
    build_batch_id_from_arn(entry).unwrap_or(entry)
}

/// What CodeBuild states as the reason a request that addresses ONE build carries no build
/// identifier at all, carried by the modelled `InvalidInputException`.
///
/// Fixed text, and it names the two FORMS the member takes rather than the member itself —
/// the sibling of the sentence this service states for a request that addresses one PROJECT
/// and names none (`crate::service`'s refusal wording): the member is typed as a plain
/// string precisely because either a build's id or its ARN is a legal value there. Recorded
/// behaviour — the model marks the member neither `@required` nor with a message, so a
/// request that omits it is refused at the SERVICE level rather than by the structural
/// required-member check.
pub const BUILD_IDENTIFIER_REQUIRED_MESSAGE: &str = "Build ID or ARN is required";

/// What CodeBuild states as the reason a request that addresses ONE batch build carries no
/// identifier at all, carried by the modelled `InvalidInputException`.
///
/// [`BUILD_IDENTIFIER_REQUIRED_MESSAGE`]'s rule for the other kind of work a project runs,
/// with the resource named the way every other sentence of this service names it —
/// `BuildBatch`, the shape's own name, which is how [`INVALID_BUILD_BATCH_ID_MESSAGE`] and
/// the absent-batch sentences name it.
pub const BUILD_BATCH_IDENTIFIER_REQUIRED_MESSAGE: &str = "BuildBatch ID or ARN is required";

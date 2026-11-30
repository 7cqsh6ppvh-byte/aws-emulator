// SPDX-License-Identifier: CC0-1.0

//! What an identifier carried in the request PATH is held to before the operation that
//! takes it resolves it.
//!
//! An id FIS reads out of the URI is a NAME of a resource, not a value it stores: the
//! operation looks it up and reports what the lookup found, so a value no id of the
//! collection can be is simply a value that matches nothing. FIS therefore does not turn
//! such an identifier's `pattern ^[\S]+$` into a request-rejection — a whitespace-bearing
//! id is resolved like any other and answered with that operation's own not-found refusal
//! — while the `@length` MAXIMUM its target publishes is still refused before the lookup,
//! with the one length wording this service states for every member
//! ([`crate::service::max_length_message`]).
//!
//! Every operation that names a resource of one of this service's collections in its path
//! therefore declares `skip_validation` for that label in `src/ops/types/`, which takes the
//! member off the boundary validator's constraint walk, and applies the bound below
//! instead. The ceilings are the ones the label's target publishes:
//! [`EXPERIMENT_ID_CEILING`], [`EXPERIMENT_TEMPLATE_ID_CEILING`], [`ACTION_ID_CEILING`]
//! and [`SAFETY_LEVER_ID_CEILING`].
//!
//! This is the same division of labour as [`super::map_key_refusal`], which applies a map
//! KEY target's bounds in the handler because the boundary validator does not reach a key:
//! both state the modelled constraint where the request can still be judged by it, and
//! both word it through the one sentence this service answers a length refusal with, so a
//! caller cannot tell from the message where the bound was applied.

use super::*;

/// `ExperimentId`'s published `@length` maximum — the bound on the `@httpLabel` an
/// experiment is read, stopped or enumerated through
/// (`smithy_query(query="shape", shape="ExperimentId", model_path="services/service-com-amazonaws-fis-faultinjectionsimulator/smithy-model/com-amazonaws-fis-faultinjectionsimulator.json")`:
/// `@length(min: 0, max: 64)`, `pattern ^[\S]+$`).
pub const EXPERIMENT_ID_CEILING: usize = 64;

/// `ExperimentTemplateId`'s published `@length` maximum — the bound on the `@httpLabel` a
/// template and its sub-resources are addressed through (`@length(min: 0, max: 64)`,
/// `pattern ^[\S]+$`).
pub const EXPERIMENT_TEMPLATE_ID_CEILING: usize = 64;

/// `ActionId`'s published `@length` maximum — the bound on the `@httpLabel` a published
/// action is read through (`@length(min: 0, max: 128)`, `pattern ^[\S]+$`).
pub const ACTION_ID_CEILING: usize = 128;

/// `SafetyLeverId`'s published `@length` maximum — the bound on the `@httpLabel` the
/// account's safety lever is read and updated through (`@length(min: 0, max: 64)`,
/// `pattern ^[\S]+$`).
pub const SAFETY_LEVER_ID_CEILING: usize = 64;

/// The message FIS refuses a path identifier longer than `ceiling` characters with, or
/// `None` when the value is within it.
///
/// The bound is on CHARACTERS, as a Smithy `@length` on a string is, so an identifier of
/// non-ASCII characters is judged by how many of them it carries and not by its bytes. The
/// published `@length` MINIMUM of every one of these targets is zero, so there is no floor
/// to apply: nothing shorter than the ceiling is refused here, and whatever the value is,
/// the operation's own lookup decides the answer.
pub fn overlong_path_id(member: &str, ceiling: usize, value: &str) -> Option<String> {
    (value.chars().count() > ceiling).then(|| crate::service::max_length_message(member))
}

/// [`overlong_path_id`] as the `ValidationException` the operations that model one answer
/// it with.
pub fn path_id_refusal(member: &str, ceiling: usize, value: &str) -> Option<ValidationException> {
    overlong_path_id(member, ceiling, value).map(invalid_input)
}

// SPDX-License-Identifier: CC0-1.0

//! The rules a `StageName` is held to, and the sentences this service refuses one with.
//!
//! A stage is identified by its NAME within its api, so the name is both what a create
//! is validated on and what a duplicate collides on. A module of its own under
//! [`crate::state`], so the create that writes a stage, the reader that resolves one and
//! the refusal wording for each cannot drift apart.
//!
//! What the model declares about the member is its LENGTH alone: `CreateStage$StageName`
//! targets `StringWithLengthBetween1And128`, "A string with a length between [1-128]"
//! (`smithy_query(query="shape", shape="StringWithLengthBetween1And128")`), which carries
//! no `@length` and no `@pattern` trait — so the request walk enforces neither and
//! [`validate_stage_name`] does. Beside that window the service accepts the plain
//! name form the API reference states ("Stage names can only contain alphanumeric
//! characters, hyphens, and underscores", `CreateStage$StageName`) and the RESERVED name
//! of the stage that serves an api's root, which is the one name carrying the `$` sigil:
//! that name is reserved WITHOUT REGARD TO CASE, so every case form of it is a name the
//! service accepts, while any other name carrying the sigil is not a name it reserves.
//!
//! Matching the reserved name case-insensitively is the ACCEPTANCE rule only: a stage is
//! stored and reported under the name the request carried, character for character, and
//! two names differing in case are two names — so they key two stages, and neither
//! collides with the other.

use super::{validate_member_length, API_NAME_LEN};

/// The `StageName` of the stage that serves an api's root: "the $default stage"
/// (`Stage$ApiGatewayManaged`), the one name that is not a plain stage name.
pub const DEFAULT_STAGE_NAME: &str = "$default";

/// The longest `StageName` the service accepts: the upper bound of
/// `StringWithLengthBetween1And128`, the shape `CreateStage$StageName` targets — the
/// same window an api's `Name` falls in ([`API_NAME_LEN`]).
pub const MAX_STAGE_NAME_LEN: usize = API_NAME_LEN.1;

/// The sentence API Gateway refuses a `CreateStage` naming a stage its api already
/// holds with.
///
/// A stage is identified by its name within its api, so the conflict is that the name
/// is taken; the sentence states that and names nothing from the request, so it is the
/// same for every name.
pub const STAGE_ALREADY_EXISTS_MESSAGE: &str = "Stage already exists";

/// The sentence API Gateway refuses a `CreateStage` that carries no stage name at all
/// with — the member absent, or the empty string.
///
/// The whole sentence is fixed text: it states the requirement and names nothing from
/// the request, because there is no value to name. It is the one sentence for both forms
/// of "no name", so a client branching on it sees the same text whichever way the name
/// was left out.
pub const STAGE_NAME_NON_EMPTY_MESSAGE: &str = "Stage name must be non-empty";

/// Whether `stage_name` is the reserved name of the stage that serves an api's root.
///
/// The name is reserved without regard to case, which is why every case form of it is a
/// name [`validate_stage_name`] accepts. It is NOT an identity: a stored stage is keyed
/// by the name the request carried.
pub fn is_default_stage_name(stage_name: &str) -> bool {
    stage_name.eq_ignore_ascii_case(DEFAULT_STAGE_NAME)
}

/// Refuse a `StageName` the service does not accept.
///
/// Three rules, in the order a caller can act on them: a name that is not there at all
/// is refused with [`STAGE_NAME_NON_EMPTY_MESSAGE`]; a name outside the window the
/// shape documents is refused by its length; and a name that is neither a plain name
/// (alphanumerics, hyphens and underscores) nor the reserved name of the stage serving
/// an api's root ([`is_default_stage_name`]) is refused by its characters. See the
/// module docs for where each rule comes from.
///
/// `Ok(())` or the message for the operation's `BadRequestException`.
pub fn validate_stage_name(stage_name: &str) -> Result<(), String> {
    if stage_name.is_empty() {
        return Err(STAGE_NAME_NON_EMPTY_MESSAGE.to_string());
    }
    if is_default_stage_name(stage_name) {
        return Ok(());
    }
    validate_member_length("StageName", stage_name, API_NAME_LEN)?;
    if !stage_name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
    {
        return Err(format!(
            "Invalid value for StageName: stage names can only contain alphanumeric \
             characters, hyphens and underscores, or be the reserved name \
             {DEFAULT_STAGE_NAME}, got '{stage_name}'."
        ));
    }
    Ok(())
}

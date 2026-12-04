// SPDX-License-Identifier: CC0-1.0

//! A setting an update can either PUT IN FORCE or CLEAR, and the one rule every such pair
//! of members follows.
//!
//! Several of this service's updates take a setting as a pair of members: the value to put
//! in force, and a boolean that removes whatever the record holds. `UpdateRole` and
//! `UpdateLoginProfile` take the sign-in session duration that way
//! (`crate::state::signin_session_duration`), and `UpdateSAMLProvider` takes both the
//! trusted identity propagation context provider and the associated IAM Identity Center
//! instance that way. Every one of those pairs reads the same: a value alone sets, the flag
//! alone clears, neither leaves the record as it is, and both at once contradict each other
//! and are refused. The rule is stated once here so no update can read its pair differently
//! from the others.

#[allow(unused_imports)]
use super::*;

/// What an update was asked to do to one clearable setting, read off the pair of members
/// that can ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingUpdate<T> {
    /// Neither member asked for anything: the record keeps the value it already holds.
    Unchanged,
    /// A value was supplied: it is what the record holds from now on.
    Set(T),
    /// The removal was asked for: the record is left holding no value for this setting.
    Cleared,
}

/// How a request's value member and its removal flag read together, or the refusal when
/// they contradict each other.
///
/// The removal flag "is mutually exclusive with" the value member
/// (`UpdateSAMLProvider$RemoveContextProvider`,
/// `UpdateSAMLProvider$RemoveIdentityCenterInstance`), and "you cannot set this value to
/// `true` and specify [the value member] in the same request"
/// (`UpdateRole$ResetMaxSigninSessionDuration`,
/// `UpdateLoginProfile$ResetMaxSigninSessionDuration`): a request that does both asks for
/// one value to be in force and for none to be, which is "an invalid … value … supplied for
/// an input parameter" — refused before anything is written, so neither member takes effect.
/// A flag supplied as `false`, or omitted, removes nothing, so such a request is read as the
/// value alone; and removing what a record does not hold "has no effect", so the removal is
/// served and leaves the record holding none.
///
/// Args:
///     value: the request's value member.
///     remove: the request's removal flag.
///     value_member: the value member's name, as the refusal names it — the name the model
///         gives the member, which is also the name the request spells on the wire.
///     remove_member: the removal flag's name, named the same way.
///
/// Returns:
///     What the update does to the held setting, or the message refusing a request that
///     asks for both.
pub fn setting_update<T>(
    value: Option<T>,
    remove: Option<bool>,
    value_member: &str,
    remove_member: &str,
) -> Result<SettingUpdate<T>, String> {
    match (value, remove) {
        (Some(_), Some(true)) => Err(conflicting_setting_message(value_member, remove_member)),
        (_, Some(true)) => Ok(SettingUpdate::Cleared),
        (Some(value), _) => Ok(SettingUpdate::Set(value)),
        (None, _) => Ok(SettingUpdate::Unchanged),
    }
}

/// How this service words the refusal of a request that both supplies a setting's value and
/// asks for that setting's removal.
///
/// Fixed text around the two MEMBERS the request carried: the conflict is between the
/// members being there at all rather than between the values they hold, so the sentence
/// names them and quotes nothing of what they carried. Its variable parts are those two
/// member names, taken from the operation whose pair was read.
pub fn conflicting_setting_message(value_member: &str, remove_member: &str) -> String {
    format!(
        "You cannot set {remove_member} to true and specify {value_member} in the same request."
    )
}

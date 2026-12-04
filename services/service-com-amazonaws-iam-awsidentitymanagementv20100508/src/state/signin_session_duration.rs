// SPDX-License-Identifier: CC0-1.0

//! The sign-in session duration a role and a login profile each carry.
//!
//! Two records hold the setting — a role (`Role$MaxSigninSessionDuration`) and a user's
//! login profile (`LoginProfile$MaxSigninSessionDuration`) — and the update of either takes
//! it as a value and a flag that clears it, read through the rule every clearable setting of
//! this service shares ([`super::clearable_setting`]). What belongs to THIS setting rather
//! than to that shape is here: the names its two members carry in a refusal, and the
//! sentence a role whose service owns the setting is refused with.

#[allow(unused_imports)]
use super::*;

/// The member a request names a sign-in session duration in, as a refusal about the pair
/// names it: the name the model gives it, which is the name the request spells on the wire.
pub const MAX_SIGNIN_SESSION_DURATION_MEMBER: &str = "MaxSigninSessionDuration";

/// The member a request asks for the reset of that duration in, named the same way.
pub const RESET_MAX_SIGNIN_SESSION_DURATION_MEMBER: &str = "ResetMaxSigninSessionDuration";

/// How a request's `MaxSigninSessionDuration` and `ResetMaxSigninSessionDuration` read
/// together, or the refusal when they contradict each other.
///
/// The shared reading of a clearable setting ([`setting_update`]), bound to this setting's
/// two member names so the two updates that take it cannot name them differently in a
/// refusal.
///
/// Args:
///     max_signin_session_duration: the request's `MaxSigninSessionDuration`.
///     reset: the request's `ResetMaxSigninSessionDuration`.
///
/// Returns:
///     What the update does to the held duration, or the message refusing a request that
///     asks for both.
pub fn signin_session_duration_update(
    max_signin_session_duration: Option<i32>,
    reset: Option<bool>,
) -> Result<SettingUpdate<i32>, String> {
    setting_update(
        max_signin_session_duration,
        reset,
        MAX_SIGNIN_SESSION_DURATION_MEMBER,
        RESET_MAX_SIGNIN_SESSION_DURATION_MEMBER,
    )
}

/// The sentence IAM refuses a change to a SERVICE-LINKED role's sign-in session duration
/// with — "you cannot set this value on a service-linked role"
/// (`UpdateRole$MaxSigninSessionDuration`), and you cannot reset it on one either
/// (`UpdateRole$ResetMaxSigninSessionDuration`), because "only the service that depends on
/// the service-linked role can modify or delete the role on your behalf"
/// (`UnmodifiableEntityException`).
///
/// The same sentence form this service refuses a change to that role's other duration with
/// ([`super::service_linked_role_session_duration_message`]), naming THIS setting: the two
/// durations are independent of each other, so a refusal says which one was asked for. Its
/// only variable part is the role as the request spelled it.
pub fn service_linked_role_signin_session_duration_message(role_name: &str) -> String {
    format!(
        "{role_name} is an AWS service linked role, max signin session duration cannot be changed."
    )
}

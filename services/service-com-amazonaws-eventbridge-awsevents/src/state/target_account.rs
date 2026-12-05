// SPDX-License-Identifier: CC0-1.0

//! Whose ACCOUNT the resources a rule's targets name belong to.
//!
//! EventBridge invokes the resources of the account the rule lives in under the
//! permissions that account gave it — "to be able to make API calls against the
//! resources that you own, Amazon EventBridge needs the appropriate permissions"
//! (`PutTargets`) — so a target naming a resource OUTSIDE that account is reached
//! only by assuming a role: "the Amazon Resource Name (ARN) of the IAM role to be
//! used for this target when the rule is triggered" (`Target$RoleArn`), the role
//! whose permissions the delivery across the account boundary is made under ("you
//! must specify a `RoleArn` with proper permissions in the `Target` structure",
//! `Target`).
//!
//! `RoleArn` is optional in the model, so that requirement is a property of the
//! REQUEST rather than of a member's bounds: a target naming another account's
//! resource and carrying no role names nothing for EventBridge to assume, and the
//! request is refused as the incomplete request it is
//! ([`super::request_validation::target_role_violation`] owns the per-target
//! requirements, this module owns the question of whose account a target's ARN
//! names).
//!
//! An account's own event bus is the ONE destination of another account a rule
//! reaches at all ([`cross_account_denial`]): every other resource of that account is
//! that account's to invoke, so a COMPLETE request naming one is refused for the
//! access it asks for — after the role requirement above, which is about the request's
//! own shape and so is answered first.
//!
//! The account a request speaks for is this emulator's own ([`super::account_id`]),
//! the account every resource it mints belongs to.

use super::{account_id, ARN_NAMESPACE};

/// The ARN namespace and resource type of an event BUS — the class `PutTargets`
/// documents as a destination of another account ("set that account's event bus as
/// a target of the rules in your account"), held here so the class is read in one
/// place.
const EVENT_BUS_TARGET_CLASS: (&str, &str) = (ARN_NAMESPACE, "event-bus");

/// Whether `arn` names a resource of an account other than the one this request
/// speaks for.
///
/// An ARN carrying no account at all names a partition- or Region-global resource,
/// which is nobody's account to be outside of, so it is NOT one. A target in
/// another REGION of the caller's own account is a resource the account owns, so
/// the Region is deliberately not read: this is about whose resource it is.
///
/// Text that is no ARN names no account either: it is refused as the malformed ARN
/// it is, before this ([`super::target_arn_violation`]).
#[must_use]
pub fn names_another_account(arn: &str) -> bool {
    let Some(parsed) = ::service_common::arn::parse(arn) else {
        return false;
    };
    !parsed.account.is_empty() && parsed.account != account_id()
}

/// Whether `arn` names an EVENT BUS — [`EVENT_BUS_TARGET_CLASS`].
///
/// Asked by the role requirement of a bus target
/// ([`super::request_validation`]), which is about the CLASS a target names rather
/// than about which account the bus belongs to.
#[must_use]
pub fn names_an_event_bus(arn: &str) -> bool {
    let Some(parsed) = ::service_common::arn::parse(arn) else {
        return false;
    };
    let (vendor, resource_type) = EVENT_BUS_TARGET_CLASS;
    parsed.vendor == vendor && parsed.resource_type() == resource_type
}

/// Why the resource `arn` names is one no rule of this account may be wired to, or
/// `None` when it may.
///
/// The ONE destination of another account a rule reaches is that account's event bus:
/// "if another Amazon Web Services account is in the same region and has granted you
/// permission (using `PutPermission`), you can send events to that account — set that
/// account's event bus as a target of the rules in your account" (`PutTargets`). The
/// resources of another account are that account's to invoke, so a target naming one of
/// any other class asks for a delivery this account cannot be given permission for at
/// all, and the request is refused for the ACCESS it asks for.
///
/// Asked only of a request that is complete: a target of another account naming no role
/// left a member out, which is what the caller is told first
/// ([`super::request_validation::target_role_violation`]).
///
/// FIXED text of that refusal class, whose one variable part is the target's own ARN as
/// the request wrote it: the resource access was denied TO, and then the reason it was.
#[must_use]
pub fn cross_account_denial(arn: &str) -> Option<String> {
    (names_another_account(arn) && !names_an_event_bus(arn)).then(|| {
        format!(
            "Access to the resource {arn} is denied. Reason: Adding cross-account target is \
             not permitted."
        )
    })
}

// SPDX-License-Identifier: CC0-1.0

//! The identity context a workflow version and a workflow run carry beside the execution
//! role.
//!
//! `OnBehalfOf` "specifies whether scheduled runs of a workflow carry identity context in
//! addition to the execution role" (`smithy_query(query="shape",
//! shape="OnBehalfOfIdentity")`): [`ON_BEHALF_OF_EXECUTION_ROLE`], the default, runs them
//! as the execution role alone, and [`ON_BEHALF_OF_ORIGIN_IDENTITY`] runs them "with the
//! identity context from the request that created the workflow version attached".
//!
//! So the context belongs to a VERSION, captured once from the request that created it and
//! frozen with the rest of that version's configuration
//! ([`super::WorkflowSnapshot::identity_context`]), and a RUN carries whatever context it
//! executes with ([`super::WorkflowRun::identity_context`]): a run a caller started carries
//! the context that caller's own request carried, "whatever the `OnBehalfOf` value of the
//! workflow is", and a run the workflow's trigger fired carries the one its version froze
//! while that context is still usable.
//!
//! # Which requests carry an identity context
//!
//! An identity context is an IAM Identity Center identity propagated by the credential a
//! request is signed with, and in this emulator such a credential is one the Identity
//! Center portal issued to a signed-in user — the one place that identity exists
//! ([`identity_center_portal`]). A long-term access key and a session another service
//! minted carry none, so a version created with one freezes no context however it sets
//! `OnBehalfOf`: there is nothing for its scheduled runs to carry and nothing for a reader
//! to report.
//!
//! # How long it lasts
//!
//! `IdentityContextStatus.ExpiresAt` is "the latest time that scheduled runs can carry the
//! identity context", and "for IAM Identity Center users, the background session duration
//! that you configure sets this limit" (`smithy_query(query="shape",
//! shape="IdentityContextStatus")`) — so the limit is the sign-in session's own expiry, read
//! off the record the credential speaks for. Past it the context is `EXPIRED`: scheduled
//! runs "can't carry the identity context, and they fail until you update the workflow with
//! `OnBehalfOf` set to `ORIGIN_IDENTITY` again", which is what
//! [`EXPIRED_SCHEDULED_RUN_MESSAGE`] states on the run that fails — and the update that
//! fixes it freezes the context ITS request carries, which is what makes the limit
//! extendable.
//!
//! # What asking for it requires
//!
//! The value is not one a request may ask for unconditionally: "to use this value, the
//! workflow definition must include a schedule. The credentials that you sign the request
//! with must also include identity context" (`smithy_query(query="doc",
//! shape="CreateWorkflowRequest", member="OnBehalfOf")`). A request that meets neither is
//! refused ([`check_origin_identity`]) rather than served a version whose scheduled runs
//! quietly carry nothing.

use std::time::SystemTime;

use ::service_com_amazonaws_sso_swbportalservice::state as identity_center_portal;

use crate::ops::types::{
    IdentityContextStatus, OnBehalfOfDetails, ScheduleConfiguration, ValidationException,
    ValidationExceptionField,
};

/// `OnBehalfOfIdentity$EXECUTION_ROLE`: "scheduled runs use only the execution role of the
/// workflow. This is the default value."
pub const ON_BEHALF_OF_EXECUTION_ROLE: &str = "EXECUTION_ROLE";

/// `OnBehalfOfIdentity$ORIGIN_IDENTITY`: "scheduled runs use the execution role of the
/// workflow, with the identity context from the request that created the workflow version
/// attached."
pub const ON_BEHALF_OF_ORIGIN_IDENTITY: &str = "ORIGIN_IDENTITY";

/// `IdentityContextStatusValue$ACTIVE`: "scheduled runs can carry the identity context."
pub const IDENTITY_CONTEXT_ACTIVE: &str = "ACTIVE";

/// `IdentityContextStatusValue$EXPIRED`: "scheduled runs can't carry the identity context,
/// and they fail until you update the workflow with `OnBehalfOf` set to `ORIGIN_IDENTITY`
/// again."
pub const IDENTITY_CONTEXT_EXPIRED: &str = "EXPIRED";

/// What `IdentityContextStatus.Reason` states for an expired context: "this message
/// explains why `Status` is `EXPIRED`, for example because the identity context reached its
/// maximum lifetime or was revoked."
///
/// This emulator's identity contexts end exactly one way — the sign-in they came from
/// reaches the end of its own duration ([`IdentityContext::expires_at`]) — so the reason
/// states that cause and no other.
pub const EXPIRED_REASON: &str =
    "The identity context reached its maximum lifetime and cannot be renewed.";

/// Why a scheduled run whose version's identity context is no longer usable FAILS, as the
/// run reports it: such runs "can't carry the identity context, and they fail until you
/// update the workflow with `OnBehalfOf` set to `ORIGIN_IDENTITY` again. Sign the update
/// request with credentials that include the identity context that you want scheduled runs
/// to carry."
pub const EXPIRED_SCHEDULED_RUN_MESSAGE: &str =
    "This scheduled run cannot carry the identity context its workflow version requires: \
     the identity context has expired. Update the workflow with OnBehalfOf set to \
     ORIGIN_IDENTITY, signed with credentials that carry the identity context to use.";

/// The identity context a version or a run carries: who it speaks for, and the instant past
/// which it can no longer be carried.
#[derive(Clone)]
pub struct IdentityContext {
    /// `OnBehalfOfDetails.Subject`: "the display identifier from the identity context that
    /// the workflow or workflow run carries, such as an email address or user ID" — the
    /// subject of the sign-in the request's credential speaks for.
    pub subject: String,
    /// `IdentityContextStatus.ExpiresAt`: "the latest time that scheduled runs can carry
    /// the identity context", which is where the sign-in's own duration ends.
    pub expires_at: SystemTime,
}

/// Prints the lifetime but never the subject: the member that carries it is `@sensitive`
/// in the model, so a record formatted into a log or a diagnostic names no identity.
impl ::std::fmt::Debug for IdentityContext {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        f.debug_struct("IdentityContext")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl IdentityContext {
    /// Whether scheduled runs can still carry this context at `now`.
    pub fn is_active_at(&self, now: SystemTime) -> bool {
        self.expires_at > now
    }

    /// `OnBehalfOfDetails` for this context: the subject it carries.
    pub fn details(&self) -> OnBehalfOfDetails {
        OnBehalfOfDetails {
            subject: Some(self.subject.clone()),
        }
    }

    /// `IdentityContextStatus` for this context at `now`: whether scheduled runs can still
    /// carry it, the instant that stops being true, and — only once it has, per the
    /// member's own docs — why.
    pub fn status_at(&self, now: SystemTime) -> IdentityContextStatus {
        let active = self.is_active_at(now);
        IdentityContextStatus {
            status: Some(
                if active {
                    IDENTITY_CONTEXT_ACTIVE
                } else {
                    IDENTITY_CONTEXT_EXPIRED
                }
                .to_string(),
            ),
            reason: (!active).then(|| EXPIRED_REASON.to_string()),
            expires_at: Some(super::timestamp(self.expires_at)),
        }
    }
}

/// The `OnBehalfOf` value in force for a request: the one it supplied, or the default the
/// model names when it supplied none ([`ON_BEHALF_OF_EXECUTION_ROLE`]).
///
/// One derivation for both operations that carry the member, so the value a create digests
/// and the value an update digests are the same function of the request.
pub fn applied_on_behalf_of(supplied: Option<&str>) -> &str {
    match supplied {
        Some(value) if !value.is_empty() => value,
        _ => ON_BEHALF_OF_EXECUTION_ROLE,
    }
}

/// The identity context a version created by THIS request freezes, out of the context
/// [`request_identity_context`] resolved for it: that context when the request asked for
/// [`ON_BEHALF_OF_ORIGIN_IDENTITY`], and none otherwise.
///
/// A version left on the modelled default runs its scheduled runs as the execution role
/// alone, so it freezes no context even when the request carries one.
pub fn frozen_identity_context(
    on_behalf_of: Option<&str>,
    carried: Option<IdentityContext>,
) -> Option<IdentityContext> {
    if applied_on_behalf_of(on_behalf_of) != ON_BEHALF_OF_ORIGIN_IDENTITY {
        return None;
    }
    carried
}

/// The wire path of the member a refusal of an unsatisfiable `OnBehalfOf` is keyed by.
pub const ON_BEHALF_OF_MEMBER: &str = "OnBehalfOf";

/// What the model requires of a request asking for [`ON_BEHALF_OF_ORIGIN_IDENTITY`], and
/// the clause stated for the requirement a request does not meet.
///
/// "To use this value, the workflow definition must include a schedule. The credentials
/// that you sign the request with must also include identity context."
/// (`smithy_query(query="doc", shape="CreateWorkflowRequest", member="OnBehalfOf")`, and
/// the same two sentences on `UpdateWorkflowRequest$OnBehalfOf`.) So a request that asks
/// for it while meeting neither is asking for a version whose scheduled runs could not
/// carry what it named, and it is refused rather than served a version with the identity
/// silently dropped.
const ORIGIN_IDENTITY_NEEDS_A_SCHEDULE: &str =
    "Member ORIGIN_IDENTITY requires a workflow definition that includes a schedule";

/// The companion clause for the second requirement.
const ORIGIN_IDENTITY_NEEDS_IDENTITY_CONTEXT: &str =
    "Member ORIGIN_IDENTITY requires credentials that include identity context";

/// Refuse an `OnBehalfOf` the request cannot satisfy, with the shape, reason and
/// `FieldList` every other member refusal of this service carries
/// ([`super::REASON_FIELD_VALIDATION_FAILED`]).
///
/// `schedule_configuration` is the schedule the version's own snapshotted definition
/// declares — the only place this service reads scheduling information from
/// ([`super::WorkflowSnapshot::schedule_configuration`]) — and `carried` is what the
/// signing credential speaks for ([`request_identity_context`]). Both requirements are the
/// model's, stated in the order it states them; a request leaving the default in force
/// names neither requirement and is served whatever they are.
///
/// Judged by every operation that ACCEPTS the member, before anything is minted or
/// appended, so a refused request leaves the store exactly as it was.
pub fn check_origin_identity(
    on_behalf_of: Option<&str>,
    schedule_configuration: Option<&ScheduleConfiguration>,
    carried: Option<&IdentityContext>,
) -> Result<(), ValidationException> {
    if applied_on_behalf_of(on_behalf_of) != ON_BEHALF_OF_ORIGIN_IDENTITY {
        return Ok(());
    }
    let unmet = if schedule_configuration.is_none() {
        ORIGIN_IDENTITY_NEEDS_A_SCHEDULE
    } else if carried.is_none() {
        ORIGIN_IDENTITY_NEEDS_IDENTITY_CONTEXT
    } else {
        return Ok(());
    };
    let clause = format!("Value at '{ON_BEHALF_OF_MEMBER}' failed to satisfy constraint: {unmet}");
    Err(ValidationException {
        message: format!("1 validation error detected: {clause}"),
        reason: super::REASON_FIELD_VALIDATION_FAILED.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: ON_BEHALF_OF_MEMBER.to_string(),
            message: clause,
        }]),
    })
}

/// The identity context the request `ctx` describes carries, and `None` for one that
/// carries none.
///
/// The access key id is read through the tree's ONE reader of it
/// ([`::service_common::request_access_key_id`]), and what it speaks for is resolved by the
/// Identity Center portal's own accessor, so this service never second-guesses what a
/// sign-in means. The resolution is asked of the portal's store ALONE — never with this
/// service's own store held — and the instant is sampled for that question only: it decides
/// what the asked store answers now, and nothing of this service's state is stamped from
/// it.
pub fn request_identity_context<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> Option<IdentityContext> {
    let access_key_id = ::service_common::request_access_key_id(ctx.parts());
    let portal = identity_center_portal::service_state(engine)?;
    // Bound rather than returned directly, so the portal's guard is dropped before the
    // store it borrows from is.
    let context = portal
        .lock()
        .signed_in_session(&access_key_id, SystemTime::now())
        .map(|session| IdentityContext {
            subject: session.subject.clone(),
            expires_at: session.expires_at,
        });
    context
}

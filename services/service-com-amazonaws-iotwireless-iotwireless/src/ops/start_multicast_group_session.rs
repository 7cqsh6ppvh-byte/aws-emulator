// SPDX-License-Identifier: CC0-1.0

//! @op StartMulticastGroupSession
//! IMPLEMENTED: schedules a multicast group's downlink session. This is the ONLY file to
//! touch for this operation.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `StartMulticastGroupSession::new(engine)` and drives it through the centralized request
//! walk: deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `StartMulticastGroupSession`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json")
//! ```
//!
//! Starts a multicast group session.
//!
//! ## Input
//!
//! * `Id` (MulticastGroupId, len 0..256) **required** — The ID of the multicast group.
//! * `LoRaWAN` (LoRaWANMulticastSession) **required** — The LoRaWAN information used with the
//!   multicast session.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — User does not have permission to perform this
//!   action.
//! * `ConflictException` (HTTP 409) — Adding, updating, or deleting the resource can cause an
//!   inconsistent state.
//! * `InternalServerException` (HTTP 500) — An unexpected error occurred while processing a
//!   request.
//! * `ResourceNotFoundException` (HTTP 404) — Resource does not exist.
//! * `ThrottlingException` (HTTP 429) — The request was denied because it exceeded the
//!   allowed API request rate.
//! * `ValidationException` (HTTP 400) — The input did not meet the specified constraints.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `StartMulticastGroupSessionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-iotwireless-iotwireless.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `StartMulticastGroupSessionError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.iotwireless#StartMulticastGroupSession")]
#[derive(Debug)]
pub enum StartMulticastGroupSessionErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::start_multicast_group_session::StartMulticastGroupSessionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type StartMulticastGroupSessionError = crate::scaffolded::Scaffolded<StartMulticastGroupSessionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<StartMulticastGroupSessionErrorModeled> for StartMulticastGroupSessionError {
    fn from(modeled: StartMulticastGroupSessionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `StartMulticastGroupSession` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct StartMulticastGroupSession<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> StartMulticastGroupSession<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for StartMulticastGroupSession<Eng>
{
    type Input = StartMulticastGroupSessionInput;
    type Output = StartMulticastGroupSessionOutput;
    type Error = StartMulticastGroupSessionError;

    const NAME: &'static str = "StartMulticastGroupSession";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_MULTICAST_GROUP_SESSION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_MULTICAST_GROUP_SESSION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 204u16;

    async fn handle(
        &self,
        input: Self::Input,
        _ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The FORM of the addressed `Id` is settled before anything resolves it, and before
        // the plan in the body is read: an id that is not one this service mints names no
        // group at all, so it is bad input rather than an absent resource, and a malformed
        // id reaches no record and schedules nothing.
        if let Some(refusal) = crate::state::malformed_multicast_group_id(&input.id) {
            return Err(
                StartMulticastGroupSessionErrorModeled::ValidationException(refusal).into(),
            );
        }

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            StartMulticastGroupSessionError::from(
                StartMulticastGroupSessionErrorModeled::InternalServerException(
                    InternalServerException {
                        message: Some("the iotwireless store is unavailable".to_string()),
                    },
                ),
            )
        })?;

        // The whole downlink session plan is required, whatever the model marks
        // `@required`: a session needs a channel (`DlDr`, `DlFreq`), an instant to open at
        // (`SessionStartTime`) and a length (`SessionTimeout`), and the service refuses an
        // absent one by name rather than scheduling half a session. `PingSlotPeriod` is not
        // among them: only a class-B session carries one. The members are read in the
        // model's own member order, so a request missing more than one is refused by the
        // first of them.
        let lorawan = &input.lo_ra_wan;
        let dl_dr = lorawan.dl_dr.ok_or_else(|| plan_member_absent("DlDr"))?;
        let dl_freq = lorawan.dl_freq.ok_or_else(|| plan_member_absent("DlFreq"))?;
        let requested_start = lorawan
            .session_start_time
            .ok_or_else(|| plan_member_absent("SessionStartTime"))?;
        let session_timeout = lorawan
            .session_timeout
            .ok_or_else(|| plan_member_absent("SessionTimeout"))?;

        let mut store = state.lock();
        // `Id` is this operation's `@httpLabel`, so it ADDRESSES the group whose session
        // is being scheduled; an id the account does not hold — a group never created, or
        // one since deleted — is the modelled 404, worded by the one helper every
        // multicast-group-addressing operation refuses through.
        let group = store.multicast_groups.get_mut(&input.id).ok_or_else(|| {
            StartMulticastGroupSessionError::from(
                StartMulticastGroupSessionErrorModeled::ResourceNotFoundException(
                    crate::state::multicast_group_not_found(&input.id),
                ),
            )
        })?;

        // The requested instant, as a wall-clock instant: `SessionStartTime` is a
        // `@timestampFormat("date-time")` member, so the caller sent an RFC-3339 string
        // and the codec handed back the instant it names. A session opens only inside the
        // published schedule window, and an instant the platform's own clock type cannot
        // represent is as unschedulable as one outside it, so both are refused in the one
        // sentence the service words for an unschedulable start time.
        let start_time = ::std::time::SystemTime::try_from(requested_start)
            .ok()
            .filter(|start| {
                crate::state::multicast_session_start_is_schedulable(
                    *start,
                    ::std::time::SystemTime::now(),
                )
            })
            .ok_or_else(|| {
                StartMulticastGroupSessionError::from(
                    StartMulticastGroupSessionErrorModeled::ValidationException(
                        ValidationException {
                            message: Some(
                                crate::state::MULTICAST_SESSION_WINDOW_MESSAGE.to_string(),
                            ),
                        },
                    ),
                )
            })?;

        // An accepted session is written onto the group: the group's status moves to the
        // one a group with a session waiting carries, and the session's own channel is
        // what the group's reader reports as its `DefaultSessionParameters` for as long as
        // the session stands.
        group.schedule_session(crate::state::MulticastSession {
            dl_dr,
            dl_freq,
            start_time,
            session_timeout,
            ping_slot_period: lorawan.ping_slot_period,
        });

        Ok(StartMulticastGroupSessionOutput {})
    }
}

/// The refusal for a request that left out a member of the downlink session plan, naming
/// that member — one function, so every member of the plan is refused alike.
fn plan_member_absent(member: &str) -> StartMulticastGroupSessionError {
    StartMulticastGroupSessionErrorModeled::ValidationException(
        crate::state::member_must_have_value(member),
    )
    .into()
}

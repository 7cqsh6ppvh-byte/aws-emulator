// SPDX-License-Identifier: CC0-1.0

//! @op CancelMulticastGroupSession
//! IMPLEMENTED: drops the multicast session scheduled on a group. This is the ONLY file to
//! touch for this operation.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `CancelMulticastGroupSession::new(engine)` and drives it through the centralized
//! request walk: deserialize → validate → `handle` → serialize. You write ONLY the
//! `handle` body.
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
//! # Modeled contract for `CancelMulticastGroupSession`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json")
//! ```
//!
//! Cancels an existing multicast group session.
//!
//! ## Input
//!
//! * `Id` (MulticastGroupId, len 0..256) **required** — The ID of the multicast group.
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
// `CancelMulticastGroupSessionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-iotwireless-iotwireless.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `CancelMulticastGroupSessionError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.iotwireless#CancelMulticastGroupSession")]
#[derive(Debug)]
pub enum CancelMulticastGroupSessionErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::cancel_multicast_group_session::CancelMulticastGroupSessionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CancelMulticastGroupSessionError = crate::scaffolded::Scaffolded<CancelMulticastGroupSessionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CancelMulticastGroupSessionErrorModeled> for CancelMulticastGroupSessionError {
    fn from(modeled: CancelMulticastGroupSessionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CancelMulticastGroupSession` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CancelMulticastGroupSession<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CancelMulticastGroupSession<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CancelMulticastGroupSession<Eng>
{
    type Input = CancelMulticastGroupSessionInput;
    type Output = CancelMulticastGroupSessionOutput;
    type Error = CancelMulticastGroupSessionError;

    const NAME: &'static str = "CancelMulticastGroupSession";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CANCEL_MULTICAST_GROUP_SESSION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CANCEL_MULTICAST_GROUP_SESSION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 204u16;

    async fn handle(
        &self,
        input: Self::Input,
        _ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The FORM of the addressed `Id` is settled before anything resolves it: an id that
        // is not one this service mints names no group at all, so it is bad input rather
        // than an absent resource, and the two negative classes a caller branches on stay
        // apart. Ordered ahead of the store, so a malformed id reaches no record and
        // cancels nothing — a session scheduled on the group whose id it resembles stands.
        if let Some(refusal) = crate::state::malformed_multicast_group_id(&input.id) {
            return Err(
                CancelMulticastGroupSessionErrorModeled::ValidationException(refusal).into(),
            );
        }

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            CancelMulticastGroupSessionError::from(
                CancelMulticastGroupSessionErrorModeled::InternalServerException(
                    InternalServerException {
                        message: Some("the iotwireless store is unavailable".to_string()),
                    },
                ),
            )
        })?;

        let mut store = state.lock();
        // `Id` ADDRESSES the group whose session is cancelled; an id the account does not
        // hold is the modelled 404, worded by the one helper every
        // multicast-group-addressing operation refuses through.
        let group = store.multicast_groups.get_mut(&input.id).ok_or_else(|| {
            CancelMulticastGroupSessionError::from(
                CancelMulticastGroupSessionErrorModeled::ResourceNotFoundException(
                    crate::state::multicast_group_not_found(&input.id),
                ),
            )
        })?;

        // The group ends with no session scheduled and the status and session parameters
        // it had before one was, whether or not this call is the one that dropped it: the
        // state a cancel asks for is the state a group that was never started is in, so a
        // group with nothing to cancel is already in it.
        group.cancel_session();

        Ok(CancelMulticastGroupSessionOutput {})
    }
}

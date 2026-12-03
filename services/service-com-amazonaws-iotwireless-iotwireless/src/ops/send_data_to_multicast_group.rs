// SPDX-License-Identifier: CC0-1.0

//! @op SendDataToMulticastGroup
//! IMPLEMENTED: broadcasts one downlink frame to a multicast group's OPEN session. This is
//! the ONLY file to touch for this operation.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `SendDataToMulticastGroup::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `SendDataToMulticastGroup`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json")
//! ```
//!
//! Sends the specified data to a multicast group.
//!
//! ## Input
//!
//! * `Id` (MulticastGroupId, len 0..256) **required** — The ID of the multicast group.
//! * `PayloadData` (PayloadData, len 0..2048, pattern
//!   ^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$) **required** — The
//!   binary to be sent to the end device, encoded in base64.
//! * `WirelessMetadata` (MulticastWirelessMetadata) **required** — Wireless metadata that is
//!   to be sent to multicast group.
//!
//! ## Output
//!
//! * `MessageId` (MulticastGroupMessageId, len 0..256) — ID of a multicast group message.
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
// `SendDataToMulticastGroupError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-iotwireless-iotwireless.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `SendDataToMulticastGroupError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.iotwireless#SendDataToMulticastGroup")]
#[derive(Debug)]
pub enum SendDataToMulticastGroupErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::send_data_to_multicast_group::SendDataToMulticastGroupError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type SendDataToMulticastGroupError = crate::scaffolded::Scaffolded<SendDataToMulticastGroupErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<SendDataToMulticastGroupErrorModeled> for SendDataToMulticastGroupError {
    fn from(modeled: SendDataToMulticastGroupErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `SendDataToMulticastGroup` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct SendDataToMulticastGroup<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> SendDataToMulticastGroup<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for SendDataToMulticastGroup<Eng>
{
    type Input = SendDataToMulticastGroupInput;
    type Output = SendDataToMulticastGroupOutput;
    type Error = SendDataToMulticastGroupError;

    const NAME: &'static str = "SendDataToMulticastGroup";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEND_DATA_TO_MULTICAST_GROUP_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEND_DATA_TO_MULTICAST_GROUP_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 201u16;

    async fn handle(
        &self,
        input: Self::Input,
        _ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The FORM of the addressed `Id` is settled before anything resolves it: an id that
        // is not one this service mints names no group at all, so it is bad input rather
        // than an absent resource, and a malformed id reaches no record and sends nothing.
        if let Some(refusal) = crate::state::malformed_multicast_group_id(&input.id) {
            return Err(SendDataToMulticastGroupErrorModeled::ValidationException(refusal).into());
        }

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            SendDataToMulticastGroupError::from(
                SendDataToMulticastGroupErrorModeled::InternalServerException(
                    InternalServerException {
                        message: Some("the iotwireless store is unavailable".to_string()),
                    },
                ),
            )
        })?;

        // ONE clock reading for the whole call, so the state the gate is decided on is the
        // state a refusal names.
        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();
        // `Id` is this operation's `@httpLabel`, so it ADDRESSES the group the frame goes out
        // to; an id the account does not hold — a group never created, or one since deleted
        // — is the modelled 404, worded by the one helper every multicast-group-addressing
        // operation refuses through.
        let group = store.multicast_groups.get_mut(&input.id).ok_or_else(|| {
            SendDataToMulticastGroupError::from(
                SendDataToMulticastGroupErrorModeled::ResourceNotFoundException(
                    crate::state::multicast_group_not_found(&input.id),
                ),
            )
        })?;

        // A multicast downlink is transmitted BY the group's session, so it is served only
        // while one is open: a group that never had a session, one whose session has not
        // reached its start instant yet, and one whose session has closed again are all
        // refused on the state the group is in — named in the refusal, so a caller probing a
        // group's readiness can tell this from the 404 for a group that does not exist.
        if !group.session_is_open(now) {
            let current_state = group.reported_status(now);
            return Err(SendDataToMulticastGroupErrorModeled::ValidationException(
                crate::state::multicast_group_state_not_allowed(&input.id, &current_state),
            )
            .into());
        }

        // The frame is recorded on the group that carried it, under the `MessageId` this call
        // answers with: the send's whole effect is that one record, so the id a caller is
        // handed names a message the store holds rather than a value minted for the response
        // alone.
        let message_id = group.record_multicast_downlink(
            input.payload_data.clone(),
            input
                .wireless_metadata
                .lo_ra_wan
                .as_ref()
                .and_then(|lorawan| lorawan.f_port),
            now,
        );
        Ok(SendDataToMulticastGroupOutput {
            message_id: Some(message_id),
        })
    }
}

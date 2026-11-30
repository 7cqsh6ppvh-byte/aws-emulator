// SPDX-License-Identifier: CC0-1.0

//! @op DeleteMLConfiguration
//! Releases the ML configuration of one membership.
//!
//! The one record `PutMLConfiguration` assigned is what this releases, so after it
//! `GetMLConfiguration` reports that membership holds none; a membership this endpoint holds
//! no configuration for is refused the modelled `ResourceNotFoundException` (404).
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
//! # Modeled contract for `DeleteMLConfiguration`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json")
//! ```
//!
//! Deletes a ML modeling configuration.
//!
//! ## Input
//!
//! * `membershipIdentifier` (UUID, len 36..36, pattern
//!   ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$) **required** — The
//!   membership ID of the of the member that is deleting the ML modeling configuration.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action.
//! * `ResourceNotFoundException` (HTTP 404) — The resource you are requesting does not exist.
//! * `ThrottlingException` (HTTP 429) — The request was denied due to request throttling.
//! * `ValidationException` (HTTP 400) — The request parameters for this request are
//!   incorrect.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `DeleteMLConfigurationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json");

#[derive(Debug, Clone, Default)]
pub struct DeleteMLConfigurationOutput;

impl DeleteMLConfigurationOutput {
    // `with_http` carries this operation's modelled response status. Remove it and
    // the status falls back to the protocol default, so a modelled 204 answers 200.
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    )
    .with_http(::aws_smithy_schema::traits::HttpTrait::new(
        "DELETE",
        "/memberships/{membershipIdentifier}/ml-configurations",
        Some(200u16),
    ));
}

pub static DELETE_ML_CONFIGURATION_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema = &DeleteMLConfigurationOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for DeleteMLConfigurationOutput {
    fn serialize_members(&self, _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer) -> Result<(), ::aws_smithy_schema::serde::SerdeError> { Ok(()) }
}

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `DeleteMLConfigurationError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.cleanroomsml#DeleteMLConfiguration")]
#[derive(Debug)]
pub enum DeleteMLConfigurationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::delete_ml_configuration::DeleteMLConfigurationError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type DeleteMLConfigurationError = crate::scaffolded::Scaffolded<DeleteMLConfigurationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<DeleteMLConfigurationErrorModeled> for DeleteMLConfigurationError {
    fn from(modeled: DeleteMLConfigurationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `DeleteMLConfiguration` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct DeleteMLConfiguration<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> DeleteMLConfiguration<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for DeleteMLConfiguration<Eng>
{
    type Input = DeleteMLConfigurationInput;
    type Output = DeleteMLConfigurationOutput;
    type Error = DeleteMLConfigurationError;

    const NAME: &'static str = "DeleteMLConfiguration";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DELETE_ML_CONFIGURATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = DELETE_ML_CONFIGURATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The endpoint the request reached is the scope the configuration is released in:
        // a Clean Rooms ML endpoint holds what was assigned through its own region.
        let region = crate::state::request_region(ctx.parts());
        // See `CreateTrainingDataset` for why an engine with no store for this service
        // answers the scaffold's 501.
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::scaffolded::Scaffolded::not_implemented(Self::NAME));
        };

        // A membership this endpoint holds no configuration for has nothing to release:
        // the modelled `ResourceNotFoundException` (404), the same refusal a read of it
        // answers, rather than a success that released nothing.
        if state
            .lock()
            .remove_ml_configuration(&input.membership_identifier, &region)
            .is_none()
        {
            return Err(DeleteMLConfigurationErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(
                    crate::state::KIND_ML_CONFIGURATION,
                    &input.membership_identifier,
                ),
            )
            .into());
        }

        Ok(DeleteMLConfigurationOutput)
    }
}

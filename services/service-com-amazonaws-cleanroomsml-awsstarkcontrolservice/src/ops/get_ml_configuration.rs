// SPDX-License-Identifier: CC0-1.0

//! @op GetMLConfiguration
//! Reports the ML configuration assigned to one membership.
//!
//! The one record `PutMLConfiguration` assigned is what this answers from, so the location it
//! reports is the one most recently assigned through this endpoint's region, and a membership
//! that holds none — never configured, or configured and since released by
//! `DeleteMLConfiguration` — is refused the modelled `ResourceNotFoundException` (404).
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read it through the guard it hands back.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `GetMLConfiguration`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json")
//! ```
//!
//! Returns information about a specific ML configuration.
//!
//! ## Input
//!
//! * `membershipIdentifier` (UUID, len 36..36, pattern
//!   ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$) **required** — The
//!   membership ID of the member that owns the ML configuration you want to return
//!   information about.
//!
//! ## Output
//!
//! * `createTime` (Timestamp) **required** — The time at which the ML configuration was
//!   created.
//! * `defaultOutputLocation` (MLOutputConfiguration) **required** — The Amazon S3 location
//!   where ML model output is stored.
//! * `membershipIdentifier` (UUID, len 36..36, pattern
//!   ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$) **required** — The
//!   membership ID of the member that owns the ML configuration you requested.
//! * `updateTime` (Timestamp) **required** — The most recent time at which the ML
//!   configuration was updated.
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
// `GetMLConfigurationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetMLConfigurationError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.cleanroomsml#GetMLConfiguration")]
#[derive(Debug)]
pub enum GetMLConfigurationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_ml_configuration::GetMLConfigurationError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type GetMLConfigurationError = crate::scaffolded::Scaffolded<GetMLConfigurationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<GetMLConfigurationErrorModeled> for GetMLConfigurationError {
    fn from(modeled: GetMLConfigurationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetMLConfiguration` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct GetMLConfiguration<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetMLConfiguration<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetMLConfiguration<Eng>
{
    type Input = GetMLConfigurationInput;
    type Output = GetMLConfigurationOutput;
    type Error = GetMLConfigurationError;

    const NAME: &'static str = "GetMLConfiguration";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_ML_CONFIGURATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_ML_CONFIGURATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // This operation reports on the store; the region the request was signed for is
        // the endpoint it reached, and a Clean Rooms ML endpoint is regional.
        let region = crate::state::request_region(ctx.parts());
        // See `CreateTrainingDataset` for why an engine with no store for this service
        // answers the scaffold's 501.
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::scaffolded::Scaffolded::not_implemented(Self::NAME));
        };

        let store = state.lock();
        // A membership holds at most one ML configuration, and it is addressed by that
        // membership alone: a membership this endpoint holds none for has nothing to
        // report, which is the modelled `ResourceNotFoundException` (404) and not an
        // answer carrying a location nothing assigned.
        let Some(configuration) =
            store.ml_configuration(&input.membership_identifier, &region)
        else {
            return Err(GetMLConfigurationErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(
                    crate::state::KIND_ML_CONFIGURATION,
                    &input.membership_identifier,
                ),
            )
            .into());
        };

        Ok(GetMLConfigurationOutput {
            membership_identifier: configuration.membership_identifier.clone(),
            default_output_location: configuration.default_output_location.clone(),
            create_time: ::aws_smithy_types::DateTime::from(configuration.create_time),
            update_time: ::aws_smithy_types::DateTime::from(configuration.update_time),
        })
    }
}

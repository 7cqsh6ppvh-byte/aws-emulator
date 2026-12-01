// SPDX-License-Identifier: CC0-1.0

//! @op PutMLConfiguration
//! Assigns the ML configuration of one membership.
//!
//! A membership holds at most one, so an assignment over an existing one REPLACES the
//! location that one carried — `GetMLConfiguration` then reports the location this call
//! carried, under the instant the membership was first configured. The membership is the
//! resource the configuration belongs to, so it is read from the service that owns it
//! ([`crate::state::membership_collaboration`]) before anything is persisted, and the
//! service access role the configuration carries has to be able to WRITE the location it
//! points at ([`crate::state::ml_output_location`]) for the assignment to mean anything.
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
//! # Modeled contract for `PutMLConfiguration`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json")
//! ```
//!
//! Assigns information about an ML configuration.
//!
//! ## Input
//!
//! * `defaultOutputLocation` (MLOutputConfiguration) **required** — The default Amazon S3
//!   location where ML output is stored for the specified member.
//! * `membershipIdentifier` (UUID, len 36..36, pattern
//!   ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$) **required** — The
//!   membership ID of the member that is being configured.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action.
//! * `ThrottlingException` (HTTP 429) — The request was denied due to request throttling.
//! * `ValidationException` (HTTP 400) — The request parameters for this request are
//!   incorrect.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `PutMLConfigurationError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json");

#[derive(Debug, Clone, Default)]
pub struct PutMLConfigurationOutput;

impl PutMLConfigurationOutput {
    // `with_http` carries this operation's modelled response status. Remove it and
    // the status falls back to the protocol default, so a modelled 204 answers 200.
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    )
    .with_http(::aws_smithy_schema::traits::HttpTrait::new(
        "PUT",
        "/memberships/{membershipIdentifier}/ml-configurations",
        Some(200u16),
    ));
}

pub static PUT_ML_CONFIGURATION_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema = &PutMLConfigurationOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for PutMLConfigurationOutput {
    fn serialize_members(&self, _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer) -> Result<(), ::aws_smithy_schema::serde::SerdeError> { Ok(()) }
}

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `PutMLConfigurationError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.cleanroomsml#PutMLConfiguration")]
#[derive(Debug)]
pub enum PutMLConfigurationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::put_ml_configuration::PutMLConfigurationError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type PutMLConfigurationError = crate::scaffolded::Scaffolded<PutMLConfigurationErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<PutMLConfigurationErrorModeled> for PutMLConfigurationError {
    fn from(modeled: PutMLConfigurationErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `PutMLConfiguration` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct PutMLConfiguration<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> PutMLConfiguration<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for PutMLConfiguration<Eng>
{
    type Input = PutMLConfigurationInput;
    type Output = PutMLConfigurationOutput;
    type Error = PutMLConfigurationError;

    const NAME: &'static str = "PutMLConfiguration";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::PUT_ML_CONFIGURATION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = PUT_ML_CONFIGURATION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The region the request was signed for is the endpoint it reached, and a Clean
        // Rooms ML endpoint is regional: the configuration is assigned at that endpoint.
        let region = crate::state::request_region(ctx.parts());
        // See `CreateTrainingDataset` for why an engine with no store for this service
        // answers the scaffold's 501.
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(crate::scaffolded::Scaffolded::not_implemented(Self::NAME));
        };

        // The configuration belongs to a membership, which is a Clean Rooms resource, so
        // the membership is read from the service that owns it: a membership this endpoint
        // does not hold is nothing to configure, and nothing is persisted for it. This
        // operation models no not-found error (only access, throttling and validation), so
        // the refusal is the modelled `ValidationException` (400), stating the membership
        // the way this service states one it cannot resolve. The read is taken before this
        // service's store is locked, so only one store is ever held at a time.
        if crate::state::membership_collaboration(
            &*self.engine,
            &input.membership_identifier,
            &region,
        )
        .is_none()
        {
            return Err(PutMLConfigurationErrorModeled::ValidationException(
                ValidationException {
                    message: crate::state::resource_not_found(
                        crate::state::KIND_MEMBERSHIP,
                        &input.membership_identifier,
                    )
                    .message,
                },
            )
            .into());
        }

        // The configuration names where ML output goes and the service access role it is
        // stored under, so an output location that role may not WRITE is a location no output
        // could ever reach: it is refused with the modelled `AccessDeniedException` (403) and
        // nothing is persisted for it, which is the whole question
        // [`crate::state::ml_output_location`] answers. Asked before this service's store is
        // locked, because it awaits the two services that hold the answer.
        if let Some(refusal) = crate::state::ml_output_location::withheld_output_write_access(
            ctx,
            &region,
            &input.default_output_location,
        )
        .await
        {
            return Err(PutMLConfigurationErrorModeled::AccessDeniedException(
                AccessDeniedException { message: refusal },
            )
            .into());
        }

        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();

        // The store is bounded: past its quota an assignment that would add ANOTHER record
        // is refused rather than growing the store without end, exactly as every create of
        // this service is bounded. A replacement of a configuration the store already holds
        // adds no record, so it needs no room. This operation models no
        // `ServiceQuotaExceededException`, so the refusal is the modelled
        // `ValidationException` (400) reporting the bound it hit — the same answer
        // `CreateTrainingDataset` gives past the same bound, through the same declared
        // client-error channel.
        let assigned_before = store
            .ml_configuration(&input.membership_identifier, &region)
            .is_some();
        if !assigned_before && store.ml_configurations.len() >= crate::state::RESOURCE_QUOTA {
            return Err(PutMLConfigurationErrorModeled::ValidationException(
                ValidationException {
                    message: format!(
                        "this account already holds the maximum of {} ML configurations; \
                         delete one before assigning another",
                        crate::state::RESOURCE_QUOTA
                    ),
                },
            )
            .into());
        }

        store.put_ml_configuration(
            &input.membership_identifier,
            &region,
            input.default_output_location,
            now,
        );

        Ok(PutMLConfigurationOutput)
    }
}

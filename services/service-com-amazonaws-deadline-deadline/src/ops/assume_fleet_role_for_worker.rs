// SPDX-License-Identifier: CC0-1.0

//! @op AssumeFleetRoleForWorker
//!
//! "Get credentials from the fleet role for a worker" — the credentials a worker signs its
//! own calls to this service as. Two facts decide the answer, both read from stored state:
//!
//! * WHICH worker is asking. A worker is reached only through its own fleet and that fleet
//!   only through its own farm, so a worker the named fleet does not hold — one of another
//!   fleet, or one already deleted — is the 404 of this error class, naming the level that
//!   is missing. Nothing about the worker's `WorkerStatus` gates the call: the fleet role is
//!   what the agent talks to the service with at every point of its life, so a worker that
//!   has only just registered and one that has reported itself stopped are both vended it.
//! * what the credentials ARE is a session of the FLEET's own `roleArn` — "the IAM role ARN
//!   for the role that the fleet's workers will use" — minted through the role-session mint
//!   ([`crate::state::vend_role_session`]), so a request signed with them is resolved as that
//!   role everywhere. A fleet's `roleArn` is `@required`, so there is always one to vend and
//!   this response's `credentials` member is `@required` in turn.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `AssumeFleetRoleForWorker`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-deadline-deadline/smithy-model/com-amazonaws-deadline-deadline.json")
//! ```
//!
//! Get credentials from the fleet role for a worker.
//!
//! ## Input
//!
//! * `farmId` (FarmId, pattern ^farm-[0-9a-f]{32}$) **required** — The farm ID for the
//!   fleet's farm.
//! * `fleetId` (FleetId, pattern ^fleet-[0-9a-f]{32}$) **required** — The fleet ID that
//!   contains the worker.
//! * `workerId` (WorkerId, pattern ^worker-[0-9a-f]{32}$) **required** — The ID of the worker
//!   assuming the fleet role.
//!
//! ## Output
//!
//! * `credentials` (AwsCredentials) **required** — The credentials for the worker.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You don't have permission to perform the action.
//! * `ConflictException` (HTTP 409) — Your request has conflicting operations. This can occur
//!   if you're trying to perform more than one operation on the same resource at the same
//!   time.
//! * `InternalServerErrorException` (HTTP 500) — Deadline Cloud can't process your request
//!   right now. Try again later.
//! * `ResourceNotFoundException` (HTTP 404) — The requested resource can't be found.
//! * `ThrottlingException` (HTTP 429) — Your request exceeded a request rate quota.
//! * `ValidationException` (HTTP 400) — The request isn't valid. This can occur if your
//!   request contains malformed JSON or unsupported characters.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `AssumeFleetRoleForWorkerError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-deadline-deadline.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `AssumeFleetRoleForWorkerError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.deadline#AssumeFleetRoleForWorker")]
#[derive(Debug)]
pub enum AssumeFleetRoleForWorkerErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerErrorException(InternalServerErrorException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::assume_fleet_role_for_worker::AssumeFleetRoleForWorkerError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type AssumeFleetRoleForWorkerError = crate::scaffolded::Scaffolded<AssumeFleetRoleForWorkerErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<AssumeFleetRoleForWorkerErrorModeled> for AssumeFleetRoleForWorkerError {
    fn from(modeled: AssumeFleetRoleForWorkerErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `AssumeFleetRoleForWorker` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct AssumeFleetRoleForWorker<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> AssumeFleetRoleForWorker<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for AssumeFleetRoleForWorker<Eng>
{
    type Input = AssumeFleetRoleForWorkerInput;
    type Output = AssumeFleetRoleForWorkerOutput;
    type Error = AssumeFleetRoleForWorkerError;

    const NAME: &'static str = "AssumeFleetRoleForWorker";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::ASSUME_FLEET_ROLE_FOR_WORKER_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::ASSUME_FLEET_ROLE_FOR_WORKER_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(
                AssumeFleetRoleForWorkerErrorModeled::InternalServerErrorException(
                    crate::state::state_unavailable(),
                )
                .into(),
            );
        };

        // Which role is to be vended, and whether this worker may hold it, is the whole of
        // what this call reads: the store guard is given up before the token service's own
        // stores are reached (see [`crate::state::vend_role_session`]).
        let role_arn = {
            let store = state.lock();
            // The worker is reached only through its own farm and fleet, so every level the
            // path names is reported as itself.
            if store.farm(&input.farm_id).is_none() {
                return Err(AssumeFleetRoleForWorkerErrorModeled::ResourceNotFoundException(
                    crate::state::not_found(crate::state::RESOURCE_TYPE_FARM, &input.farm_id),
                )
                .into());
            }
            let Some(fleet) = store.fleet(&input.farm_id, &input.fleet_id) else {
                return Err(AssumeFleetRoleForWorkerErrorModeled::ResourceNotFoundException(
                    crate::state::not_found(crate::state::RESOURCE_TYPE_FLEET, &input.fleet_id),
                )
                .into());
            };
            if !fleet.workers.contains_key(&input.worker_id) {
                return Err(AssumeFleetRoleForWorkerErrorModeled::ResourceNotFoundException(
                    crate::state::not_found(crate::state::RESOURCE_TYPE_WORKER, &input.worker_id),
                )
                .into());
            }
            // Whatever status the worker is in, the role it signs as is the one its fleet
            // carries: the fleet's `roleArn` is `@required`, so a held fleet always has one.
            fleet.role_arn.clone()
        };

        // The session is named after the worker that holds it, so the principal a call made
        // with these credentials reads as names the worker the fleet role was vended to.
        let credentials = crate::state::vend_role_session(
            &*self.engine,
            ctx.credential_store(),
            ::std::time::SystemTime::now(),
            &role_arn,
            &input.worker_id,
        )
        .ok_or_else(|| {
            AssumeFleetRoleForWorkerError::from(
                AssumeFleetRoleForWorkerErrorModeled::InternalServerErrorException(
                    crate::state::state_unavailable(),
                ),
            )
        })?;

        Ok(AssumeFleetRoleForWorkerOutput { credentials })
    }
}

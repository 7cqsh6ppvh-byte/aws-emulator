// SPDX-License-Identifier: CC0-1.0

//! @op StartFuotaTask
//! IMPLEMENTED: schedules a FUOTA task's firmware-transfer session, once the task's own
//! firmware image can be read under the task's own role. This is the ONLY file to touch for
//! this operation.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `StartFuotaTask::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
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
//! # Modeled contract for `StartFuotaTask`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-iotwireless-iotwireless/smithy-model/com-amazonaws-iotwireless-iotwireless.json")
//! ```
//!
//! Starts a FUOTA task.
//!
//! ## Input
//!
//! * `Id` (FuotaTaskId, len 0..256) **required** — The ID of a FUOTA task.
//! * `LoRaWAN` (LoRaWANStartFuotaTask) — The LoRaWAN information used to start a FUOTA task.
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
// `StartFuotaTaskError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-iotwireless-iotwireless.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `StartFuotaTaskError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.iotwireless#StartFuotaTask")]
#[derive(Debug)]
pub enum StartFuotaTaskErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::start_fuota_task::StartFuotaTaskError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type StartFuotaTaskError = crate::scaffolded::Scaffolded<StartFuotaTaskErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<StartFuotaTaskErrorModeled> for StartFuotaTaskError {
    fn from(modeled: StartFuotaTaskErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `StartFuotaTask` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct StartFuotaTask<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> StartFuotaTask<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for StartFuotaTask<Eng>
{
    type Input = StartFuotaTaskInput;
    type Output = StartFuotaTaskOutput;
    type Error = StartFuotaTaskError;

    const NAME: &'static str = "StartFuotaTask";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_FUOTA_TASK_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_FUOTA_TASK_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 204u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            StartFuotaTaskError::from(StartFuotaTaskErrorModeled::InternalServerException(
                InternalServerException {
                    message: Some("the iotwireless store is unavailable".to_string()),
                },
            ))
        })?;

        // What the addressed task carries, read under the guard and the guard then dropped:
        // the image question below is AWAITED (it is put to the components that hold the
        // object and the role), so nothing of this store is held while it is in flight.
        //
        // `Id` is this operation's `@httpLabel`, so it ADDRESSES the task whose session is
        // being started; an id the account does not hold — a task never created, or one
        // since deleted — is the modelled 404, worded by the one helper every
        // FUOTA-task-addressing operation refuses through.
        let (image, role, already_scheduled) = {
            let store = state.lock();
            let task = store
                .fuota_tasks
                .get(&input.id)
                .ok_or_else(|| task_not_found(&input.id))?;
            (
                task.firmware_update_image.clone(),
                task.firmware_update_role.clone(),
                task.start_time.is_some(),
            )
        };

        // `StartTime` is a `@timestampFormat("date-time")` member, so the caller sent an
        // RFC-3339 string and the codec handed back the instant it names. A start time
        // must be ahead of now: a session cannot open in the past, and an instant the
        // platform's own clock type cannot represent is as unstartable as one already
        // gone. A request that names no start time schedules the session for now, which is
        // what asking to start a task without saying when means.
        //
        // The ORDER is deliberate and is the one the whole service uses: what the REQUEST
        // says is checked before what the TASK's state says, so a malformed schedule is
        // refused as the bad input it is whatever state the task is in — the same order
        // `StartMulticastGroupSession` checks its session plan in before it resolves the
        // group. A second start carrying a past instant is therefore the 400, not the 409
        // below.
        let now = ::std::time::SystemTime::now();
        let start_time = match input.lo_ra_wan.as_ref().and_then(|lorawan| lorawan.start_time) {
            Some(requested) => ::std::time::SystemTime::try_from(requested)
                .ok()
                .filter(|start| *start > now)
                .ok_or_else(|| {
                    StartFuotaTaskError::from(StartFuotaTaskErrorModeled::ValidationException(
                        ValidationException {
                            message: Some(
                                crate::state::FUOTA_START_TIME_NOT_IN_FUTURE_MESSAGE.to_string(),
                            ),
                        },
                    ))
                })?,
            None => now,
        };

        // A task's session is started once: its start time is the schedule the transfer
        // runs to, so a second start conflicts with the one already set rather than
        // re-scheduling it.
        if already_scheduled {
            return Err(task_start_time_already_set(&input.id));
        }

        // Starting the task is the service taking the task's own firmware image AS the
        // task's own role, so a start is accepted only where that image can be read under
        // that role: an object the store holds nothing at, and permissions in force that do
        // not allow its read, are each refused here with the sentence naming the bucket, the
        // key and the role — and the task is left unscheduled, which is what makes the
        // refusal observable through its reader.
        let region = crate::state::request_region(ctx.parts());
        if let Some(refusal) =
            crate::state::firmware_image_read_refusal(ctx, &region, &image, &role).await
        {
            return Err(StartFuotaTaskErrorModeled::ValidationException(refusal).into());
        }

        // An accepted start is written onto the task: the instant its session opens, which
        // `GetFuotaTask` reports as `LoRaWAN.StartTime`, and the status a task with a
        // session waiting carries. The task is resolved again, because the store was not
        // held across the question above: a task deleted meanwhile is the same 404, and one
        // started meanwhile is the same conflict.
        let mut store = state.lock();
        let task = store
            .fuota_tasks
            .get_mut(&input.id)
            .ok_or_else(|| task_not_found(&input.id))?;
        if task.start_time.is_some() {
            return Err(task_start_time_already_set(&input.id));
        }
        task.schedule_session(start_time);

        Ok(StartFuotaTaskOutput {})
    }
}

/// The modelled 404 for an `Id` this account holds no FUOTA task under.
fn task_not_found(id: &str) -> StartFuotaTaskError {
    StartFuotaTaskErrorModeled::ResourceNotFoundException(crate::state::fuota_task_not_found(id))
        .into()
}

/// The modelled 409 for a task whose session start time is already set.
fn task_start_time_already_set(id: &str) -> StartFuotaTaskError {
    StartFuotaTaskErrorModeled::ConflictException(crate::state::fuota_task_start_time_already_set(
        id,
    ))
    .into()
}

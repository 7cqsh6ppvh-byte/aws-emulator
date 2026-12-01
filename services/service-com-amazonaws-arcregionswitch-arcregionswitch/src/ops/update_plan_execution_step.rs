// SPDX-License-Identifier: CC0-1.0

//! @op UpdatePlanExecutionStep
//!
//! Applies one `UpdatePlanExecutionStepAction` to ONE step of a plan execution, and
//! answers with the empty response the model declares.
//!
//! `skip` takes the step out of the execution's way — it reports `skipped` without having
//! been performed and the clock reaches the next step — which is how an operator gets a
//! switch past the step a failure paused it on; `switchToUngraceful` re-points that one
//! step at ungraceful mode. A step the clock has NOT reached is nothing to skip yet, and
//! one that has already ended is past updating. The whole transition lives in
//! [`crate::state::ComAmazonawsArcregionswitchArcregionswitchState::apply_step_update`],
//! so this handler and the clock's own progression cannot disagree about it.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request. Reach the
//! store through [`crate::state::service_state`] and read and write it through the guard
//! it hands back. `ctx` ([`smithy_server_runtime::OperationContext`]) carries request
//! metadata only; the engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `UpdatePlanExecutionStep`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json")
//! ```
//!
//! Updates a specific step in an in-progress plan execution. This operation allows you to
//! modify the step's comment or action.
//!
//! ## Input
//!
//! * `actionToTake` (UpdatePlanExecutionStepAction, one of: skip | switchToUngraceful)
//!   **required** — The updated action to take for the step. This can be used to skip or
//!   retry a step.
//! * `comment` (ExecutionComment, len ..1024) **required** — An optional comment about the
//!   plan execution.
//! * `executionId` (ExecutionId) **required** — The unique identifier of the plan execution
//!   containing the step to update.
//! * `planArn` (PlanArn, pattern
//!   ^arn:aws[a-zA-Z-]*:arc-region-switch::[0-9]{12}:plan/([a-zA-Z0-9](?:[a-zA-Z0-9-]{0,30}[a-zA-Z0-9])?):([a-z0-9]{6})$)
//!   **required** — The Amazon Resource Name (ARN) of the plan containing the execution step
//!   to update.
//! * `stepName` (String) **required** — The name of the execution step to update.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action. HTTP Status Code: 403
//! * `ResourceNotFoundException` (HTTP 404) — The specified resource was not found. HTTP
//!   Status Code: 404

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `UpdatePlanExecutionStepError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `UpdatePlanExecutionStepError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
// `IllegalStateException` and `InternalServerException` — shapes the SERVICE models, which
// this operation does not list — are widened in through `extra_errors`, so a step whose
// own state disallows the update, and an unreachable shared store, each have a modelled
// failure to answer with.
#[smithy_macros::operation_error(
    "com.amazonaws.arcregionswitch#UpdatePlanExecutionStep",
    extra_errors = ["IllegalStateException", "InternalServerException"]
)]
#[derive(Debug)]
pub enum UpdatePlanExecutionStepErrorModeled {
    AccessDeniedException(AccessDeniedException),
    IllegalStateException(IllegalStateException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::update_plan_execution_step::UpdatePlanExecutionStepError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type UpdatePlanExecutionStepError = crate::scaffolded::Scaffolded<UpdatePlanExecutionStepErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<UpdatePlanExecutionStepErrorModeled> for UpdatePlanExecutionStepError {
    fn from(modeled: UpdatePlanExecutionStepErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `UpdatePlanExecutionStep` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct UpdatePlanExecutionStep<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> UpdatePlanExecutionStep<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for UpdatePlanExecutionStep<Eng>
{
    type Input = UpdatePlanExecutionStepInput;
    type Output = UpdatePlanExecutionStepOutput;
    type Error = UpdatePlanExecutionStepError;

    const NAME: &'static str = "UpdatePlanExecutionStep";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::UPDATE_PLAN_EXECUTION_STEP_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::UPDATE_PLAN_EXECUTION_STEP_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // IAM decides before the resource's state is looked at, so a caller no
        // identity-based policy allows is told only that it is not authorized.
        crate::service::authorization::authorize(&*self.engine, ctx, Self::NAME, &input.plan_arn)
            .map_err(UpdatePlanExecutionStepErrorModeled::AccessDeniedException)?;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(
                UpdatePlanExecutionStepErrorModeled::InternalServerException(
                    InternalServerException {
                        message: "the Region switch plan store is unavailable".to_string(),
                    },
                )
                .into(),
            );
        };

        // The boundary validator refuses a value the `UpdatePlanExecutionStepAction` enum
        // does not declare before this handler runs, so this is unreachable; it refuses
        // the request rather than answering 501, which would mean "not written yet".
        let Some(update) = crate::state::StepUpdate::of(&input.action_to_take) else {
            return Err(crate::scaffolded::Scaffolded::validation(format!(
                "actionToTake: {} is not a plan execution step action",
                input.action_to_take
            )));
        };

        let now = ::std::time::SystemTime::now();
        // Materialise what the clock already made due first, so this update is applied to
        // the state a reader would see at the same instant — including the approval window
        // that has just closed on the step the request is about.
        crate::state::settle_due(&state, ctx.callback(), now).await;
        let mut store = state.lock();

        let key = (input.plan_arn.clone(), input.execution_id.clone());
        // `comment` is modelled required but documented optional, so an empty one is a
        // request that carries none rather than a comment that reads as nothing.
        let comment = (!input.comment.is_empty()).then(|| input.comment.clone());
        match store.apply_step_update(&key, update, &input.step_name, comment, now) {
            crate::state::StepUpdateOutcome::Applied => Ok(UpdatePlanExecutionStepOutput {}),
            crate::state::StepUpdateOutcome::NoSuchPlan => Err(
                UpdatePlanExecutionStepErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: crate::state::plan_not_found_message(&input.plan_arn),
                    },
                )
                .into(),
            ),
            crate::state::StepUpdateOutcome::NoSuchExecution => Err(
                UpdatePlanExecutionStepErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: crate::state::execution_not_found_message(&input.execution_id),
                    },
                )
                .into(),
            ),
            crate::state::StepUpdateOutcome::NoSuchStep => Err(
                UpdatePlanExecutionStepErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: format!(
                            "No step {} found for execution {}",
                            input.step_name, input.execution_id
                        ),
                    },
                )
                .into(),
            ),
            crate::state::StepUpdateOutcome::ExecutionEnded { state } => Err(
                UpdatePlanExecutionStepErrorModeled::IllegalStateException(IllegalStateException {
                    message: format!(
                        "The execution {} of plan {} is {state} and its steps can no longer be \
                         updated",
                        input.execution_id, input.plan_arn
                    ),
                })
                .into(),
            ),
            // The service's own sentence for a step the clock has not reached: there is
            // nothing to take out of the way until the execution stands on it.
            crate::state::StepUpdateOutcome::StepNotStarted => Err(
                crate::scaffolded::Scaffolded::validation(STEP_NOT_STARTED_REFUSAL),
            ),
            crate::state::StepUpdateOutcome::StepEnded { status } => Err(
                UpdatePlanExecutionStepErrorModeled::IllegalStateException(IllegalStateException {
                    message: format!(
                        "The step {} of execution {} is {status} and can no longer be {}",
                        input.step_name,
                        input.execution_id,
                        update.effect()
                    ),
                })
                .into(),
            ),
        }
    }
}

/// What a request asking to skip a step the clock has not reached is refused with.
///
/// Fixed text: it is the sentence the service emits, and it interpolates nothing — the
/// step is the one the caller named, and what the caller has to do is wait.
const STEP_NOT_STARTED_REFUSAL: &str = "Wait for the step to start before skipping";

// SPDX-License-Identifier: CC0-1.0

//! @op CancelPlanExecution
//!
//! Stops one in-progress plan execution, and answers with the empty response the model
//! declares.
//!
//! Cancelling prevents any further step of the execution from being processed: the clock
//! owes it nothing more, it reports `canceled` with an end time, the step the workflow
//! stood on is recorded as stopped from outside itself, and the plan it held is released,
//! so the plan can be deleted or executed again. An execution that has already reached a
//! state it never leaves has no further steps to prevent — and this operation models no
//! state error — so the call changes nothing and still answers 200. A plan or an execution
//! this emulator does not hold is the modelled `ResourceNotFoundException` (HTTP 404). The
//! whole transition lives in
//! [`crate::state::ComAmazonawsArcregionswitchArcregionswitchState::cancel_execution`], so
//! this handler and the clock's own progression cannot disagree about it.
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
//! # Modeled contract for `CancelPlanExecution`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json")
//! ```
//!
//! Cancels an in-progress plan execution. This operation stops the execution of the plan
//! and prevents any further steps from being processed. You must specify the plan ARN and
//! execution ID. You can also provide an optional comment explaining why the execution was
//! canceled.
//!
//! ## Input
//!
//! * `comment` (ExecutionComment, len ..1024) — A comment that you can enter about canceling
//!   a plan execution step.
//! * `executionId` (ExecutionId) **required** — The execution identifier of a plan execution.
//! * `planArn` (PlanArn, pattern
//!   ^arn:aws[a-zA-Z-]*:arc-region-switch::[0-9]{12}:plan/([a-zA-Z0-9](?:[a-zA-Z0-9-]{0,30}[a-zA-Z0-9])?):([a-z0-9]{6})$)
//!   **required** — The Amazon Resource Name (ARN) of the plan.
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
// `CancelPlanExecutionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json");

// The operation's MODELED errors. `InternalServerException` — a shape the SERVICE models,
// which this operation does not list — is widened in through `extra_errors`, so an
// unreachable shared store has a modelled server failure to answer with.
#[smithy_macros::operation_error(
    "com.amazonaws.arcregionswitch#CancelPlanExecution",
    extra_errors = ["InternalServerException"]
)]
#[derive(Debug)]
pub enum CancelPlanExecutionErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::cancel_plan_execution::CancelPlanExecutionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type CancelPlanExecutionError = crate::scaffolded::Scaffolded<CancelPlanExecutionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<CancelPlanExecutionErrorModeled> for CancelPlanExecutionError {
    fn from(modeled: CancelPlanExecutionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `CancelPlanExecution` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct CancelPlanExecution<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> CancelPlanExecution<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for CancelPlanExecution<Eng>
{
    type Input = CancelPlanExecutionInput;
    type Output = CancelPlanExecutionOutput;
    type Error = CancelPlanExecutionError;

    const NAME: &'static str = "CancelPlanExecution";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CANCEL_PLAN_EXECUTION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::CANCEL_PLAN_EXECUTION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // IAM decides before the resource's state is looked at, so a caller no
        // identity-based policy allows is told only that it is not authorized.
        crate::service::authorization::authorize(&*self.engine, ctx, Self::NAME, &input.plan_arn)
            .map_err(CancelPlanExecutionErrorModeled::AccessDeniedException)?;
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(CancelPlanExecutionErrorModeled::InternalServerException(
                InternalServerException {
                    message: "the Region switch plan store is unavailable".to_string(),
                },
            )
            .into());
        };

        let now = ::std::time::SystemTime::now();
        // Materialise what the clock already made due first, so this cancel is applied to
        // the state a reader would see at the same instant — an execution the clock has
        // already ended is not one this call stops.
        crate::state::settle_due(&state, ctx.callback(), now).await;
        let mut store = state.lock();

        let key = (input.plan_arn.clone(), input.execution_id.clone());
        match store.cancel_execution(&key, input.comment, now) {
            // The execution was stopped; and one that had already ended has no further
            // step to prevent, which this operation models no error for. Both are the
            // empty response the model declares.
            crate::state::CancelOutcome::Canceled | crate::state::CancelOutcome::AlreadyEnded => {
                Ok(CancelPlanExecutionOutput {})
            }
            crate::state::CancelOutcome::NoSuchPlan => Err(
                CancelPlanExecutionErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: crate::state::plan_not_found_message(&input.plan_arn),
                    },
                )
                .into(),
            ),
            crate::state::CancelOutcome::NoSuchExecution => Err(
                CancelPlanExecutionErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        // This operation's own wording for an execution the addressed plan
                        // holds nothing under, rendered from the id the REQUEST carried.
                        message: crate::state::cancel_execution_not_found_message(
                            &input.execution_id,
                        ),
                    },
                )
                .into(),
            ),
        }
    }
}

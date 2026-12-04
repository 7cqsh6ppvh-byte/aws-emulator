// SPDX-License-Identifier: CC0-1.0

//! @op DeleteTrainingJob
//!
//! Releases the record of ONE training job: "after SageMaker deletes a training job, all of
//! the metadata for the training job is lost … After deleting the job, you can reuse its name
//! to create another training job" (this operation's own doc). So the stored job is removed
//! outright and nothing of it is reported afterwards — a later describe answers the
//! training-job family's not-found refusal, and a create may take the name again.
//!
//! The precondition is the operation's own documented one: only a job in a TERMINAL state
//! (`Completed`, `Failed`, `Stopped`) that retains no `Available` managed warm pool may go,
//! and a job that is still `InProgress` or `Stopping` is refused with the modelled
//! `ResourceInUse` rather than destroyed under its own run. The status it is judged on is the
//! one a read would report at this instant, so whatever the clock already owed the job is
//! materialised first ([`crate::state::TrainingJob::settle_status`]) — the one write a
//! judgement may make, because it fell due whether or not anybody called.
//!
//! What this call does NOT touch is the trial component SageMaker created FOR the job
//! (`crate::state::record_job_trial_component`): a component is an Amazon SageMaker
//! Experiments entity of its own, with its own `DeleteTrialComponent`, so losing the job's
//! metadata leaves it listed — sourced at an ARN no job answers for, which is exactly what
//! its reader then reports.
//!
//! ---
//!
//! # Modeled contract for `DeleteTrainingJob`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json")
//! ```
//!
//! Deletes a training job. After SageMaker deletes a training job, all of the metadata for
//! the training job is lost. You can delete only training jobs that are in a terminal state
//! (Stopped, Failed, or Completed) and don't retain an Available managed warm pool. You
//! cannot delete a job that is in the InProgress or Stopping state. After deleting the job,
//! you can reuse its name to create another training job.
//!
//! ## Input
//!
//! * `TrainingJobName` (TrainingJobName, len 1..63, pattern
//!   ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$) **required** — The name of the training job to
//!   delete.
//!
//! ## Errors
//!
//! * `ResourceInUse` (HTTP 400) — Resource being accessed is in use.
//! * `ResourceNotFound` (HTTP 400) — Resource being access is not found.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `DeleteTrainingJobError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-sagemaker-sagemaker.json");

#[derive(Debug, Clone, Default)]
pub struct DeleteTrainingJobOutput;

impl DeleteTrainingJobOutput {
    // `with_http` carries this operation's modelled response status. Remove it and
    // the status falls back to the protocol default, so a modelled 204 answers 200.
    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static("smithy.api#Unit", "smithy.api", "Unit"),
        ::aws_smithy_schema::ShapeType::Structure,
        &[],
    );
}

pub static DELETE_TRAINING_JOB_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema = &DeleteTrainingJobOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for DeleteTrainingJobOutput {
    fn serialize_members(&self, _s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer) -> Result<(), ::aws_smithy_schema::serde::SerdeError> { Ok(()) }
}

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `DeleteTrainingJobError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.sagemaker#DeleteTrainingJob")]
#[derive(Debug)]
pub enum DeleteTrainingJobErrorModeled {
    ResourceInUse(ResourceInUse),
    ResourceNotFound(ResourceNotFound),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::delete_training_job::DeleteTrainingJobError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type DeleteTrainingJobError = crate::scaffolded::Scaffolded<DeleteTrainingJobErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<DeleteTrainingJobErrorModeled> for DeleteTrainingJobError {
    fn from(modeled: DeleteTrainingJobErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `DeleteTrainingJob` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct DeleteTrainingJob<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> DeleteTrainingJob<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for DeleteTrainingJob<Eng>
{
    type Input = DeleteTrainingJobInput;
    type Output = DeleteTrainingJobOutput;
    type Error = DeleteTrainingJobError;

    const NAME: &'static str = "DeleteTrainingJob";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::DELETE_TRAINING_JOB_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = DELETE_TRAINING_JOB_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let state = crate::state::service_state(&*self.engine)
            .ok_or_else(|| crate::scaffolded::Scaffolded::validation(crate::state::NO_STATE))?;

        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();
        // `TrainingJobName` is unique within an account and Region and is keyed as sent, so
        // the lookup is the same one every training-job reader performs.
        let Some(job) = store.training_jobs.get_mut(&input.training_job_name) else {
            // A name nothing created names no job, so there is nothing to release and nothing
            // is mutated. The training-job family answers a name it cannot resolve with the
            // 400 `ValidationException` carrying its fixed sentence — the same refusal
            // `DescribeTrainingJob` and `StopTrainingJob` answer — rather than with the
            // modelled `ResourceNotFound`.
            return Err(crate::scaffolded::Scaffolded::validation(
                crate::state::REQUESTED_RESOURCE_NOT_FOUND,
            ));
        };

        // Whatever the clock already owed this job is materialised FIRST, so the delete is
        // judged against the status a read would report at this instant rather than against a
        // stale one: a job whose run has just ended is deletable here even though no read has
        // reported it yet. That transition is a state change in its own right, so it leaves
        // the same record here as it does on a reporting path.
        let settled = job.settle_status(now);
        let arn = job.arn.clone();
        // "You can delete only training jobs that are in a terminal state (Stopped, Failed,
        // or Completed) and don't retain an Available managed warm pool. You cannot delete a
        // job that is in the InProgress or Stopping state": the one precondition, read off the
        // record. Both halves are reachable — every non-terminal span is never zero — and the
        // job SURVIVES the refusal, so a later read still replays it.
        let in_use = if !job.is_terminal() {
            Some(format!("it is in the {} state", job.status))
        } else if job
            .warm_pool_status
            .as_ref()
            .is_some_and(|warm_pool| warm_pool.status == WARM_POOL_AVAILABLE)
        {
            Some(format!("it retains an {WARM_POOL_AVAILABLE} managed warm pool"))
        } else {
            None
        };
        if let Some(reason) = in_use {
            let refusal = DeleteTrainingJobErrorModeled::ResourceInUse(ResourceInUse {
                message: Some(format!(
                    "Unable to delete training job {} because {reason}. You can delete only \
                     training jobs that are in a terminal state (Stopped, Failed, or \
                     Completed) and don't retain an {WARM_POOL_AVAILABLE} managed warm pool.",
                    job.name
                )),
            });
            drop(store);
            if settled {
                crate::state::record_state_change(Self::NAME, &arn, ctx);
            }
            return Err(refusal.into());
        }

        // "All of the metadata for the training job is lost": the record itself is all there
        // is to release, so the name is free for another create from here on and every reader
        // of it answers as it did before the job existed.
        store.training_jobs.remove(&input.training_job_name);
        // Every decision is taken under the one guard; it is released before anything is
        // recorded, so no record is emitted while the store is locked.
        drop(store);

        crate::state::record_state_change(Self::NAME, &arn, ctx);
        Ok(DeleteTrainingJobOutput)
    }
}

/// The `WarmPoolResourceStatus` member a RETAINED warm pool carries, which is the one the
/// documented precondition above names (`smithy_query(query="shape",
/// shape="WarmPoolResourceStatus")`: Available | InUse | Reused | Terminated).
const WARM_POOL_AVAILABLE: &str = "Available";

// SPDX-License-Identifier: CC0-1.0

//! The STEPS of a workflow run: what the run recorded about each step of the document it ran,
//! and what a read of one step reports.
//!
//! `GetWorkflowStepExecution` "retrieves runtime information for a specific runtime instance of
//! the workflow step", named by a `stepExecutionId` — "the unique identifier for the runtime
//! instance of the workflow step". A runtime instance of a step exists because a RUN of a
//! workflow ran that step, and a run exists because a BUILD ran the workflow
//! ([`super::WorkflowExecutionRecord`]) — so a step's runtime instance is a fact of that run,
//! recorded where the run starts and held ON the run it belongs to. A build version this store
//! forgets takes its runs, and their steps, with it.
//!
//! What each step instance HOLDS is what the run established and nothing else:
//!
//! * the id Image Builder assigned it ([`new_workflow_step_execution_id`]), which is what a
//!   read names it by. The VALUE is per-run and is not a requirement — nothing can predict one
//!   — so it is minted the way every other id of this service is ([`super::new_uuid`]) behind
//!   the prefix the modelled `WorkflowStepExecutionId` pattern requires;
//! * what the workflow DOCUMENT declared for the step ([`super::DeclaredWorkflowStep`]): its
//!   name, its action, its description, the inputs its action was given, the mode it takes on
//!   failure, its timeout and its retry configuration. Those are properties of the document
//!   the run ran, so they are read off it once, where the run starts — exactly as the step
//!   COUNT a read of the run reports is ([`super::workflow_document_step_count`]). A workflow
//!   AWS itself owns is not a resource of this store and this emulator holds no document for
//!   one, so a run of one records no step and claims nothing about the steps it ran.
//!
//! Everything a read reports that the CLOCK decides is derived from the build the step's run
//! belongs to rather than stored, through the one outcome reading the run itself reports
//! ([`super::WorkflowExecutionRecord::outcome_at`]): this emulator runs a build as ONE span
//! ([`super::IMAGE_BUILD_SPAN`]), so the steps of a workflow of that build run for exactly that
//! span — they start when the build was queued and reach their terminal status when the build
//! reaches its own. Nothing is written when a step is read.
//!
//! The listing of a run's steps (`ListWorkflowStepExecutions`) reports the same records through
//! the same reading ([`WorkflowStepRunRecord::metadata`]), so a listed entry and a read of the
//! entry it names cannot disagree.

use std::time::SystemTime;

use crate::ops::types::{GetWorkflowStepExecutionOutput, WorkflowStepMetadata};

use super::{
    iso8601, new_uuid, ComAmazonawsImagebuilderImagebuilderState, DeclaredWorkflowStep,
    ImageBuildVersionRecord, WorkflowExecutionRecord,
};

/// The prefix the modelled `WorkflowStepExecutionId` requires of every step instance id
/// (`smithy_query(query="shape",shape="WorkflowStepExecutionId")`: `^step-` followed by the
/// 8-4-4-4-12 hex form this API's ids take).
pub const WORKFLOW_STEP_EXECUTION_ID_PREFIX: &str = "step-";

/// The kind of resource a report of a step instance this store holds nothing for names
/// ([`super::missing_resource_message`]).
///
/// A `stepExecutionId` is not an ARN, so it carries no resource type of its own to read one off
/// ([`super::arn_resource_type`]); the kind is this model's own name for the resource the id
/// identifies — the runtime instance of a workflow step, which this model carries as
/// `WorkflowStepExecution`.
pub const WORKFLOW_STEP_EXECUTION_RESOURCE_TYPE: &str = "WorkflowStepExecution";

/// The mode a step that configures none takes when its action fails.
///
/// The `onFailure` member's own rule: "Abort fails the workflow and rolls back completed steps.
/// Continue proceeds to the next step. If the step doesn't set a value, it defaults to Abort."
pub const DEFAULT_STEP_ON_FAILURE: &str = "Abort";

/// How many attempts a step that configures no retries is allowed.
///
/// The `maxAttempts` member's own rule: "the maximum number of attempts allowed for the
/// specified runtime instance of the workflow step, based on the retry configuration in the
/// workflow document. If the step doesn't configure retries, the maximum is one attempt."
pub const DEFAULT_STEP_MAX_ATTEMPTS: i32 = 1;

/// The attempt a step instance nothing has retried is on.
///
/// The `attemptNumber` member's own rule: "the current attempt number for the specified runtime
/// instance of the workflow step. The first run is attempt one. The number increases by one for
/// each retry" — and nothing in this emulator retries a step, so every instance it records is
/// on its first attempt.
pub const FIRST_STEP_ATTEMPT: i32 = 1;

/// The most steps of one workflow document a run records instances for.
///
/// A CHOSEN bound, like [`super::MAX_WAITING_WORKFLOW_STEPS`]: a workflow document arrives on a
/// request path, so how many records one run files cannot be left to the document.
pub const MAX_WORKFLOW_DOCUMENT_STEPS: usize = 1_000;

/// Mint the id Image Builder assigns one runtime instance of a workflow step.
///
/// The one mint of this crate ([`super::new_uuid`]) behind the prefix the modelled
/// `WorkflowStepExecutionId` requires, so an id names exactly one step instance for the same
/// reason every other id of this service is unique.
#[must_use]
pub fn new_workflow_step_execution_id() -> String {
    format!("{WORKFLOW_STEP_EXECUTION_ID_PREFIX}{}", new_uuid())
}

/// ONE runtime instance of a workflow step a run ran, as the run recorded it.
#[derive(Debug, Clone, Default)]
pub struct WorkflowStepRunRecord {
    /// The id Image Builder assigned this instance ([`new_workflow_step_execution_id`]), which
    /// is what a read names it by.
    pub step_execution_id: String,
    /// What the workflow document declared for the step this instance ran.
    pub declared: DeclaredWorkflowStep,
}

impl WorkflowStepRunRecord {
    /// The instance a run starts for the step the document declared as `declared`.
    #[must_use]
    pub fn started(declared: DeclaredWorkflowStep) -> Self {
        Self {
            step_execution_id: new_workflow_step_execution_id(),
            declared,
        }
    }

    /// This instance as the answer a read of it reports: the step as the document declared it,
    /// the run and the build it belongs to, and the status the build's own clock decides at the
    /// instant `at`.
    ///
    /// The status is the one the RUN reports ([`WorkflowExecutionRecord::outcome_at`]), so a
    /// step and the run that ran it cannot disagree about whether the work has finished: each
    /// of the four values that reading reports is a value of the modelled
    /// `WorkflowStepExecutionStatus` as well as of the run's own status enum
    /// (`smithy_query(query="shape",shape="WorkflowStepExecutionStatus")`). Nothing here
    /// retries, skips or rolls back a step: this emulator reports no step outcome it did not
    /// derive from the status of the build that ran the workflow.
    #[must_use]
    pub fn view(
        &self,
        build: &ImageBuildVersionRecord,
        run: &WorkflowExecutionRecord,
        at: SystemTime,
    ) -> GetWorkflowStepExecutionOutput {
        let outcome = WorkflowExecutionRecord::outcome_at(build, at);
        GetWorkflowStepExecutionOutput {
            // The request this answer names is reported by the operation that answers it,
            // which is where this service mints a request id.
            request_id: None,
            step_execution_id: Some(self.step_execution_id.clone()),
            workflow_build_version_arn: Some(run.workflow_build_version_arn.clone()),
            workflow_execution_id: Some(run.workflow_execution_id.clone()),
            // "The Amazon Resource Name (ARN) of the image build version that owns the
            // specified runtime instance of the workflow step", which is the build the run this
            // step belongs to is recorded on.
            image_build_version_arn: Some(build.arn.clone()),
            name: self.declared.name.clone(),
            description: self.declared.description.clone(),
            action: self.declared.action.clone(),
            status: Some(outcome.status.to_string()),
            // "Reports on the rollback status of the specified runtime instance of the workflow
            // step, if applicable. Rollback runs when the workflow execution fails": nothing
            // here rolls a step back, so there is no rollback to report on.
            rollback_status: None,
            // "The output message from the specified runtime instance of the workflow step, if
            // applicable": nothing of this step produced a message.
            message: None,
            inputs: self.declared.inputs.clone(),
            // "The output values that the specified runtime instance of the workflow step
            // produced": nothing of this step produced an output value.
            outputs: None,
            // "The timestamp when the specified runtime instance of the workflow step started":
            // the workflows of a build, and so their steps, start with the build, which is the
            // instant the build version records as its own.
            start_time: Some(build.date_created.clone()),
            end_time: outcome.ended_at.map(iso8601),
            on_failure: Some(
                self.declared
                    .on_failure
                    .clone()
                    .unwrap_or_else(|| DEFAULT_STEP_ON_FAILURE.to_string()),
            ),
            // "If the workflow document doesn't set a timeout for the step, Image Builder
            // applies the default timeout for the step's action. This field returns that value":
            // the per-action defaults are AWS's to publish and this emulator holds no catalogue
            // of them, so a step the document set no timeout for reports none rather than a
            // duration nothing stated.
            timeout_seconds: self.declared.timeout_seconds,
            attempt_number: Some(FIRST_STEP_ATTEMPT),
            max_attempts: Some(
                self.declared
                    .max_attempts
                    .unwrap_or(DEFAULT_STEP_MAX_ATTEMPTS),
            ),
        }
    }

    /// This instance as the modelled `WorkflowStepMetadata` one entry of the listing of a run's
    /// steps carries, read at the instant `at`.
    ///
    /// Every member it shares with a read of the instance is the same answer, read the same way
    /// ([`Self::view`]), so a listed entry and a read of the entry it names cannot disagree. The
    /// entry stands for a step of the run the request named, so it reports nothing about the run
    /// or the build that owns it — those are members of the listing's own answer, stated once
    /// there (the modelled `WorkflowStepMetadata` carries neither, nor the `onFailure` and
    /// `timeoutSeconds` a read of the step reports).
    #[must_use]
    pub fn metadata(
        &self,
        build: &ImageBuildVersionRecord,
        run: &WorkflowExecutionRecord,
        at: SystemTime,
    ) -> WorkflowStepMetadata {
        let read = self.view(build, run, at);
        WorkflowStepMetadata {
            step_execution_id: read.step_execution_id,
            name: read.name,
            description: read.description,
            action: read.action,
            status: read.status,
            rollback_status: read.rollback_status,
            message: read.message,
            inputs: read.inputs,
            outputs: read.outputs,
            start_time: read.start_time,
            end_time: read.end_time,
            attempt_number: read.attempt_number,
            max_attempts: read.max_attempts,
        }
    }
}

/// The operation a page token of the step listing of ONE workflow run is issued under. See
/// [`super::LIST_WORKFLOW_EXECUTIONS_OPERATION`].
pub const LIST_WORKFLOW_STEP_EXECUTIONS_OPERATION: &str = "ListWorkflowStepExecutions";

/// A deterministic rendering of which step instances one `ListWorkflowStepExecutions` request
/// asked for, so a token issued for one workflow run is refused for another.
///
/// `maxResults` is deliberately NOT part of it, for the reason
/// [`super::image_recipe_query_fingerprint`] states.
#[must_use]
pub fn workflow_step_execution_query_fingerprint(workflow_execution_id: &str) -> String {
    format!(
        "workflowExecutionId={};",
        super::text(Some(workflow_execution_id))
    )
}

impl ComAmazonawsImagebuilderImagebuilderState {
    /// The step instance `step_execution_id` names, together with the run and the image build
    /// version it belongs to, when a build of `request_region` recorded one.
    ///
    /// A step instance id is not an ARN, so it names no Region of its own: a step belongs to the
    /// run that ran it and a run to the build that ran it, and a regional endpoint reaches only
    /// the builds of its own Region ([`Self::image`]) — so an id minted by a build of another
    /// Region reaches nothing here, exactly as a run's own id does
    /// ([`Self::workflow_execution`]).
    #[must_use]
    pub fn workflow_step_execution(
        &self,
        step_execution_id: &str,
        request_region: &str,
    ) -> Option<(
        &ImageBuildVersionRecord,
        &WorkflowExecutionRecord,
        &WorkflowStepRunRecord,
    )> {
        self.images
            .values()
            .filter(|build| build.region == request_region)
            .find_map(|build| {
                build.workflow_executions.iter().find_map(|run| {
                    run.steps
                        .iter()
                        .find(|step| step.step_execution_id == step_execution_id)
                        .map(|step| (build, run, step))
                })
            })
    }

    /// The answer a read of the step instance `step_execution_id` names reports at the instant
    /// `at`, or `None` when no build of `request_region` recorded that instance.
    ///
    /// A pure read: the step, the run and the build that ran it are copied out as the modelled
    /// answer and nothing is written.
    #[must_use]
    pub fn workflow_step_execution_answer(
        &self,
        step_execution_id: &str,
        request_region: &str,
        at: SystemTime,
    ) -> Option<GetWorkflowStepExecutionOutput> {
        let (build, run, step) = self.workflow_step_execution(step_execution_id, request_region)?;
        Some(step.view(build, run, at))
    }
}

// SPDX-License-Identifier: CC0-1.0

//! What ONE ACTION EXECUTION reports: the record `ListActionExecutions` pages through,
//! built from the action's declaration and from the run the execution's plan holds for it
//! ([`execution::ActionRun`]).
//!
//! The status side of that is the part worth stating here: an action execution exists for
//! an action its execution has REACHED, and the status it carries is the outcome its own
//! run reported — or, while no outcome has been reported for it,
//! [`unreported_action_status`], which is what the execution's own state makes true of it.
//!
//! Nothing here reads the store: a record is built from one execution and one declaration,
//! so the listing cannot drift from what `GetPipelineState` reports about the same action.

use super::*;

/// One stored action execution: an action of a pipeline execution that the execution
/// has STARTED, as `ListActionExecutions` reports it.
///
/// Every member is either read from the declaration the execution runs, recorded when
/// the action started, or recorded when its outcome was reported — by an approver, by a
/// job worker, or by the execution plane's refusal to invent an outcome for work that
/// runs outside this emulator (see [`execution`]).
#[derive(Debug, Clone)]
pub struct ActionExecutionRecord {
    /// The generated id, modelled `ActionExecutionId`.
    pub action_execution_id: String,
    /// The execution this action execution belongs to.
    pub pipeline_execution_id: String,
    /// The pipeline whose execution it is, so the listing can select by pipeline.
    pub pipeline_name: String,
    /// The pipeline version the action ran at — the execution's version.
    pub pipeline_version: i32,
    /// The stage that contains the action.
    pub stage_name: String,
    /// The declared action's name.
    pub action_name: String,
    /// An `ActionExecutionStatus` value.
    pub status: String,
    /// When the action started.
    pub start_time: SystemTime,
    /// When this record last changed.
    pub last_update_time: SystemTime,
    /// The ARN of the principal that last changed this run, when a caller's own call did
    /// — the reviewer that answered an approval. `None` for a run only the execution
    /// plane moved.
    pub updated_by: Option<String>,
    /// The action's input, as its declaration configures it.
    pub input: ActionExecutionInput,
    /// What the action's run produced, once it has produced anything.
    pub output: Option<ActionExecutionOutput>,
}

impl ActionExecutionRecord {
    /// The action execution of `action_run` — the run of `action`, in `stage`, of
    /// `execution`.
    ///
    /// Everything about the RUN is read from the plan: the id it is reported under, the
    /// `ActionExecutionStatus` it carries, when it started, when it last changed and what
    /// its work produced.
    ///
    /// An action the execution has reached and that has not started its work yet is
    /// `InProgress`, which is what it is — for as long as the execution is still in
    /// flight. Once the execution has reached a terminal `PipelineExecutionStatus` that
    /// run was given up ([`unreported_action_status`]).
    ///
    /// The input is the declaration's: the action's type id, its configured
    /// `configuration`, the role that performs it, its Region, its variable namespace and
    /// the input artifacts it consumes — each by the name the declaration gives it,
    /// with no `s3location`, because the location an input artifact was read at is the
    /// producing action's output rather than this action's declaration.
    ///
    /// `ActionExecutionInput$roleArn` is "the ARN of the IAM service role that PERFORMS the
    /// declared action[, which] is assumed through the roleArn for the pipeline", so it is
    /// reported for an action a service role performs — the action's own `roleArn` when it
    /// declares one, else the pipeline's, which is what the second sentence names — and not
    /// at all for an action no service role performs
    /// ([`action_assumes_a_service_role`]), where the pipeline's role would attribute work
    /// to a role that did not do it.
    ///
    /// `updatedBy` is the identity of the principal that last changed the run, which is
    /// recorded on the run itself when a caller's own call moved it.
    pub(super) fn of(
        execution: &PipelineExecutionRecord,
        action_run: &ActionRun,
        stage_name: &str,
        action: &ActionDeclaration,
        declaration: &PipelineDeclaration,
        pipeline_region: Option<String>,
    ) -> Self {
        let configuration = action.configuration.clone();
        Self {
            action_execution_id: action_run.action_execution_id.clone(),
            pipeline_execution_id: execution.pipeline_execution_id.clone(),
            pipeline_name: execution.pipeline_name.clone(),
            pipeline_version: execution.pipeline_version,
            stage_name: stage_name.to_string(),
            action_name: action.name.clone(),
            status: action_run
                .status
                .clone()
                .unwrap_or_else(|| unreported_action_status(execution).to_string()),
            start_time: action_run.start_time.unwrap_or(execution.start_time),
            last_update_time: action_run.last_status_change,
            updated_by: action_run.last_updated_by.clone(),
            input: ActionExecutionInput {
                action_type_id: Some(action.action_type_id.clone()),
                resolved_configuration: configuration
                    .as_ref()
                    .and_then(|configuration| {
                        resolved_configuration(configuration, execution)
                    }),
                configuration,
                role_arn: action_assumes_a_service_role(action).then(|| {
                    action
                        .role_arn
                        .clone()
                        .unwrap_or_else(|| declaration.role_arn.clone())
                }),
                region: action.region.clone().or(pipeline_region),
                // `ActionExecutionInput$inputArtifacts` is "details of input artifacts of
                // the action that correspond to the action execution": the list belongs
                // to the action's input, so an action that declares none reports it EMPTY
                // rather than absent — a caller may iterate it without first telling an
                // action with no input artifacts from a missing member.
                //
                // WHERE each one is, is what the execution recorded for it: an input
                // artifact is the object an earlier action of this execution produced, so
                // the detail names that object — the same location the consuming action
                // was handed. One this execution has not produced (an action that has not
                // run, or one whose producer failed) has none to name, and the detail then
                // carries the artifact's name alone rather than a location nothing wrote.
                input_artifacts: Some(
                    action
                        .input_artifacts
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .map(|artifact| ArtifactDetail {
                            name: Some(artifact.name.clone()),
                            s3location: execution.artifacts.get(&artifact.name).map(
                                |location| S3Location {
                                    bucket: Some(location.bucket.clone()),
                                    key: Some(location.key.clone()),
                                },
                            ),
                        })
                        .collect(),
                ),
                namespace: action.namespace.clone(),
            },
            output: action_execution_output(execution, action_run, action),
        }
    }

    /// This action execution as `ListActionExecutions` reports it.
    pub fn to_detail(&self) -> ActionExecutionDetail {
        ActionExecutionDetail {
            pipeline_execution_id: Some(self.pipeline_execution_id.clone()),
            action_execution_id: Some(self.action_execution_id.clone()),
            pipeline_version: Some(self.pipeline_version),
            stage_name: Some(self.stage_name.clone()),
            action_name: Some(self.action_name.clone()),
            start_time: Some(to_date_time(self.start_time)),
            last_update_time: Some(to_date_time(self.last_update_time)),
            // The ARN of the user who last changed the execution: recorded when a
            // caller's own call moved this run (the reviewer that answered its
            // approval), and absent for a run only the execution plane moved.
            updated_by: self.updated_by.clone(),
            status: Some(self.status.clone()),
            input: Some(self.input.clone()),
            output: self.output.clone(),
        }
    }
}

/// The `ActionExecutionStatus` an action of `execution` reports while its own run has
/// reported no outcome.
///
/// An action execution exists for an action its execution has REACHED, and the status it
/// then carries is what is true of that run: it is `InProgress` while the execution is
/// still in flight — the work is the execution's next, or is being performed — and
/// `Abandoned` once the execution has reached a terminal `PipelineExecutionStatus`,
/// because no worker, approver or engine will report an outcome for it any more. One rule
/// for every way an execution can end (superseded by a later one, stopped, failed at a
/// gate before the action ran), so a terminal execution never reports an action of its own
/// as still running.
pub(super) fn unreported_action_status(execution: &PipelineExecutionRecord) -> &'static str {
    match execution::is_terminal_status(&execution.status) {
        true => ACTION_STATUS_ABANDONED,
        false => ACTION_STATUS_IN_PROGRESS,
    }
}

/// Whether `action`'s work is performed by an IAM SERVICE ROLE this service assumes, which
/// is what `ActionExecutionInput$roleArn` names ("the ARN of the IAM service role that
/// performs the declared action").
///
/// Every category the model declares (`smithy_query query="shape" shape="ActionCategory"`:
/// `Source`, `Build`, `Deploy`, `Test`, `Invoke`, `Approval`, `Compute`) is work this
/// service, or a provider it calls on the pipeline's behalf, performs under a role — except
/// `Approval`, which is performed by the PRINCIPAL that answers it (`PutApprovalResult`
/// records that principal as the run's `lastUpdatedBy`, and nothing assumes a role to hold
/// a stage open). An approval therefore has no performing role to name, and naming the
/// pipeline's would attribute the decision to a role that did not make it.
pub fn action_assumes_a_service_role(action: &ActionDeclaration) -> bool {
    action.action_type_id.category != driver::CATEGORY_APPROVAL
}

/// What an action's run produced, or `None` while it has produced nothing.
///
/// An action that has not reported an outcome has no output at all: nothing has run, so
/// there are no artifacts, no result and no variables to report. Once it HAS — by its
/// own work, by an approver or by a job worker — the output is what that outcome was:
/// the artifacts it actually produced into the artifact store (an empty list for an
/// action that produced none, which is a fact about the run rather than a missing
/// member), the external run its work was performed as, the summary that run reported,
/// the `errorDetails` of a failure, and the output variables it published.
///
/// `outputVariables` is what the RUN published ([`ActionRun::output_variables`]), so it
/// is reported for every action that published any — the `namespace` an action declares
/// is the prefix its execution's LATER actions resolve those variables through
/// ([`PipelineExecutionRecord::variables_map`]) and not a condition on reporting them.
/// The map itself belongs to the output, so a run that published none reports it EMPTY
/// rather than absent, exactly as the artifact list beside it does.
pub(super) fn action_execution_output(
    execution: &PipelineExecutionRecord,
    action_run: &ActionRun,
    action: &ActionDeclaration,
) -> Option<ActionExecutionOutput> {
    if !action_run.is_terminal() {
        return None;
    }
    let output_artifacts = action
        .output_artifacts
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(|artifact| {
            let location = execution.artifacts.get(&artifact.name)?;
            Some(ArtifactDetail {
                name: Some(artifact.name.clone()),
                s3location: Some(S3Location {
                    bucket: Some(location.bucket.clone()),
                    key: Some(location.key.clone()),
                }),
            })
        })
        .collect();
    let output_variables: HashMap<String, String> = action_run
        .output_variables
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    Some(ActionExecutionOutput {
        output_artifacts: Some(output_artifacts),
        execution_result: Some(ActionExecutionResult {
            external_execution_id: action_run.external_execution_id.clone(),
            // What the run reported about itself, which is the same text the action's
            // state reports as its `summary`.
            external_execution_summary: action_run.summary.clone(),
            external_execution_url: None,
            error_details: action_run.error.as_ref().map(|failure| ErrorDetails {
                code: Some(failure.code.clone()),
                // A sentence the action PROVIDER published about a failure it classified
                // is its summary for the execution, reported once — as
                // `externalExecutionSummary` above — rather than again here. A message
                // the party that failed published about its own work is that party's own
                // statement, so the history reports it beside the code
                // ([`execution::ActionFailure::provider_summary`]).
                message: (!failure.provider_summary).then(|| failure.message.clone()),
            }),
            log_stream_arn: None,
        }),
        output_variables: Some(output_variables),
    })
}

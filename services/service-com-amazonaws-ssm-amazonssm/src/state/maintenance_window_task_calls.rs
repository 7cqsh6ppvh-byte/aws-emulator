// SPDX-License-Identifier: CC0-1.0

//! WHICH call one dispatch of a registered maintenance-window task owes, and the request
//! document it carries: the one place a task TYPE is turned into work in the service its
//! `TaskArn` names.
//!
//! "The ARN of the task to run" is an ARN or a name in ANOTHER surface for every task type a
//! window takes — "for RUN_COMMAND and AUTOMATION task types, the value is the SSM document
//! name or ARN […] for STEP_FUNCTIONS tasks, the value is the state machine ARN"
//! (`MaintenanceWindowTask$TaskArn`) — so a run that dispatched such a task owes that surface
//! one call, and the invocation reports what it minted: "the ID of the action performed in the
//! service that actually handled the task invocation"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`).
//!
//! What each type owes:
//!
//! * [`super::maintenance_window_dispatch::TASK_TYPE_RUN_COMMAND`] — a `SendCommand` of the
//!   document the task names, against the TARGETS this invocation is for, carrying "the
//!   parameters that the task should use during execution"
//!   (`MaintenanceWindowTaskInvocationParameters$RunCommand`) and the concurrency and error
//!   bounds the task was registered with. One invocation is one target, so the command a
//!   dispatch sends is the command for that target and the invocation reports its id.
//! * [`super::maintenance_window_dispatch::TASK_TYPE_AUTOMATION`] — a
//!   `StartAutomationExecution` of the runbook the task names, carrying "the parameters for
//!   the AUTOMATION task" (`MaintenanceWindowAutomationParameters`).
//! * [`super::maintenance_window_dispatch::TASK_TYPE_STEP_FUNCTIONS`] — a `StartExecution` of
//!   the state machine the task names, carrying "the inputs for the STEP_FUNCTIONS task"
//!   (`MaintenanceWindowStepFunctionsParameters$Input`).
//!
//! A `LAMBDA` task owes NOTHING here: nothing in this emulator invokes a function on a
//! window's behalf, so such an invocation reports no `ExecutionId` rather than an id nothing
//! minted.
//!
//! The document is built from what the REGISTRATION states and from the registered target this
//! invocation is for, and from nothing else: no value is invented for a member the task did not
//! state, so a member it stated nothing for is left out and the serving operation applies its
//! own default. Building it is pure computation, which is why it happens in the walk that
//! opens a run; the call itself is made with no store guard held
//! ([`super::maintenance_window_dispatch`]).
//!
//! What the registration states for a task's parameters is a TEMPLATE, not a constant: the
//! parameter values it holds are resolved against the ids of the dispatch being made before the
//! target is called ([`super::maintenance_window_pseudo_parameters`]), so a target sees the
//! window, the task, the run, the task execution and the invocation it was started for. The
//! stored registration is untouched by that — it is what a read of the task reports — so the
//! expansion exists only in the document one dispatch carries.

use ::serde_json::{Map, Value};

use crate::ops::types::{
    CloudWatchOutputConfig, MaintenanceWindowRunCommandParameters, NotificationConfig, Target,
};

use super::maintenance_window_dispatch::{
    OwedTaskStart, AUTOMATION_EXECUTION_ID_PATH, COMMAND_ID_PATH, EXECUTION_ARN_PATH,
    SEND_COMMAND_OPERATION, SSM_SERVICE, START_AUTOMATION_OPERATION, START_EXECUTION_OPERATION,
    STEP_FUNCTIONS_SERVICE, TASK_TYPE_AUTOMATION, TASK_TYPE_RUN_COMMAND,
    TASK_TYPE_STEP_FUNCTIONS,
};
use super::maintenance_window_pseudo_parameters::InvocationIds;
use super::maintenance_window_tasks::{MaintenanceWindowTaskRecord, WINDOW_TARGET_IDS_KEY};
use super::ComAmazonawsSsmAmazonssmState;

/// The input member `StartExecution` names the state machine in, as that service's model
/// spells it.
const STATE_MACHINE_ARN_MEMBER: &str = "stateMachineArn";

/// The input member it carries the execution's input document in, same spelling.
const INPUT_MEMBER: &str = "input";

/// The input member it names the execution in, same spelling.
const NAME_MEMBER: &str = "name";

impl ComAmazonawsSsmAmazonssmState {
    /// What ONE dispatch of `task` has to PERFORM in the service the task's `TaskArn` names,
    /// or `None` for a task type whose work nothing in this emulator performs.
    ///
    /// `ids` are the live ids of the dispatch: the invocation it is recorded on, which is what
    /// names the work where the serving operation takes a name for it, the registered target it
    /// is for — whose own criteria are the nodes a command is sent to — and the run, task
    /// execution and registration the parameter templates resolve against.
    #[must_use]
    pub fn owed_task_start(
        &self,
        region: &str,
        task: &MaintenanceWindowTaskRecord,
        ids: InvocationIds<'_>,
    ) -> Option<OwedTaskStart> {
        let body = match task.task_type.as_str() {
            TASK_TYPE_STEP_FUNCTIONS => state_machine_start(task, ids),
            TASK_TYPE_AUTOMATION => automation_start(task, ids),
            TASK_TYPE_RUN_COMMAND => self.command_send(region, task, ids)?,
            _ => return None,
        };
        let (service, operation, id_path) = match task.task_type.as_str() {
            TASK_TYPE_STEP_FUNCTIONS => (
                STEP_FUNCTIONS_SERVICE,
                START_EXECUTION_OPERATION,
                EXECUTION_ARN_PATH,
            ),
            TASK_TYPE_AUTOMATION => (
                SSM_SERVICE,
                START_AUTOMATION_OPERATION,
                AUTOMATION_EXECUTION_ID_PATH,
            ),
            _ => (SSM_SERVICE, SEND_COMMAND_OPERATION, COMMAND_ID_PATH),
        };
        Some(OwedTaskStart {
            service,
            operation,
            body: Value::Object(body).to_string(),
            id_path,
            service_role_arn: task.service_role_arn.clone(),
            claimed_at: None,
        })
    }

    /// The `SendCommand` one dispatch of a `RUN_COMMAND` `task` owes, or `None` when this
    /// invocation names a registered target the window no longer holds — a target that was
    /// deregistered names no nodes, so there is nothing to send a command to.
    fn command_send(
        &self,
        region: &str,
        task: &MaintenanceWindowTaskRecord,
        ids: InvocationIds<'_>,
    ) -> Option<Map<String, Value>> {
        // WHERE the command goes: the criteria of the registered target this invocation is
        // for — "the targets, either managed nodes or tags" that target was registered with
        // (`MaintenanceWindowTarget$Targets`) — and, for an invocation against no registered
        // target, the node criteria the TASK itself names.
        let targets: Vec<Target> = match ids.window_target_id {
            Some(window_target_id) => self
                .maintenance_window_target(region, ids.window_id, window_target_id)?
                .targets
                .clone(),
            None => task
                .targets
                .iter()
                .filter(|criterion| {
                    criterion
                        .key
                        .as_deref()
                        .is_none_or(|key| !key.eq_ignore_ascii_case(WINDOW_TARGET_IDS_KEY))
                })
                .cloned()
                .collect(),
        };
        // "Targets is required if you don't provide one or more managed node IDs in the call"
        // (`SendCommandRequest$Targets`): a task that names no node and no criteria at all
        // names nothing to run a command ON, so the dispatch owes no call rather than one
        // nothing could serve.
        if targets.is_empty() {
            return None;
        }
        let mut input = Map::new();
        // "The name of the Amazon Web Services Systems Manager document (SSM document) to
        // run" (`SendCommandRequest$DocumentName`), which for this task type is what its
        // `TaskArn` names.
        input.insert(
            "DocumentName".to_string(),
            Value::String(task.task_arn.clone()),
        );
        if !targets.is_empty() {
            input.insert("Targets".to_string(), stated_targets(&targets));
        }
        // "The maximum number of managed nodes that are run the command at the same time" and
        // "the maximum number of errors allowed without the command failing": the bounds the
        // TASK was registered with, which are the same bounds the command runs under.
        if let Some(max_concurrency) = &task.max_concurrency {
            input.insert(
                "MaxConcurrency".to_string(),
                Value::String(max_concurrency.clone()),
            );
        }
        if let Some(max_errors) = &task.max_errors {
            input.insert("MaxErrors".to_string(), Value::String(max_errors.clone()));
        }
        if let Some(parameters) = task
            .task_invocation_parameters
            .as_ref()
            .and_then(|held| held.run_command.as_ref())
        {
            stated_run_command(&mut input, parameters, ids);
        }
        // "For RUN_COMMAND tasks, Systems Manager uses specified values for TaskParameters and
        // LoggingInfo only if no values are specified for TaskInvocationParameters"
        // (`MaintenanceWindowRunCommandParameters`'s own note): the deprecated member is what
        // a task registered before those parameters existed states its document's parameters
        // in, so a task carrying only that one still runs the document with them.
        if !input.contains_key("Parameters") && !task.task_parameters.is_empty() {
            input.insert(
                "Parameters".to_string(),
                deprecated_task_parameters(&task.task_parameters, ids),
            );
        }
        Some(input)
    }
}

/// The members "the parameters for a RUN_COMMAND task type"
/// (`MaintenanceWindowRunCommandParameters`) states, as `SendCommand` names them.
///
/// Every member is carried as the registration stated it and one it stated nothing for is left
/// out, so the send runs under its own documented default rather than under a value invented
/// here.
fn stated_run_command(
    input: &mut Map<String, Value>,
    parameters: &MaintenanceWindowRunCommandParameters,
    ids: InvocationIds<'_>,
) {
    if let Some(comment) = &parameters.comment {
        input.insert("Comment".to_string(), Value::String(comment.clone()));
    }
    if let Some(document_hash) = &parameters.document_hash {
        input.insert(
            "DocumentHash".to_string(),
            Value::String(document_hash.clone()),
        );
    }
    if let Some(document_hash_type) = &parameters.document_hash_type {
        input.insert(
            "DocumentHashType".to_string(),
            Value::String(document_hash_type.clone()),
        );
    }
    if let Some(document_version) = &parameters.document_version {
        input.insert(
            "DocumentVersion".to_string(),
            Value::String(document_version.clone()),
        );
    }
    if let Some(output_s3_bucket_name) = &parameters.output_s3_bucket_name {
        input.insert(
            "OutputS3BucketName".to_string(),
            Value::String(output_s3_bucket_name.clone()),
        );
    }
    if let Some(output_s3_key_prefix) = &parameters.output_s3_key_prefix {
        input.insert(
            "OutputS3KeyPrefix".to_string(),
            Value::String(output_s3_key_prefix.clone()),
        );
    }
    if let Some(timeout_seconds) = parameters.timeout_seconds {
        input.insert(
            "TimeoutSeconds".to_string(),
            Value::Number(timeout_seconds.into()),
        );
    }
    if let Some(supplied) = &parameters.parameters {
        input.insert("Parameters".to_string(), stated_parameters(supplied, ids));
    }
    if let Some(notification) = &parameters.notification_config {
        input.insert(
            "NotificationConfig".to_string(),
            stated_notification(notification),
        );
    }
    if let Some(cloud_watch) = &parameters.cloud_watch_output_config {
        input.insert(
            "CloudWatchOutputConfig".to_string(),
            stated_cloud_watch(cloud_watch),
        );
    }
}

/// The `StartAutomationExecution` one dispatch of an `AUTOMATION` task owes.
fn automation_start(
    task: &MaintenanceWindowTaskRecord,
    ids: InvocationIds<'_>,
) -> Map<String, Value> {
    let mut input = Map::new();
    // "The name of the SSM document to run" (`StartAutomationExecutionRequest$DocumentName`),
    // which for this task type is what its `TaskArn` names.
    input.insert(
        "DocumentName".to_string(),
        Value::String(task.task_arn.clone()),
    );
    if let Some(parameters) = task
        .task_invocation_parameters
        .as_ref()
        .and_then(|held| held.automation.as_ref())
    {
        if let Some(document_version) = &parameters.document_version {
            input.insert(
                "DocumentVersion".to_string(),
                Value::String(document_version.clone()),
            );
        }
        if let Some(supplied) = &parameters.parameters {
            input.insert("Parameters".to_string(), stated_parameters(supplied, ids));
        }
    }
    input
}

/// The `StartExecution` one dispatch of a `STEP_FUNCTIONS` task owes.
///
/// The execution is named for the INVOCATION it was started for, which is what makes one
/// dispatch start one execution: "the name must be unique for your Amazon Web Services
/// account, Region, and state machine for 90 days" (`StartExecution$name`), so a repeat of
/// that very call — a claim that lapsed while the first attempt was in flight — is answered
/// with the execution it already started rather than starting a second one. The task's own
/// `Name` is not that name: it names the TASK and is the same for every run of the window, so
/// naming the execution after it would make the second run of a window a repeat of the first
/// rather than a run of its own.
fn state_machine_start(
    task: &MaintenanceWindowTaskRecord,
    ids: InvocationIds<'_>,
) -> Map<String, Value> {
    let mut input = Map::new();
    input.insert(
        STATE_MACHINE_ARN_MEMBER.to_string(),
        Value::String(task.task_arn.clone()),
    );
    // "The inputs for the STEP_FUNCTIONS task": the document the execution is started with,
    // which is the registered template resolved against the ids of THIS dispatch
    // ([`super::maintenance_window_pseudo_parameters`]). A task that stated none starts an
    // execution carrying none, which is the input Step Functions' own default supplies.
    if let Some(stated) = task
        .task_invocation_parameters
        .as_ref()
        .and_then(|held| held.step_functions.as_ref())
        .and_then(|step_functions| step_functions.input.as_deref())
    {
        input.insert(
            INPUT_MEMBER.to_string(),
            Value::String(ids.expanded(stated)),
        );
    }
    input.insert(
        NAME_MEMBER.to_string(),
        Value::String(ids.invocation_id.to_string()),
    );
    input
}

/// Criteria as the serving operation's `Targets` carries them.
fn stated_targets(targets: &[Target]) -> Value {
    Value::Array(
        targets
            .iter()
            .map(|criterion| {
                let mut stated = Map::new();
                if let Some(key) = &criterion.key {
                    stated.insert("Key".to_string(), Value::String(key.clone()));
                }
                if let Some(values) = &criterion.values {
                    stated.insert(
                        "Values".to_string(),
                        Value::Array(
                            values
                                .iter()
                                .map(|value| Value::String(value.clone()))
                                .collect(),
                        ),
                    );
                }
                Value::Object(stated)
            })
            .collect(),
    )
}

/// The deprecated `TaskParameters` a registration states its document's parameters in — "the
/// parameters that should be passed to the task when it is run"
/// (`MaintenanceWindowTask$TaskParameters`) — as the serving operation's `Parameters` map
/// carries them.
fn deprecated_task_parameters(
    supplied: &::std::collections::BTreeMap<
        String,
        crate::ops::types::MaintenanceWindowTaskParameterValueExpression,
    >,
    ids: InvocationIds<'_>,
) -> Value {
    Value::Object(
        supplied
            .iter()
            .map(|(name, expression)| {
                (
                    name.clone(),
                    Value::Array(
                        expression
                            .values
                            .iter()
                            .flat_map(|values| values.iter())
                            .map(|value| Value::String(ids.expanded(value)))
                            .collect(),
                    ),
                )
            })
            .collect(),
    )
}

/// A document's parameters as the serving operation's `Parameters` map carries them.
fn stated_parameters(
    supplied: &::std::collections::HashMap<String, Vec<String>>,
    ids: InvocationIds<'_>,
) -> Value {
    // Ordered, so one registration builds one document however the map is iterated.
    let ordered: ::std::collections::BTreeMap<&String, &Vec<String>> = supplied.iter().collect();
    Value::Object(
        ordered
            .into_iter()
            .map(|(name, values)| {
                (
                    name.clone(),
                    Value::Array(
                        values
                            .iter()
                            .map(|value| Value::String(ids.expanded(value)))
                            .collect(),
                    ),
                )
            })
            .collect(),
    )
}

/// "Configurations for sending notifications about command status changes"
/// (`SendCommandRequest$NotificationConfig`), as that member carries them.
fn stated_notification(notification: &NotificationConfig) -> Value {
    let mut stated = Map::new();
    if let Some(notification_arn) = &notification.notification_arn {
        stated.insert(
            "NotificationArn".to_string(),
            Value::String(notification_arn.clone()),
        );
    }
    if let Some(events) = &notification.notification_events {
        stated.insert(
            "NotificationEvents".to_string(),
            Value::Array(
                events
                    .iter()
                    .map(|event| Value::String(event.clone()))
                    .collect(),
            ),
        );
    }
    if let Some(notification_type) = &notification.notification_type {
        stated.insert(
            "NotificationType".to_string(),
            Value::String(notification_type.clone()),
        );
    }
    Value::Object(stated)
}

/// "Enables Systems Manager to send Run Command output to Amazon CloudWatch Logs"
/// (`SendCommandRequest$CloudWatchOutputConfig`), as that member carries it.
fn stated_cloud_watch(cloud_watch: &CloudWatchOutputConfig) -> Value {
    let mut stated = Map::new();
    if let Some(log_group_name) = &cloud_watch.cloud_watch_log_group_name {
        stated.insert(
            "CloudWatchLogGroupName".to_string(),
            Value::String(log_group_name.clone()),
        );
    }
    stated.insert(
        "CloudWatchOutputEnabled".to_string(),
        Value::Bool(cloud_watch.cloud_watch_output_enabled),
    );
    Value::Object(stated)
}

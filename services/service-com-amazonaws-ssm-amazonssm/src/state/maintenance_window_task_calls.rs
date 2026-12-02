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
//! * [`super::maintenance_window_dispatch::TASK_TYPE_LAMBDA`] — an `Invoke` of the function the
//!   task names, carrying "the parameters for a LAMBDA task type"
//!   (`MaintenanceWindowLambdaParameters`): the `Payload` as the function's input, the
//!   `ClientContext` the task passes it and the `Qualifier` naming which version or alias is
//!   invoked. That call RUNS the work rather than submitting it
//!   ([`super::maintenance_window_dispatch::StartKind::Awaited`]), so the dispatch lasts as
//!   long as the function does.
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
    OwedTaskStart, StartKind, AUTOMATION_EXECUTION_ID_PATH, COMMAND_ID_PATH, EXECUTION_ARN_PATH,
    INVOKE_OPERATION, LAMBDA_SERVICE, SEND_COMMAND_OPERATION, SSM_SERVICE,
    START_AUTOMATION_OPERATION, START_EXECUTION_OPERATION, STEP_FUNCTIONS_SERVICE,
    TASK_TYPE_AUTOMATION, TASK_TYPE_LAMBDA, TASK_TYPE_RUN_COMMAND, TASK_TYPE_STEP_FUNCTIONS,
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

/// The input member `Invoke` names the function in, as that service's model spells it.
const FUNCTION_NAME_MEMBER: &str = "FunctionName";

/// The input member it carries the function's input document in, same spelling.
const INVOKE_PAYLOAD_MEMBER: &str = "Payload";

/// The input member it carries the client-specific information in, same spelling.
const CLIENT_CONTEXT_MEMBER: &str = "ClientContext";

/// The input member it names the version or alias invoked in, same spelling.
const QUALIFIER_MEMBER: &str = "Qualifier";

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
            TASK_TYPE_LAMBDA => function_invoke(task, ids),
            TASK_TYPE_RUN_COMMAND => self.command_send(region, task, ids)?,
            _ => return None,
        };
        let (service, operation, kind) = match task.task_type.as_str() {
            TASK_TYPE_STEP_FUNCTIONS => (
                STEP_FUNCTIONS_SERVICE,
                START_EXECUTION_OPERATION,
                StartKind::Submitted(EXECUTION_ARN_PATH),
            ),
            TASK_TYPE_AUTOMATION => (
                SSM_SERVICE,
                START_AUTOMATION_OPERATION,
                StartKind::Submitted(AUTOMATION_EXECUTION_ID_PATH),
            ),
            // "Invokes a Lambda function": the call RUNS the function and answers once it has
            // returned, so this dispatch takes as long as the function does.
            TASK_TYPE_LAMBDA => (LAMBDA_SERVICE, INVOKE_OPERATION, StartKind::Awaited),
            _ => (
                SSM_SERVICE,
                SEND_COMMAND_OPERATION,
                StartKind::Submitted(COMMAND_ID_PATH),
            ),
        };
        Some(OwedTaskStart {
            service,
            operation,
            body: Value::Object(body).to_string(),
            kind,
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

/// The `Invoke` one dispatch of a `LAMBDA` task owes.
///
/// "For LAMBDA tasks, the value is the function name or ARN" (`MaintenanceWindowTask$TaskArn`),
/// which is what the call names the function by, and every member "the parameters for a LAMBDA
/// task type" (`MaintenanceWindowLambdaParameters`) states travels as the member `Invoke` takes
/// it in: "JSON to provide to your Lambda function as input" as the invocation's `Payload`, the
/// client-specific information the task passes it as its `ClientContext`, and the version or
/// alias it names as its `Qualifier`. A member the registration stated nothing for is left out,
/// so the invocation is made under that operation's own defaults — the KIND of invocation above
/// all, which is the one that runs the function and answers what it returned.
///
/// The payload is a blob the registration holds the bytes of, and a `restJson1` call carries a
/// blob member as the base64 of its bytes, which is what the seam decodes back into the
/// request's body.
fn function_invoke(
    task: &MaintenanceWindowTaskRecord,
    ids: InvocationIds<'_>,
) -> Map<String, Value> {
    let mut input = Map::new();
    input.insert(
        FUNCTION_NAME_MEMBER.to_string(),
        Value::String(task.task_arn.clone()),
    );
    let Some(parameters) = task
        .task_invocation_parameters
        .as_ref()
        .and_then(|held| held.lambda.as_ref())
    else {
        return input;
    };
    if let Some(payload) = parameters.payload.as_deref() {
        // The parameters the registration states are a template, resolved against the ids of
        // THIS dispatch ([`super::maintenance_window_pseudo_parameters`]) — so a function reads
        // the window, the task, the run and the invocation it was invoked for where the
        // registration names them. A payload that is not text is carried as the bytes it is.
        let carried = match ::std::str::from_utf8(payload) {
            Ok(text) => ids.expanded(text).into_bytes(),
            Err(_not_text) => payload.to_vec(),
        };
        input.insert(
            INVOKE_PAYLOAD_MEMBER.to_string(),
            Value::String(::base64::Engine::encode(
                &::base64::engine::general_purpose::STANDARD,
                carried,
            )),
        );
    }
    if let Some(client_context) = &parameters.client_context {
        input.insert(
            CLIENT_CONTEXT_MEMBER.to_string(),
            Value::String(client_context.clone()),
        );
    }
    if let Some(qualifier) = &parameters.qualifier {
        input.insert(
            QUALIFIER_MEMBER.to_string(),
            Value::String(qualifier.clone()),
        );
    }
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

#[cfg(test)]
mod tests {
    //! The rules this module owns, over a SET of registrations rather than one. What the whole
    //! surface answers — a window's `LAMBDA` task really running the function it names, with
    //! the payload the registration states — is driven through real requests in
    //! `core/router/tests/all/ssm_maintenance_window_lambda_task_runs_the_function.rs`.

    use super::*;

    use crate::ops::types::{
        MaintenanceWindowLambdaParameters, MaintenanceWindowTaskInvocationParameters,
    };

    /// The ids of the dispatch the rows below build a call for.
    fn ids() -> InvocationIds<'static> {
        InvocationIds {
            window_id: "mw-0123456789abcdef0",
            window_task_id: "11111111-1111-1111-1111-111111111111",
            window_execution_id: "22222222-2222-2222-2222-222222222222",
            task_execution_id: "33333333-3333-3333-3333-333333333333",
            invocation_id: "44444444-4444-4444-4444-444444444444",
            window_target_id: None,
        }
    }

    /// A registered `LAMBDA` task naming `function`, carrying `parameters`.
    fn lambda_task(
        function: &str,
        parameters: Option<MaintenanceWindowLambdaParameters>,
    ) -> MaintenanceWindowTaskRecord {
        MaintenanceWindowTaskRecord {
            window_task_id: "11111111-1111-1111-1111-111111111111".to_string(),
            region: "us-west-2".to_string(),
            window_id: "mw-0123456789abcdef0".to_string(),
            task_arn: function.to_string(),
            task_type: TASK_TYPE_LAMBDA.to_string(),
            targets: Vec::new(),
            task_parameters: ::std::collections::BTreeMap::new(),
            task_invocation_parameters: parameters.map(|lambda| {
                MaintenanceWindowTaskInvocationParameters {
                    lambda: Some(lambda),
                    ..MaintenanceWindowTaskInvocationParameters::default()
                }
            }),
            priority: 1,
            max_concurrency: None,
            max_errors: None,
            logging_info: None,
            service_role_arn: "arn:aws:iam::123456789012:role/window".to_string(),
            name: None,
            description: None,
            cutoff_behavior: None,
            alarm_configuration: None,
            client_token: None,
            registered_at: ::std::time::SystemTime::UNIX_EPOCH,
        }
    }

    /// The base64 of `bytes`, as the member a `restJson1` blob travels in carries it.
    fn encoded(bytes: &[u8]) -> Value {
        Value::String(::base64::Engine::encode(
            &::base64::engine::general_purpose::STANDARD,
            bytes,
        ))
    }

    /// RULE: one dispatch of a `LAMBDA` task owes an `Invoke` of the function its `TaskArn`
    /// names, carrying every member the registration states as the member that operation takes
    /// it in and no member it states nothing for — with the payload's pseudo parameters
    /// resolved against the ids of THIS dispatch.
    ///
    /// The rows differ along which members the registration states, what the payload holds
    /// (nothing, a document, a template, bytes that are no text) and whether it states the
    /// `LAMBDA` parameters at all.
    #[test]
    fn a_lambda_dispatch_owes_an_invoke_of_what_the_registration_states() {
        /// One row: the case, the parameters registered, and the members the call carries
        /// beside the function's name.
        type InvokeRow = (
            &'static str,
            Option<MaintenanceWindowLambdaParameters>,
            Vec<(&'static str, Value)>,
        );

        let rows: [InvokeRow; 6] = [
            ("a task stating no parameters at all", None, Vec::new()),
            (
                "parameters stating nothing",
                Some(MaintenanceWindowLambdaParameters::default()),
                Vec::new(),
            ),
            (
                "a payload document",
                Some(MaintenanceWindowLambdaParameters {
                    payload: Some(br#"{"wave":1}"#.to_vec()),
                    ..MaintenanceWindowLambdaParameters::default()
                }),
                vec![("Payload", encoded(br#"{"wave":1}"#))],
            ),
            (
                "a payload naming the ids of the dispatch",
                Some(MaintenanceWindowLambdaParameters {
                    payload: Some(
                        br#"{"run":"{{WINDOW_EXECUTION_ID}}","call":"{{INVOCATION_ID}}"}"#
                            .to_vec(),
                    ),
                    ..MaintenanceWindowLambdaParameters::default()
                }),
                vec![(
                    "Payload",
                    encoded(
                        br#"{"run":"22222222-2222-2222-2222-222222222222","call":"44444444-4444-4444-4444-444444444444"}"#,
                    ),
                )],
            ),
            (
                "a payload whose bytes are no text",
                Some(MaintenanceWindowLambdaParameters {
                    payload: Some(vec![0x00, 0xff, 0xfe]),
                    ..MaintenanceWindowLambdaParameters::default()
                }),
                vec![("Payload", encoded(&[0x00, 0xff, 0xfe]))],
            ),
            (
                "a client context and a qualifier",
                Some(MaintenanceWindowLambdaParameters {
                    client_context: Some("eyJjdXN0b20iOnt9fQ==".to_string()),
                    qualifier: Some("patch".to_string()),
                    ..MaintenanceWindowLambdaParameters::default()
                }),
                vec![
                    (
                        "ClientContext",
                        Value::String("eyJjdXN0b20iOnt9fQ==".to_string()),
                    ),
                    ("Qualifier", Value::String("patch".to_string())),
                ],
            ),
        ];

        let function = "arn:aws:lambda:us-west-2:123456789012:function:SSM-patch-report";
        for (case, parameters, carried) in rows {
            let task = lambda_task(function, parameters);
            let owed = ComAmazonawsSsmAmazonssmState::default()
                .owed_task_start("us-west-2", &task, ids())
                .unwrap_or_else(|| panic!("case {case:?}: a LAMBDA task owes a call"));
            assert_eq!(
                (owed.service, owed.operation),
                (LAMBDA_SERVICE, INVOKE_OPERATION),
                "case {case:?}: expected the invoke of the function, got {owed:?}"
            );
            assert_eq!(
                owed.kind,
                StartKind::Awaited,
                "case {case:?}: an invoke RUNS the work, got {owed:?}"
            );
            let mut expected = Map::new();
            expected.insert(
                FUNCTION_NAME_MEMBER.to_string(),
                Value::String(function.to_string()),
            );
            for (member, value) in carried {
                expected.insert(member.to_string(), value);
            }
            let built: Value = ::serde_json::from_str(&owed.body)
                .unwrap_or_else(|_| panic!("case {case:?}: the body is a document"));
            assert_eq!(
                built,
                Value::Object(expected),
                "case {case:?}: expected the members the registration states, got {}",
                owed.body
            );
        }
    }
}

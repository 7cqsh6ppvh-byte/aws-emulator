// SPDX-License-Identifier: CC0-1.0

//! What a maintenance-window task invocation reports as the ACTION THAT HANDLED IT, for the
//! task types whose `TaskArn` names an action Systems Manager itself performs.
//!
//! RULE under test: a dispatched window task is really performed by the service its TYPE names
//! — "for RUN_COMMAND and AUTOMATION task types, the value is the SSM document name or ARN"
//! (`MaintenanceWindowTask$TaskArn`), carrying "the parameters for" that type
//! (`MaintenanceWindowTaskInvocationParameters`) — and the invocation then reports that
//! action's own id as "the ID of the action performed in the service that actually handled the
//! task invocation. If the task type is RUN_COMMAND, this value is the command ID"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`). So the id a window
//! invocation reports is an id the SERVING surface resolves: the command id
//! `GetCommandInvocation(CommandId=..., InstanceId=...)` reads the node's output through, and
//! the Automation execution id `GetAutomationExecution(AutomationExecutionId=...)` reads the
//! runbook's run through. An action that service REFUSED mints no id, so the invocation
//! reports no `ExecutionId` and fails carrying that service's own refusal.
//!
//! That is the drill-down an operator takes from a window's history to the work it performed:
//! the window says a task ran, and the reported id is what makes the command's stdout or the
//! Automation execution's steps reachable from it.
//!
//! Nothing is seeded into this service's state: the node is the managed node an Amazon EC2
//! launch became, the runbook is created over this service's own `CreateDocument`, and every
//! call goes through the front door (`POST /` with `X-Amz-Target: AmazonSSM.<Operation>`),
//! using the shared harness in `all/ec2_instance_managed_nodes.rs`.
//!
//! The rows span what the rule generalises over: the task TYPE, HOW the task addresses its
//! nodes (its own node criteria, or a registered target of the window), WHICH parameters the
//! registration states for the type, and whether the serving service admits the action at all.
//!
//! Nothing here sleeps for a transition: a window's `CreatedDate` is moved BACK through the
//! engine so an occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};

/// The published command document a `RUN_COMMAND` row runs on its node.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// The schedule every window below carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence due.
const SCHEDULE: &str = "rate(1 hour)";

/// How far back a row's window is moved, which is just past the one occurrence its schedule
/// names in that span — so exactly one run of it is owed however often it is materialised.
const AGED: Duration = Duration::from_secs(3_700);

/// How long a read that waits for the window to have run keeps looking. Generous: the
/// condition is what the suite waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long such a read waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The `AutomationExecutionStatus` values an execution stops moving at, from that modelled
/// enum's terminal members — the ones a run has finished in.
const TERMINAL_AUTOMATION: [&str; 4] = ["Success", "Failed", "TimedOut", "Cancelled"];

/// One Systems Manager call that must be served.
async fn ssm(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = emulator.ssm(REGION, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status}: {answered}"
    );
    answered
}

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    // The registration is owed a span after the launch; this suite is about what a WINDOW then
    // does with the node, so the launch instant is moved back past it rather than waited out.
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Create a window on [`SCHEDULE`] and answer the `WindowId`.
async fn create_window(emulator: &Emulator, case: &str, name: &str) -> String {
    let created = ssm(
        emulator,
        case,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": SCHEDULE,
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string()
}

/// Register the task `task` states with `window_id`.
async fn register_task(emulator: &Emulator, case: &str, window_id: &str, task: &Value) {
    let mut register = task.clone();
    register["WindowId"] = json!(window_id);
    ssm(
        emulator,
        case,
        "RegisterTaskWithMaintenanceWindow",
        &register,
    )
    .await;
}

/// Move `window_id`'s `CreatedDate` back by [`AGED`], so the one occurrence its stored schedule
/// names in that span has already passed.
///
/// The schedule is read against the clock and a rate series is anchored at the window's
/// creation, so this is the controllable clock this suite drives the scheduler with — rather
/// than waiting for an hour to come round.
fn age_window(emulator: &Emulator, case: &str, window_id: &str) {
    let state = emulator.ssm_state();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(AGED)
        .unwrap_or(window.created_date);
}

/// Register a target with `window_id` naming `instance`, and answer the `WindowTargetId`.
async fn window_target(emulator: &Emulator, case: &str, window_id: &str, instance: &str) -> String {
    let registered = ssm(
        emulator,
        case,
        "RegisterTargetWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "ResourceType": "INSTANCE",
            "Targets": [{ "Key": "InstanceIds", "Values": [instance] }],
            "OwnerInformation": "execution-id-suite",
        }),
    )
    .await;
    registered["WindowTargetId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the register reports a WindowTargetId, got {registered}")
        })
        .to_string()
}

/// Every invocation of every run `window_id` has opened, as the window's own reads report them.
async fn invocations(emulator: &Emulator, case: &str, window_id: &str) -> Vec<Value> {
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    let mut reported = Vec::new();
    for run in listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let Some(run_id) = run["WindowExecutionId"].as_str() else {
            continue;
        };
        let tasks = ssm(
            emulator,
            case,
            "DescribeMaintenanceWindowExecutionTasks",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        for task in tasks["WindowExecutionTaskIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let Some(task_id) = task["TaskExecutionId"].as_str() else {
                continue;
            };
            let held = ssm(
                emulator,
                case,
                "DescribeMaintenanceWindowExecutionTaskInvocations",
                &json!({ "WindowExecutionId": run_id, "TaskId": task_id }),
            )
            .await;
            reported.extend(
                held["WindowExecutionTaskInvocationIdentities"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }
    reported
}

/// Look at `window_id`'s invocations again until ONE of them satisfies `settled`, or until
/// [`DEADLINE`] passes.
async fn settled_invocation(
    emulator: &Emulator,
    case: &str,
    window_id: &str,
    what: &str,
    settled: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = invocations(emulator, case, window_id).await;
        if let Some(found) = reported.iter().find(|invocation| settled(invocation)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {reported:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `ExecutionId` an invocation that has one reports.
async fn execution_id(emulator: &Emulator, case: &str, window_id: &str) -> (String, Value) {
    let invocation = settled_invocation(
        emulator,
        case,
        window_id,
        "the invocation to report the action that handled it",
        |invocation| invocation["ExecutionId"].as_str().is_some(),
    )
    .await;
    let id = invocation["ExecutionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (id, invocation)
}

/// The trust policy a maintenance window's service role carries: the service that runs the
/// task is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which is what
/// the documentation tells an operator to attach to it — and what decides the calls a
/// dispatched task may make.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// What a case's service role carries as its grant.
enum Grants {
    /// The AWS-managed policy for a maintenance window's service role, attached to it.
    ManagedWindowPolicy,
    /// An inline policy allowing the calls a window task makes on the nodes and documents of
    /// the account — the custom policy AWS's own documentation tells an operator to write
    /// instead of the managed one, which is SCOPED to those resources rather than to every
    /// resource.
    ScopedToNodesAndDocuments,
}

/// Create the service role a window task runs as, carrying `grants`, and answer its ARN.
async fn window_service_role(
    emulator: &Emulator,
    case: &str,
    name: &str,
    grants: &Grants,
) -> String {
    let created = emulator
        .iam(
            case,
            "CreateRole",
            &[("RoleName", name), ("AssumeRolePolicyDocument", SSM_TRUST_POLICY)],
        )
        .await;
    match grants {
        Grants::ManagedWindowPolicy => {
            emulator
                .iam(
                    case,
                    "AttachRolePolicy",
                    &[("RoleName", name), ("PolicyArn", MANAGED_WINDOW_POLICY)],
                )
                .await;
        }
        Grants::ScopedToNodesAndDocuments => {
            let document = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": [
                        "ssm:SendCommand",
                        "ssm:GetCommandInvocation",
                        "ssm:StartAutomationExecution",
                        "ssm:GetAutomationExecution",
                    ],
                    "Resource": [
                        format!("arn:aws:ec2:{REGION}:*:instance/*"),
                        format!("arn:aws:ssm:{REGION}:*:document/*"),
                        format!("arn:aws:ssm:{REGION}:*:automation-definition/*"),
                    ],
                }],
            })
            .to_string();
            emulator
                .iam(
                    case,
                    "PutRolePolicy",
                    &[
                        ("RoleName", name),
                        ("PolicyName", "window-task-calls"),
                        ("PolicyDocument", &document),
                    ],
                )
                .await;
        }
    }
    Emulator::answered(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: the role must report its ARN, got {created}"))
}

/// RULE: a `RUN_COMMAND` task's dispatch really SENDS the command, so the invocation reports
/// the command id and that command's own invocation on the node reports what the guest ran.
///
/// The rows differ along how the task addresses its nodes, what script the registration states
/// for it, and which SERVICE ROLE the task runs as — the call is made as a session of that
/// role, so the service that serves it decides it against the role's policies, whether those
/// cover every resource or only the account's nodes and documents.
#[tokio::test]
async fn a_run_command_task_reports_the_command_id_it_sent() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the run command table", "window-command-role").await;
    let broad = window_service_role(
        &emulator,
        "the run command table",
        "window-runner",
        &Grants::ManagedWindowPolicy,
    )
    .await;
    let scoped = window_service_role(
        &emulator,
        "the run command table",
        "window-runner-scoped",
        &Grants::ScopedToNodesAndDocuments,
    )
    .await;

    // (case, whether the nodes are addressed through a REGISTERED target, the role the task
    // runs as, the script, what the guest writes for it)
    let rows: [(&str, bool, Option<&String>, Value, &str); 5] = [
        (
            "the task's own node criteria",
            false,
            None,
            json!(["echo window-ran"]),
            "window-ran\n",
        ),
        (
            "a registered target of the window",
            true,
            None,
            json!(["echo through-the-target"]),
            "through-the-target\n",
        ),
        (
            "a script of several lines, through the task's own criteria",
            false,
            None,
            json!(["echo first", "echo second"]),
            "first\nsecond\n",
        ),
        (
            "as a service role carrying the AWS-managed maintenance-window policy",
            false,
            Some(&broad),
            json!(["echo as-the-role"]),
            "as-the-role\n",
        ),
        (
            "as a service role granted the call on the account's nodes and documents alone",
            false,
            Some(&scoped),
            json!(["echo as-the-scoped-role"]),
            "as-the-scoped-role\n",
        ),
    ];

    for (ordinal, (case, through_target, as_the_role, commands, wrote)) in
        rows.into_iter().enumerate()
    {
        let mut task = json!({
            "TaskArn": RUN_SHELL_SCRIPT,
            "TaskType": "RUN_COMMAND",
            "Priority": 1,
            "MaxConcurrency": "1",
            "MaxErrors": "1",
            "TaskInvocationParameters": {
                "RunCommand": {
                    "Comment": "sent by a window",
                    "Parameters": { "commands": commands },
                },
            },
        });
        if let Some(role) = as_the_role {
            task["ServiceRoleArn"] = json!(role);
        }
        let window = create_window(
            &emulator,
            case,
            &format!("command-execution-id-window-{ordinal}"),
        )
        .await;
        if through_target {
            // The task names a REGISTERED target of the window by id, which is the other way a
            // window task says which nodes it runs on — the target's own criteria are then
            // what the send addresses.
            let target = window_target(&emulator, case, &window, &instance).await;
            task["Targets"] = json!([{ "Key": "WindowTargetIds", "Values": [target] }]);
        } else {
            task["Targets"] = json!([{ "Key": "InstanceIds", "Values": [instance.clone()] }]);
        }
        register_task(&emulator, case, &window, &task).await;
        age_window(&emulator, case, &window);

        let (command_id, invocation) = execution_id(&emulator, case, &window).await;
        assert_eq!(
            invocation["TaskType"].as_str(),
            Some("RUN_COMMAND"),
            "case {case:?}: expected the task type the register stated, got {invocation}"
        );

        // The id the invocation reports is one RUN COMMAND holds a command under, and that
        // command's invocation on the node carries what the guest wrote: the window really
        // sent it, rather than reporting an id nothing minted.
        let read = ssm(
            &emulator,
            case,
            "GetCommandInvocation",
            &json!({ "CommandId": command_id, "InstanceId": instance }),
        )
        .await;
        assert_eq!(
            read["DocumentName"].as_str(),
            Some(RUN_SHELL_SCRIPT),
            "case {case:?}: expected the document the task named, got {read}"
        );
        assert_eq!(
            read["Comment"].as_str(),
            Some("sent by a window"),
            "case {case:?}: expected the comment the registration stated, got {read}"
        );
        let finished = crate::run_command_in_the_guest::finished(
            &emulator,
            case,
            &command_id,
            &instance,
        )
        .await;
        assert_eq!(
            finished["Status"].as_str(),
            Some("Success"),
            "case {case:?}: expected the script the registration stated to run, got {finished}"
        );
        assert_eq!(
            finished["StandardOutputContent"].as_str(),
            Some(wrote),
            "case {case:?}: expected what the guest wrote for that script, got {finished}"
        );
    }
}

/// RULE: an `AUTOMATION` task's dispatch really STARTS the runbook, so the invocation reports
/// the Automation execution id and that execution reads back as a run of the runbook the task
/// named, at the version and with the parameters the registration stated.
///
/// The rows differ along the version the registration states and the parameters it supplies.
#[tokio::test]
async fn an_automation_task_reports_the_automation_execution_id_it_started() {
    let emulator = Emulator::new();
    let case = "the runbook every row of the automation table runs";
    // A runbook of one step that waits out no span at all, so the execution a row starts is one
    // Automation can really run to an outcome.
    ssm(
        &emulator,
        case,
        "CreateDocument",
        &json!({
            "Name": "WindowSleep",
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "mainSteps": [
                    {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
                ],
            })
            .to_string(),
        }),
    )
    .await;
    // A second runbook, declaring a parameter, so a row can state one for it.
    ssm(
        &emulator,
        case,
        "CreateDocument",
        &json!({
            "Name": "WindowSleepWithWave",
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "parameters": {"Wave": {"type": "String"}},
                "mainSteps": [
                    {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
                ],
            })
            .to_string(),
        }),
    )
    .await;

    // (case, the runbook the task names, the `Automation` invocation parameters the
    // registration states)
    let rows: [(&str, &str, Value); 4] = [
        ("no invocation parameters at all", "WindowSleep", json!(null)),
        (
            "the default version, named",
            "WindowSleep",
            json!({ "DocumentVersion": "$DEFAULT" }),
        ),
        (
            "the runbook's own version number",
            "WindowSleep",
            json!({ "DocumentVersion": "1" }),
        ),
        (
            "a parameter the runbook declares",
            "WindowSleepWithWave",
            json!({ "DocumentVersion": "$DEFAULT", "Parameters": { "Wave": ["1"] } }),
        ),
    ];

    for (ordinal, (case, runbook, automation)) in rows.into_iter().enumerate() {
        let mut task = json!({
            "TaskArn": runbook,
            "TaskType": "AUTOMATION",
            "Priority": 1,
        });
        if !automation.is_null() {
            task["TaskInvocationParameters"] = json!({ "Automation": automation });
        }
        let window = create_window(
            &emulator,
            case,
            &format!("automation-execution-id-window-{ordinal}"),
        )
        .await;
        register_task(&emulator, case, &window, &task).await;
        age_window(&emulator, case, &window);

        let (execution, invocation) = execution_id(&emulator, case, &window).await;
        assert_eq!(
            invocation["TaskType"].as_str(),
            Some("AUTOMATION"),
            "case {case:?}: expected the task type the register stated, got {invocation}"
        );

        // The id the invocation reports is one AUTOMATION holds an execution under, and that
        // execution is a run of the runbook the task named.
        let read = ssm(
            &emulator,
            case,
            "GetAutomationExecution",
            &json!({ "AutomationExecutionId": execution }),
        )
        .await;
        assert_eq!(
            read["AutomationExecution"]["DocumentName"].as_str(),
            Some(runbook),
            "case {case:?}: expected a run of the runbook the task named, got {read}"
        );
        assert_eq!(
            read["AutomationExecution"]["AutomationExecutionId"].as_str(),
            Some(execution.as_str()),
            "case {case:?}: expected the execution the dispatch started, got {read}"
        );

        // ...and it really runs: the steps the runbook declares reach an outcome on the clock.
        let deadline = Instant::now() + DEADLINE;
        let finished = loop {
            let read = ssm(
                &emulator,
                case,
                "GetAutomationExecution",
                &json!({ "AutomationExecutionId": execution }),
            )
            .await;
            let status = read["AutomationExecution"]["AutomationExecutionStatus"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if TERMINAL_AUTOMATION.contains(&status.as_str()) {
                break read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the execution to finish with nothing but the clock \
                 running, still {status:?}: {read}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };
        assert_eq!(
            finished["AutomationExecution"]["AutomationExecutionStatus"].as_str(),
            Some("Success"),
            "case {case:?}: expected the runbook's one step to succeed, got {finished}"
        );
    }
}

/// RULE: the action is decided by the service that performs it, so a task that service REFUSES
/// mints no id at all — the invocation reports no `ExecutionId` and fails carrying that
/// service's own refusal, and nothing was started.
///
/// The rows differ along WHY the serving service refuses: a node the Region holds none of, a
/// command document whose required parameter the registration does not state, and a runbook
/// whose declared parameter it does not state either.
#[tokio::test]
async fn a_task_the_serving_service_refuses_reports_no_execution_id() {
    let emulator = Emulator::new();
    let case = "the runbook the refused automation row names";
    ssm(
        &emulator,
        case,
        "CreateDocument",
        &json!({
            "Name": "WindowRequiringWave",
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "parameters": {"Wave": {"type": "String"}},
                "mainSteps": [
                    {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
                ],
            })
            .to_string(),
        }),
    )
    .await;

    // (case, the task registered, the refusal the serving service's own error carries)
    let rows: [(&str, Value, &str); 3] = [
        (
            "a command addressed to a node this Region holds none of",
            json!({
                "TaskArn": RUN_SHELL_SCRIPT,
                "TaskType": "RUN_COMMAND",
                "Priority": 1,
                "MaxConcurrency": "1",
                "MaxErrors": "1",
                "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
                "TaskInvocationParameters": {
                    "RunCommand": { "Parameters": { "commands": ["echo never"] } },
                },
            }),
            "InvalidInstanceId",
        ),
        (
            "a command whose document the registration states no required parameter for",
            json!({
                "TaskArn": RUN_SHELL_SCRIPT,
                "TaskType": "RUN_COMMAND",
                "Priority": 1,
                "MaxConcurrency": "1",
                "MaxErrors": "1",
                "Targets": [{ "Key": "tag:Group", "Values": ["web"] }],
            }),
            "InvalidParameters",
        ),
        (
            "a runbook whose declared parameter the registration does not state",
            json!({
                "TaskArn": "WindowRequiringWave",
                "TaskType": "AUTOMATION",
                "Priority": 1,
            }),
            "InvalidAutomationExecutionParametersException",
        ),
    ];

    for (ordinal, (case, task, refusal)) in rows.into_iter().enumerate() {
        let window = create_window(
            &emulator,
            case,
            &format!("refused-dispatch-window-{ordinal}"),
        )
        .await;
        register_task(&emulator, case, &window, &task).await;
        age_window(&emulator, case, &window);
        let invocation = settled_invocation(
            &emulator,
            case,
            &window,
            "the invocation to report the refusal of its action",
            |invocation| invocation["Status"].as_str() == Some("FAILED"),
        )
        .await;
        assert!(
            invocation["ExecutionId"].as_str().is_none(),
            "case {case:?}: expected no id for an action nothing performed, got {invocation}"
        );
        let details = invocation["StatusDetails"].as_str().unwrap_or_default();
        assert!(
            details.contains(refusal),
            "case {case:?}: expected the serving service's own refusal {refusal:?}, got \
             {invocation}"
        );

        // And nothing was started: Run Command holds no command of this account at all, which
        // is what a refused send leaves behind.
        let listed = ssm(&emulator, case, "ListCommands", &json!({})).await;
        assert_eq!(
            listed["Commands"].as_array().map(Vec::len).unwrap_or(0),
            0,
            "case {case:?}: expected a refused dispatch to send nothing, got {listed}"
        );
    }
}

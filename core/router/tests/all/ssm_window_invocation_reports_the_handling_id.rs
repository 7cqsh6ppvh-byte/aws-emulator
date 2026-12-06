// SPDX-License-Identifier: CC0-1.0

//! What a maintenance-window task invocation reports as the id of the work it performed, and
//! where that id resolves.
//!
//! RULE: an invocation of a dispatched maintenance-window task reports "the ID of the action
//! performed in the service that actually handled the task invocation. If the task type is
//! `RUN_COMMAND`, this value is the command ID"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`) — so for every task type a
//! window dispatches, the member carries the id the SERVING service minted for the work, that
//! service really holds the work under it, and the work it names is the one the registration
//! asked for. Both reads of one invocation report the same value, because
//! `GetMaintenanceWindowExecutionTaskInvocation` and
//! `DescribeMaintenanceWindowExecutionTaskInvocations` report one record: the single read's
//! `ExecutionId` is the identical member of the identity the listing reports.
//!
//! That is the pivot every monitoring or audit flow over a window takes: from the window's own
//! records to the work the window performed, read in the service that performed it. A window
//! that reports no id for a dispatch it made is a dead end — nothing links the invocation to
//! the command, the Automation execution or the state machine execution it started, so the
//! status, input and output of that work cannot be reached from the window at all.
//!
//! The rows span what the rule generalises over: the TASK TYPE, and with it which service
//! handled the dispatch and which id space it mints — a Step Functions execution ARN, an
//! Automation execution id and a Run Command command id — each resolved through the serving
//! service's OWN read of the work. One row is one test, so no row waits behind another's
//! dispatch.
//!
//! Step Functions holds one of those id spaces, so this is the suite that can pin the rule
//! across them: Systems Manager runs the window and reports the invocation, Step Functions
//! holds the execution, IAM holds the role the task runs as and its grants, and STS mints the
//! session the dispatch is signed with.
//!
//! Nothing here sleeps for a transition: the window's `CreatedDate` is moved BACK through the
//! engine so the one occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request here signs for.
const REGION: &str = "us-west-2";

/// The long-term key every emulator publishes, which is the account's own ambient identity: the
/// administrative caller the setup and the reads are written as.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The `X-Amz-Target` prefix of Systems Manager's awsJson1_1 wire.
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// The `X-Amz-Target` prefix of Step Functions' awsJson1_0 wire.
const SFN_TARGET_PREFIX: &str = "AWSStepFunctions";

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which grants
/// the window's dispatches every action a row below performs.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// A state-machine definition that succeeds immediately, so the machine a row starts is one
/// Step Functions can really run.
const DEFINITION: &str =
    r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","Result":{"ran":true},"End":true}}}"#;

/// The published command document the `RUN_COMMAND` row runs.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// The runbook the `AUTOMATION` row names, created by [`given_runbook`].
const RUNBOOK: &str = "window-handling-id-runbook";

/// The schedule every row's window carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence due.
const SCHEDULE: &str = "rate(1 hour)";

/// How far back a row's window is moved, which is just past the one occurrence its schedule
/// names in that span — so exactly one run of it is owed however often it is materialised.
const AGED: Duration = Duration::from_secs(3_700);

/// How long a read that waits for the window to have dispatched keeps looking. Generous: the
/// condition is what a row waits for, never a span of time.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// Which service handled a row's dispatch, and so where the id the invocation reports resolves.
#[derive(Debug, Clone, Copy)]
enum Handled {
    /// Step Functions, by the execution ARN its `StartExecution` minted.
    StateMachineExecution,
    /// Automation, by the execution id its `StartAutomationExecution` minted.
    AutomationExecution,
    /// Run Command, by the command id its `SendCommand` minted.
    Command,
}

/// The four services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts
/// them — with the engine, which is where a row moves its window's creation back.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region and the caller's access key id.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One awsJson call, returning `(status, body)`.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// One Systems Manager call, which must succeed.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = json_call(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        SSM_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} {answered}"
    );
    answered
}

/// One Step Functions call, which must succeed.
async fn sfn(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = json_call(
        router,
        "states",
        "application/x-amz-json-1.0",
        SFN_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} {answered}"
    );
    answered
}

/// One IAM awsQuery call, which must succeed, answering the XML it sent.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, String)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("https://iam.amazonaws.com/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must succeed, got {status} with {text}"
    );
    text
}

/// Create a role `role_name` trusted by `principal`, and answer its ARN.
async fn role(router: &MultiServiceRouter, case: &str, role_name: &str, principal: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": principal},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// Create the service role a row's window task runs as — the role of a maintenance window,
/// carrying the AWS-managed policy AWS publishes for one — and answer its ARN.
async fn window_service_role(router: &MultiServiceRouter, case: &str, role_name: &str) -> String {
    let arn = role(router, case, role_name, "ssm.amazonaws.com").await;
    iam(
        router,
        case,
        "AttachRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyArn", MANAGED_WINDOW_POLICY.to_string()),
        ],
    )
    .await;
    arn
}

/// Create the state machine the `STEP_FUNCTIONS` row names, and answer its ARN.
async fn state_machine(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let execution_role = role(
        router,
        case,
        &format!("{name}-execution"),
        "states.amazonaws.com",
    )
    .await;
    let created = sfn(
        router,
        case,
        "CreateStateMachine",
        &json!({ "name": name, "definition": DEFINITION, "roleArn": execution_role }),
    )
    .await;
    created["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a stateMachineArn"))
        .to_string()
}

/// Create [`RUNBOOK`]: one step that finishes at once, so the `AUTOMATION` row names a runbook
/// Automation can really start.
async fn given_runbook(router: &MultiServiceRouter, case: &str) {
    ssm(
        router,
        case,
        "CreateDocument",
        &json!({
            "Name": RUNBOOK,
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "mainSteps": [{
                    "name": "settle",
                    "action": "aws:sleep",
                    "inputs": { "Duration": "PT0S" },
                }],
            })
            .to_string(),
        }),
    )
    .await;
}

/// Create a window on [`SCHEDULE`], register `task` with it, and move the window's creation back
/// so an occurrence its own schedule names has already passed.
///
/// Answers the `WindowId`.
async fn window_running(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    task: &Value,
) -> String {
    let created = ssm(
        router,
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
    let window_id = created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string();
    let mut register = task.clone();
    register["WindowId"] = json!(window_id);
    ssm(router, case, "RegisterTaskWithMaintenanceWindow", &register).await;

    // The schedule is read against the clock, so ageing the window is how this suite asks about
    // an occurrence the clock has reached without waiting for one.
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, &window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(AGED)
        .unwrap_or(window.created_date);
    drop(store);
    window_id
}

/// Every invocation of every run `window_id` has opened, as the LISTING reports them.
async fn listed_invocations(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
) -> Vec<Value> {
    let listed = ssm(
        router,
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
            router,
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
                router,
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

/// Look at `window_id`'s invocations again until one of them reports the id of the action that
/// handled it, or until [`POLL_DEADLINE`] passes.
///
/// The row waits for the INVOCATION rather than for a span: one the window has not dispatched
/// yet is looked for again, and one that never reports an id fails the row at the deadline
/// rather than hanging it.
async fn invocation_reporting_its_action(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = listed_invocations(router, case, window_id).await;
        if let Some(found) = reported
            .iter()
            .find(|invocation| invocation["ExecutionId"].as_str().is_some())
        {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window to dispatch its task and the invocation to \
             report the id of the action that handled it, with nothing but the clock running, \
             got {reported:?}"
        );
        // Hand the runtime back, so anything the emulator is doing beside this task makes
        // progress between attempts rather than only when this one happens to block.
        ::tokio::task::yield_now().await;
    }
}

/// The string member `name` of a reported record.
fn member(case: &str, reported: &Value, name: &str) -> String {
    reported[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the member {name}, got {reported}"))
        .to_string()
}

/// RULE: whichever service handled a window task's dispatch, the invocation reports the id THAT
/// service minted for the work, both reads of the invocation report the same value, and the
/// work it names is the one the registration asked for.
///
/// One row of that rule: a window whose single task is of the type `handled` names, dispatched
/// once, read back through both reads of its invocation and then through the serving service's
/// own read of the work. Each task type is a test of its own, so a row proves its own type
/// rather than waiting behind another's dispatch.
async fn a_dispatch_is_reported_by_the_id_its_service_minted(
    case: &str,
    window_name: &str,
    handled: Handled,
) {
    let (router, engine) = build_router();
    let service_role = window_service_role(&router, case, &format!("{window_name}-role")).await;

    // What the row REGISTERS, and the `TaskArn` the handled work must name back.
    let (task_arn, task) = match handled {
        Handled::StateMachineExecution => {
            let machine_arn = state_machine(&router, case, window_name).await;
            let task = json!({
                "TaskArn": machine_arn,
                "TaskType": "STEP_FUNCTIONS",
                "ServiceRoleArn": service_role,
                "Priority": 1,
                "TaskInvocationParameters": {
                    "StepFunctions": { "Input": r#"{"wave":1}"# },
                },
            });
            (machine_arn, task)
        }
        Handled::AutomationExecution => {
            given_runbook(&router, case).await;
            let task = json!({
                "TaskArn": RUNBOOK,
                "TaskType": "AUTOMATION",
                "ServiceRoleArn": service_role,
                "Priority": 1,
            });
            (RUNBOOK.to_string(), task)
        }
        Handled::Command => {
            // Node CRITERIA no node of this Region meets: the send is still made, and the
            // command it minted is still what the invocation reports, which is the rule this
            // row is about. The document's own parameter is stated, because a send of
            // [`RUN_SHELL_SCRIPT`] that states none is one Run Command refuses.
            let task = json!({
                "TaskArn": RUN_SHELL_SCRIPT,
                "TaskType": "RUN_COMMAND",
                "ServiceRoleArn": service_role,
                "Priority": 1,
                "MaxConcurrency": "1",
                "MaxErrors": "1",
                "Targets": [{ "Key": "tag:Patch Group", "Values": ["prod"] }],
                "TaskInvocationParameters": {
                    "RunCommand": { "Parameters": { "commands": ["echo window"] } },
                },
            });
            (RUN_SHELL_SCRIPT.to_string(), task)
        }
    };

    let window_id = window_running(&router, &engine, case, window_name, &task).await;
    let identity = invocation_reporting_its_action(&router, case, &window_id).await;
    let run_id = member(case, &identity, "WindowExecutionId");
    let task_execution_id = member(case, &identity, "TaskExecutionId");
    let invocation_id = member(case, &identity, "InvocationId");
    let execution_id = member(case, &identity, "ExecutionId");
    assert_eq!(
        identity["TaskType"].as_str(),
        task["TaskType"].as_str(),
        "case {case:?}: expected the task type the register stated, got {identity}"
    );

    // The id names the action in the OTHER service, so it is none of the window's own ids: an
    // invocation echoing one of those links to nothing that performed work.
    for (named, held) in [
        ("the run", &run_id),
        ("the task execution", &task_execution_id),
        ("the invocation", &invocation_id),
        ("the window", &window_id),
    ] {
        assert_ne!(
            &execution_id, held,
            "case {case:?}: expected the id of the action that handled the invocation, not \
             {named}, got {identity}"
        );
    }

    // The SINGLE read of the same invocation reports the same record, so it carries the same
    // id: the two reads of one invocation never disagree.
    let read = ssm(
        &router,
        case,
        "GetMaintenanceWindowExecutionTaskInvocation",
        &json!({
            "WindowExecutionId": run_id,
            "TaskId": task_execution_id,
            "InvocationId": invocation_id,
        }),
    )
    .await;
    assert_eq!(
        read["ExecutionId"].as_str(),
        Some(execution_id.as_str()),
        "case {case:?}: expected the single read to report the same action id as the listing, \
         got {read}"
    );
    assert_eq!(
        read["TaskType"].as_str(),
        identity["TaskType"].as_str(),
        "case {case:?}: expected the single read to report the same task type as the listing, \
         got {read}"
    );

    // ...and the service that handled the dispatch really holds the work under that id, for the
    // very resource the registration named.
    match handled {
        Handled::StateMachineExecution => {
            let described = sfn(
                &router,
                case,
                "DescribeExecution",
                &json!({ "executionArn": execution_id }),
            )
            .await;
            assert_eq!(
                described["executionArn"].as_str(),
                Some(execution_id.as_str()),
                "case {case:?}: expected Step Functions to hold the execution the invocation \
                 reports, got {described}"
            );
            assert_eq!(
                described["stateMachineArn"].as_str(),
                Some(task_arn.as_str()),
                "case {case:?}: expected the execution to belong to the machine the task named, \
                 got {described}"
            );
        }
        Handled::AutomationExecution => {
            let read = ssm(
                &router,
                case,
                "GetAutomationExecution",
                &json!({ "AutomationExecutionId": execution_id }),
            )
            .await;
            let execution = &read["AutomationExecution"];
            assert_eq!(
                execution["AutomationExecutionId"].as_str(),
                Some(execution_id.as_str()),
                "case {case:?}: expected Automation to hold the execution the invocation \
                 reports, got {read}"
            );
            assert_eq!(
                execution["DocumentName"].as_str(),
                Some(task_arn.as_str()),
                "case {case:?}: expected the execution to run the runbook the task named, got \
                 {read}"
            );
        }
        Handled::Command => {
            let listed = ssm(
                &router,
                case,
                "ListCommands",
                &json!({ "CommandId": execution_id }),
            )
            .await;
            let commands = listed["Commands"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                commands.len(),
                1,
                "case {case:?}: expected Run Command to hold the one command the invocation \
                 reports, got {listed}"
            );
            assert_eq!(
                commands[0]["CommandId"].as_str(),
                Some(execution_id.as_str()),
                "case {case:?}: expected the command the invocation reports, got {listed}"
            );
            assert_eq!(
                commands[0]["DocumentName"].as_str(),
                Some(task_arn.as_str()),
                "case {case:?}: expected the command to run the document the task named, got \
                 {listed}"
            );
        }
    }
}

/// The rule over a `STEP_FUNCTIONS` task: the id is the ARN of the execution Step Functions
/// started, which is the service that handled the dispatch.
#[tokio::test]
async fn a_step_functions_dispatch_reports_the_execution_step_functions_started() {
    a_dispatch_is_reported_by_the_id_its_service_minted(
        "a STEP_FUNCTIONS task, handled by Step Functions",
        "window-step-functions",
        Handled::StateMachineExecution,
    )
    .await;
}

/// The same rule over an `AUTOMATION` task: the id is the Automation execution id, a different
/// id space in a different service, reported by the same member.
#[tokio::test]
async fn an_automation_dispatch_reports_the_execution_automation_started() {
    a_dispatch_is_reported_by_the_id_its_service_minted(
        "an AUTOMATION task, handled by Automation",
        "window-automation",
        Handled::AutomationExecution,
    )
    .await;
}

/// The same rule over a `RUN_COMMAND` task, which is the type the member's own documentation
/// names: "if the task type is `RUN_COMMAND`, this value is the command ID".
#[tokio::test]
async fn a_run_command_dispatch_reports_the_command_run_command_sent() {
    a_dispatch_is_reported_by_the_id_its_service_minted(
        "a RUN_COMMAND task, handled by Run Command",
        "window-run-command",
        Handled::Command,
    )
    .await;
}

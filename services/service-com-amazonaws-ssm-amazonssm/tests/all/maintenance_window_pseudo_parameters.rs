// SPDX-License-Identifier: CC0-1.0

//! The PSEUDO PARAMETERS a maintenance-window task's registered parameters state, end to end:
//! what the dispatch really delivers to the target, and what a read of the registration still
//! reports.
//!
//! RULE under test: "the parameters that the task should use during execution"
//! (`MaintenanceWindowTask$TaskInvocationParameters`) are a TEMPLATE, registered once and
//! dispatched once per occurrence the window's schedule names and once per target inside each
//! run — so each `{{…}}` pseudo parameter a parameter value states is replaced, in the copy the
//! dispatch delivers, by the live id of the dispatch being made: the window, the registered
//! task, the registered target, the run, the task execution and the invocation. Everything
//! else in the value is handed on exactly as written, including a `{{…}}` name no id of a
//! window run stands for. The stored registration is untouched: a read of the task reports the
//! template it was registered with.
//!
//! That is the whole point of registering a templated parameter: a target that correlates its
//! own work back to the window invocation that started it — recording the run id, looking the
//! invocation up, keying idempotency on it — needs the ids of THIS dispatch, and every
//! dispatch of one registration would otherwise deliver the same constant.
//!
//! The dispatch is asserted where the TARGET reports it: a `RUN_COMMAND` task's dispatch really
//! sends the command, so the delivered parameters are the ones `ListCommands` reports for the
//! command the invocation names (`Command$Parameters`), and an `AUTOMATION` task's dispatch
//! really starts the runbook, so they are the ones `GetAutomationExecution` reports for the
//! execution it names (`AutomationExecution$Parameters`). The same rule over a
//! `STEP_FUNCTIONS` task's `Input` spans two services, so it is driven in
//! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`; the expansion
//! itself is a table in `state::maintenance_window_pseudo_parameters`.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`call`], [`router_with_engine`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.
//!
//! Nothing here sleeps for a transition: the window's `CreatedDate` is moved BACK through the
//! engine so the one occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router_with_engine, REGION};

/// The schedule every window below carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`AGED`] makes exactly one occurrence due.
const SCHEDULE: &str = "rate(1 hour)";

/// How far back a window is moved, which is just past the one occurrence [`SCHEDULE`] names in
/// that span — so exactly one run of it is owed however often it is materialised.
const AGED: Duration = Duration::from_secs(3_700);

/// How long a read that waits for the window to have dispatched keeps looking. Generous: the
/// condition is what a case waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long such a read waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The published command document a `RUN_COMMAND` row runs, whose `commands` parameter carries
/// no default and so is the one a registration states.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// The runbook an `AUTOMATION` row names, created by [`given_runbook`].
const RUNBOOK: &str = "pseudo-parameter-runbook";

/// The parameter that runbook declares, which is where an `AUTOMATION` row states its template.
const RUNBOOK_PARAMETER: &str = "Correlation";

/// The live ids ONE dispatch of a window task carries, as the window's own reads report them.
#[derive(Debug, Clone)]
struct Ids {
    /// The `WindowId` the create minted.
    window: String,
    /// The `WindowTaskId` the register minted.
    task: String,
    /// The `WindowExecutionId` of the run that dispatched it.
    run: String,
    /// The `TaskExecutionId` of that run's task execution.
    task_execution: String,
    /// The `InvocationId` of the invocation itself.
    invocation: String,
    /// The id of the action the serving service minted for the dispatch, which is what names
    /// the work the delivered parameters are read back off.
    execution: String,
}

/// One Systems Manager call that must be served.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status} {answered}"
    );
    answered
}

/// Create [`RUNBOOK`]: one step that finishes at once, declaring [`RUNBOOK_PARAMETER`], so an
/// `AUTOMATION` row's registration has a parameter of the runbook to state its template in.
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
                "parameters": { RUNBOOK_PARAMETER: { "type": "String" } },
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

/// Create a window on [`SCHEDULE`] and answer the `WindowId`.
async fn create_window(router: &MultiServiceRouter, case: &str, name: &str) -> String {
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
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string()
}

/// Register `task` with `window_id` and answer the `WindowTaskId`.
async fn register_task(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    task: &Value,
) -> String {
    let mut body = task.clone();
    body["WindowId"] = json!(window_id);
    let registered = ssm(router, case, "RegisterTaskWithMaintenanceWindow", &body).await;
    registered["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the register reports a WindowTaskId, got {registered}")
        })
        .to_string()
}

/// Move `window_id`'s `CreatedDate` back by [`AGED`], so the one occurrence its stored schedule
/// names in that span has already passed.
///
/// The schedule is read against the clock and a rate series is anchored at the window's
/// creation, so this is the controllable clock these cases drive the scheduler with — rather
/// than waiting for an hour to come round.
fn age_window(engine: &Arc<engine::InMemoryEngine>, case: &str, window_id: &str) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(AGED)
        .unwrap_or(window.created_date);
}

/// Every invocation of every run `window_id` has opened, as the window's own reads report them.
async fn invocations(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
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

/// Register `task` with a window of its own, make an occurrence of that window due, and answer
/// the live ids of the ONE dispatch it opened — once the serving service has minted the id of
/// the action that handled it.
async fn dispatched(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    task: &Value,
) -> Ids {
    let window = create_window(router, case, name).await;
    let window_task_id = register_task(router, case, &window, task).await;
    age_window(engine, case, &window);

    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = invocations(router, case, &window).await;
        if let Some(found) = reported
            .iter()
            .find(|invocation| invocation["ExecutionId"].as_str().is_some())
        {
            let member = |name: &str| {
                found[name]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the invocation reports {name}, got {found}")
                    })
                    .to_string()
            };
            return Ids {
                window: window.clone(),
                task: window_task_id,
                run: member("WindowExecutionId"),
                task_execution: member("TaskExecutionId"),
                invocation: member("InvocationId"),
                execution: member("ExecutionId"),
            };
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the window to dispatch its task and the serving service to \
             mint the action's id, with nothing but the clock running, got {reported:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `TaskInvocationParameters` a read of the registration reports, which is what the
/// template must still be after a dispatch delivered its expansion.
async fn registered_parameters(
    router: &MultiServiceRouter,
    case: &str,
    ids: &Ids,
) -> (Value, Value) {
    let read = ssm(
        router,
        case,
        "GetMaintenanceWindowTask",
        &json!({ "WindowId": ids.window, "WindowTaskId": ids.task }),
    )
    .await;
    (
        read["TaskInvocationParameters"].clone(),
        read["TaskParameters"].clone(),
    )
}

/// The parameter values the COMMAND the dispatch sent carries, as Run Command's own listing
/// reports them.
async fn delivered_to_the_command(
    router: &MultiServiceRouter,
    case: &str,
    ids: &Ids,
    parameter: &str,
) -> Vec<String> {
    let listed = ssm(
        router,
        case,
        "ListCommands",
        &json!({ "CommandId": ids.execution }),
    )
    .await;
    let commands = listed["Commands"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        commands.len(),
        1,
        "case {case:?}: expected the one command the dispatch sent, got {listed}"
    );
    values(case, &commands[0]["Parameters"], parameter)
}

/// The parameter values the AUTOMATION EXECUTION the dispatch started carries, as Automation's
/// own read reports them.
async fn delivered_to_the_runbook(
    router: &MultiServiceRouter,
    case: &str,
    ids: &Ids,
    parameter: &str,
) -> Vec<String> {
    let read = ssm(
        router,
        case,
        "GetAutomationExecution",
        &json!({ "AutomationExecutionId": ids.execution }),
    )
    .await;
    values(case, &read["AutomationExecution"]["Parameters"], parameter)
}

/// The values a reported parameter map holds for `parameter`.
fn values(case: &str, reported: &Value, parameter: &str) -> Vec<String> {
    reported[parameter]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the {parameter:?} parameter, got {reported}")
        })
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: a `RUN_COMMAND` task's dispatch delivers the registered parameter values with every
/// pseudo parameter replaced by the live id of that dispatch, and the registration itself still
/// reports the template.
///
/// The rows differ along WHICH pseudo parameter the value states, where in the value it stands
/// (the whole value, embedded in surrounding text, several in one value, the same one twice),
/// whether the braces carry whitespace, and whether the name is one no id of a window run
/// stands for.
#[tokio::test]
async fn a_run_command_dispatch_delivers_the_live_ids() {
    let (router, engine) = router_with_engine();

    // (case, the registered value, the value the command must carry)
    #[allow(clippy::type_complexity)]
    let rows: [(&str, &str, fn(&Ids) -> String); 8] = [
        ("the window", "{{WINDOW_ID}}", |ids| ids.window.clone()),
        ("the registered task", "{{WINDOW_TASK_ID}}", |ids| {
            ids.task.clone()
        }),
        ("the run", "{{WINDOW_EXECUTION_ID}}", |ids| ids.run.clone()),
        ("the task execution", "{{TASK_EXECUTION_ID}}", |ids| {
            ids.task_execution.clone()
        }),
        ("the invocation", "{{INVOCATION_ID}}", |ids| {
            ids.invocation.clone()
        }),
        (
            "several in one value, the window twice, inside surrounding text",
            "echo {{WINDOW_ID}} {{INVOCATION_ID}} {{ WINDOW_ID }}",
            |ids| {
                format!(
                    "echo {} {} {}",
                    ids.window, ids.invocation, ids.window
                )
            },
        ),
        (
            "a name no id of a window run stands for, beside one that is",
            "{{NOT_A_PSEUDO_PARAMETER}}/{{INVOCATION_ID}}",
            |ids| format!("{{{{NOT_A_PSEUDO_PARAMETER}}}}/{}", ids.invocation),
        ),
        (
            "an id after ordinary text, followed by an opening with no close",
            "echo {{WINDOW_ID}} tail {{UNCLOSED",
            |ids| format!("echo {} tail {{{{UNCLOSED", ids.window),
        ),
    ];

    for (ordinal, (case, template, expected)) in rows.into_iter().enumerate() {
        // Node CRITERIA no node of this Region meets: the send is still made and still carries
        // the parameters, which is what this case is about.
        let task = json!({
            "TaskArn": RUN_SHELL_SCRIPT,
            "TaskType": "RUN_COMMAND",
            "Priority": 1,
            "MaxConcurrency": "1",
            "MaxErrors": "1",
            "Targets": [{ "Key": "tag:Patch Group", "Values": ["prod"] }],
            "TaskInvocationParameters": {
                "RunCommand": { "Parameters": { "commands": [template] } },
            },
        });
        let ids = dispatched(
            &router,
            &engine,
            case,
            &format!("pseudo-parameter-command-window-{ordinal}"),
            &task,
        )
        .await;

        let delivered = delivered_to_the_command(&router, case, &ids, "commands").await;
        let want = vec![expected(&ids)];
        assert_eq!(
            delivered, want,
            "case {case:?}: expected the command to carry {want:?}, got {delivered:?}"
        );

        // The REGISTRATION is untouched: a read of the task still reports the template, so a
        // later run of the window resolves it against its own ids.
        let (invocation_parameters, _) = registered_parameters(&router, case, &ids).await;
        assert_eq!(
            invocation_parameters["RunCommand"]["Parameters"]["commands"],
            json!([template]),
            "case {case:?}: expected the registered template read back as written, got \
             {invocation_parameters}"
        );
    }
}

/// RULE: the same expansion runs over the parameters a registration states in the DEPRECATED
/// member — "the parameters that should be passed to the task when it is run"
/// (`MaintenanceWindowTask$TaskParameters`), which is what a task registered before the
/// invocation parameters existed carries — because that member is the document's parameters too.
///
/// The rows differ along how many values the parameter carries and which ids they state.
#[tokio::test]
async fn the_deprecated_task_parameters_are_expanded_too() {
    let (router, engine) = router_with_engine();

    // (case, the registered values, the values the command must carry)
    #[allow(clippy::type_complexity)]
    let rows: [(&str, &[&str], fn(&Ids) -> Vec<String>); 3] = [
        (
            "one value naming the run",
            &["{{WINDOW_EXECUTION_ID}}"],
            |ids| vec![ids.run.clone()],
        ),
        (
            "two values, naming the window and the invocation",
            &["echo {{WINDOW_ID}}", "echo {{INVOCATION_ID}}"],
            |ids| {
                vec![
                    format!("echo {}", ids.window),
                    format!("echo {}", ids.invocation),
                ]
            },
        ),
        (
            "a value naming the task execution inside surrounding text",
            &["echo run={{WINDOW_EXECUTION_ID}} task={{TASK_EXECUTION_ID}}"],
            |ids| {
                vec![format!(
                    "echo run={} task={}",
                    ids.run, ids.task_execution
                )]
            },
        ),
    ];

    for (ordinal, (case, templates, expected)) in rows.into_iter().enumerate() {
        let task = json!({
            "TaskArn": RUN_SHELL_SCRIPT,
            "TaskType": "RUN_COMMAND",
            "Priority": 1,
            "MaxConcurrency": "1",
            "MaxErrors": "1",
            "Targets": [{ "Key": "tag:Patch Group", "Values": ["prod"] }],
            "TaskParameters": { "commands": { "Values": templates } },
        });
        let ids = dispatched(
            &router,
            &engine,
            case,
            &format!("pseudo-parameter-deprecated-window-{ordinal}"),
            &task,
        )
        .await;

        let delivered = delivered_to_the_command(&router, case, &ids, "commands").await;
        let want = expected(&ids);
        assert_eq!(
            delivered, want,
            "case {case:?}: expected the command to carry {want:?}, got {delivered:?}"
        );

        let (_, task_parameters) = registered_parameters(&router, case, &ids).await;
        assert_eq!(
            task_parameters["commands"]["Values"],
            json!(templates),
            "case {case:?}: expected the registered template read back as written, got \
             {task_parameters}"
        );
    }
}

/// RULE: an `AUTOMATION` task's dispatch delivers the same expansion to the runbook it starts,
/// so the rule is the task's parameters' and not one task type's.
///
/// The rows differ along which ids the value states and how they stand in it.
#[tokio::test]
async fn an_automation_dispatch_delivers_the_live_ids() {
    let (router, engine) = router_with_engine();
    given_runbook(&router, "the automation rows").await;

    // (case, the registered value, the value the execution must carry)
    #[allow(clippy::type_complexity)]
    let rows: [(&str, &str, fn(&Ids) -> String); 3] = [
        ("the run alone", "{{WINDOW_EXECUTION_ID}}", |ids| {
            ids.run.clone()
        }),
        (
            "every id of the dispatch, in one value",
            "{{WINDOW_ID}}|{{WINDOW_TASK_ID}}|{{WINDOW_EXECUTION_ID}}|{{TASK_EXECUTION_ID}}|{{INVOCATION_ID}}",
            |ids| {
                format!(
                    "{}|{}|{}|{}|{}",
                    ids.window, ids.task, ids.run, ids.task_execution, ids.invocation
                )
            },
        ),
        (
            "an id embedded in surrounding text",
            "window {{WINDOW_ID}} invocation {{INVOCATION_ID}}",
            |ids| format!("window {} invocation {}", ids.window, ids.invocation),
        ),
    ];

    for (ordinal, (case, template, expected)) in rows.into_iter().enumerate() {
        let task = json!({
            "TaskArn": RUNBOOK,
            "TaskType": "AUTOMATION",
            "Priority": 1,
            "TaskInvocationParameters": {
                "Automation": { "Parameters": { RUNBOOK_PARAMETER: [template] } },
            },
        });
        let ids = dispatched(
            &router,
            &engine,
            case,
            &format!("pseudo-parameter-automation-window-{ordinal}"),
            &task,
        )
        .await;

        let delivered = delivered_to_the_runbook(&router, case, &ids, RUNBOOK_PARAMETER).await;
        let want = vec![expected(&ids)];
        assert_eq!(
            delivered, want,
            "case {case:?}: expected the execution to carry {want:?}, got {delivered:?}"
        );

        let (invocation_parameters, _) = registered_parameters(&router, case, &ids).await;
        assert_eq!(
            invocation_parameters["Automation"]["Parameters"][RUNBOOK_PARAMETER],
            json!([template]),
            "case {case:?}: expected the registered template read back as written, got \
             {invocation_parameters}"
        );
    }
}

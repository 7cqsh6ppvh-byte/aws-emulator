// SPDX-License-Identifier: CC0-1.0

//! What a run of a maintenance window WAITS FOR: the work its dispatch handed to the service
//! the task's `TaskArn` names.
//!
//! RULE under test: a dispatched maintenance-window task is finished only once the work it
//! handed to the serving service has finished, so the priority group queued behind it is
//! dispatched — and its own work started — only then. "Tasks in a maintenance window are
//! scheduled in priority order, with tasks that have the same priority scheduled in parallel"
//! (`MaintenanceWindowTask$Priority`), and a group runs once the group before it is done; the
//! call that STARTED the work answers as soon as that service admitted it
//! (`StartAutomationExecution` "initiates execution of an Automation runbook", `SendCommand`
//! "runs commands on one or more managed nodes"), which is not the work being over. So while
//! the Automation execution a dispatch started is still running, the run reports no terminal
//! status and the task queued behind that dispatch has started nothing at all — and when the
//! run does report a terminal status, every execution it started has reached one too.
//!
//! The consequence this suite also pins is the one a cancel depends on: a cancel landing while
//! the first group's work is still running withholds the group queued behind it, because that
//! group has not been dispatched — "cancels any tasks in the window that haven't already
//! starting running" (`CancelMaintenanceWindowExecution`).
//!
//! An `AUTOMATION` task's work is an Automation execution this emulator really runs to
//! completion in its own surface, so "the work is still running" is observable where that work
//! lives: `GetAutomationExecution`'s own `AutomationExecutionStatus`. The runbooks are created
//! over this service's `CreateDocument` and the service role the tasks run as over IAM's
//! `CreateRole`, through the harness in `all/ec2_instance_managed_nodes.rs`.
//!
//! Nothing here sleeps for a transition and nothing asserts on elapsed time: a window's
//! `CreatedDate` is moved BACK so an occurrence its own schedule names has already passed —
//! far enough back that the span the CLOCK alone gives a dispatch is already over when the
//! first read happens, which is what makes these rows about the work rather than about the
//! clock — and every read that waits looks AGAIN until the condition holds or a generous
//! deadline passes.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_runs::RUN_STEP;

use crate::ec2_instance_managed_nodes::{Emulator, REGION};

/// The schedule every window below carries: one occurrence an hour, the series anchored at the
/// window's creation, so moving the creation back by [`PERIOD`] makes exactly one occurrence
/// due.
const SCHEDULE: &str = "rate(1 hour)";

/// One period of [`SCHEDULE`].
const PERIOD: Duration = Duration::from_secs(3_600);

/// How long a read that waits for a run to get somewhere keeps looking. Generous: the condition
/// is what the suite waits for, never a span of time.
pub(crate) const DEADLINE: Duration = Duration::from_secs(90);

/// How long such a read waits before looking again.
pub(crate) const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The `AutomationExecutionStatus` values an execution stops moving at, from that modelled
/// enum's terminal members.
pub(crate) const TERMINAL_AUTOMATION: [&str; 4] = ["Success", "Failed", "TimedOut", "Cancelled"];

/// The trust policy a maintenance window's service role carries: the service that runs the task
/// is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which decides
/// the calls a dispatched task may make.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// One Systems Manager call that must be served.
pub(crate) async fn ssm(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = emulator.ssm(REGION, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status}: {answered}"
    );
    answered
}

/// Create the service role a window task runs as, carrying the AWS-managed policy for one, and
/// answer its ARN.
pub(crate) async fn window_service_role(emulator: &Emulator, case: &str, name: &str) -> String {
    let created = emulator
        .iam(
            case,
            "CreateRole",
            &[
                ("RoleName", name),
                ("AssumeRolePolicyDocument", SSM_TRUST_POLICY),
            ],
        )
        .await;
    emulator
        .iam(
            case,
            "AttachRolePolicy",
            &[("RoleName", name), ("PolicyArn", MANAGED_WINDOW_POLICY)],
        )
        .await;
    Emulator::answered(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: the role must report its ARN, got {created}"))
}

/// Create the runbook `name`: one step that waits out `span`, and no parameter without a
/// default, so an `AUTOMATION` task naming it starts an execution Automation admits and runs
/// for as long as the span the step asks for.
pub(crate) async fn given_runbook(emulator: &Emulator, case: &str, name: &str, span: &str) {
    ssm(
        emulator,
        case,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Automation",
            "Content": json!({
                "schemaVersion": "0.3",
                "mainSteps": [{
                    "name": "work",
                    "action": "aws:sleep",
                    "inputs": { "Duration": span },
                }],
            })
            .to_string(),
        }),
    )
    .await;
}

/// Create a window on [`SCHEDULE`], register `tasks` with it and move the window back so its one
/// occurrence — and the span the clock alone gives that run's first group — has already passed.
///
/// The schedule is read against the clock and a rate series is anchored at the window's
/// creation, so this is the controllable clock the suite drives the scheduler with — rather than
/// waiting for an hour to come round. The extra spans past the period are what makes the row
/// about the WORK: by the first read, the clock alone would have finished the first group and
/// dispatched the one behind it.
pub(crate) async fn window_past_its_first_group(
    emulator: &Emulator,
    case: &str,
    name: &str,
    tasks: &[Value],
) -> String {
    let created = ssm(
        emulator,
        case,
        "CreateMaintenanceWindow",
        &json!({
            "Name": name,
            "Schedule": SCHEDULE,
            "Duration": 2,
            "Cutoff": 0,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    let window_id = created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string();
    for task in tasks {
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
    let aged = PERIOD + 4 * RUN_STEP;
    {
        let state = emulator.ssm_state();
        let mut store = state.lock();
        let window = store
            .maintenance_window_mut(REGION, &window_id)
            .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
        window.created_date = window
            .created_date
            .checked_sub(aged)
            .unwrap_or(window.created_date);
    }
    window_id
}

/// An `AUTOMATION` task of `window`'s, naming `runbook` at `priority` and running as `role`.
pub(crate) fn automation_task(runbook: &str, priority: i64, role: &str) -> Value {
    json!({
        "TaskType": "AUTOMATION",
        "TaskArn": runbook,
        "Priority": priority,
        "ServiceRoleArn": role,
        "TaskInvocationParameters": {
            "Automation": { "DocumentVersion": "$DEFAULT" },
        },
    })
}

/// The runs `window_id` holds, as the listing reports them.
async fn runs(emulator: &Emulator, case: &str, window_id: &str) -> Vec<Value> {
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `Status` a reported record carries.
pub(crate) fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// Whether `status` is a terminal `MaintenanceWindowExecutionStatus`: one that is `PENDING` or
/// `IN_PROGRESS` is still going, and `CANCELLING` is still stopping.
pub(crate) fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "SUCCESS" | "FAILED" | "TIMED_OUT" | "CANCELLED" | "SKIPPED_OVERLAPPING"
    )
}

/// The task execution of `run_id` for the task naming `task_arn`, or `None` when the run lists
/// none for it.
pub(crate) async fn task_execution_of(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    task_arn: &str,
) -> Option<Value> {
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutionTasks",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    listed["WindowExecutionTaskIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|identity| identity["TaskArn"].as_str() == Some(task_arn))
}

/// The ids of the actions the invocations of `task_arn`'s task of `run_id` report: "the ID of
/// the action performed in the service that actually handled the task invocation"
/// (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`), so one is reported exactly
/// for a dispatch whose work the serving service really started.
pub(crate) async fn reported_actions(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    task_arn: &str,
) -> Vec<String> {
    let Some(identity) = task_execution_of(emulator, case, run_id, task_arn).await else {
        return Vec::new();
    };
    let task_execution_id = identity["TaskExecutionId"].as_str().unwrap_or_default();
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
    )
    .await;
    listed["WindowExecutionTaskInvocationIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|invocation| invocation["ExecutionId"].as_str().map(str::to_string))
        .collect()
}

/// The `AutomationExecutionStatus` the execution `execution_id` stands at.
pub(crate) async fn automation_status(emulator: &Emulator, case: &str, execution_id: &str) -> String {
    let read = ssm(
        emulator,
        case,
        "GetAutomationExecution",
        &json!({ "AutomationExecutionId": execution_id }),
    )
    .await;
    read["AutomationExecution"]["AutomationExecutionStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Look at `window_id`'s runs again until one of them satisfies `reached`, or until [`DEADLINE`]
/// passes.
pub(crate) async fn run_until(
    emulator: &Emulator,
    case: &str,
    window_id: &str,
    what: &str,
    reached: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = runs(emulator, case, window_id).await;
        if let Some(found) = listed.iter().find(|run| reached(run)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {listed:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The ONE action the task naming `task_arn` of `run_id` reports, once the run has really
/// performed that dispatch.
pub(crate) async fn until_performed(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    task_arn: &str,
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = reported_actions(emulator, case, run_id, task_arn).await;
        if let Some(action) = reported.first() {
            return action.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {task_arn}'s dispatch to report the action that handled it, \
             got {:?}",
            task_execution_of(emulator, case, run_id, task_arn).await
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The run `run_id` of `window_id`, as the listing reports it — which it does from the instant
/// the window opened it.
async fn run_of(emulator: &Emulator, case: &str, window_id: &str, run_id: &str) -> Value {
    run_until(emulator, case, window_id, "the run to be listed", |run| {
        run["WindowExecutionId"].as_str() == Some(run_id)
    })
    .await
}

/// The id of the run `window_id` has opened, once it has opened one.
pub(crate) async fn opened_run(emulator: &Emulator, case: &str, window_id: &str) -> String {
    let run = run_until(emulator, case, window_id, "the run to open", |run| {
        !status_of(run).is_empty()
    })
    .await;
    run["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
        .to_string()
}

/// RULE: a dispatch of a window task is finished only once the WORK it started has finished —
/// so while the Automation execution it started is still running, the run reports no terminal
/// status and the task queued behind it has started nothing; and once the run does report a
/// terminal status, every execution it started has reached one too.
///
/// The rows differ along how long the started work takes: one whose work is over as soon as
/// Automation has picked it up, and one whose work outlasts the span the clock alone gives a
/// dispatch.
#[tokio::test]
async fn a_dispatch_lasts_as_long_as_the_work_it_started() {
    let emulator = Emulator::new();
    let case_role = "the work-span rows";
    let role = window_service_role(&emulator, case_role, "window-work-span-role").await;

    // (case, the span the first group's runbook waits out)
    let rows: [(&str, &str); 2] = [
        ("work that is over as soon as it has been picked up", "PT0S"),
        (
            "work that outlasts the span the clock alone gives a dispatch",
            "PT6S",
        ),
    ];

    for (ordinal, (case, span)) in rows.into_iter().enumerate() {
        let running = format!("work-span-running-{ordinal}");
        let queued = format!("work-span-queued-{ordinal}");
        given_runbook(&emulator, case, &running, span).await;
        given_runbook(&emulator, case, &queued, "PT0S").await;
        let window = window_past_its_first_group(
            &emulator,
            case,
            &format!("work-span-window-{ordinal}"),
            &[
                automation_task(&running, 1, &role),
                automation_task(&queued, 2, &role),
            ],
        )
        .await;
        let run_id = opened_run(&emulator, case, &window).await;
        let started = until_performed(&emulator, case, &run_id, &running).await;

        // While the work that dispatch started is still running, the run has not finished and
        // the group queued behind it has started nothing at all.
        let deadline = Instant::now() + DEADLINE;
        loop {
            let work = automation_status(&emulator, case, &started).await;
            if TERMINAL_AUTOMATION.contains(&work.as_str()) {
                break;
            }
            let run = run_of(&emulator, case, &window, &run_id).await;
            assert!(
                !is_terminal(&status_of(&run)),
                "case {case:?}: the work {started} is {work}, so the run has not finished, got \
                 {run}"
            );
            let behind = reported_actions(&emulator, case, &run_id, &queued).await;
            assert!(
                behind.is_empty(),
                "case {case:?}: the work {started} is {work}, so the task queued behind it has \
                 started nothing, got {behind:?}"
            );
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the work {started} to finish with nothing but the clock \
                 running, it is {work}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }

        // And once every group's work is over the run settles — on what those dispatches came
        // to, with each of them reporting the one action that handled it and every execution it
        // started terminal.
        let settled = run_until(&emulator, case, &window, "the run to settle", |run| {
            run["WindowExecutionId"].as_str() == Some(run_id.as_str())
                && is_terminal(&status_of(run))
        })
        .await;
        assert_eq!(
            status_of(&settled),
            "SUCCESS",
            "case {case:?}: a run nothing cancelled settles on what its tasks came to, got \
             {settled}"
        );
        for runbook in [&running, &queued] {
            let reported = reported_actions(&emulator, case, &run_id, runbook).await;
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: {runbook} reports the one action that handled it, got {reported:?}"
            );
            let work = automation_status(&emulator, case, &reported[0]).await;
            assert_eq!(
                work, "Success",
                "case {case:?}: the run reports {}, so the work {} it started has finished, got \
                 {work}",
                status_of(&settled),
                reported[0]
            );
        }
    }
}

/// RULE: a cancel that lands while the first group's work is still RUNNING withholds the group
/// queued behind it — such a task was never dispatched, so it reports no action, Automation
/// holds no execution of its runbook and the run reports `CANCELLED` — while the dispatch the
/// cancel caught running keeps the action it reports, because the work it started had already
/// begun.
#[tokio::test]
async fn a_cancel_while_the_work_runs_withholds_the_group_behind_it() {
    let emulator = Emulator::new();
    let case = "a cancel landing while the first group's runbook runs";
    let role = window_service_role(&emulator, case, "window-cancel-work-role").await;
    let running = "cancel-work-running";
    let queued = "cancel-work-queued";
    // A span generous enough that the cancel is issued while the work is still being performed,
    // however slow the host is: the suite waits for the condition and never for the span.
    given_runbook(&emulator, case, running, "PT30S").await;
    given_runbook(&emulator, case, queued, "PT0S").await;
    let window = window_past_its_first_group(
        &emulator,
        case,
        "cancel-work-window",
        &[
            automation_task(running, 1, &role),
            automation_task(queued, 2, &role),
        ],
    )
    .await;
    let run_id = opened_run(&emulator, case, &window).await;
    let started = until_performed(&emulator, case, &run_id, running).await;

    // The premise: the work the run started is still running, and the task behind it is still
    // queued, so what follows is about work the run had NOT started.
    let work = automation_status(&emulator, case, &started).await;
    assert!(
        !TERMINAL_AUTOMATION.contains(&work.as_str()),
        "case {case:?}: the first group's work must still be running when the cancel lands, got \
         {work}"
    );
    let behind = reported_actions(&emulator, case, &run_id, queued).await;
    assert!(
        behind.is_empty(),
        "case {case:?}: the queued task must have started nothing when the cancel lands, got \
         {behind:?}"
    );

    let cancelled = ssm(
        &emulator,
        case,
        "CancelMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        cancelled["WindowExecutionId"].as_str(),
        Some(run_id.as_str()),
        "case {case:?}: the cancel reports the run it stopped, got {cancelled}"
    );

    let stopped = run_until(&emulator, case, &window, "the cancelled run to stop", |run| {
        run["WindowExecutionId"].as_str() == Some(run_id.as_str()) && is_terminal(&status_of(run))
    })
    .await;
    assert_eq!(
        status_of(&stopped),
        "CANCELLED",
        "case {case:?}: a cancelled run reports CANCELLED, got {stopped}"
    );

    // The withheld task started nothing, in both readings of that: the run reports no action for
    // it, and Automation holds no execution of the runbook it would have run.
    let behind = reported_actions(&emulator, case, &run_id, queued).await;
    assert!(
        behind.is_empty(),
        "case {case:?}: the cancel withheld {queued}, so no invocation of it reports an action, \
         got {behind:?}"
    );
    if let Some(identity) = task_execution_of(&emulator, case, &run_id, queued).await {
        assert_eq!(
            status_of(&identity),
            "CANCELLED",
            "case {case:?}: {queued} was never started, so the cancelled run reports it \
             CANCELLED, got {identity}"
        );
    }
    let listed = ssm(
        &emulator,
        case,
        "DescribeAutomationExecutions",
        &json!({ "MaxResults": 50 }),
    )
    .await;
    let withheld = listed["AutomationExecutionMetadataList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|metadata| metadata["DocumentName"].as_str() == Some(queued))
        .count();
    assert_eq!(
        withheld, 0,
        "case {case:?}: nothing performed {queued}, so Automation holds no execution of it, got \
         {withheld}"
    );

    // "Tasks already in progress will continue to completion": the dispatch the cancel caught
    // running keeps the action it reports, and that execution really is Automation's own.
    let reported = reported_actions(&emulator, case, &run_id, running).await;
    assert_eq!(
        reported,
        vec![started.clone()],
        "case {case:?}: {running} had already started, so its invocation still reports the action \
         that handled it"
    );
}

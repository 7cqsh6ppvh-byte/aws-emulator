// SPDX-License-Identifier: CC0-1.0

//! What a CANCEL of a maintenance window execution WITHHOLDS: the work the run had not
//! started yet.
//!
//! RULE under test: a run of a maintenance window asks the serving service to perform a
//! registered task only once the run has DISPATCHED that task — "tasks in a maintenance window
//! are scheduled in priority order, with tasks that have the same priority scheduled in
//! parallel" (`MaintenanceWindowTask$Priority`), so a task of a lower-priority group is still
//! waiting while a higher-priority one runs — and a cancel of the run stops every task it had
//! not started: "stops a maintenance window execution that is already in progress and cancels
//! any tasks in the window that haven't already starting running. Tasks already in progress
//! will continue to completion" (`CancelMaintenanceWindowExecution`). So a task still queued
//! behind a running priority group when the cancel lands reports `CANCELLED` and no
//! `ExecutionId` at all, and the serving service holds no execution of the work it would have
//! performed; a task that HAD started keeps the action it reports.
//!
//! The two sides of that rule are one suite: the cancelled run withholds its queued groups
//! ([`a_cancel_withholds_the_tasks_the_run_had_not_started`]) and an uncancelled run performs
//! every group in turn, each when the run dispatches it and not before
//! ([`an_uncancelled_run_performs_each_priority_group_when_it_is_dispatched`]) — the second is
//! what makes the first a withholding rather than a dispatcher that stopped working.
//!
//! An `AUTOMATION` task is the task type whose work this emulator really performs in its own
//! Automation surface, so "no work was started for it" is observable twice over: the
//! invocation reports no `ExecutionId`, and `DescribeAutomationExecutions` holds no execution
//! of that task's runbook. The runbooks are created over this service's own `CreateDocument`
//! and the service role the tasks run as over IAM's own `CreateRole`, through the harness in
//! `all/ec2_instance_managed_nodes.rs`.
//!
//! Nothing here sleeps for a transition: a window's `CreatedDate` is moved BACK through the
//! engine so an occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes.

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

/// How long a read that waits for a run to get somewhere keeps looking. Generous: the
/// condition is what the suite waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long such a read waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The trust policy a maintenance window's service role carries: the service that runs the
/// task is the principal that assumes it.
const SSM_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ssm.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The AWS-managed policy AWS publishes for a maintenance window's service role, which is what
/// its documentation tells an operator to attach to it — and what decides the calls a
/// dispatched task may make.
const MANAGED_WINDOW_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonSSMMaintenanceWindowRole";

/// One Systems Manager call that must be served.
async fn ssm(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = emulator.ssm(REGION, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status}: {answered}"
    );
    answered
}

/// Create the service role a window task runs as, carrying the AWS-managed policy for one, and
/// answer its ARN.
async fn window_service_role(emulator: &Emulator, case: &str, name: &str) -> String {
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

/// Create the runbook `name`: one step that finishes at once, and no parameter without a
/// default, so an `AUTOMATION` task naming it starts an execution Automation admits.
async fn given_runbook(emulator: &Emulator, case: &str, name: &str) {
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

/// Create a window on [`SCHEDULE`], register one `AUTOMATION` task per `tasks` entry — each
/// naming the runbook of that entry at the priority of that entry — and move the window back so
/// its one occurrence has just passed.
///
/// `AGED` is one period plus the span a run waits before dispatching its highest-priority
/// group, so the run is open with that group dispatched and every later group still queued
/// behind it. The schedule is read against the clock and a rate series is anchored at the
/// window's creation, so this is the controllable clock the suite drives the scheduler with —
/// rather than waiting for an hour to come round.
async fn window_running_its_first_group(
    emulator: &Emulator,
    case: &str,
    name: &str,
    tasks: &[(&str, i64)],
    service_role: &str,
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
    for (runbook, priority) in tasks {
        ssm(
            emulator,
            case,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskType": "AUTOMATION",
                "TaskArn": runbook,
                "Priority": priority,
                "ServiceRoleArn": service_role,
                "TaskInvocationParameters": {
                    "Automation": { "DocumentVersion": "$DEFAULT" },
                },
            }),
        )
        .await;
    }
    let aged = PERIOD + RUN_STEP + Duration::from_secs(1);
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

/// The task executions of `run_id`, as the run's own listing reports them.
async fn task_executions(emulator: &Emulator, case: &str, run_id: &str) -> Vec<Value> {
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
}

/// The invocations of one task execution of `run_id`.
async fn invocations(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    task_execution_id: &str,
) -> Vec<Value> {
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
}

/// The `Status` a reported record carries.
fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// Whether `status` is a terminal `MaintenanceWindowExecutionStatus`: one that is `PENDING` or
/// `IN_PROGRESS` is still going, and `CANCELLING` is still stopping.
fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "SUCCESS" | "FAILED" | "TIMED_OUT" | "CANCELLED" | "SKIPPED_OVERLAPPING"
    )
}

/// The task execution `run_id` holds for the task naming `runbook`, or `None` when the run
/// lists none for it — which is the other reading of a task a cancel withheld.
async fn task_execution_of(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    runbook: &str,
) -> Option<Value> {
    task_executions(emulator, case, run_id)
        .await
        .into_iter()
        .find(|identity| identity["TaskArn"].as_str() == Some(runbook))
}

/// How many invocations of `runbook`'s task of `run_id` report an `ExecutionId`: "the ID of the
/// action performed in the service that actually handled the task invocation"
/// (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`), so one is reported exactly
/// for a dispatch whose work the serving service really started.
async fn reported_actions(emulator: &Emulator, case: &str, run_id: &str, runbook: &str) -> usize {
    let Some(identity) = task_execution_of(emulator, case, run_id, runbook).await else {
        return 0;
    };
    let task_execution_id = identity["TaskExecutionId"].as_str().unwrap_or_default();
    invocations(emulator, case, run_id, task_execution_id)
        .await
        .iter()
        .filter(|invocation| invocation["ExecutionId"].as_str().is_some())
        .count()
}

/// How many Automation executions of `runbook` this Region holds — the other side of the same
/// question, asked of the service that would have performed the work.
async fn automation_executions(emulator: &Emulator, case: &str, runbook: &str) -> usize {
    let listed = ssm(
        emulator,
        case,
        "DescribeAutomationExecutions",
        &json!({ "MaxResults": 50 }),
    )
    .await;
    listed["AutomationExecutionMetadataList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|metadata| metadata["DocumentName"].as_str() == Some(runbook))
        .count()
}

/// Look at `window_id`'s runs again until one of them satisfies `reached`, or until
/// [`DEADLINE`] passes.
async fn run_until(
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

/// Wait until the task of `run_id` naming `runbook` reports the action that handled it, which is
/// what a dispatch the run has really performed reports.
async fn until_performed(emulator: &Emulator, case: &str, run_id: &str, runbook: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if reported_actions(emulator, case, run_id, runbook).await > 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {runbook}'s dispatch to report the action that handled \
             it, got {:?}",
            task_execution_of(emulator, case, run_id, runbook).await
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// One row of [`a_cancel_withholds_the_tasks_the_run_had_not_started`]: the case, the tasks to
/// register as `(runbook, priority)`, and which of those runbooks the cancel must withhold.
type WithheldRow = (&'static str, Vec<(&'static str, i64)>, Vec<&'static str>);

/// RULE: a cancel of a run WITHHOLDS every task of it that had not started — such a task
/// reports `CANCELLED` (or is not listed at all), reports no `ExecutionId`, and the service
/// that would have performed its work holds no execution of it — while a task that HAD started
/// keeps the action it reports.
///
/// The rows differ along how many priority groups stand behind the running one, how far apart
/// their priorities are and how many tasks share the group that is running.
#[tokio::test]
async fn a_cancel_withholds_the_tasks_the_run_had_not_started() {
    let emulator = Emulator::new();
    let role = window_service_role(&emulator, "the withheld-task rows", "window-cancel-role").await;

    // (case, the tasks as (runbook, priority), which of those runbooks the cancel must withhold)
    let rows: [WithheldRow; 3] = [
        (
            "one task queued behind the running one",
            vec![("cancel-running-0", 1), ("cancel-queued-0", 2)],
            vec!["cancel-queued-0"],
        ),
        (
            "two groups queued behind it, at priorities far apart",
            vec![
                ("cancel-running-1", 1),
                ("cancel-queued-1a", 5),
                ("cancel-queued-1b", 90),
            ],
            vec!["cancel-queued-1a", "cancel-queued-1b"],
        ),
        (
            "two tasks sharing the running priority, one queued behind them",
            vec![
                ("cancel-running-2a", 3),
                ("cancel-running-2b", 3),
                ("cancel-queued-2", 4),
            ],
            vec!["cancel-queued-2"],
        ),
    ];

    for (ordinal, (case, tasks, withheld)) in rows.into_iter().enumerate() {
        for (runbook, _) in &tasks {
            given_runbook(&emulator, case, runbook).await;
        }
        let window = window_running_its_first_group(
            &emulator,
            case,
            &format!("cancel-queued-window-{ordinal}"),
            &tasks,
            &role,
        )
        .await;
        let running: Vec<&str> = tasks
            .iter()
            .map(|(runbook, _)| *runbook)
            .filter(|runbook| !withheld.contains(runbook))
            .collect();

        // The run is open and has really performed the group it dispatched.
        let run = run_until(&emulator, case, &window, "the run to open", |run| {
            !status_of(run).is_empty()
        })
        .await;
        let run_id = run["WindowExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
            .to_string();
        for runbook in &running {
            until_performed(&emulator, case, &run_id, runbook).await;
        }

        // The premise of the row: the cancel lands while the queued tasks are still waiting,
        // so what follows is about work the run had NOT started.
        for runbook in &withheld {
            let identity = task_execution_of(&emulator, case, &run_id, runbook).await;
            let status = identity.as_ref().map(status_of).unwrap_or_default();
            assert!(
                status == "PENDING" || identity.is_none(),
                "case {case:?}: {runbook} must still be queued when the cancel lands, got \
                 {identity:?}"
            );
        }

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

        let stopped = run_until(
            &emulator,
            case,
            &window,
            "the cancelled run to stop",
            |run| {
                run["WindowExecutionId"].as_str() == Some(run_id.as_str())
                    && is_terminal(&status_of(run))
            },
        )
        .await;
        assert_eq!(
            status_of(&stopped),
            "CANCELLED",
            "case {case:?}: a cancelled run reports CANCELLED, got {stopped}"
        );

        for runbook in &withheld {
            let identity = task_execution_of(&emulator, case, &run_id, runbook).await;
            if let Some(identity) = identity.as_ref() {
                assert_eq!(
                    status_of(identity),
                    "CANCELLED",
                    "case {case:?}: {runbook} was never started, so the cancelled run reports \
                     it CANCELLED, got {identity}"
                );
            }
            let actions = reported_actions(&emulator, case, &run_id, runbook).await;
            assert_eq!(
                actions, 0,
                "case {case:?}: {runbook} was withheld, so no invocation of it reports an \
                 action, got {actions} reporting one"
            );
            let started = automation_executions(&emulator, case, runbook).await;
            assert_eq!(
                started, 0,
                "case {case:?}: nothing performed {runbook}, so Automation holds no execution \
                 of it, got {started}"
            );
        }

        // "Tasks already in progress will continue to completion": the group the run HAD
        // started keeps the action it reports, and the work really was performed.
        for runbook in &running {
            let actions = reported_actions(&emulator, case, &run_id, runbook).await;
            assert_eq!(
                actions, 1,
                "case {case:?}: {runbook} had already started, so its invocation still reports \
                 the action that handled it, got {actions}"
            );
            let started = automation_executions(&emulator, case, runbook).await;
            assert_eq!(
                started, 1,
                "case {case:?}: {runbook} had already started, so Automation holds its one \
                 execution, got {started}"
            );
        }
    }
}

/// RULE: an UNCANCELLED run performs every priority group in turn — each group's work is
/// started when the run dispatches that group and not before, so a task queued behind a running
/// group reports no action yet and reports one once its own group has been dispatched, and the
/// run settles on `SUCCESS` with every task performed exactly once.
#[tokio::test]
async fn an_uncancelled_run_performs_each_priority_group_when_it_is_dispatched() {
    let emulator = Emulator::new();
    let case = "a run of two priority groups that nothing cancels";
    let role = window_service_role(&emulator, case, "window-uncancelled-role").await;
    let tasks = [("uncancelled-running", 1), ("uncancelled-queued", 2)];
    for (runbook, _) in &tasks {
        given_runbook(&emulator, case, runbook).await;
    }
    let window = window_running_its_first_group(
        &emulator,
        case,
        "uncancelled-window",
        &tasks,
        &role,
    )
    .await;

    let run = run_until(&emulator, case, &window, "the run to open", |run| {
        !status_of(run).is_empty()
    })
    .await;
    let run_id = run["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
        .to_string();

    // The group the run has dispatched is performed; the one queued behind it is not, because
    // the run has not dispatched it yet.
    until_performed(&emulator, case, &run_id, tasks[0].0).await;
    let queued = reported_actions(&emulator, case, &run_id, tasks[1].0).await;
    assert_eq!(
        queued, 0,
        "case {case:?}: a task still queued behind a running group reports no action yet, got \
         {queued}"
    );

    // And once the run has dispatched it, its work is performed too: the run settles with every
    // task performed exactly once.
    let settled = run_until(&emulator, case, &window, "the run to settle", |run| {
        run["WindowExecutionId"].as_str() == Some(run_id.as_str()) && is_terminal(&status_of(run))
    })
    .await;
    assert_eq!(
        status_of(&settled),
        "SUCCESS",
        "case {case:?}: a run nothing cancelled settles on what its tasks came to, got {settled}"
    );
    for (runbook, priority) in &tasks {
        until_performed(&emulator, case, &run_id, runbook).await;
        let actions = reported_actions(&emulator, case, &run_id, runbook).await;
        assert_eq!(
            actions, 1,
            "case {case:?}: the task at priority {priority} reports the one action that handled \
             it, got {actions}"
        );
        let started = automation_executions(&emulator, case, runbook).await;
        assert_eq!(
            started, 1,
            "case {case:?}: Automation holds one execution of {runbook}, got {started}"
        );
    }
}

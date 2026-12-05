// SPDX-License-Identifier: CC0-1.0

//! What a run of a maintenance window REPORTS over the Automation executions its `AUTOMATION`
//! tasks started.
//!
//! RULE under test: a window execution registered with an `AUTOMATION` task is a wrapper over
//! the Automation executions its dispatches start — "the ID of the action performed in the
//! service that actually handled the task invocation"
//! (`MaintenanceWindowExecutionTaskInvocationIdentity$ExecutionId`) is that execution — so the
//! invocation, the task execution holding it and the window execution are terminal only once
//! that execution has reached a terminal `AutomationExecutionStatus`, and each of them reports
//! what it came to: a run is `SUCCESS` only where every one of those executions completed, and
//! reports the failure of one that did not, with the sentence Automation failed it with.
//!
//! The rows differ along what the started executions came to and which priority group the one
//! that failed stands in; the suite drives the failure through the runbook itself — a step
//! whose `aws:sleep` `Duration` names no span that can be waited out fails the step, and with
//! it the execution — rather than by writing a status into the store, so what the window
//! reports is read off work that really ran.
//!
//! Nothing here sleeps for a transition and nothing asserts on elapsed time: the window is
//! moved back so an occurrence its own schedule names has already passed, and every read that
//! waits looks AGAIN until the condition holds or a generous deadline passes — the harness this
//! shares with `all/maintenance_window_waits_for_the_work_it_started.rs`, which pins how long a
//! dispatch LASTS.

use serde_json::{json, Value};

use crate::ec2_instance_managed_nodes::Emulator;
use crate::maintenance_window_waits_for_the_work_it_started::{
    automation_task, given_runbook, is_terminal, opened_run, run_until, ssm, status_of,
    task_execution_of, window_past_its_first_group, window_service_role,
};

/// A `Duration` of no span at all: such a step is over as soon as Automation has picked the
/// execution up, so the runbook completes.
const AT_ONCE: &str = "PT0S";

/// A `Duration` that is no ISO 8601 span, so there is no instant to wait until: it fails the
/// step that declares it, and with it the execution the dispatch started.
const UNRUNNABLE: &str = "every other Tuesday";

/// What one of a row's two tasks declares and must come to.
struct Task {
    /// The `Duration` its runbook's one step declares.
    span: &'static str,
    /// The `AutomationExecutionStatus` the execution it started must rest at.
    came_to: &'static str,
    /// The `MaintenanceWindowExecutionStatus` its invocation and its task execution must
    /// report.
    reports: &'static str,
}

/// One row: two `AUTOMATION` tasks of one window, at priority 1 and priority 2, and the status
/// the run itself must report over them.
struct Row {
    case: &'static str,
    first: Task,
    second: Task,
    run: &'static str,
}

/// The single invocation the task naming `task_arn` of the run `run_id` holds, as the listing
/// reports it.
async fn invocation_of(emulator: &Emulator, case: &str, run_id: &str, task_arn: &str) -> Value {
    let identity = task_execution_of(emulator, case, run_id, task_arn)
        .await
        .unwrap_or_else(|| {
            panic!("case {case:?}: the run must list a task execution for {task_arn}")
        });
    let task_execution_id = identity["TaskExecutionId"].as_str().unwrap_or_default();
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
    )
    .await;
    let held = listed["WindowExecutionTaskInvocationIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: {task_arn} was dispatched once, so it reports one invocation, got \
         {held:?}"
    );
    held[0].clone()
}

/// The Automation execution `execution_id`, as `GetAutomationExecution` reports it.
async fn automation_execution(emulator: &Emulator, case: &str, execution_id: &str) -> Value {
    let read = ssm(
        emulator,
        case,
        "GetAutomationExecution",
        &json!({ "AutomationExecutionId": execution_id }),
    )
    .await;
    read["AutomationExecution"].clone()
}

/// RULE: the invocation, the task execution and the window execution report what the Automation
/// execution the dispatch started came to — a run is `SUCCESS` only where every one of them
/// completed, and reports the failure of one that did not.
#[tokio::test]
async fn a_run_reports_what_the_automation_its_tasks_started_came_to() {
    let emulator = Emulator::new();
    let case_role = "the automation-outcome rows";
    let role = window_service_role(&emulator, case_role, "window-outcome-role").await;

    let rows: [Row; 3] = [
        Row {
            case: "every runbook completes",
            first: Task {
                span: AT_ONCE,
                came_to: "Success",
                reports: "SUCCESS",
            },
            second: Task {
                span: AT_ONCE,
                came_to: "Success",
                reports: "SUCCESS",
            },
            run: "SUCCESS",
        },
        Row {
            case: "the first group's runbook fails",
            first: Task {
                span: UNRUNNABLE,
                came_to: "Failed",
                reports: "FAILED",
            },
            second: Task {
                span: AT_ONCE,
                came_to: "Success",
                reports: "SUCCESS",
            },
            run: "FAILED",
        },
        Row {
            case: "the last group's runbook fails",
            first: Task {
                span: AT_ONCE,
                came_to: "Success",
                reports: "SUCCESS",
            },
            second: Task {
                span: UNRUNNABLE,
                came_to: "Failed",
                reports: "FAILED",
            },
            run: "FAILED",
        },
    ];

    for (ordinal, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            first,
            second,
            run: expected_run,
        } = row;
        let first_runbook = format!("outcome-first-{ordinal}");
        let second_runbook = format!("outcome-second-{ordinal}");
        given_runbook(&emulator, case, &first_runbook, first.span).await;
        given_runbook(&emulator, case, &second_runbook, second.span).await;
        let window = window_past_its_first_group(
            &emulator,
            case,
            &format!("outcome-window-{ordinal}"),
            &[
                automation_task(&first_runbook, 1, &role),
                automation_task(&second_runbook, 2, &role),
            ],
        )
        .await;
        let run_id = opened_run(&emulator, case, &window).await;

        let settled = run_until(&emulator, case, &window, "the run to settle", |run| {
            run["WindowExecutionId"].as_str() == Some(run_id.as_str())
                && is_terminal(&status_of(run))
        })
        .await;
        assert_eq!(
            status_of(&settled),
            expected_run,
            "case {case:?}: the run reports what the work its tasks started came to, got {settled}"
        );

        for (runbook, task) in [(&first_runbook, &first), (&second_runbook, &second)] {
            let invocation = invocation_of(&emulator, case, &run_id, runbook).await;
            let started = invocation["ExecutionId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: {runbook}'s invocation reports the action that handled \
                         it, got {invocation}"
                    )
                })
                .to_string();

            // The work the dispatch handed over really ran, and it has stopped moving: a
            // terminal window status is never published over an execution that has not.
            let execution = automation_execution(&emulator, case, &started).await;
            assert_eq!(
                (
                    execution["AutomationExecutionStatus"].as_str(),
                    execution["DocumentName"].as_str(),
                ),
                (Some(task.came_to), Some(runbook.as_str())),
                "case {case:?}: the run settled, so the execution {started} it started has \
                 finished its own runbook, got {execution}"
            );
            assert!(
                !execution["ExecutionEndTime"].is_null(),
                "case {case:?}: the execution {started} has finished, so it reports when, got \
                 {execution}"
            );

            // And what it came to is what the invocation and the task execution holding it
            // report.
            assert_eq!(
                invocation["Status"].as_str(),
                Some(task.reports),
                "case {case:?}: the execution {started} ended {}, so its invocation reports {}, \
                 got {invocation}",
                task.came_to,
                task.reports
            );
            let identity = task_execution_of(&emulator, case, &run_id, runbook)
                .await
                .unwrap_or_else(|| panic!("case {case:?}: the run lists {runbook}'s task"));
            assert_eq!(
                identity["Status"].as_str(),
                Some(task.reports),
                "case {case:?}: a task execution is as good as the invocation it holds, got \
                 {identity}"
            );

            if task.reports == "SUCCESS" {
                continue;
            }
            // A failure is EXPLAINED by the sentence the service that performed the work
            // answered, and the level above states the same one.
            let details = invocation["StatusDetails"].as_str().unwrap_or_default();
            let failure = execution["FailureMessage"].as_str().unwrap_or_default();
            assert!(
                !details.is_empty() && failure.starts_with(details),
                "case {case:?}: the invocation explains its failure with the sentence Automation \
                 failed the execution with, got {details:?} against {failure:?}"
            );
            assert_eq!(
                identity["StatusDetails"].as_str(),
                Some(details),
                "case {case:?}: the task execution states what explained its invocation's \
                 failure, got {identity}"
            );
            assert!(
                !settled["StatusDetails"]
                    .as_str()
                    .unwrap_or_default()
                    .is_empty(),
                "case {case:?}: a run that failed states what explained it, got {settled}"
            );
        }
    }
}

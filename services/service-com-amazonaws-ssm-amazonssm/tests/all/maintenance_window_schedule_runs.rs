// SPDX-License-Identifier: CC0-1.0

//! A maintenance window's SCHEDULE running it, end to end: the run its schedule opens, the
//! task executions that run records for the tasks registered with the window, the
//! invocations each of those records per target, and what a cancel of a run does.
//!
//! "A maintenance window […] defines a schedule for performing potentially disruptive
//! actions on your nodes", as `CreateMaintenanceWindow`'s own documentation puts it. ONE
//! rule spans this suite: at each occurrence a window is scheduled to open at — inside its
//! activation interval, while it is enabled — the service opens one `WindowExecution` for it,
//! dispatches every task registered with the window, records one task execution per task and
//! one invocation per target that task was dispatched against, and drives all three levels to
//! a terminal `MaintenanceWindowExecutionStatus`. A window the clock has not reached an
//! occurrence of opens no run.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`call`], [`error_code`], [`router_with_engine`]) dispatches
//! `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.
//!
//! The ONE thing reached through the engine is the window's `CreatedDate`, moved BACK so the
//! occurrences its own schedule names have already passed: the schedule is read against the
//! clock, so ageing the window is how a suite asks about an occurrence the clock has reached
//! without waiting for one. Nothing here sleeps for a transition: a read that waits looks
//! AGAIN until the condition holds or [`DEADLINE`] passes, and nothing asserts on elapsed
//! time.
//!
//! The suites are tables: the rows differ along the form of the schedule (a rate in minutes
//! or hours, a cron naming every minute or one time of day, a one-time `at`), how long the
//! window has been scheduled for, how many tasks are registered with it, what type each task
//! is and what its targets name — rather than the single window a recorded unit happened to
//! create.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, router_with_engine, REGION};

/// How long a read that waits for a run to settle keeps looking. Generous: the condition is
/// what the suite waits for, never a span of time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long such a read waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(100);

/// The modelled `MaintenanceWindowExecutionStatus` values, which is what
/// every status this surface reports has to be one of.
const EXECUTION_STATUSES: [&str; 8] = [
    "PENDING",
    "IN_PROGRESS",
    "SUCCESS",
    "FAILED",
    "TIMED_OUT",
    "CANCELLING",
    "CANCELLED",
    "SKIPPED_OVERLAPPING",
];

/// One task to register with the window of a row.
struct TaskSpec {
    /// The modelled `MaintenanceWindowTaskType` the task is registered as.
    task_type: &'static str,
    /// "The ARN of the task to run", held as stated.
    task_arn: &'static str,
    /// "The priority of the task in the maintenance window".
    priority: i64,
    /// `Targets` as the register states them, or `None` for a task registered with none.
    targets: Option<Value>,
    /// "The parameters that the task should use during execution", or `None` for a task
    /// registered with none: a dispatch of a `RUN_COMMAND` or an `AUTOMATION` task really
    /// performs the work its `TaskArn` names, in Run Command and in Automation
    /// (`crate::state::maintenance_window_task_calls`), so a task whose document declares a
    /// parameter with no default states it here exactly as a client registering one does.
    invocation_parameters: Option<Value>,
    /// How many invocations ONE dispatch of this task records.
    invocations: usize,
    /// The terminal `MaintenanceWindowExecutionStatus` a dispatch of this task settles on.
    ///
    /// A task type whose `TaskArn` names an action this emulator PERFORMS is really performed
    /// by the serving service when the window dispatches it
    /// (`crate::state::maintenance_window_dispatch`), so a task the serving service ADMITS
    /// settles on `SUCCESS` and one it REFUSES — a runbook whose required parameter the
    /// registration does not state, a command addressed to a node this Region holds none of —
    /// settles on `FAILED`, carrying that service's own refusal.
    settles: &'static str,
}

/// Create a maintenance window carrying `members` beside its name and schedule, returning the
/// `WindowId` the create minted.
async fn create_window(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    schedule: &str,
    members: Value,
) -> String {
    let mut body = json!({
        "Name": name,
        "Schedule": schedule,
        "Duration": 2,
        "Cutoff": 1,
        "AllowUnassociatedTargets": true,
    });
    for (member, value) in members.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    let (status, created) = call(router, "CreateMaintenanceWindow", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must be created, got {status} {created}"
    );
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string()
}

/// Register `task` with `window_id`, returning the `WindowTaskId` the register minted.
async fn register_task(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    task: &TaskSpec,
) -> String {
    let mut body = json!({
        "WindowId": window_id,
        "TaskArn": task.task_arn,
        "TaskType": task.task_type,
        "Priority": task.priority,
    });
    if let Some(targets) = task.targets.clone() {
        body["Targets"] = targets;
        body["MaxConcurrency"] = json!("1");
        body["MaxErrors"] = json!("1");
    }
    if let Some(parameters) = task.invocation_parameters.clone() {
        body["TaskInvocationParameters"] = parameters;
    }
    let (status, registered) = call(router, "RegisterTaskWithMaintenanceWindow", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task must be registered, got {status} {registered}"
    );
    registered["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the register reports a WindowTaskId, got {registered}")
        })
        .to_string()
}

/// Register a target with `window_id`, returning the `WindowTargetId` the register minted.
async fn register_target(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    owner_information: &str,
) -> String {
    let (status, registered) = call(
        router,
        "RegisterTargetWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "ResourceType": "INSTANCE",
            "Targets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
            "OwnerInformation": owner_information,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the target must be registered, got {status} {registered}"
    );
    registered["WindowTargetId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the register reports a WindowTargetId, got {registered}")
        })
        .to_string()
}

/// Move `window_id`'s `CreatedDate` back by `aged`, so the occurrences its stored schedule
/// names have already passed.
///
/// The schedule is read against the clock and a rate series is anchored at the window's
/// creation, so this is the controllable clock this suite drives the scheduler with — rather
/// than waiting for a cron minute to come round.
fn age_window(engine: &Arc<engine::InMemoryEngine>, case: &str, window_id: &str, aged: Duration) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    let window = store
        .maintenance_window_mut(REGION, window_id)
        .unwrap_or_else(|| panic!("case {case:?}: the created window must be held"));
    window.created_date = window
        .created_date
        .checked_sub(aged)
        .unwrap_or(window.created_date);
}

/// The runs `window_id` holds, as the listing reports them.
async fn runs(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let (status, listed) = call(
        router,
        "DescribeMaintenanceWindowExecutions",
        &json!({ "WindowId": window_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the listing must succeed, got {status} {listed}"
    );
    listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Look at `window_id`'s runs again until `settled` holds of them, or [`DEADLINE`] passes.
async fn runs_until(
    router: &MultiServiceRouter,
    case: &str,
    window_id: &str,
    what: &str,
    settled: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = runs(router, case, window_id).await;
        if settled(&listed) {
            return listed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} with nothing but the clock running, got {listed:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `Status` a reported record carries.
fn status_of(reported: &Value) -> String {
    reported["Status"].as_str().unwrap_or_default().to_string()
}

/// Whether `status` is a terminal one: a run, task execution or invocation that is `PENDING`
/// or `IN_PROGRESS` is still going, and `CANCELLING` is still stopping.
fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "SUCCESS" | "FAILED" | "TIMED_OUT" | "CANCELLED" | "SKIPPED_OVERLAPPING"
    )
}

/// The runbook an `AUTOMATION` row's task names, created by [`given_runbook`]: a dispatch of
/// such a task really starts the Automation execution the runbook declares, so the runbook has
/// to be one Automation can run.
const RUNBOOK: &str = "scheduled-run-runbook";

/// Create [`RUNBOOK`]: one step that finishes at once, and no parameter without a default, so
/// a window task naming it starts an execution the service admits.
async fn given_runbook(router: &MultiServiceRouter, case: &str) {
    let (status, created) = call(
        router,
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
    assert_eq!(
        status, 200,
        "case {case:?}: the runbook must be created first, got {status} {created}"
    );
}

/// RULE: a window whose schedule names an occurrence the clock has reached opens ONE run per
/// occurrence, dispatching every task registered with it; the run carries the task executions
/// it dispatched, each of those the invocations it ran, and all three settle on a terminal
/// status — the one the dispatch of each task reached, with each level as good as what it
/// holds. The rows differ along the schedule's form and period, how long the window has been
/// scheduled for, how many tasks it holds, each task's type, what its targets name and whether
/// the service that performs its type admits the action it names.
#[tokio::test]
async fn a_scheduled_window_opens_a_run_that_dispatches_its_tasks() {
    let (router, engine) = router_with_engine();
    given_runbook(&router, "the scheduled-run rows").await;

    // (case, the schedule, how long the window has been scheduled for, its tasks)
    let rows: [(&str, String, Duration, Vec<TaskSpec>); 5] = [
        (
            "a rate schedule in minutes, one task registered with no target",
            "rate(30 minutes)".to_string(),
            Duration::from_secs(40 * 60),
            vec![TaskSpec {
                // A `LAMBDA` task names a function this emulator's window runner does not
                // invoke, so its dispatch performs no call at all and settles on the status
                // the clock's own progression reached.
                task_type: "LAMBDA",
                task_arn: "arn:aws:lambda:us-west-2:123456789012:function:patch-report",
                priority: 1,
                targets: None,
                invocation_parameters: None,
                invocations: 1,
                settles: "SUCCESS",
            }],
        ),
        (
            "a rate schedule in hours, two tasks of different priorities",
            "rate(1 hour)".to_string(),
            Duration::from_secs(95 * 60),
            vec![
                TaskSpec {
                    // Node CRITERIA rather than node ids: a dispatch of this task really
                    // sends the command its document names
                    // (`crate::state::maintenance_window_task_calls`), and Run Command
                    // refuses a send that NAMES a node this Region holds none of — criteria no
                    // node meets are a command that reaches none, which is what a window task
                    // registered ahead of its nodes does.
                    task_type: "RUN_COMMAND",
                    task_arn: "AWS-RunShellScript",
                    priority: 10,
                    targets: Some(json!([{ "Key": "tag:Patch Group", "Values": ["prod"] }])),
                    // "The parameters for the RUN_COMMAND task execution": the document's
                    // `commands` parameter carries no default, so the task states it.
                    invocation_parameters: Some(json!({
                        "RunCommand": { "Parameters": { "commands": ["echo scheduled"] } },
                    })),
                    invocations: 1,
                    settles: "SUCCESS",
                },
                TaskSpec {
                    // A runbook whose required parameter the registration DOES state, so
                    // Automation admits the start.
                    task_type: "AUTOMATION",
                    // A runbook Automation can run, whose every parameter carries a default,
                    // so the dispatch really starts the execution it names.
                    task_arn: RUNBOOK,
                    priority: 1,
                    targets: None,
                    invocation_parameters: None,
                    invocations: 1,
                    settles: "SUCCESS",
                },
            ],
        ),
        (
            "a cron naming every minute",
            "cron(0/1 * * * ? *)".to_string(),
            Duration::from_secs(4 * 60),
            vec![TaskSpec {
                task_type: "LAMBDA",
                task_arn: "arn:aws:lambda:us-west-2:123456789012:function:every-minute",
                priority: 1,
                targets: None,
                invocation_parameters: None,
                invocations: 1,
                settles: "SUCCESS",
            }],
        ),
        (
            "a cron naming one time of day",
            "cron(15 3 * * ? *)".to_string(),
            Duration::from_secs(3 * 86_400),
            vec![TaskSpec {
                // Not a `STEP_FUNCTIONS` task: dispatching one really starts the state
                // machine its `TaskArn` names, through the Step Functions service
                // (`crate::state::maintenance_window_dispatch`), and this suite mounts this
                // service alone — so the task types here are the ones whose work this service
                // performs itself or does not perform at all. The `STEP_FUNCTIONS` dispatch is
                // driven across both services in
                // `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`,
                // and the `RUN_COMMAND` and `AUTOMATION` dispatches a window performs against
                // a real managed node in `tests/all/maintenance_window_task_execution_ids.rs`.
                task_type: "AUTOMATION",
                task_arn: RUNBOOK,
                priority: 1,
                targets: Some(json!([{ "Key": "tag:Patch Group", "Values": ["prod"] }])),
                invocation_parameters: None,
                invocations: 1,
                settles: "SUCCESS",
            }],
        ),
        (
            "a one-time at() schedule whose instant has passed",
            format!(
                "at({})",
                one_hour_ago_local(),
            ),
            Duration::from_secs(2 * 3_600),
            vec![TaskSpec {
                // A `RUN_COMMAND` task that names no node and no criteria at all: there is
                // nothing to run a command ON, so the dispatch owes no call and the invocation
                // settles on what the clock's own progression reached.
                task_type: "RUN_COMMAND",
                task_arn: "AWS-UpdateSSMAgent",
                priority: 1,
                targets: None,
                invocation_parameters: None,
                invocations: 1,
                settles: "SUCCESS",
            }],
        ),
    ];

    for (ordinal, (case, schedule, aged, tasks)) in rows.into_iter().enumerate() {
        let window = create_window(
            &router,
            case,
            &format!("scheduled-run-window-{ordinal}"),
            &schedule,
            json!({}),
        )
        .await;
        for task in &tasks {
            register_task(&router, case, &window, task).await;
        }
        age_window(&engine, case, &window, aged);

        // The OLDEST run the window holds is the one every occurrence of this row has had
        // time to settle: a schedule naming an occurrence a minute keeps opening runs, so the
        // newest may still be going.
        let listed = runs_until(
            &router,
            case,
            &window,
            "the schedule to open a run that settles",
            |listed| {
                listed
                    .first()
                    .is_some_and(|run| is_terminal(&status_of(run)))
            },
        )
        .await;
        let run = listed
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the listing reported a run"));
        assert_eq!(
            run["WindowId"].as_str(),
            Some(window.as_str()),
            "case {case:?}: a run names the window it is a run of, got {run}"
        );
        for reported in &listed {
            let status = status_of(reported);
            assert!(
                EXECUTION_STATUSES.contains(&status.as_str()),
                "case {case:?}: {status:?} is no modelled execution status, got {reported}"
            );
        }
        // A run is as good as the dispatches it made: one whose every task the serving service
        // admitted settles on SUCCESS, and one holding a task that service refused reports that
        // failure.
        let settled_run = if tasks.iter().any(|task| task.settles == "FAILED") {
            "FAILED"
        } else {
            "SUCCESS"
        };
        assert_eq!(
            status_of(&run),
            settled_run,
            "case {case:?}: a run is as good as the tasks it dispatched, got {run}"
        );
        assert!(
            run["StartTime"].as_f64().is_some() && run["EndTime"].as_f64().is_some(),
            "case {case:?}: a settled run reports when it started and ended, got {run}"
        );
        let run_id = run["WindowExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {run}"))
            .to_string();

        // The single read of the same run agrees with the listing and names the task
        // executions it dispatched — one per task registered with the window.
        let (status, read) = call(
            &router,
            "GetMaintenanceWindowExecution",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the run must be readable, got {status} {read}"
        );
        assert_eq!(
            status_of(&read),
            status_of(&run),
            "case {case:?}: a read and a listing report one run, got {read}"
        );
        let task_ids: Vec<String> = read["TaskIds"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            task_ids.len(),
            tasks.len(),
            "case {case:?}: expected one task execution per registered task, got {read}"
        );

        // The listing of that run's task executions reports the same ids, each settled.
        let (status, listed_tasks) = call(
            &router,
            "DescribeMaintenanceWindowExecutionTasks",
            &json!({ "WindowExecutionId": run_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the task executions must be listed, got {status} {listed_tasks}"
        );
        let identities = listed_tasks["WindowExecutionTaskIdentities"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            identities.len(),
            tasks.len(),
            "case {case:?}: expected one identity per registered task, got {listed_tasks}"
        );
        for identity in &identities {
            assert_eq!(
                identity["WindowExecutionId"].as_str(),
                Some(run_id.as_str()),
                "case {case:?}: a task execution names its run, got {identity}"
            );
            let reported_arn = identity["TaskArn"].as_str().unwrap_or_default();
            let task = tasks
                .iter()
                .find(|task| task.task_arn == reported_arn)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {reported_arn:?} is no registered task, got {identity}")
                });
            assert_eq!(
                status_of(identity),
                task.settles,
                "case {case:?}: a dispatched task settles on what its dispatch came to, got \
                 {identity}"
            );
            assert_eq!(
                identity["TaskType"].as_str(),
                Some(task.task_type),
                "case {case:?}: a task execution reports the type registered, got {identity}"
            );

            let task_execution_id = identity["TaskExecutionId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let (status, read_task) = call(
                &router,
                "GetMaintenanceWindowExecutionTask",
                &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the task execution must be readable, got {status} {read_task}"
            );
            assert_eq!(
                read_task["Priority"].as_i64(),
                Some(task.priority),
                "case {case:?}: a task execution reports the priority registered, got {read_task}"
            );
            assert_eq!(
                read_task["Type"].as_str(),
                Some(task.task_type),
                "case {case:?}: a read of a task execution reports its type, got {read_task}"
            );

            // And the invocations that task execution ran, one per target it was dispatched
            // against.
            let (status, listed_invocations) = call(
                &router,
                "DescribeMaintenanceWindowExecutionTaskInvocations",
                &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the invocations must be listed, got {status} {listed_invocations}"
            );
            let invocations = listed_invocations["WindowExecutionTaskInvocationIdentities"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                invocations.len(),
                task.invocations,
                "case {case:?}: expected {} invocation(s), got {listed_invocations}",
                task.invocations
            );
            for invocation in &invocations {
                assert_eq!(
                    status_of(invocation),
                    task.settles,
                    "case {case:?}: a finished invocation settles on what its dispatch came \
                     to, got {invocation}"
                );
                // An invocation the serving service REFUSED reports that service's own
                // sentence, and one it admitted reports the id it minted — never both.
                if task.settles == "FAILED" {
                    assert!(
                        invocation["StatusDetails"]
                            .as_str()
                            .is_some_and(|why| !why.is_empty()),
                        "case {case:?}: a refused dispatch reports why, got {invocation}"
                    );
                    assert!(
                        invocation["ExecutionId"].as_str().is_none(),
                        "case {case:?}: a refused dispatch minted no action, got {invocation}"
                    );
                }
                assert_eq!(
                    invocation["TaskType"].as_str(),
                    Some(task.task_type),
                    "case {case:?}: an invocation reports the task's type, got {invocation}"
                );
                let invocation_id = invocation["InvocationId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let (status, read_invocation) = call(
                    &router,
                    "GetMaintenanceWindowExecutionTaskInvocation",
                    &json!({
                        "WindowExecutionId": run_id,
                        "TaskId": task_execution_id,
                        "InvocationId": invocation_id,
                    }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the invocation must be readable, got {status} \
                     {read_invocation}"
                );
                assert_eq!(
                    status_of(&read_invocation),
                    status_of(invocation),
                    "case {case:?}: a read and a listing report one invocation, got \
                     {read_invocation}"
                );
            }
        }
    }
}

/// An instant one hour ago, in the local-date-and-time form an `at(...)` body states its
/// instant in (`at(yyyy-mm-ddThh:mm:ss)`, read in the window's own zone, which is UTC when it
/// states none).
fn one_hour_ago_local() -> String {
    let now = ::chrono::Utc::now() - ::chrono::Duration::hours(1);
    now.format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// RULE: the same rule in the negative — a window the clock has reached no occurrence of
/// opens no run, so its execution history stays empty with HTTP 200 rather than being
/// refused. The rows differ along WHY no occurrence has been reached: the schedule's next
/// instant is still ahead, the window is disabled, it has no task to run, its activation is
/// still ahead, its inactivation already passed, or its schedule names no instant at all.
#[tokio::test]
async fn a_window_the_clock_has_reached_no_occurrence_of_opens_no_run() {
    let (router, engine) = router_with_engine();
    let far_future = "2099-01-01T00:00:00Z";
    let long_past = "2000-01-01T00:00:00Z";

    // (case, the schedule, the members the create adds, whether a task is registered, how
    // long the window has been scheduled for)
    let rows: [(&str, &str, Value, bool, Duration); 6] = [
        (
            "a schedule whose next occurrence is still ahead",
            "rate(30 days)",
            json!({}),
            true,
            Duration::from_secs(60),
        ),
        (
            "a window with no task to run",
            "rate(30 minutes)",
            json!({}),
            false,
            Duration::from_secs(2 * 3_600),
        ),
        (
            "a window whose activation is still ahead",
            "rate(30 minutes)",
            json!({ "StartDate": far_future }),
            true,
            Duration::from_secs(2 * 3_600),
        ),
        (
            "a window whose inactivation already passed",
            "rate(30 minutes)",
            json!({ "EndDate": long_past }),
            true,
            Duration::from_secs(2 * 3_600),
        ),
        (
            "a schedule in this service's own cron dialect, naming no instant this emulator \
             places",
            "cron(0 0 L * ? *)",
            json!({}),
            true,
            Duration::from_secs(3 * 86_400),
        ),
        (
            "a one-time schedule whose instant is still ahead",
            "at(2099-01-01T00:00:00)",
            json!({}),
            true,
            Duration::from_secs(2 * 3_600),
        ),
    ];

    for (ordinal, (case, schedule, members, registers_task, aged)) in
        rows.into_iter().enumerate()
    {
        let window = create_window(
            &router,
            case,
            &format!("no-run-window-{ordinal}"),
            schedule,
            members,
        )
        .await;
        if registers_task {
            register_task(
                &router,
                case,
                &window,
                &TaskSpec {
                    task_type: "LAMBDA",
                    task_arn: "arn:aws:lambda:us-west-2:123456789012:function:never-run",
                    priority: 1,
                    targets: None,
                    invocation_parameters: None,
                    invocations: 1,
                    settles: "SUCCESS",
                },
            )
            .await;
        }
        age_window(&engine, case, &window, aged);

        let listed = runs(&router, case, &window).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no run at all, got {listed:?}"
        );
    }

    // A disabled window opens no run either, however long its schedule has been due: the
    // window is created enabled, so the disable goes through the update.
    let window = create_window(
        &router,
        "a disabled window",
        "no-run-window-disabled",
        "rate(30 minutes)",
        json!({}),
    )
    .await;
    register_task(
        &router,
        "a disabled window",
        &window,
        &TaskSpec {
            task_type: "LAMBDA",
            task_arn: "arn:aws:lambda:us-west-2:123456789012:function:disabled",
            priority: 1,
            targets: None,
            invocation_parameters: None,
            invocations: 1,
            settles: "SUCCESS",
        },
    )
    .await;
    let (status, updated) = call(
        &router,
        "UpdateMaintenanceWindow",
        &json!({ "WindowId": window, "Enabled": false }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the window must be disabled, got {status} {updated}"
    );
    age_window(&engine, "a disabled window", &window, Duration::from_secs(2 * 3_600));
    let listed = runs(&router, "a disabled window", &window).await;
    assert!(
        listed.is_empty(),
        "a disabled window opens no run, got {listed:?}"
    );
}

/// RULE: a task dispatched against a REGISTERED target of its window records one invocation
/// for that target, carrying the target's id and the owner information its registration
/// states; a task naming node criteria or no target at all records one invocation carrying no
/// target id. The rows differ along what the task's targets name.
#[tokio::test]
async fn an_invocation_names_the_registered_target_it_ran_against() {
    let (router, engine) = router_with_engine();
    let case = "a task naming the window's registered targets";
    let window = create_window(
        &router,
        case,
        "registered-target-window",
        "rate(30 minutes)",
        json!({}),
    )
    .await;
    let owner = "patch-group-owner";
    let first = register_target(&router, case, &window, owner).await;
    let second = register_target(&router, case, &window, owner).await;
    register_task(
        &router,
        case,
        &window,
        &TaskSpec {
            task_type: "RUN_COMMAND",
            task_arn: "AWS-RunPatchBaseline",
            priority: 1,
            targets: Some(json!([{
                "Key": "WindowTargetIds",
                "Values": [first.clone(), second.clone()],
            }])),
            invocation_parameters: None,
            invocations: 2,
            // Each registered target names a node this Region holds none of, so Run Command
            // refuses the send this invocation addresses to it — which is beside the point
            // here: what this case is about is WHICH target each invocation ran against.
            settles: "FAILED",
        },
    )
    .await;
    age_window(&engine, case, &window, Duration::from_secs(40 * 60));

    let listed = runs_until(&router, case, &window, "a settled run", |listed| {
        listed
            .first()
            .is_some_and(|run| is_terminal(&status_of(run)))
    })
    .await;
    let run_id = listed[0]["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {listed:?}"))
        .to_string();
    let (status, listed_tasks) = call(
        &router,
        "DescribeMaintenanceWindowExecutionTasks",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task executions must be listed, got {status} {listed_tasks}"
    );
    let task_execution_id = listed_tasks["WindowExecutionTaskIdentities"][0]["TaskExecutionId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the run dispatched a task execution, got {listed_tasks}")
        })
        .to_string();

    let (status, listed_invocations) = call(
        &router,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocations must be listed, got {status} {listed_invocations}"
    );
    let invocations = listed_invocations["WindowExecutionTaskInvocationIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut reported_targets: Vec<String> = invocations
        .iter()
        .map(|invocation| {
            invocation["WindowTargetId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    reported_targets.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(
        reported_targets, expected,
        "case {case:?}: expected one invocation per registered target, got \
         {listed_invocations}"
    );
    for invocation in &invocations {
        assert_eq!(
            invocation["OwnerInformation"].as_str(),
            Some(owner),
            "case {case:?}: an invocation reports the target's owner information, got \
             {invocation}"
        );
    }
}

/// RULE: a cancel stops a run that is still going — the run reports `CANCELLING` while it
/// stops what it dispatched and `CANCELLED` once it has, and every task execution and
/// invocation it had not finished by then is `CANCELLED` too — while a run that had already
/// finished is left exactly as it finished. An id this endpoint holds no run under is
/// refused.
#[tokio::test]
async fn a_cancel_stops_a_run_that_is_still_going() {
    let (router, engine) = router_with_engine();

    // A run that has only just opened: the window's first occurrence stands one period after
    // it was created, so ageing it by exactly one period makes that occurrence now.
    let case = "a run that has only just opened";
    let window = create_window(
        &router,
        case,
        "cancelled-run-window",
        "rate(30 minutes)",
        json!({}),
    )
    .await;
    register_task(
        &router,
        case,
        &window,
        &TaskSpec {
            task_type: "LAMBDA",
            task_arn: "arn:aws:lambda:us-west-2:123456789012:function:cancel-me",
            priority: 1,
            targets: None,
            invocation_parameters: None,
            invocations: 1,
            settles: "SUCCESS",
        },
    )
    .await;
    age_window(&engine, case, &window, Duration::from_secs(30 * 60));

    let listed = runs_until(&router, case, &window, "the run to open", |listed| {
        !listed.is_empty()
    })
    .await;
    let run_id = listed[0]["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {listed:?}"))
        .to_string();

    let (status, cancelled) = call(
        &router,
        "CancelMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the cancel must succeed, got {status} {cancelled}"
    );
    assert_eq!(
        cancelled["WindowExecutionId"].as_str(),
        Some(run_id.as_str()),
        "case {case:?}: the cancel reports the run it stopped, got {cancelled}"
    );

    // The run stops: `CANCELLING` while it is stopping, `CANCELLED` once it has.
    let listed = runs_until(
        &router,
        case,
        &window,
        "the cancelled run to stop",
        |listed| {
            listed
                .iter()
                .any(|run| status_of(run) == "CANCELLED")
        },
    )
    .await;
    let stopped = listed
        .iter()
        .find(|run| run["WindowExecutionId"].as_str() == Some(run_id.as_str()))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the cancelled run is still listed, got {listed:?}"));
    assert_eq!(
        status_of(&stopped),
        "CANCELLED",
        "case {case:?}: a stopped run reports CANCELLED, got {stopped}"
    );
    assert!(
        stopped["EndTime"].as_f64().is_some(),
        "case {case:?}: a stopped run reports when it stopped, got {stopped}"
    );
    let (status, read) = call(
        &router,
        "GetMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the stopped run must be readable, got {status} {read}"
    );
    assert_eq!(
        status_of(&read),
        "CANCELLED",
        "case {case:?}: a read and a listing report one stopped run, got {read}"
    );

    // And the task the cancel stopped: a task execution the run had not finished when the
    // cancel arrived is `CANCELLED`, as is the invocation it was dispatched against.
    let (status, listed_tasks) = call(
        &router,
        "DescribeMaintenanceWindowExecutionTasks",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task executions must be listed, got {status} {listed_tasks}"
    );
    let identities = listed_tasks["WindowExecutionTaskIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        identities.len(),
        1,
        "case {case:?}: expected the one task the run dispatched, got {listed_tasks}"
    );
    assert_eq!(
        status_of(&identities[0]),
        "CANCELLED",
        "case {case:?}: a task the cancel stopped reports CANCELLED, got {listed_tasks}"
    );
    let task_execution_id = identities[0]["TaskExecutionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, listed_invocations) = call(
        &router,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({ "WindowExecutionId": run_id, "TaskId": task_execution_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocations must be listed, got {status} {listed_invocations}"
    );
    let invocations = listed_invocations["WindowExecutionTaskInvocationIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for invocation in &invocations {
        assert_eq!(
            status_of(invocation),
            "CANCELLED",
            "case {case:?}: an invocation the cancel stopped reports CANCELLED, got \
             {invocation}"
        );
    }

    // A run that had already finished is left as it finished, so a cancel of it changes
    // nothing a later caller sees.
    let case = "a run that had already finished";
    let settled_window = create_window(
        &router,
        case,
        "finished-run-window",
        "rate(1 hour)",
        json!({}),
    )
    .await;
    register_task(
        &router,
        case,
        &settled_window,
        &TaskSpec {
            task_type: "LAMBDA",
            task_arn: "arn:aws:lambda:us-west-2:123456789012:function:finished",
            priority: 1,
            targets: None,
            invocation_parameters: None,
            invocations: 1,
            settles: "SUCCESS",
        },
    )
    .await;
    age_window(&engine, case, &settled_window, Duration::from_secs(95 * 60));
    let listed = runs_until(&router, case, &settled_window, "a settled run", |listed| {
        listed
            .first()
            .is_some_and(|run| is_terminal(&status_of(run)))
    })
    .await;
    let settled_run = listed[0]["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {listed:?}"))
        .to_string();
    let (status, cancelled) = call(
        &router,
        "CancelMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": settled_run }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the cancel of a finished run must succeed, got {status} {cancelled}"
    );
    let (status, read) = call(
        &router,
        "GetMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": settled_run }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the finished run must still be readable, got {status} {read}"
    );
    assert_eq!(
        status_of(&read),
        "SUCCESS",
        "case {case:?}: a finished run is left as it finished, got {read}"
    );

    // (case, the id asked for) — an id no run of this endpoint is held under names no run to
    // stop, whatever form it takes.
    for (case, id) in [
        ("an id nothing recorded", "11111111-2222-3333-4444-555555555555"),
        ("an id of all zeroes", "00000000-0000-0000-0000-000000000000"),
        (
            "an id in upper case, which the modelled pattern admits",
            "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
        ),
    ] {
        let (status, response) = call(
            &router,
            "CancelMaintenanceWindowExecution",
            &json!({ "WindowExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: {id} names no run, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "DoesNotExistException",
            "case {case:?}: expected the modelled not-found refusal, got {response}"
        );
    }
}

/// RULE: the tasks of a run are dispatched in PRIORITY order — "tasks in a maintenance
/// window are scheduled in priority order, with tasks that have the same priority scheduled
/// in parallel" (`MaintenanceWindowTask$Priority`) — so a lower-priority task execution of
/// one run starts no earlier than the higher-priority ones finished, while two tasks sharing
/// a priority start together.
#[tokio::test]
async fn the_tasks_of_a_run_are_dispatched_in_priority_order() {
    let (router, engine) = router_with_engine();
    let case = "three tasks over two priorities";
    let window = create_window(
        &router,
        case,
        "priority-order-window",
        "rate(1 hour)",
        json!({}),
    )
    .await;
    // Registered out of priority order, so the order reported follows the priority rather
    // than the order they were registered in.
    let tasks = [
        ("arn:aws:lambda:us-west-2:123456789012:function:late", 10),
        ("arn:aws:lambda:us-west-2:123456789012:function:first", 1),
        ("arn:aws:lambda:us-west-2:123456789012:function:also-first", 1),
    ];
    for (task_arn, priority) in tasks {
        register_task(
            &router,
            case,
            &window,
            &TaskSpec {
                task_type: "LAMBDA",
                task_arn,
                priority,
                targets: None,
                invocation_parameters: None,
                invocations: 1,
                settles: "SUCCESS",
            },
        )
        .await;
    }
    age_window(&engine, case, &window, Duration::from_secs(95 * 60));

    let listed = runs_until(&router, case, &window, "a settled run", |listed| {
        listed
            .first()
            .is_some_and(|run| is_terminal(&status_of(run)))
    })
    .await;
    let run_id = listed[0]["WindowExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its id, got {listed:?}"))
        .to_string();
    let (status, listed_tasks) = call(
        &router,
        "DescribeMaintenanceWindowExecutionTasks",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task executions must be listed, got {status} {listed_tasks}"
    );
    let identities = listed_tasks["WindowExecutionTaskIdentities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        identities.len(),
        tasks.len(),
        "case {case:?}: expected one task execution per registered task, got {listed_tasks}"
    );

    // When each task execution ran, by the ARN of the task it ran.
    let span_of = |task_arn: &str| -> (f64, f64) {
        let identity = identities
            .iter()
            .find(|identity| identity["TaskArn"].as_str() == Some(task_arn))
            .unwrap_or_else(|| {
                panic!("case {case:?}: {task_arn} has a task execution, got {listed_tasks}")
            });
        (
            identity["StartTime"].as_f64().unwrap_or_default(),
            identity["EndTime"].as_f64().unwrap_or_default(),
        )
    };
    let (first_start, first_end) = span_of(tasks[1].0);
    let (parallel_start, _) = span_of(tasks[2].0);
    let (late_start, late_end) = span_of(tasks[0].0);
    assert_eq!(
        first_start, parallel_start,
        "case {case:?}: two tasks of one priority are dispatched together, got \
         {first_start} and {parallel_start}"
    );
    assert!(
        first_end <= late_start,
        "case {case:?}: the lower-priority task starts no earlier than the higher-priority \
         ones finished, got {first_end} then {late_start}"
    );
    assert!(
        late_start < late_end,
        "case {case:?}: the lower-priority task ends after it starts, got {late_start} then \
         {late_end}"
    );
}

/// RULE: reading a window's runs changes nothing a later caller sees — two listings with
/// nothing due in between report the same runs, with the same statuses, and the window's own
/// read is unaffected.
#[tokio::test]
async fn reading_a_window_s_runs_leaves_them_where_they_were() {
    let (router, engine) = router_with_engine();
    let case = "a window with one settled run and nothing else due";
    // One occurrence has passed (an hour after the window was created, 35 minutes ago) and the
    // next stands 25 minutes ahead, so nothing falls due while this suite reads.
    let window = create_window(
        &router,
        case,
        "stable-history-window",
        "rate(1 hour)",
        json!({}),
    )
    .await;
    register_task(
        &router,
        case,
        &window,
        &TaskSpec {
            task_type: "LAMBDA",
            task_arn: "arn:aws:lambda:us-west-2:123456789012:function:stable",
            priority: 1,
            targets: None,
            invocation_parameters: None,
            invocations: 1,
            settles: "SUCCESS",
        },
    )
    .await;
    age_window(&engine, case, &window, Duration::from_secs(95 * 60));

    let first = runs_until(&router, case, &window, "a settled run", |listed| {
        listed
            .first()
            .is_some_and(|run| is_terminal(&status_of(run)))
    })
    .await;
    assert_eq!(
        first.len(),
        1,
        "case {case:?}: expected the one occurrence that has passed, got {first:?}"
    );
    let second = runs(&router, case, &window).await;
    assert_eq!(
        second, first,
        "case {case:?}: a listing changes nothing, got {second:?} after {first:?}"
    );

    let (status, read) = call(
        &router,
        "GetMaintenanceWindow",
        &json!({ "WindowId": window }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must still be readable, got {status} {read}"
    );
    assert_eq!(
        read["WindowId"].as_str(),
        Some(window.as_str()),
        "case {case:?}: expected the window the create minted, got {read}"
    );
    assert_eq!(
        read["Schedule"].as_str(),
        Some("rate(1 hour)"),
        "case {case:?}: a run of a window leaves its schedule where it was, got {read}"
    );

    // A settled run's own instants come off the run: it started at the occurrence its
    // schedule named and ended once what it dispatched had finished, so the end stands after
    // the start.
    let run = &first[0];
    let started = run["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: a run reports when it started, got {run}"));
    let ended = run["EndTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: a settled run reports when it ended, got {run}"));
    assert!(
        started < ended,
        "case {case:?}: a run ends after it starts, got started={started} ended={ended}"
    );
}

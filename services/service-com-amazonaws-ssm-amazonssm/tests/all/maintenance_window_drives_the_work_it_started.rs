// SPDX-License-Identifier: CC0-1.0

//! What a maintenance window's OWN surface is enough to observe: a run driven to a terminal
//! status over work only the window is waiting for, an invocation whose reported span covers
//! that work, and the window's runs listed newest first.
//!
//! RULE under test, in the three readings this suite pins:
//!
//! * A dispatched task's WORK is performed by whoever is waiting for it, and for work a window
//!   started that is the window: nothing else need ever read the surface the work lives in. So
//!   a client that only ever reads the window — `DescribeMaintenanceWindowExecutions` and
//!   `GetMaintenanceWindowExecution` — sees the run reach a terminal status and reach the one
//!   its work came to: `SUCCESS` where every dispatch's work completed, and the failure of one
//!   that did not, with "the details explaining the status"
//!   (`MaintenanceWindowExecution$StatusDetails`) carrying the sentence the serving service
//!   failed it with.
//! * A dispatch lasts as long as the work it handed over does, so an invocation's own
//!   `StartTime`/`EndTime` bracket that work rather than a span of this emulator's own: a
//!   command whose script states it waited longer than that span is an invocation that ran for
//!   as long as the script said. Run Command's own reading of the same work is its
//!   `ExecutionElapsedTime`, "the amount of time the invocation ran"
//!   (`GetCommandInvocationResult$ExecutionElapsedTime`).
//! * A window's executions are listed NEWEST FIRST, so `WindowExecutions[0]` of the first page
//!   is the window's latest run (recorded behaviour; the model states no order).
//!
//! Nothing here sleeps for a transition and nothing asserts on the wall clock: a window's
//! `CreatedDate` is moved BACK so occurrences its own schedule names have already passed, every
//! read that waits looks AGAIN until the condition holds or a generous deadline passes, and
//! every assertion about a span is about the instants the API REPORTS — never about how long
//! this host took. The runbooks, the window and the node are created through the front door,
//! with the harnesses in `all/ec2_instance_managed_nodes.rs` and
//! `all/maintenance_window_waits_for_the_work_it_started.rs`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::commands::INVOCATION_COMPLETES_AFTER;
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_runs::RUN_STEP;

use crate::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use crate::maintenance_window_waits_for_the_work_it_started::{
    automation_task, is_terminal, opened_run, run_until, ssm, status_of, task_execution_of,
    window_past_its_first_group, window_service_role, DEADLINE, POLL_PAUSE,
};

/// The published command document a `RUN_COMMAND` row runs on its node.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// The schedule the windows this suite creates itself carry: one occurrence an hour, the series
/// anchored at the window's creation, so moving the creation back by whole periods makes exactly
/// that many occurrences due.
const SCHEDULE: &str = "rate(1 hour)";

/// One period of [`SCHEDULE`].
const PERIOD: Duration = Duration::from_secs(3_600);

/// The runtime every script row below declares, one of the published `python3.x` values an
/// `aws:executeScript` step's `Runtime` takes.
const RUNTIME: &str = "python3.11";

/// One Systems Manager call that must be REFUSED or served — answered as it came back.
async fn ssm_raw(emulator: &Emulator, operation: &str, body: &Value) -> (u16, Value) {
    emulator.ssm(REGION, operation, body).await
}

/// Create the runbook `name`: one `aws:executeScript` step running `script`, so an `AUTOMATION`
/// task naming it starts an execution whose outcome is what that script came to.
async fn given_script_runbook(emulator: &Emulator, case: &str, name: &str, script: &str) {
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
                    "action": "aws:executeScript",
                    "inputs": {
                        "Runtime": RUNTIME,
                        "Handler": "handler",
                        "Script": script,
                        "InputPayload": {},
                    },
                }],
            })
            .to_string(),
        }),
    )
    .await;
}

/// Create a window on [`SCHEDULE`], register `tasks` with it and move it back by `periods` whole
/// periods — plus the spans the clock alone gives a run — so that many occurrences of its own
/// schedule have already passed.
async fn window_aged_by(
    emulator: &Emulator,
    case: &str,
    name: &str,
    periods: u32,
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
    let aged = PERIOD * periods + 4 * RUN_STEP;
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

/// The run `run_id` as `GetMaintenanceWindowExecution` reports it.
async fn read_run(emulator: &Emulator, case: &str, run_id: &str) -> Value {
    ssm(
        emulator,
        case,
        "GetMaintenanceWindowExecution",
        &json!({ "WindowExecutionId": run_id }),
    )
    .await
}

/// The runs `window_id` holds, in the order the listing reports them.
async fn listed_runs(emulator: &Emulator, case: &str, window_id: &str, max: Option<i64>) -> Vec<Value> {
    let mut body = json!({ "WindowId": window_id });
    if let Some(max) = max {
        body["MaxResults"] = json!(max);
    }
    let listed = ssm(
        emulator,
        case,
        "DescribeMaintenanceWindowExecutions",
        &body,
    )
    .await;
    listed["WindowExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The single invocation of the task naming `task_arn` of the run `run_id`.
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
        "case {case:?}: {task_arn} was dispatched once, so it reports one invocation, got {held:?}"
    );
    held[0].clone()
}

/// The instant a reported record carries under `member`, as the seconds its timestamp names.
fn instant_of(case: &str, reported: &Value, member: &str) -> f64 {
    reported[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an instant at {member}, got {reported}"))
}

/// Look at the invocation of `task_arn` of `run_id` again until it reaches a terminal status.
async fn invocation_until_terminal(
    emulator: &Emulator,
    case: &str,
    run_id: &str,
    task_arn: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let invocation = invocation_of(emulator, case, run_id, task_arn).await;
        if is_terminal(&status_of(&invocation)) {
            return invocation;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the invocation of {task_arn} to finish with nothing but the \
             clock running, got {invocation}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// RULE: the work a window's dispatch started is driven by the window itself, so a client that
/// reads nothing but the window's own surface sees the run reach a terminal status — and the one
/// its work came to, with the sentence the serving service failed it with.
///
/// The rows differ along what the started work comes to: a script that answers, and one that
/// raises. Neither the Automation surface the work lives in nor the store is read here: if
/// something else had to drive that work, the run would never leave `IN_PROGRESS`.
#[tokio::test]
async fn a_run_is_driven_by_the_windows_own_reads() {
    let emulator = Emulator::new();
    let case_role = "the driven-work rows";
    let role = window_service_role(&emulator, case_role, "window-driven-work-role").await;

    // (case, the script the runbook's one step runs, the status the run must reach, what its
    // StatusDetails must name)
    let rows: [(&str, &str, &str, Option<&str>); 2] = [
        (
            "work that answers",
            "def handler(events, context):\n    return {\"ok\": True}\n",
            "SUCCESS",
            None,
        ),
        (
            "work that raises",
            "def handler(events, context):\n    raise ValueError(\"the runbook could not go on\")\n",
            "FAILED",
            Some("ValueError"),
        ),
    ];

    for (ordinal, (case, script, reaches, names)) in rows.into_iter().enumerate() {
        let runbook = format!("driven-work-runbook-{ordinal}");
        given_script_runbook(&emulator, case, &runbook, script).await;
        let window = window_past_its_first_group(
            &emulator,
            case,
            &format!("driven-work-window-{ordinal}"),
            &[automation_task(&runbook, 1, &role)],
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
            reaches,
            "case {case:?}: the run reports what the work its task started came to, got {settled}"
        );

        // The read of ONE run reports the same, and explains a status that is not a success
        // with the sentence the service that performed the work answered.
        let read = read_run(&emulator, case, &run_id).await;
        assert_eq!(
            status_of(&read),
            reaches,
            "case {case:?}: the read of the run agrees with the listing, got {read}"
        );
        match names {
            None => assert!(
                read["StatusDetails"]
                    .as_str()
                    .is_none_or(|detail| detail.is_empty()),
                "case {case:?}: a run that succeeded has nothing to explain, got {read}"
            ),
            Some(named) => {
                let detail = read["StatusDetails"].as_str().unwrap_or_default();
                assert!(
                    detail.contains(named) && detail.contains("work"),
                    "case {case:?}: expected the StatusDetails to name the step and {named:?}, \
                     got {read}"
                );
            }
        }
    }
}

/// RULE: a command invocation's run is over when the script it ran states it is, so Run
/// Command's own `ExecutionElapsedTime` — and the span between its `ExecutionStartDateTime` and
/// `ExecutionEndDateTime` — is the time the script stated it took, and never less than the span
/// the clock owes the move off `Pending`.
///
/// The rows differ along the wait the script states: none at all, one wait past that span, and
/// two waits that add up.
#[tokio::test]
async fn an_invocation_runs_for_as_long_as_its_script_states() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the stated-wait rows", "stated-wait-role").await;

    // (case, the script sent, the seconds it states it took)
    let rows: [(&str, &[&str], u64); 3] = [
        ("a script that states no wait", &["echo done"], 0),
        (
            "a script whose wait outlasts the span the clock owes",
            &["echo working", "sleep 6"],
            6,
        ),
        ("two waits of its own", &["sleep 4", "sleep 5"], 9),
    ];

    for (case, commands, stated) in rows {
        let (status, sent) = ssm_raw(
            &emulator,
            "SendCommand",
            &json!({
                "DocumentName": RUN_SHELL_SCRIPT,
                "InstanceIds": [instance.clone()],
                "Parameters": { "commands": commands },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the send must be served, got {status}: {sent}"
        );
        let command_id = sent["Command"]["CommandId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the send mints a command id, got {sent}"))
            .to_string();

        let finished =
            crate::run_command_in_the_guest::finished(&emulator, case, &command_id, &instance)
                .await;
        assert_eq!(
            finished["Status"].as_str(),
            Some("Success"),
            "case {case:?}: the script runs to success in the guest, got {finished}"
        );
        // The run is never shorter than the span the clock owes that move, and as long as the
        // script said where it said longer.
        let expected = format!("PT{}S", stated.max(INVOCATION_COMPLETES_AFTER.as_secs()));
        assert_eq!(
            finished["ExecutionElapsedTime"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the invocation to have run for {expected}, got {finished}"
        );
        assert!(
            finished["ExecutionEndDateTime"]
                .as_str()
                .is_some_and(|at| !at.is_empty()),
            "case {case:?}: a finished invocation reports when its run ended, got {finished}"
        );
    }
}

/// RULE: a window task's invocation lasts as long as the WORK it handed over does, so the
/// invocation's own reported span covers the wait the command's script stated — not the span
/// this emulator gives one level of a run — and the command the invocation names reports the
/// same run.
#[tokio::test]
async fn a_window_invocation_brackets_the_command_it_sent() {
    let emulator = Emulator::new();
    let case = "a window task whose script states a wait";
    let instance = node(&emulator, case, "window-stated-wait-role").await;
    let role = window_service_role(&emulator, case, "window-stated-wait-runner").await;
    // A wait well past the span the clock alone gives a dispatch ([`RUN_STEP`]), so the row is
    // about the WORK rather than about that span; the suite waits for the condition, never for
    // the span.
    let stated = Duration::from_secs(6);
    let window = window_aged_by(
        &emulator,
        case,
        "window-stated-wait-window",
        1,
        &[json!({
            "TaskType": "RUN_COMMAND",
            "TaskArn": RUN_SHELL_SCRIPT,
            "Priority": 1,
            "ServiceRoleArn": role,
            "MaxConcurrency": "1",
            "MaxErrors": "1",
            "Targets": [{ "Key": "InstanceIds", "Values": [instance.clone()] }],
            "TaskInvocationParameters": {
                "RunCommand": {
                    "Parameters": {
                        "commands": ["echo window-work", format!("sleep {}", stated.as_secs())],
                    },
                },
            },
        })],
    )
    .await;
    let run_id = opened_run(&emulator, case, &window).await;
    let invocation = invocation_until_terminal(&emulator, case, &run_id, RUN_SHELL_SCRIPT).await;
    assert_eq!(
        status_of(&invocation),
        "SUCCESS",
        "case {case:?}: the command ran to success, so the invocation did, got {invocation}"
    );

    let started_at = instant_of(case, &invocation, "StartTime");
    let ended_at = instant_of(case, &invocation, "EndTime");
    let ran_for = ended_at - started_at;
    assert!(
        ran_for >= stated.as_secs_f64(),
        "case {case:?}: expected the invocation to span the {}s its script stated, it spans \
         {ran_for}s: {invocation}",
        stated.as_secs()
    );
    assert!(
        ran_for > RUN_STEP.as_secs_f64(),
        "case {case:?}: expected the invocation to outlast the {}s span the clock alone gives a \
         dispatch, it spans {ran_for}s: {invocation}",
        RUN_STEP.as_secs()
    );

    // And the command the invocation names reports the same run: the window reported the work
    // Run Command really performed rather than a span of its own.
    let command_id = invocation["ExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the invocation names the command it sent, got {invocation}"));
    let read = ssm(
        &emulator,
        case,
        "GetCommandInvocation",
        &json!({ "CommandId": command_id, "InstanceId": instance }),
    )
    .await;
    assert_eq!(
        read["ExecutionElapsedTime"].as_str(),
        Some(format!("PT{}S", stated.as_secs()).as_str()),
        "case {case:?}: the command reports the run the invocation spans, got {read}"
    );
    assert_eq!(
        read["StandardOutputContent"].as_str(),
        Some("window-work\n"),
        "case {case:?}: the guest ran the script the registration stated, got {read}"
    );
}

/// RULE: a window's executions are listed NEWEST FIRST — descending by the instant each run
/// started — so the first item of the first page is the window's latest run.
///
/// The rows differ along how many runs the window has opened and the page size asked for, so the
/// order is pinned over one page and over a page smaller than the window's history.
#[tokio::test]
async fn a_windows_runs_are_listed_newest_first() {
    let emulator = Emulator::new();
    let case_role = "the newest-first rows";
    let role = window_service_role(&emulator, case_role, "window-newest-first-role").await;
    let runbook = "newest-first-runbook";
    given_script_runbook(
        &emulator,
        case_role,
        runbook,
        "def handler(events, context):\n    return {\"ok\": True}\n",
    )
    .await;

    // (case, how many occurrences of its schedule have passed, the MaxResults asked for)
    let rows: [(&str, u32, Option<i64>); 3] = [
        ("two runs, no page size asked for", 2, None),
        ("three runs, no page size asked for", 3, None),
        ("three runs, the smallest page the model admits", 3, Some(10)),
    ];

    for (ordinal, (case, periods, max_results)) in rows.into_iter().enumerate() {
        let window = window_aged_by(
            &emulator,
            case,
            &format!("newest-first-window-{ordinal}"),
            periods,
            &[automation_task(runbook, 1, &role)],
        )
        .await;
        // Every occurrence that has passed has opened its own run, which is what there is an
        // order over: looked for until they are all listed, never waited out.
        let wanted = usize::try_from(periods).unwrap_or_default();
        let deadline = Instant::now() + DEADLINE;
        let listed = loop {
            let listed = listed_runs(&emulator, case, &window, max_results).await;
            if listed.len() >= wanted {
                break listed;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the window's {wanted} passed occurrences to have opened \
                 a run each, got {listed:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };

        let starts: Vec<f64> = listed
            .iter()
            .map(|run| instant_of(case, run, "StartTime"))
            .collect();
        let mut newest_first = starts.clone();
        newest_first.sort_by(|left, right| right.partial_cmp(left).unwrap_or(std::cmp::Ordering::Equal));
        assert_eq!(
            starts, newest_first,
            "case {case:?}: expected the runs newest first, got {starts:?}"
        );
        let latest = starts
            .iter()
            .copied()
            .fold(f64::MIN, f64::max);
        assert_eq!(
            starts.first().copied(),
            Some(latest),
            "case {case:?}: expected the window's latest run first, got {starts:?}"
        );
    }
}

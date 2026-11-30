// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `StopWorkflowRun`: what stopping a workflow run does to the run and to
//! the work it initiated, and what the call answers for a run with no execution left to stop.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: "stops the execution of the specified workflow run" — a run that is
//! EXECUTING is brought to an end, which is the one status a stop has anything to act on. The
//! run leaves `RUNNING` for `STOPPING`, every job run its actions began takes a stop of its
//! own, the clock owes the run `STOPPED` once those runs have come to rest, and a run being
//! brought to an end initiates nothing further — so no gate of its workflow begins the stage
//! behind it, however its predicate stands. A run with no execution left to stop — one that
//! has already finished, and one a stop is already bringing to an end — is refused with the
//! modelled `IllegalWorkflowStateException`, worded as the state that run is in: a run a stop
//! already ended, or is ending, in the terms of a stopped run, and a run that finished on its
//! own in the terms of a run that has run its course. A `Name` or `RunId` this account holds no
//! record under is the modelled `EntityNotFoundException`.
//!
//! The rows differ along how many job actions the stopped run initiated, which call began the
//! run (`StartWorkflowRun`, or firing the workflow's own entry point with `StartTrigger`),
//! whether a `CONDITIONAL` gate waits behind the stopped stage at all, and which `JobRunState`
//! that gate's predicate watches — including `STOPPED`, the very state the stop produces.
//!
//! The due instants the lifecycle turns on are moved THROUGH THE STORE and polled for rather
//! than slept out, so no row depends on how fast the host runs.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages::WORKFLOW_NOT_FOUND;
use service_com_amazonaws_glue_awsglue::state::{
    JOB_RUN_STATE_STOPPED, JOB_RUN_STATE_STOPPING, JOB_RUN_STATE_SUCCEEDED, NODE_TYPE_JOB,
    TERMINAL_WORKFLOW_RUN_STATUSES, WORKFLOW_RUN_STATUS_COMPLETED, WORKFLOW_RUN_STATUS_RUNNING,
    WORKFLOW_RUN_STATUS_STOPPED, WORKFLOW_RUN_STATUS_STOPPING,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::job_runs::{
    already_past, emulator_with_engine, far_future, set_workflow_due_instant,
    RUN_AT_REST_DEADLINE, RUN_POLL_INTERVAL,
};
use crate::wire::{call, error_code, error_message, ok};

/// The role ARN every job here is registered with.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/sim2real-glue-job-role";

/// The sentence Glue refuses a stop of a run that finished on its own with: the FIXED wording
/// of that state conflict, naming neither the workflow nor the run. Pinned here as the wire
/// value, beside the constant the service answers it from.
const ALREADY_COMPLETED: &str = "Cannot stop an already completed Workflow run";

/// The sentence Glue refuses a stop of a run a stop already ended, or is ending, with — a
/// different sentence from [`ALREADY_COMPLETED`], down to its capitalisation, so neither
/// refusal is a second spelling of the other.
const ALREADY_STOPPED: &str = "Cannot stop an already stopped workflow";

/// The one `LogicalOperator` a condition can carry (`smithy_query shape=LogicalOperator`).
const LOGICAL_OPERATOR: &str = "EQUALS";

/// Every counter of a run's `WorkflowRunStatistics` (`smithy_query shape=
/// WorkflowRunStatistics`), so a row names the ones it moves and has every other asserted at
/// the model's own default of 0.
const STATISTICS_COUNTERS: [&str; 8] = [
    "TotalActions",
    "RunningActions",
    "SucceededActions",
    "FailedActions",
    "StoppedActions",
    "TimeoutActions",
    "ErroredActions",
    "WaitingActions",
];

/// Which call begins the run a row stops.
#[derive(Clone, Copy, Debug)]
enum Begun {
    /// `StartWorkflowRun` on the workflow.
    StartingTheWorkflow,
    /// `StartTrigger` on the workflow's own `ON_DEMAND` entry point, which fires it.
    FiringTheEntryPoint,
}

/// One row: a workflow whose entry point initiates job actions, and how the run of it that the
/// stop is asked for is begun and gated.
#[derive(Debug)]
struct Row {
    /// What this row varies, named in every assertion it drives.
    case: &'static str,
    /// The call that begins the run.
    begun: Begun,
    /// How many job actions the entry point initiates.
    actions: usize,
    /// The `JobRunState` a `CONDITIONAL` gate behind the first action watches, or `None` for a
    /// workflow with no gate at all. "Currently, the only job states that a trigger can listen
    /// for are SUCCEEDED, STOPPED, FAILED, and TIMEOUT" (`Condition$State`).
    gate_watches: Option<&'static str>,
}

/// The rows the stop suite drives, one per axis the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one action, begun by StartWorkflowRun, no gate behind it",
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: None,
        },
        Row {
            // The recorded shape: a stage behind a gate on the stopped stage SUCCEEDING.
            case: "one action, begun by StartWorkflowRun, a gate on SUCCEEDED behind it",
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: Some(JOB_RUN_STATE_SUCCEEDED),
        },
        Row {
            // The state the stop itself produces: a stopped run still begins nothing further.
            case: "two actions, begun by StartWorkflowRun, a gate on STOPPED behind them",
            begun: Begun::StartingTheWorkflow,
            actions: 2,
            gate_watches: Some(JOB_RUN_STATE_STOPPED),
        },
        Row {
            case: "two actions, begun by firing the entry point, no gate behind them",
            begun: Begun::FiringTheEntryPoint,
            actions: 2,
            gate_watches: None,
        },
        Row {
            case: "three actions, begun by firing the entry point, a gate on SUCCEEDED",
            begun: Begun::FiringTheEntryPoint,
            actions: 3,
            gate_watches: Some(JOB_RUN_STATE_SUCCEEDED),
        },
    ]
}

/// Register one job definition with room for the runs this suite begins of it.
///
/// Its `ScriptLocation` names an object no Amazon S3 serves — Glue is mounted on its own —
/// which is immaterial here: every run of it is held in flight through the store and then
/// stopped, so nothing of this suite turns on what a script would have done.
async fn given_job(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateJob",
        &json!({
            "Name": name,
            "Role": ROLE_ARN,
            "Command": { "Name": "glueetl", "ScriptLocation": "s3://etl-scripts/etl.py" },
            "ExecutionProperty": { "MaxConcurrentRuns": 10 },
        }),
    )
    .await;
}

/// What one row's workflow is made of.
#[derive(Debug)]
struct Layout {
    /// The workflow's name.
    workflow: String,
    /// The `ON_DEMAND` entry point bound to it.
    trigger: String,
    /// The job definitions the entry point's actions run.
    actions: Vec<String>,
    /// The job definition the gate's action runs, for a row that has a gate.
    successor: Option<String>,
}

/// Lay out one row: a workflow, one job per action, the `ON_DEMAND` entry point over those
/// actions, and — for a row that has one — an armed `CONDITIONAL` gate whose action runs a
/// successor job.
async fn lay_out(router: &MultiServiceRouter, index: usize, row: &Row) -> Layout {
    let workflow = format!("stopped-run-wf-{index}");
    ok(router, "CreateWorkflow", &json!({ "Name": &workflow })).await;

    let mut actions = Vec::new();
    for action in 0..row.actions {
        let job = format!("stopped-run-job-{index}-{action}");
        given_job(router, &job).await;
        actions.push(job);
    }

    let trigger = format!("stopped-run-entry-{index}");
    ok(
        router,
        "CreateTrigger",
        &json!({
            "Name": &trigger,
            "WorkflowName": &workflow,
            "Type": "ON_DEMAND",
            "Actions": actions
                .iter()
                .map(|job| json!({ "JobName": job }))
                .collect::<Vec<Value>>(),
        }),
    )
    .await;

    let mut successor = None;
    if let Some(watched) = row.gate_watches {
        let job = format!("stopped-run-successor-{index}");
        given_job(router, &job).await;
        ok(
            router,
            "CreateTrigger",
            &json!({
                "Name": format!("stopped-run-gate-{index}"),
                "WorkflowName": &workflow,
                "Type": "CONDITIONAL",
                // "Set to true to start SCHEDULED and CONDITIONAL triggers when created": a
                // gate nothing armed watches nothing at all.
                "StartOnCreation": true,
                "Predicate": {
                    "Conditions": [{
                        "LogicalOperator": LOGICAL_OPERATOR,
                        "JobName": &actions[0],
                        "State": watched,
                    }],
                },
                "Actions": [{ "JobName": &job }],
            }),
        )
        .await;
        successor = Some(job);
    }

    Layout {
        workflow,
        trigger,
        actions,
        successor,
    }
}

/// The `WorkflowRunId` of the newest run `GetWorkflowRuns` reports for `workflow` — the runs
/// come newest started first, so a run just begun is the first of them.
async fn newest_run_id(router: &MultiServiceRouter, case: &str, workflow: &str) -> String {
    let page = ok(router, "GetWorkflowRuns", &json!({ "Name": workflow })).await;
    let newest = page
        .get("Runs")
        .and_then(Value::as_array)
        .and_then(|runs| runs.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: the listing must report the run, got {page}"));
    newest
        .get("WorkflowRunId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a listed run carries its id, got {newest}"))
        .to_string()
}

/// Begin the run of `layout`'s workflow the way `begun` says, and answer its id.
async fn begin_run(
    router: &MultiServiceRouter,
    case: &str,
    layout: &Layout,
    begun: Begun,
) -> String {
    match begun {
        Begun::StartingTheWorkflow => {
            let started = ok(
                router,
                "StartWorkflowRun",
                &json!({ "Name": &layout.workflow }),
            )
            .await;
            started
                .get("RunId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: StartWorkflowRun must answer a RunId, got {started}")
                })
                .to_string()
        }
        Begun::FiringTheEntryPoint => {
            ok(router, "StartTrigger", &json!({ "Name": &layout.trigger })).await;
            newest_run_id(router, case, &layout.workflow).await
        }
    }
}

/// The `WorkflowRun` `GetWorkflowRun` reports for one run, with its graph when asked for.
async fn get_run(
    router: &MultiServiceRouter,
    case: &str,
    workflow: &str,
    run_id: &str,
    include_graph: bool,
) -> Value {
    let body = ok(
        router,
        "GetWorkflowRun",
        &json!({ "Name": workflow, "RunId": run_id, "IncludeGraph": include_graph }),
    )
    .await;
    body.get("Run")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: GetWorkflowRun must report a Run, got {body}"))
}

/// The runs `GetJobRuns` reports for the job definition `job`.
async fn job_runs(router: &MultiServiceRouter, job: &str) -> Vec<Value> {
    let body = ok(router, "GetJobRuns", &json!({ "JobName": job })).await;
    body.get("JobRuns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `JobRunState` of the ONE run `job` holds, asserting it holds exactly one.
async fn the_one_run_state(router: &MultiServiceRouter, case: &str, job: &str) -> String {
    let runs = job_runs(router, job).await;
    assert_eq!(
        runs.len(),
        1,
        "case {case:?}: job {job:?} must hold the one run the run's action began, got {runs:?}"
    );
    runs[0]
        .get("JobRunState")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a reported run carries its state, got {runs:?}"))
        .to_string()
}

/// Read the run `run_id` of `workflow` back until it has come to rest, making everything the
/// clock owes it and its actions due through the store on every turn, and answer the `Run` with
/// its graph.
///
/// The CONDITION is polled for rather than slept out, against a window far longer than any span
/// the lifecycle turns on, so a run still in flight when it closes fails the case instead of
/// hanging.
async fn run_at_rest(
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    workflow: &str,
    run_id: &str,
) -> Value {
    let deadline = SystemTime::now() + RUN_AT_REST_DEADLINE;
    loop {
        set_workflow_due_instant(engine, workflow, already_past());
        let run = get_run(router, case, workflow, run_id, true).await;
        let status = run
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if TERMINAL_WORKFLOW_RUN_STATUSES.contains(&status.as_str()) {
            return run;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: run {run_id:?} of workflow {workflow:?} must come to rest, and it \
             reports {run}"
        );
        tokio::time::sleep(RUN_POLL_INTERVAL).await;
    }
}

/// Assert that `run`'s statistics report `expected` for the counters named and the model's own
/// default of 0 for every other.
fn assert_statistics(case: &str, run: &Value, expected: &[(&str, i64)]) {
    let statistics = run
        .get("Statistics")
        .unwrap_or_else(|| panic!("case {case:?}: a run reports its Statistics, got {run}"));
    for counter in STATISTICS_COUNTERS {
        let want = expected
            .iter()
            .find(|(named, _)| *named == counter)
            .map_or(0, |(_, want)| *want);
        // An absent counter is the zero the shape defaults it to, which awsJson may omit.
        let got = statistics.get(counter).and_then(Value::as_i64).unwrap_or(0);
        assert_eq!(
            got, want,
            "case {case:?}: expected {counter} {want}, got {got} in {statistics}"
        );
    }
}

/// The runs the `JOB` node for `job` reports under `JobDetails.JobRuns` in `graph`.
fn job_node_runs(case: &str, graph: &Value, job: &str) -> Vec<Value> {
    let node = graph
        .get("Nodes")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: Graph.Nodes must be a list, got {graph}"))
        .iter()
        .find(|node| {
            node.get("Type").and_then(Value::as_str) == Some(NODE_TYPE_JOB)
                && node.get("Name").and_then(Value::as_str) == Some(job)
        })
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the graph must carry the JOB node of {job:?}, got {graph}")
        });
    node.get("JobDetails")
        .filter(|details| !details.is_null())
        .and_then(|details| details.get("JobRuns"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Assert that a stop of `run_id` is refused with the modelled state conflict — the class every
/// run with no execution left to stop earns, and the sentence `expected` its own state is
/// worded with.
async fn assert_stop_refused_as_illegal_state(
    router: &MultiServiceRouter,
    case: &str,
    workflow: &str,
    run_id: &str,
    expected: &str,
) {
    let (status, body) = call(
        router,
        "StopWorkflowRun",
        &json!({ "Name": workflow, "RunId": run_id }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a run with no execution left to stop is refused, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("IllegalWorkflowStateException"),
        "case {case:?}: expected IllegalWorkflowStateException, got {}",
        error_code(&body)
    );
    assert_eq!(
        error_message(&body),
        expected,
        "case {case:?}: expected the sentence this run's state is refused with, got {:?}",
        error_message(&body)
    );
}

/// A run that is executing is stopped: it reports `STOPPING` with the job runs its actions
/// began stopping too, comes to rest `STOPPED` with those actions counted as stopped, refuses
/// every further stop, and begins no stage behind a gate of its workflow.
#[tokio::test]
async fn a_running_workflow_run_is_stopped_with_its_actions_and_begins_no_successor() {
    let (router, engine) = emulator_with_engine();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let layout = lay_out(&router, index, row).await;
        let run_id = begin_run(&router, case, &layout, row.begun).await;

        // Hold the transient window open, so the run the stop is asked for is one that is
        // really executing rather than whatever the clock has since made due.
        set_workflow_due_instant(&engine, &layout.workflow, far_future());
        let running = get_run(&router, case, &layout.workflow, &run_id, false).await;
        assert_eq!(
            running.get("Status").and_then(Value::as_str),
            Some(WORKFLOW_RUN_STATUS_RUNNING),
            "case {case:?}: the run must be executing before it is stopped, got {running}"
        );

        let (status, body) = call(
            &router,
            "StopWorkflowRun",
            &json!({ "Name": &layout.workflow, "RunId": &run_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: StopWorkflowRun must answer 200, got {status} with {body}"
        );
        assert_eq!(
            body,
            json!({}),
            "case {case:?}: StopWorkflowRun reports no member of its own, got {body}"
        );

        // The way to rest the stop leaves owed is the clock's, so hold that window open too:
        // what is asserted next is the state the stop itself left behind.
        set_workflow_due_instant(&engine, &layout.workflow, far_future());
        let stopping = get_run(&router, case, &layout.workflow, &run_id, false).await;
        assert_eq!(
            stopping.get("Status").and_then(Value::as_str),
            Some(WORKFLOW_RUN_STATUS_STOPPING),
            "case {case:?}: a stopped run is brought to an end, got {stopping}"
        );
        assert!(
            stopping.get("CompletedOn").is_none_or(Value::is_null),
            "case {case:?}: a run that has not come to rest reports no CompletedOn, got {stopping}"
        );
        for job in &layout.actions {
            assert_eq!(
                the_one_run_state(&router, case, job).await,
                JOB_RUN_STATE_STOPPING,
                "case {case:?}: the run of action {job:?} took the stop too"
            );
        }

        // A stop already bringing the run to an end leaves nothing further to ask for, and the
        // refusal is worded as the state a stop put the run in.
        assert_stop_refused_as_illegal_state(
            &router,
            case,
            &layout.workflow,
            &run_id,
            ALREADY_STOPPED,
        )
        .await;

        let stopped = run_at_rest(&router, &engine, case, &layout.workflow, &run_id).await;
        assert_eq!(
            stopped.get("Status").and_then(Value::as_str),
            Some(WORKFLOW_RUN_STATUS_STOPPED),
            "case {case:?}: a run a stop ended comes to rest stopped, got {stopped}"
        );
        assert!(
            stopped.get("CompletedOn").and_then(Value::as_f64).is_some(),
            "case {case:?}: a finished run reports when it finished, got {stopped}"
        );
        // Every action of the run was stopped, and the gate — if the row has one — never fired,
        // so the run's total action count is the entry point's own.
        let actions = i64::try_from(layout.actions.len()).expect("a row has few actions");
        assert_statistics(
            case,
            &stopped,
            &[("TotalActions", actions), ("StoppedActions", actions)],
        );
        for job in &layout.actions {
            assert_eq!(
                the_one_run_state(&router, case, job).await,
                JOB_RUN_STATE_STOPPED,
                "case {case:?}: the run of action {job:?} came to rest stopped"
            );
        }

        // The stage behind the gate was never begun: neither the job definition nor the run's
        // own graph knows of a run of it, however the gate's predicate stands.
        if let Some(successor) = layout.successor.as_ref() {
            assert!(
                job_runs(&router, successor).await.is_empty(),
                "case {case:?}: a stopped run begins no stage behind its gate, and {successor:?} \
                 reports runs"
            );
            let graph = stopped.get("Graph").unwrap_or_else(|| {
                panic!("case {case:?}: a read asking for the graph reports one, got {stopped}")
            });
            assert!(
                job_node_runs(case, graph, successor).is_empty(),
                "case {case:?}: the graph's node for {successor:?} must report no run, got {graph}"
            );
        }

        // A run a stop brought to rest has no execution left to stop either, and is refused in
        // the same terms as the run that was still being stopped.
        assert_stop_refused_as_illegal_state(
            &router,
            case,
            &layout.workflow,
            &run_id,
            ALREADY_STOPPED,
        )
        .await;
    }
}

/// A run that has already FINISHED of its own accord takes no stop: the refusal is the same
/// state conflict in the wording of a run that ran its course — not the wording a stopped run
/// is refused with — and the run it names is left exactly as it was.
#[tokio::test]
async fn a_workflow_run_that_has_finished_takes_no_stop() {
    let case = "a run that completed before the stop was asked for";
    let (router, engine) = emulator_with_engine();
    let layout = lay_out(
        &router,
        50,
        &Row {
            case,
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: None,
        },
    )
    .await;
    let run_id = begin_run(&router, case, &layout, Begun::StartingTheWorkflow).await;

    let finished = run_at_rest(&router, &engine, case, &layout.workflow, &run_id).await;
    assert_eq!(
        finished.get("Status").and_then(Value::as_str),
        Some(WORKFLOW_RUN_STATUS_COMPLETED),
        "case {case:?}: the run must have run its course before the stop, got {finished}"
    );

    assert_stop_refused_as_illegal_state(
        &router,
        case,
        &layout.workflow,
        &run_id,
        ALREADY_COMPLETED,
    )
    .await;

    // The refused stop wrote nothing: the finished run reads back exactly as it did.
    let again = get_run(&router, case, &layout.workflow, &run_id, true).await;
    assert_eq!(
        again, finished,
        "case {case:?}: a refused stop must leave the run as it was, got {again}"
    );
}

/// A stop addresses ONE run: another run of the same workflow keeps executing, and the runs its
/// own actions began are untouched.
#[tokio::test]
async fn stopping_one_run_leaves_another_run_of_the_same_workflow_executing() {
    let case = "two runs of one workflow, one of them stopped";
    let (router, engine) = emulator_with_engine();
    let layout = lay_out(
        &router,
        60,
        &Row {
            case,
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: None,
        },
    )
    .await;

    let stopped_run = begin_run(&router, case, &layout, Begun::StartingTheWorkflow).await;
    let kept_run = begin_run(&router, case, &layout, Begun::StartingTheWorkflow).await;
    assert_ne!(
        stopped_run, kept_run,
        "case {case:?}: each start mints its own run id"
    );
    set_workflow_due_instant(&engine, &layout.workflow, far_future());

    ok(
        &router,
        "StopWorkflowRun",
        &json!({ "Name": &layout.workflow, "RunId": &stopped_run }),
    )
    .await;
    set_workflow_due_instant(&engine, &layout.workflow, far_future());

    let stopping = get_run(&router, case, &layout.workflow, &stopped_run, false).await;
    assert_eq!(
        stopping.get("Status").and_then(Value::as_str),
        Some(WORKFLOW_RUN_STATUS_STOPPING),
        "case {case:?}: the run the stop named is brought to an end, got {stopping}"
    );
    let kept = get_run(&router, case, &layout.workflow, &kept_run, false).await;
    assert_eq!(
        kept.get("Status").and_then(Value::as_str),
        Some(WORKFLOW_RUN_STATUS_RUNNING),
        "case {case:?}: the run the stop did not name keeps executing, got {kept}"
    );
    assert_statistics(
        case,
        &kept,
        &[("TotalActions", 1), ("RunningActions", 1)],
    );

    // The job holds one run per workflow run: the stopped run's action is stopping and the
    // other's is still in flight, so exactly one of the two took the stop.
    let states: Vec<String> = job_runs(&router, &layout.actions[0])
        .await
        .iter()
        .filter_map(|run| run.get("JobRunState").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    assert_eq!(
        states.iter().filter(|state| *state == JOB_RUN_STATE_STOPPING).count(),
        1,
        "case {case:?}: exactly one of the two runs of the action took the stop, got {states:?}"
    );
    assert_eq!(
        states.len(),
        2,
        "case {case:?}: the job must hold one run per workflow run, got {states:?}"
    );
}

/// A `Name` this account holds no workflow under, and a `RunId` no run of a workflow it DOES
/// hold carries, are each the modelled miss — in the fixed words this surface words a miss
/// with, which disclose neither half of a run's address.
///
/// The rows differ along which half of the address misses: an unknown workflow, a well-formed
/// run id no run has, a run id of ANOTHER workflow's run, and a value that is no minted run id
/// at all.
#[tokio::test]
async fn a_stop_of_a_run_this_account_does_not_hold_is_the_modelled_miss() {
    let (router, engine) = emulator_with_engine();
    let held = lay_out(
        &router,
        70,
        &Row {
            case: "the workflow that holds the run",
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: None,
        },
    )
    .await;
    let other = lay_out(
        &router,
        71,
        &Row {
            case: "another workflow of the same account",
            begun: Begun::StartingTheWorkflow,
            actions: 1,
            gate_watches: None,
        },
    )
    .await;
    let other_run = begin_run(
        &router,
        "another workflow's run",
        &other,
        Begun::StartingTheWorkflow,
    )
    .await;
    // Nothing of this suite turns on what the clock makes of those runs.
    set_workflow_due_instant(&engine, &other.workflow, far_future());

    let misses: Vec<(&str, String, String)> = vec![
        (
            "a workflow this account holds nothing under",
            "no-such-workflow-at-all".to_string(),
            format!("wr_{}", "0".repeat(64)),
        ),
        (
            "a run id the workflow holds no run under",
            held.workflow.clone(),
            format!("wr_{}", "a".repeat(64)),
        ),
        (
            "a run id of another workflow's run",
            held.workflow.clone(),
            other_run.clone(),
        ),
        (
            "a value that is no minted run id at all",
            held.workflow.clone(),
            "not a run id".to_string(),
        ),
    ];

    for (case, workflow, run_id) in misses {
        let (status, body) = call(
            &router,
            "StopWorkflowRun",
            &json!({ "Name": &workflow, "RunId": &run_id }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("EntityNotFoundException"),
            "case {case:?}: expected EntityNotFoundException, got {}",
            error_code(&body)
        );
        assert_eq!(
            error_message(&body),
            WORKFLOW_NOT_FOUND,
            "case {case:?}: expected this surface's own miss wording, got {:?}",
            error_message(&body)
        );
    }

    // The other workflow's run was not touched by a stop addressed through another workflow.
    let untouched = get_run(
        &router,
        "another workflow's run",
        &other.workflow,
        &other_run,
        false,
    )
    .await;
    assert_eq!(
        untouched.get("Status").and_then(Value::as_str),
        Some(WORKFLOW_RUN_STATUS_RUNNING),
        "a refused stop must leave the run it named in another workflow executing, got {untouched}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH series a Distributed Map's child workflow executions are
//! counted in, driven over each service's own wire protocol through the production
//! `MultiServiceRouter` with Step Functions and CloudWatch mounted on ONE engine and read
//! back through CloudWatch's own `GetMetricStatistics`, so what is asserted is what a
//! client alarming or dashboarding on a state machine's execution counts sees.
//!
//! The rule under test: a child workflow execution a Distributed Map state started is
//! counted in the `AWS/States` execution series of the MAP RUN that started it and in no
//! series of the parent's — so a state machine's own dimension counts one start and one
//! outcome per run started ON it, whatever its `Map` states fan out over, and the items'
//! own outcomes are read off the Map Run's dimension.
//!
//! The rows differ along what the rule generalises over: how many items the state fans
//! out over (one, two, three, five), how the items turn out (all succeeded, some failed
//! inside what the state tolerates, failures past it so the Map Run and the run around it
//! fail), how many runs the state machine serves (one, two with different outcomes),
//! whether the `Map` state declares a `Label`, and the processor's `Mode` — an INLINE
//! `Map` starts no child at all, so its iterations stay the state machine's own one run.
//!
//! The harness (`Metered`, `machine_dimensions`) is the one `states_metric_families`
//! already builds; `tests/all/main.rs` is this binary's crate root, so it is reached
//! through `crate::states_metric_families`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::observability;

use crate::state_machine_lifecycle::string;
use crate::states_metric_families::{machine_dimensions, Metered};

/// How long a poll below sleeps between two looks at a status the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long a poll below waits for every child of a Map Run to leave `RUNNING`:
/// generous beside the span this service settles one in, because what the poll waits for
/// is the CONDITION and not an elapsed time.
const PATIENCE: Duration = Duration::from_secs(60);

/// The dimension set of a series reported per MAP RUN, as a CloudWatch request carries
/// it, built from the very constant the publisher writes the series under.
fn map_run_dimensions(map_run_arn: &str) -> Value {
    json!([{ "Name": observability::MAP_RUN_ARN_DIMENSION, "Value": map_run_arn }])
}

/// The `ItemProcessor` every row runs under `mode`: an item carrying `"ok": true`
/// succeeds and one carrying `false` fails at a `Fail` state, so each item's own outcome
/// is decided by the item.
fn processor(mode: &str) -> Value {
    json!({
        "ProcessorConfig": { "Mode": mode },
        "StartAt": "Check",
        "States": {
            "Check": {
                "Type": "Choice",
                "Choices": [{ "Variable": "$.ok", "BooleanEquals": true, "Next": "P" }],
                "Default": "F",
            },
            "P": { "Type": "Pass", "Parameters": { "id.$": "$.id" }, "End": true },
            "F": { "Type": "Fail", "Error": "ItemBroke", "Cause": "the item said so" },
        },
    })
}

/// `[{"id": 0, "ok": ...}, ...]`: one item per entry of `outcomes`, each succeeding where
/// its entry is `true`.
fn items(outcomes: &[bool]) -> Value {
    Value::Array(
        outcomes
            .iter()
            .enumerate()
            .map(|(index, ok)| json!({ "id": index, "ok": ok }))
            .collect(),
    )
}

/// The execution input one run is handed: the items its `Map` state iterates.
fn input(outcomes: &[bool]) -> String {
    json!({ "items": items(outcomes) }).to_string()
}

/// One state machine whose single `Map` state iterates the items of the run's own input
/// under `mode`, with the members `extra` adds to that state.
fn definition(mode: &str, extra: &Value) -> String {
    let mut state = json!({
        "Type": "Map",
        "ItemsPath": "$.items",
        "ItemProcessor": processor(mode),
        "End": true,
    });
    for (member, value) in extra.as_object().expect("the extras are an object") {
        state[member] = value.clone();
    }
    json!({ "StartAt": "M", "States": { "M": state } }).to_string()
}

/// One run of a row's state machine: the items it fans out over, the outcome the run
/// itself reaches, and what the Map Run's own series must then count.
struct Run {
    /// The items the `Map` state iterates, each succeeding or failing as given.
    outcomes: &'static [bool],
    /// The terminal status the run around the Map Run reaches.
    status: &'static str,
    /// `(started, succeeded, failed)` the series of this run's Map Runs must count.
    children: (f64, f64, f64),
}

/// One row of the table: a `Map` state, and the runs of it this row starts.
struct Row {
    case: &'static str,
    /// The `Mode` the state's processor declares.
    mode: &'static str,
    /// The members the `Map` state declares beside its items and its processor.
    extra: Value,
    runs: Vec<Run>,
}

fn rows() -> Vec<Row> {
    vec![
        // The shape this rule was filed against: two runs of one state machine, one
        // succeeding and one failing, over a state that fans out over several items.
        Row {
            case: "two runs of a Distributed Map, one of them failing",
            mode: "DISTRIBUTED",
            extra: json!({ "ToleratedFailureCount": 1 }),
            runs: vec![
                Run {
                    outcomes: &[true, true, true],
                    status: "SUCCEEDED",
                    children: (3.0, 3.0, 0.0),
                },
                Run {
                    outcomes: &[true, false, false],
                    status: "FAILED",
                    children: (3.0, 1.0, 2.0),
                },
            ],
        },
        Row {
            case: "a Distributed Map over a single item",
            mode: "DISTRIBUTED",
            extra: json!({}),
            runs: vec![Run {
                outcomes: &[true],
                status: "SUCCEEDED",
                children: (1.0, 1.0, 0.0),
            }],
        },
        // The run SUCCEEDS while two of its children failed, so a child's failure
        // reaches the state machine's own failure series in no way at all.
        Row {
            case: "five items of which two fail inside what the state tolerates",
            mode: "DISTRIBUTED",
            extra: json!({ "ToleratedFailureCount": 2 }),
            runs: vec![Run {
                outcomes: &[true, false, true, false, true],
                status: "SUCCEEDED",
                children: (5.0, 3.0, 2.0),
            }],
        },
        Row {
            case: "a Distributed Map under a Label of the state's own",
            mode: "DISTRIBUTED",
            extra: json!({ "Label": "metered", "MaxConcurrency": 1 }),
            runs: vec![Run {
                outcomes: &[true, true],
                status: "SUCCEEDED",
                children: (2.0, 2.0, 0.0),
            }],
        },
        // An INLINE Map starts no child workflow execution, so its iterations are part
        // of the one run the state machine's own series counts.
        Row {
            case: "an INLINE Map over the same items, which starts no child",
            mode: "INLINE",
            extra: json!({}),
            runs: vec![Run {
                outcomes: &[true, true],
                status: "SUCCEEDED",
                children: (0.0, 0.0, 0.0),
            }],
        },
    ]
}

/// The Map Runs the execution `execution_arn` started, in the order `ListMapRuns`
/// reports them.
async fn map_runs_of(metered: &Metered, case: &str, execution_arn: &str) -> Vec<String> {
    let listed = metered
        .ok(case, "ListMapRuns", &json!({ "executionArn": execution_arn }))
        .await;
    listed
        .get("mapRuns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|map_run| string(map_run, "mapRunArn"))
        .collect()
}

/// The children of the Map Run `map_run_arn` once none of them is `RUNNING` any more,
/// looked at again until that holds or [`PATIENCE`] has passed: a child's outcome is
/// owed to the clock exactly as its parent's is, so the series it publishes are read
/// once every child has reached the status its own item left it.
async fn settled_children(metered: &Metered, case: &str, map_run_arn: &str) -> Vec<Value> {
    let began = Instant::now();
    loop {
        let listed = metered
            .ok(case, "ListExecutions", &json!({ "mapRunArn": map_run_arn }))
            .await;
        let children = listed
            .get("executions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if children
            .iter()
            .all(|child| child.get("status").and_then(Value::as_str) != Some("RUNNING"))
        {
            return children;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "case {case:?}: expected every child of {map_run_arn} to reach a terminal status, \
             last saw {listed}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// How many of `children` report `status`.
fn counted(children: &[Value], status: &str) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let held = children
        .iter()
        .filter(|child| child.get("status").and_then(Value::as_str) == Some(status))
        .count() as f64;
    held
}

/// A Distributed Map's child workflow executions are counted in the series of their Map
/// Run and in none of the parent's: the state machine's own dimension counts one start
/// and one outcome per run started on it, and the items' outcomes are counted under the
/// Map Run that started them.
#[tokio::test]
async fn a_map_run_s_children_are_counted_under_the_map_run_and_not_the_state_machine() {
    let metered = Metered::new();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            mode,
            extra,
            runs,
        } = row;
        // One state machine per row, so the state machine's series hold exactly the runs
        // this row started.
        let machine = metered
            .machine(case, &format!("mapped-{index}"), &definition(mode, &extra))
            .await;
        let mut expected_starts = 0.0;
        let mut expected_succeeded = 0.0;
        let mut expected_failed = 0.0;

        for (number, run) in runs.iter().enumerate() {
            // Each run is handed its OWN items, so one definition serves a row whose
            // runs fan out differently.
            let started = metered
                .ok(
                    case,
                    "StartExecution",
                    &json!({
                        "stateMachineArn": machine,
                        "name": format!("run-{number}"),
                        "input": input(run.outcomes),
                    }),
                )
                .await;
            let execution = string(&started, "executionArn");
            let settled = metered.settled(case, &execution).await;
            assert_eq!(
                settled.get("status").and_then(Value::as_str),
                Some(run.status),
                "case {case:?}: expected run {number} to end {}, got {settled}",
                run.status
            );
            expected_starts += 1.0;
            if run.status == "SUCCEEDED" {
                expected_succeeded += 1.0;
            } else {
                expected_failed += 1.0;
            }

            let map_runs = map_runs_of(&metered, case, &execution).await;
            let fans_out = run.children.0 > 0.0;
            assert_eq!(
                !map_runs.is_empty(),
                fans_out,
                "case {case:?}: expected run {number} to {} a Map Run, got {map_runs:?}",
                if fans_out { "start" } else { "start no" }
            );

            // What the Map Run's own series must count, summed over the Map Runs this
            // run started: one start per child, and one outcome per child under the
            // series of the status its item left it in.
            let mut children: Vec<Value> = Vec::new();
            for map_run in &map_runs {
                children.extend(settled_children(&metered, case, map_run).await);
            }
            let (started_in_map_runs, succeeded, failed) = run.children;
            #[allow(clippy::cast_precision_loss)]
            let listed = children.len() as f64;
            assert_eq!(
                (
                    listed,
                    counted(&children, "SUCCEEDED"),
                    counted(&children, "FAILED"),
                ),
                (started_in_map_runs, succeeded, failed),
                "case {case:?}: expected run {number} to leave {started_in_map_runs} children, \
                 {succeeded} of them succeeded and {failed} failed, got {children:?}"
            );
            let mut summed = [0.0; 5];
            for map_run in &map_runs {
                let dimensions = map_run_dimensions(map_run);
                for (slot, metric) in [
                    observability::EXECUTIONS_STARTED_METRIC,
                    observability::EXECUTIONS_SUCCEEDED_METRIC,
                    observability::EXECUTIONS_FAILED_METRIC,
                    observability::EXECUTIONS_ABORTED_METRIC,
                    observability::EXECUTIONS_TIMED_OUT_METRIC,
                ]
                .iter()
                .enumerate()
                {
                    summed[slot] += metered.summed(case, metric, &dimensions).await;
                }
            }
            assert_eq!(
                (summed[0], summed[1], summed[2], summed[3], summed[4]),
                (started_in_map_runs, succeeded, failed, 0.0, 0.0),
                "case {case:?}: expected run {number}'s Map Runs to count (started, succeeded, \
                 failed, aborted, timed out) ({started_in_map_runs}, {succeeded}, {failed}, 0, \
                 0), got {summed:?} from {map_runs:?}"
            );
            // And the Map Run's own series is internally consistent: every child it
            // counted a start for reached exactly one outcome.
            assert_eq!(
                summed[1] + summed[2] + summed[3] + summed[4],
                summed[0],
                "case {case:?}: run {number}'s Map Runs count one outcome per start, got \
                 {summed:?}"
            );
        }

        // The state machine's OWN series: one start per run started on it, one outcome
        // per run, and nothing of the children — whatever the Map states fanned out
        // over.
        let dimensions = machine_dimensions(&machine);
        for (metric, expected) in [
            (observability::EXECUTIONS_STARTED_METRIC, expected_starts),
            (
                observability::EXECUTIONS_SUCCEEDED_METRIC,
                expected_succeeded,
            ),
            (observability::EXECUTIONS_FAILED_METRIC, expected_failed),
            (observability::EXECUTIONS_ABORTED_METRIC, 0.0),
            (observability::EXECUTIONS_TIMED_OUT_METRIC, 0.0),
        ] {
            let held = metered.summed(case, metric, &dimensions).await;
            assert_eq!(
                held, expected,
                "case {case:?}: expected the state machine's {metric} to count {expected}, got \
                 {held}"
            );
        }
        // Which is what makes the state machine's series internally consistent: the
        // outcomes summed over the window equal the starts summed over it, so an
        // error-rate alarm built from them reads a rate of the runs a client started.
        let outcomes = expected_succeeded + expected_failed;
        assert_eq!(
            outcomes, expected_starts,
            "case {case:?}: expected {expected_starts} outcomes beside {expected_starts} starts, \
             got {outcomes}"
        );
    }
}

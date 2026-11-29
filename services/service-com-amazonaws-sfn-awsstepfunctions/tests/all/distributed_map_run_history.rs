// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a DISTRIBUTED `Map` records in the PARENT execution's
//! history, what its Map Run counts, and what an INLINE `Map` fails with — driven over
//! this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. a DISTRIBUTED `Map` starts a MAP RUN, so the parent execution's history records
//!    `MapRunStarted` naming that run's ARN and the event of the status the run reached
//!    (`MapRunSucceeded`/`MapRunFailed`, the latter carrying the failure the run ended
//!    with); the ARN the event names is the one `ListMapRuns` lists and
//!    `DescribeMapRun` answers for, the run's own child workflow executions keep their
//!    states out of the parent's history, and an INLINE `Map` — which starts no Map Run
//!    — records none of those events
//!    (`smithy_query(query="shape",shape="MapRunStartedEventDetails")`);
//! 2. a Map Run's `itemCounts` count the state's ITEMS and not the iterations that
//!    processed them: an `ItemBatcher` hands one iteration a whole batch, so every item
//!    of a batch is counted under the status that batch reached;
//! 3. a tolerated-failure threshold is a MAP RUN's failure budget, so an INLINE `Map`
//!    has none: its first failed iteration fails the state with that ITERATION's own
//!    error, which is the error its `Catch` is matched against — a catcher naming the
//!    threshold error takes nothing over.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`,
//! `string`) is the one `state_machine_lifecycle` builds, the Distributed Map fixtures
//! are `map_run_updates`' and the history reader is `execution_history`'s;
//! `tests/all/main.rs` is this binary's crate root, so each is reached through
//! `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::TOLERATED_FAILURE_ERROR;

use crate::execution_history::history;
use crate::map_run_updates::{describe, ok_or_fail_processor};
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, string, Emulator,
};

/// How long a poll waits for a status the clock owes before giving up, and how long it
/// pauses between looks.
///
/// Every wait here is for the CONDITION — an execution leaving `RUNNING`, a Map Run
/// reaching a terminal status — so a host that gets there quickly spends none of the
/// deadline and nothing below measures how fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
/// See [`SETTLE_DEADLINE`].
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The error one iteration of the inline rows fails with, and the explanation beside it.
const ITEM_ERROR: &str = "Item.Broke";
const ITEM_CAUSE: &str = "the iteration raised";

/// One state machine definition from the `Map` state it runs.
fn machine(state: Value) -> String {
    json!({ "StartAt": "Fan", "States": { "Fan": state } }).to_string()
}

/// Describe `execution_arn` until it reports something other than `RUNNING`, and answer
/// what it then said.
async fn settled(emulator: &Emulator, case: &str, execution_arn: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = describe_execution(emulator, execution_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {execution_arn} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Describe the Map Run `map_run_arn` until it reports a terminal status, and answer
/// what it then said.
async fn finished_map_run(emulator: &Emulator, case: &str, map_run_arn: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = describe(emulator, map_run_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {map_run_arn} to finish, got {described:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `type` of each event of `execution_arn`, in the order the history answers them.
async fn event_types(emulator: &Emulator, execution_arn: &str) -> Vec<String> {
    history(emulator, execution_arn, json!({}))
        .await
        .iter()
        .filter_map(|event| event.get("type").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// The ARNs `ListMapRuns` reports for `execution_arn`.
async fn listed_map_runs(emulator: &Emulator, execution_arn: &str) -> Vec<String> {
    let listed = emulator
        .ok("ListMapRuns", &json!({ "executionArn": execution_arn }))
        .await;
    listed
        .get("mapRuns")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a mapRuns list in {listed:?}"))
        .iter()
        .map(|map_run| string(map_run, "mapRunArn"))
        .collect()
}

// ---------------------------------------------------------------------------
// Rule 1: the Map Run the parent history records
// ---------------------------------------------------------------------------

/// One row of the parent-history table.
struct HistoryCase {
    case: &'static str,
    /// The `Map` state the execution runs, whose processor declares the mode the row is
    /// about: a `"Mode": "DISTRIBUTED"` processor starts a Map Run, an inline one none.
    state: Value,
    /// The status the Map Run reaches, and the event the parent records for it; `None`
    /// for a state that starts no Map Run.
    reached: Option<(&'static str, &'static str)>,
}

/// A DISTRIBUTED `Map`'s parent history records the Map Run — started, and the status it
/// reached — and names it by the ARN every other read of that run reports; an inline
/// `Map` records none of it.
///
/// Rows differ along the processor's mode and along how the run turned out (every item
/// succeeded, more items failed than the run tolerated).
#[tokio::test]
async fn a_distributed_maps_parent_history_records_its_map_run() {
    let rows = [
        HistoryCase {
            case: "a run whose items all succeeded",
            state: json!({
                "Type": "Map",
                "Items": [{ "ok": true }, { "ok": true }],
                "ItemProcessor": ok_or_fail_processor(),
                "ToleratedFailureCount": 0,
                "End": true,
            }),
            reached: Some(("SUCCEEDED", "MapRunSucceeded")),
        },
        HistoryCase {
            case: "a run past the failures it tolerates",
            state: json!({
                "Type": "Map",
                "Items": [{ "ok": true }, { "ok": false }],
                "ItemProcessor": ok_or_fail_processor(),
                "ToleratedFailureCount": 0,
                "End": true,
            }),
            reached: Some(("FAILED", "MapRunFailed")),
        },
        HistoryCase {
            case: "an inline Map starts no Map Run",
            state: json!({
                "Type": "Map",
                "Items": [{ "ok": true }, { "ok": true }],
                "ItemProcessor": {
                    "StartAt": "P",
                    "States": { "P": { "Type": "Pass", "End": true } },
                },
                "End": true,
            }),
            reached: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let definition = machine(row.state.clone());
        let created = create_machine(&emulator, &format!("map-run-history-{index}"), &definition)
            .await;
        let execution = start_execution(&emulator, &created, "only", r#"{"go":true}"#).await;
        settled(&emulator, case, &execution).await;

        let listed = listed_map_runs(&emulator, &execution).await;
        let Some((status, terminal_event)) = row.reached else {
            let types = event_types(&emulator, &execution).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: an inline Map starts no Map Run, got {listed:?}"
            );
            assert!(
                !types.iter().any(|event| event.starts_with("MapRun")),
                "case {case:?}: an inline Map records no MapRun event, got {types:?}"
            );
            continue;
        };
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: one Distributed Map state started one Map Run, got {listed:?}"
        );
        let map_run_arn = &listed[0];
        let described = finished_map_run(&emulator, case, map_run_arn).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some(status),
            "case {case:?}: expected the Map Run to report {status}, got {described:?}"
        );

        let events = history(&emulator, &execution, json!({})).await;
        let of_type = |event_type: &str| -> Vec<Value> {
            events
                .iter()
                .filter(|event| event.get("type").and_then(Value::as_str) == Some(event_type))
                .cloned()
                .collect()
        };
        let types: Vec<String> = events
            .iter()
            .filter_map(|event| event.get("type").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        let started = of_type("MapRunStarted");
        assert_eq!(
            started.len(),
            1,
            "case {case:?}: expected one MapRunStarted event, got {types:?}"
        );
        assert_eq!(
            started[0]
                .get("mapRunStartedEventDetails")
                .and_then(|details| details.get("mapRunArn"))
                .and_then(Value::as_str),
            Some(map_run_arn.as_str()),
            "case {case:?}: expected the event to name {map_run_arn}, got {:?}",
            started[0]
        );
        let terminal = of_type(terminal_event);
        assert_eq!(
            terminal.len(),
            1,
            "case {case:?}: expected one {terminal_event} event, got {types:?}"
        );
        // A run that FAILED names what it failed with, which is what the `Map` state
        // around it failed with too.
        if terminal_event == "MapRunFailed" {
            let described = describe_execution(&emulator, &execution).await;
            let details = terminal[0]
                .get("mapRunFailedEventDetails")
                .unwrap_or_else(|| panic!("case {case:?}: expected details on {:?}", terminal[0]));
            assert_eq!(
                (
                    details.get("error").and_then(Value::as_str),
                    details.get("cause").and_then(Value::as_str),
                ),
                (
                    described.get("error").and_then(Value::as_str),
                    described.get("cause").and_then(Value::as_str),
                ),
                "case {case:?}: expected the run's failure to be the execution's, got \
                 {details:?} against {described:?}"
            );
        }
        // "The parent workflow redrives all the unsuccessful states": the children run
        // as executions of their OWN, so the parent's history steps through none of
        // their states.
        assert!(
            !types.iter().any(|event| event.starts_with("MapIteration")),
            "case {case:?}: a Distributed Map's children keep their states out of the \
             parent history, got {types:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: the items a Map Run counts
// ---------------------------------------------------------------------------

/// One row of the item-count table.
struct CountCase {
    case: &'static str,
    /// The items the state iterates.
    items: Value,
    /// The `ItemBatcher` it declares, if any.
    batcher: Option<Value>,
    /// How many failures it tolerates.
    tolerated: i64,
    /// `(total, succeeded, failed)` the Map Run must report once its items are counted.
    counts: (i64, i64, i64),
    /// The same figures for its CHILD WORKFLOW EXECUTIONS, which are one per iteration:
    /// a batched state has fewer of them than it has items.
    executions: (i64, i64, i64),
}

/// A Map Run counts the state's ITEMS: an iteration handed a batch counts every item in
/// that batch under the status the batch reached.
///
/// Rows differ along whether the state batches its items, how many items a batch holds,
/// and how the batches turned out (all succeeded, one of several failed).
#[tokio::test]
async fn a_map_runs_item_counts_count_items_and_not_iterations() {
    let rows = [
        CountCase {
            case: "one item per iteration",
            items: json!([{ "ok": true }, { "ok": false }, { "ok": true }]),
            batcher: None,
            tolerated: 3,
            counts: (3, 2, 1),
            executions: (3, 2, 1),
        },
        CountCase {
            case: "a failed batch counts every item in it failed",
            items: json!([
                { "ok": true }, { "ok": true },
                { "ok": true }, { "ok": true },
                { "ok": false }, { "ok": false },
            ]),
            batcher: Some(json!({ "MaxItemsPerBatch": 2 })),
            tolerated: 3,
            counts: (6, 4, 2),
            executions: (3, 2, 1),
        },
        CountCase {
            case: "a batch larger than the items left holds what is left",
            items: json!([{ "ok": true }, { "ok": true }, { "ok": true }]),
            batcher: Some(json!({ "MaxItemsPerBatch": 2 })),
            tolerated: 0,
            counts: (3, 3, 0),
            executions: (2, 2, 0),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        // A batched iteration is handed `{"Items": [...]}`, so the processor that
        // decides a batch's fate reads the FIRST item of the batch it was handed.
        let processor = match row.batcher {
            None => ok_or_fail_processor(),
            Some(_) => json!({
                "ProcessorConfig": { "Mode": "DISTRIBUTED" },
                "StartAt": "C",
                "States": {
                    "C": {
                        "Type": "Choice",
                        "Choices": [{
                            "Variable": "$.Items[0].ok",
                            "BooleanEquals": false,
                            "Next": "F",
                        }],
                        "Default": "P",
                    },
                    "P": { "Type": "Pass", "End": true },
                    "F": { "Type": "Fail", "Error": "BatchBroke" },
                },
            }),
        };
        let mut state = json!({
            "Type": "Map",
            "Items": row.items.clone(),
            "ItemProcessor": processor,
            "ToleratedFailureCount": row.tolerated,
            "End": true,
        });
        if let Some(batcher) = &row.batcher {
            state["ItemBatcher"] = batcher.clone();
        }
        let definition = machine(state);
        let created = create_machine(&emulator, &format!("map-run-counts-{index}"), &definition)
            .await;
        let execution = start_execution(&emulator, &created, "only", r#"{"go":true}"#).await;
        settled(&emulator, case, &execution).await;
        let listed = listed_map_runs(&emulator, &execution).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: one Distributed Map state started one Map Run, got {listed:?}"
        );
        let described = finished_map_run(&emulator, case, &listed[0]).await;
        let counts = described
            .get("itemCounts")
            .unwrap_or_else(|| panic!("case {case:?}: expected itemCounts in {described:?}"));
        let figure = |member: &str| counts.get(member).and_then(Value::as_i64);
        assert_eq!(
            (figure("total"), figure("succeeded"), figure("failed")),
            (
                Some(row.counts.0),
                Some(row.counts.1),
                Some(row.counts.2),
            ),
            "case {case:?}: expected (total, succeeded, failed) {:?}, got {counts:?}",
            row.counts
        );
        // Every item is counted, so none is left over as pending or running.
        assert_eq!(
            (figure("pending"), figure("running")),
            (Some(0), Some(0)),
            "case {case:?}: expected a finished run to have counted every item, got {counts:?}"
        );
        // "The count of child workflow executions for each status" counts the children
        // the run started, which is one per ITERATION.
        let executions = described
            .get("executionCounts")
            .unwrap_or_else(|| panic!("case {case:?}: expected executionCounts in {described:?}"));
        let started = |member: &str| executions.get(member).and_then(Value::as_i64);
        assert_eq!(
            (
                started("total"),
                started("succeeded"),
                started("failed"),
            ),
            (
                Some(row.executions.0),
                Some(row.executions.1),
                Some(row.executions.2),
            ),
            "case {case:?}: expected (total, succeeded, failed) child executions {:?}, got \
             {executions:?}",
            row.executions
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: what an inline Map fails with
// ---------------------------------------------------------------------------

/// One row of the inline-failure table.
struct InlineCase {
    case: &'static str,
    /// The threshold members the state declares, which govern no inline state.
    tolerance: Value,
    /// The error its `Catch` names.
    catches: &'static str,
    /// Whether that catcher takes the state's failure over, so the execution SUCCEEDS
    /// at the catch transition; a catcher that takes nothing over leaves the execution
    /// failed with the iteration's own error.
    caught: bool,
}

/// An inline `Map` has no tolerated-failure threshold, so its failed iteration's own
/// error is the state's failure: a catcher naming THAT error takes the execution on, and
/// one naming the threshold error takes nothing over.
///
/// Rows differ along which error the catcher names and along the threshold the state
/// declares (a count that would tolerate the failure, a share that would, none at all).
#[tokio::test]
async fn an_inline_maps_iteration_failure_is_what_its_catch_is_matched_against() {
    let rows = [
        InlineCase {
            case: "a catcher naming the iteration's error, under a tolerating count",
            tolerance: json!({ "ToleratedFailureCount": 2 }),
            catches: ITEM_ERROR,
            caught: true,
        },
        InlineCase {
            case: "a catcher naming the iteration's error, under a tolerating share",
            tolerance: json!({ "ToleratedFailurePercentage": 100 }),
            catches: ITEM_ERROR,
            caught: true,
        },
        InlineCase {
            case: "a catcher naming the iteration's error, with no threshold declared",
            tolerance: json!({}),
            catches: ITEM_ERROR,
            caught: true,
        },
        InlineCase {
            case: "a catcher naming the threshold error catches nothing",
            tolerance: json!({ "ToleratedFailureCount": 2 }),
            catches: TOLERATED_FAILURE_ERROR,
            caught: false,
        },
        InlineCase {
            case: "a catcher on the wildcard takes the iteration's failure too",
            tolerance: json!({ "ToleratedFailureCount": 0 }),
            catches: "States.ALL",
            caught: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let mut state = json!({
            "Type": "Map",
            "Items": [{ "ok": true }, { "ok": false }],
            "ItemProcessor": {
                "StartAt": "C",
                "States": {
                    "C": {
                        "Type": "Choice",
                        "Choices": [{ "Variable": "$.ok", "BooleanEquals": false, "Next": "F" }],
                        "Default": "P",
                    },
                    "P": { "Type": "Pass", "End": true },
                    "F": { "Type": "Fail", "Error": ITEM_ERROR, "Cause": ITEM_CAUSE },
                },
            },
            "Catch": [{
                "ErrorEquals": [row.catches],
                "ResultPath": "$.caught",
                "Next": "Handled",
            }],
            "Next": "Done",
        });
        for (member, value) in row.tolerance.as_object().expect("an object of members") {
            state[member.as_str()] = value.clone();
        }
        let definition = json!({
            "StartAt": "Fan",
            "States": {
                "Fan": state,
                "Handled": { "Type": "Pass", "End": true },
                "Done": { "Type": "Pass", "End": true },
            },
        })
        .to_string();
        let created = create_machine(&emulator, &format!("inline-catch-{index}"), &definition)
            .await;
        let execution = start_execution(&emulator, &created, "only", r#"{"go":true}"#).await;
        let described = settled(&emulator, case, &execution).await;

        if !row.caught {
            assert_eq!(
                (
                    described.get("status").and_then(Value::as_str),
                    described.get("error").and_then(Value::as_str),
                    described.get("cause").and_then(Value::as_str),
                ),
                (Some("FAILED"), Some(ITEM_ERROR), Some(ITEM_CAUSE)),
                "case {case:?}: expected the iteration's own failure to stand, got {described:?}"
            );
            continue;
        }
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the catcher to carry the execution on, got {described:?}"
        );
        let output: Value = described
            .get("output")
            .and_then(Value::as_str)
            .map(|text| serde_json::from_str(text).expect("the output is JSON"))
            .unwrap_or_else(|| panic!("case {case:?}: expected an output in {described:?}"));
        assert_eq!(
            output.get("caught"),
            Some(&json!({ "Error": ITEM_ERROR, "Cause": ITEM_CAUSE })),
            "case {case:?}: expected the error output the catcher placed, got {output:?}"
        );
    }
}

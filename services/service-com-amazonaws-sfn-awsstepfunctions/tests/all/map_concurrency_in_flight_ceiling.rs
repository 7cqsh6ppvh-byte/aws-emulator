// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for how many of an inline `Map` state's iterations are IN FLIGHT at
//! one instant, driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! RULE: the parallelism a `Map` state asks for is an upper bound and not a promise — the
//! service runs an inline state's iterations under a ceiling of its own ("concurrent
//! iterations may be limited. When this occurs, some iterations will not begin until
//! previous iterations have completed. The likelihood of this occurring increases when
//! your input array has more than 40 items"), so the iterations a RUNNING execution's
//! history shows as started and not yet ended plateau at the smaller of what the state
//! asked for and that ceiling, and the items past it begin as earlier ones end. The
//! documented default of `0` — "no limit on parallelism" — asks for every item at once
//! and is served the same way, so an unbounded `Map` fans out no wider than the service
//! itself does.
//!
//! The rows span what the rule generalises over: how many items the state iterates
//! (fewer than the ceiling, one under it, the ceiling itself, one past it, far past it),
//! the FORM the parallelism is asked for in (no `MaxConcurrency` member at all, the
//! documented no-limit default, a figure below the ceiling, a figure above it), and
//! whether the item count divides evenly into what is admitted.
//!
//! In-flight iterations are read exactly as a client reads them, off
//! `GetExecutionHistory`: `MapIterationStarted` less
//! `MapIterationSucceeded`/`MapIterationFailed`/`MapIterationAborted`, looked at again
//! until two readings agree.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`,
//! `settled_execution`, `string`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` picks this file up, so each is reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, describe_execution, settled_execution, start_execution, string, Emulator,
    SETTLE_POLL,
};

/// How many iterations of ONE inline `Map` state the service has in flight at a time,
/// whatever parallelism the state asks for.
///
/// DOCUMENTED figure, written out here rather than read off the implementation: a `Map`
/// state's "concurrent iterations may be limited. When this occurs, some iterations will
/// not begin until previous iterations have completed. The likelihood of this occurring
/// increases when your input array has more than 40 items."
const IN_FLIGHT_CEILING: usize = 40;

/// The event an inline `Map` records for each iteration it STARTS.
const ITERATION_STARTED: &str = "MapIterationStarted";

/// And the events one of its iterations can END on, under any outcome.
const ITERATION_ENDED: [&str; 3] = [
    "MapIterationSucceeded",
    "MapIterationFailed",
    "MapIterationAborted",
];

/// How long each iteration of the holding definition waits in its own `Wait` state.
///
/// Far longer than any reading below takes, so an execution that is read while it runs
/// has none of its iterations ended and none of the items past the ceiling started yet:
/// the figure a reading sees is the plateau itself. Nothing sleeps for it — the walk
/// carries a logical clock — so a generous span costs the test nothing.
const HOLD_SECONDS: u64 = 3_600;

/// How long a reading waits for two in-flight counts in a row to agree, and how long it
/// waits between looks.
///
/// The wait is for that CONDITION rather than for a span, so the deadline is generous and
/// a host that answers quickly spends none of it.
const PLATEAU_DEADLINE: Duration = Duration::from_secs(60);

/// How many pages of one execution's history a reading will walk before it gives up: the
/// histories below are a few hundred events, so a longer walk means the token stopped
/// advancing rather than a longer history.
const MAX_HISTORY_PAGES: usize = 100;

/// A state machine whose one inline `Map` iterates `$.items` with `processor` as its
/// `ItemProcessor` state list, asking for `concurrency` of parallelism — and carrying no
/// `MaxConcurrency` member at all when it names none.
fn definition(concurrency: Option<i64>, processor: Value) -> String {
    let mut state = json!({
        "Type": "Map",
        "ItemsPath": "$.items",
        "ItemProcessor": {
            "ProcessorConfig": { "Mode": "INLINE" },
            "StartAt": "Each",
            "States": { "Each": processor },
        },
        "End": true,
    });
    if let Some(concurrency) = concurrency {
        state["MaxConcurrency"] = json!(concurrency);
    }
    json!({ "StartAt": "Fan", "States": { "Fan": state } }).to_string()
}

/// A processor whose single state holds the iteration for [`HOLD_SECONDS`].
fn holding() -> Value {
    json!({ "Type": "Wait", "Seconds": HOLD_SECONDS, "End": true })
}

/// A processor whose single state passes the item straight through, so every iteration
/// ends at once and the state's result is the item list itself.
fn passing() -> Value {
    json!({ "Type": "Pass", "End": true })
}

/// An execution input of `items` items, each its own position.
fn items_input(items: usize) -> String {
    json!({ "items": (0..items).collect::<Vec<usize>>() }).to_string()
}

/// Every event of `execution`'s history, following `nextToken` to the end.
async fn whole_history(emulator: &Emulator, case: &str, execution: &str) -> Vec<Value> {
    let mut events: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..MAX_HISTORY_PAGES {
        let mut request = json!({ "executionArn": execution, "maxResults": 1000 });
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let answered = emulator.ok("GetExecutionHistory", &request).await;
        let page = answered
            .get("events")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected an events list in {answered:?}"))
            .clone();
        events.extend(page);
        token = answered
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return events;
        }
    }
    panic!("case {case:?}: expected the history of {execution} to end within {MAX_HISTORY_PAGES} pages")
}

/// How many events of `events` carry one of `wanted` types.
fn counted(events: &[Value], wanted: &[&str]) -> usize {
    events
        .iter()
        .filter(|event| {
            event
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|found| wanted.contains(&found))
        })
        .count()
}

/// How many of `execution`'s `Map` iterations its history shows as RUNNING: the ones it
/// started, less the ones it has shown as ended.
async fn in_flight(emulator: &Emulator, case: &str, execution: &str) -> usize {
    let events = whole_history(emulator, case, execution).await;
    counted(&events, &[ITERATION_STARTED]).saturating_sub(counted(&events, &ITERATION_ENDED))
}

/// The in-flight count of `execution` once two readings in a row agree on a positive
/// figure, which is the plateau the fan-out reached.
///
/// Panics naming `case` when [`PLATEAU_DEADLINE`] passes with no two readings agreeing.
/// The sleep between looks is `std::thread::sleep` for the reason
/// `state_machine_lifecycle::PAST_THE_EXECUTION_DELAY` records: the workspace's `tokio`
/// carries no `time` feature.
async fn plateau(emulator: &Emulator, case: &str, execution: &str) -> usize {
    let began = Instant::now();
    let mut last: Option<usize> = None;
    loop {
        let read = in_flight(emulator, case, execution).await;
        if read > 0 && last == Some(read) {
            return read;
        }
        assert!(
            began.elapsed() < PLATEAU_DEADLINE,
            "case {case:?}: expected two readings of the iterations in flight to agree, last \
             read {read} after {last:?}"
        );
        last = Some(read);
        std::thread::sleep(SETTLE_POLL);
    }
}

/// One row: how many items the state iterates, the parallelism it asks for, and the
/// in-flight count its iterations must plateau at.
struct Row {
    case: &'static str,
    items: usize,
    concurrency: Option<i64>,
    plateau: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "fewer items than the ceiling under the documented no-limit default",
            items: 10,
            concurrency: Some(0),
            plateau: 10,
        },
        Row {
            case: "fewer items than the ceiling with no MaxConcurrency member at all",
            items: 7,
            concurrency: None,
            plateau: 7,
        },
        Row {
            case: "one item under the ceiling, unbounded",
            items: IN_FLIGHT_CEILING - 1,
            concurrency: Some(0),
            plateau: IN_FLIGHT_CEILING - 1,
        },
        Row {
            case: "exactly as many items as the ceiling, unbounded",
            items: IN_FLIGHT_CEILING,
            concurrency: Some(0),
            plateau: IN_FLIGHT_CEILING,
        },
        Row {
            case: "one item past the ceiling, unbounded",
            items: IN_FLIGHT_CEILING + 1,
            concurrency: Some(0),
            plateau: IN_FLIGHT_CEILING,
        },
        Row {
            case: "far more items than the ceiling, unbounded",
            items: 150,
            concurrency: Some(0),
            plateau: IN_FLIGHT_CEILING,
        },
        Row {
            case: "far more items than the ceiling with no MaxConcurrency member at all",
            items: 150,
            concurrency: None,
            plateau: IN_FLIGHT_CEILING,
        },
        Row {
            case: "a declared limit below the ceiling, which is the tighter bound",
            items: 90,
            concurrency: Some(3),
            plateau: 3,
        },
        Row {
            case: "a declared limit the items do not divide evenly into",
            items: 11,
            concurrency: Some(4),
            plateau: 4,
        },
        Row {
            case: "a declared limit above the ceiling, which the ceiling bounds",
            items: 150,
            concurrency: Some(1_000),
            plateau: IN_FLIGHT_CEILING,
        },
    ]
}

/// The iterations of an inline `Map` in flight at one instant plateau at the smaller of
/// the parallelism the state asked for and the ceiling the service runs it under.
#[tokio::test]
async fn an_inline_maps_iterations_in_flight_plateau_at_the_services_ceiling() {
    let emulator = Emulator::new();
    let rows = rows();
    let mut started = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("in-flight-{index}"),
            &definition(row.concurrency, holding()),
        )
        .await;
        started.push(start_execution(&emulator, &machine, "only", &items_input(row.items)).await);
    }

    for (row, execution) in rows.iter().zip(&started) {
        let case = row.case;
        // The plateau is of a RUNNING execution: its iterations are holding, so nothing
        // has ended and the figure is the fan-out itself.
        let described = describe_execution(&emulator, execution).await;
        assert_eq!(
            string(&described, "status"),
            "RUNNING",
            "case {case:?}: expected the holding execution to still be running, got {described:?}"
        );
        let read = plateau(&emulator, case, execution).await;
        assert_eq!(
            read, row.plateau,
            "case {case:?}: {} items asking for {:?} parallelism must plateau at {} iterations \
             in flight, got {read}",
            row.items, row.concurrency, row.plateau
        );
        // And nothing of the plateau is an iteration that already ended: every one of
        // them is really in flight.
        let events = whole_history(&emulator, case, execution).await;
        let ended = counted(&events, &ITERATION_ENDED);
        assert_eq!(
            ended, 0,
            "case {case:?}: expected no iteration of a holding Map to have ended, got {ended}"
        );
    }

    // And the executions are stopped, as a caller that measured the fan-out cleans up:
    // each one reports a terminal status afterwards.
    for (row, execution) in rows.iter().zip(&started) {
        let case = row.case;
        emulator
            .ok("StopExecution", &json!({ "executionArn": execution }))
            .await;
        let described = settled_execution(&emulator, case, execution).await;
        assert_eq!(
            string(&described, "status"),
            "ABORTED",
            "case {case:?}: expected the stopped execution to be ABORTED, got {described:?}"
        );
    }
}

/// And the ceiling bounds only what runs TOGETHER: the items past it are started as
/// earlier iterations end, so every item of an unbounded `Map` still runs and the state's
/// result carries one entry per item in item order.
#[tokio::test]
async fn every_item_past_the_ceiling_still_runs() {
    // (case, items, the parallelism asked for) — each well past the ceiling.
    let rows: [(&str, usize, Option<i64>); 3] = [
        ("an evenly divisible count of items", IN_FLIGHT_CEILING * 3, Some(0)),
        ("a count that leaves a short last admission", 150, Some(0)),
        ("no MaxConcurrency member at all", 101, None),
    ];

    let emulator = Emulator::new();
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_, items, concurrency)) in rows.iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("every-item-{index}"),
            &definition(*concurrency, passing()),
        )
        .await;
        started.push(start_execution(&emulator, &machine, "only", &items_input(*items)).await);
    }

    for ((case, items, _), execution) in rows.iter().zip(started) {
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            string(&described, "status"),
            "SUCCEEDED",
            "case {case:?}: expected every item to have run, got {described:?}"
        );
        let output: Value = serde_json::from_str(&string(&described, "output"))
            .unwrap_or_else(|_| panic!("case {case:?}: expected JSON output in {described:?}"));
        assert_eq!(
            output,
            json!((0..*items).collect::<Vec<usize>>()),
            "case {case:?}: expected one result per item in item order, got {output}"
        );
        // One started and one succeeded event per item, however many were admitted at a
        // time.
        let events = whole_history(&emulator, case, &execution).await;
        let started_events = counted(&events, &[ITERATION_STARTED]);
        let ended_events = counted(&events, &ITERATION_ENDED);
        assert_eq!(
            (started_events, ended_events),
            (*items, *items),
            "case {case:?}: expected {items} iterations started and {items} ended, got \
             {started_events} and {ended_events}"
        );
    }
}

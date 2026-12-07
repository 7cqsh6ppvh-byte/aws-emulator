// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the TEARDOWN a failing unit of concurrent work triggers, driven
//! over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! RULE: when a `Map` iteration or a `Parallel` branch fails, the states that unit list
//! left IN FLIGHT are reported aborted — each by the event `HistoryEventType` models for
//! its kind (`WaitStateAborted`, `TaskStateAborted`, `MapStateAborted`,
//! `ParallelStateAborted` and no others, so a state of a kind it models none for records
//! nothing) — and a state whose own field expression could not be evaluated is one of
//! them: it was entered to do work that expression was to build, recorded no outcome of
//! its own, and so was still running when the teardown reached it. The teardown is
//! recorded WHERE it happened, so the history's ids run from the diagnosis outwards: the
//! evaluation that failed, the iteration it failed in, what that iteration was still
//! doing, and only then the states enclosing it reporting their own failure.
//!
//! The rows differ along what the rule generalises over: WHICH field misevaluates
//! (`Arguments`, a `TimeoutSeconds`, a `Wait`'s `Seconds`, a `Pass`'s `Output`), the KIND
//! of state it leaves in flight (a `Task`, a `Wait`, and a `Pass`, for which the model
//! declares no aborted event), and HOW DEEP the failing state sits (inside an inline
//! `Map`, inside a `Map` inside a `Parallel` branch, and inside a `Parallel` branch
//! directly).
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`) is
//! the one `state_machine_lifecycle` builds, the history reader is
//! `execution_history`'s and the activity helpers are `activity_tasks`'; `tests/all/main.rs`
//! picks every suite of this target up, so each is reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::activity_tasks::{claimed, create_activity};
use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, Emulator,
};

/// How long a poll waits for the outcome the clock owes before giving up.
///
/// Generous: what the loop waits for is the CONDITION, so no row turns on how fast this
/// host runs.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long one poll pauses between two looks.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The error the language names a JSONata expression that misevaluated with
/// ("States.QueryEvaluationError — the JSONata expression evaluation failed").
const QUERY_EVALUATION_ERROR: &str = "States.QueryEvaluationError";

/// An expression that is evaluated and THROWS: casting text that is not a number.
const THROWING_EXPRESSION: &str = "{% $number('not-a-number') %}";

/// A `Resource` naming an AWS SDK integration, so the row's `Task` state is one whose
/// work would have been a call the field being misevaluated was to build.
const SDK_RESOURCE: &str = "arn:aws:states:::aws-sdk:sts:getCallerIdentity";

/// The events a teardown writes, as `HistoryEventType` models them
/// (`smithy_query(query="shape",shape="HistoryEventType")`).
const TASK_STATE_ABORTED: &str = "TaskStateAborted";
const WAIT_STATE_ABORTED: &str = "WaitStateAborted";
const EVALUATION_FAILED: &str = "EvaluationFailed";
const MAP_ITERATION_FAILED: &str = "MapIterationFailed";
const MAP_STATE_FAILED: &str = "MapStateFailed";
const PARALLEL_STATE_FAILED: &str = "ParallelStateFailed";
const EXECUTION_FAILED: &str = "ExecutionFailed";
const ACTIVITY_SCHEDULED: &str = "ActivityScheduled";
const ACTIVITY_STARTED: &str = "ActivityStarted";

/// The suffix of every `<Type>StateAborted` event's type, which is what makes the set of
/// them readable off a history.
const STATE_ABORTED_SUFFIX: &str = "StateAborted";

/// One `Map` state over a single item, running `processor` for it.
fn inline_map(processor: Value) -> Value {
    json!({
        "Type": "Map",
        "Items": [1],
        "ItemProcessor": processor,
        "End": true,
    })
}

/// A one-state processor: the state `name`, declared as `state`.
fn one_state(name: &str, state: Value) -> Value {
    json!({ "StartAt": name, "States": { name: state } })
}

/// A whole JSONata state machine whose one top-level state is `state`, named `name`.
fn machine(name: &str, state: Value) -> String {
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": name,
        "States": { name: state },
    })
    .to_string()
}

/// The `Task` state a row misevaluates a field of: the field `member`, written as the
/// expression that throws.
fn bad_task(member: &str) -> Value {
    let mut state = json!({ "Type": "Task", "Resource": SDK_RESOURCE, "End": true });
    state
        .as_object_mut()
        .expect("the state is an object")
        .insert(member.to_string(), json!(THROWING_EXPRESSION));
    state
}

/// One row: the machine it runs, the aborted event the teardown must write and the first
/// occurrences the history's ids must run in.
struct Row {
    case: &'static str,
    definition: String,
    /// The event the state left in flight records, and `None` for a row whose state is of
    /// a kind `HistoryEventType` models no aborted event for.
    aborted: Option<&'static str>,
    /// The name of the state left in flight, which the history must never report as
    /// LEFT: a state the teardown stopped did not finish its turn.
    in_flight: &'static str,
    /// The events whose FIRST occurrences the id-ordered history must run in this order.
    chain: &'static [&'static str],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a Task's Arguments misevaluates inside an inline Map",
            definition: machine("Each", inline_map(one_state("BadTask", bad_task("Arguments")))),
            aborted: Some(TASK_STATE_ABORTED),
            in_flight: "BadTask",
            chain: &[
                EVALUATION_FAILED,
                MAP_ITERATION_FAILED,
                TASK_STATE_ABORTED,
                MAP_STATE_FAILED,
                EXECUTION_FAILED,
            ],
        },
        Row {
            case: "a Task's TimeoutSeconds misevaluates inside a Map inside a Parallel branch",
            definition: machine(
                "Fan",
                json!({
                    "Type": "Parallel",
                    "Branches": [one_state(
                        "Each",
                        inline_map(one_state("BadTask", bad_task("TimeoutSeconds"))),
                    )],
                    "End": true,
                }),
            ),
            aborted: Some(TASK_STATE_ABORTED),
            in_flight: "BadTask",
            chain: &[
                EVALUATION_FAILED,
                MAP_ITERATION_FAILED,
                TASK_STATE_ABORTED,
                MAP_STATE_FAILED,
                PARALLEL_STATE_FAILED,
                EXECUTION_FAILED,
            ],
        },
        Row {
            case: "a Task's Arguments misevaluates in a Parallel branch, with no Map around it",
            definition: machine(
                "Fan",
                json!({
                    "Type": "Parallel",
                    "Branches": [one_state("BadTask", bad_task("Arguments"))],
                    "End": true,
                }),
            ),
            aborted: Some(TASK_STATE_ABORTED),
            in_flight: "BadTask",
            chain: &[
                EVALUATION_FAILED,
                TASK_STATE_ABORTED,
                PARALLEL_STATE_FAILED,
                EXECUTION_FAILED,
            ],
        },
        Row {
            case: "a Wait's Seconds misevaluates inside an inline Map",
            definition: machine(
                "Each",
                inline_map(one_state(
                    "BadWait",
                    json!({ "Type": "Wait", "Seconds": THROWING_EXPRESSION, "End": true }),
                )),
            ),
            aborted: Some(WAIT_STATE_ABORTED),
            in_flight: "BadWait",
            chain: &[
                EVALUATION_FAILED,
                MAP_ITERATION_FAILED,
                WAIT_STATE_ABORTED,
                MAP_STATE_FAILED,
                EXECUTION_FAILED,
            ],
        },
        Row {
            case: "a Pass's Output misevaluates inside an inline Map, a kind with no aborted event",
            definition: machine(
                "Each",
                inline_map(one_state(
                    "BadPass",
                    json!({ "Type": "Pass", "Output": THROWING_EXPRESSION, "End": true }),
                )),
            ),
            aborted: None,
            in_flight: "BadPass",
            chain: &[
                EVALUATION_FAILED,
                MAP_ITERATION_FAILED,
                MAP_STATE_FAILED,
                EXECUTION_FAILED,
            ],
        },
    ]
}

/// Describe `execution` until it reports a terminal status, and answer what it then said.
async fn settled(emulator: &Emulator, case: &str, execution: &str) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let described = describe_execution(emulator, execution).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {execution} to reach an outcome, got {described:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The types of the events an execution's history holds, in the order their ids run.
fn event_types(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| event.get("type").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// How many events of `types` are of the type `kind`.
fn count(types: &[String], kind: &str) -> usize {
    types.iter().filter(|seen| *seen == kind).count()
}

/// Assert that the FIRST occurrence of each of `chain` is present and that they run in
/// the order `chain` lists them.
fn runs_in_order(types: &[String], chain: &[&str], case: &str) {
    let found: Vec<usize> = chain
        .iter()
        .map(|kind| {
            types
                .iter()
                .position(|seen| seen == kind)
                .unwrap_or_else(|| panic!("case {case:?}: expected a {kind} event, got {types:?}"))
        })
        .collect();
    assert!(
        found.windows(2).all(|pair| pair[0] < pair[1]),
        "case {case:?}: expected {chain:?} in that order, got {types:?} (at {found:?})"
    );
}

/// Assert that `events` are ONE unbroken series: numbered from 1, each naming the one
/// before it.
fn numbered_unbroken(events: &[Value], case: &str) {
    let ids: Vec<i64> = events
        .iter()
        .filter_map(|event| event.get("id").and_then(Value::as_i64))
        .collect();
    let expected: Vec<i64> = (1..=i64::try_from(events.len()).unwrap_or(0)).collect();
    assert_eq!(
        ids, expected,
        "case {case:?}: expected one unbroken series of event ids, got {ids:?}"
    );
    for pair in events.windows(2) {
        let [before, after] = pair else { continue };
        // An `ExecutionStarted` is no predecessor: the event after it reports the sentinel
        // the service reports for "no previous event".
        if before.get("type").and_then(Value::as_str) == Some("ExecutionStarted") {
            continue;
        }
        assert_eq!(
            after.get("previousEventId").and_then(Value::as_i64),
            before.get("id").and_then(Value::as_i64),
            "case {case:?}: expected {after:?} to name {before:?} as its predecessor"
        );
    }
}

/// Whether `events` reports the state `name` as LEFT.
fn left(events: &[Value], name: &str) -> bool {
    events.iter().any(|event| {
        event
            .get("stateExitedEventDetails")
            .and_then(|details| details.get("name"))
            .and_then(Value::as_str)
            == Some(name)
    })
}

/// The state a field misevaluation left in flight is reported ABORTED by the teardown of
/// the concurrent work around it, before the states enclosing it report their failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_teardown_reports_the_state_whose_field_misevaluated_as_aborted() {
    let emulator = Emulator::new();
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("teardown-{index}");
        let machine = create_machine(&emulator, &name, &row.definition).await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;
        let ended = settled(&emulator, case, &execution).await;
        assert_eq!(
            (
                ended.get("status").and_then(Value::as_str),
                ended.get("error").and_then(Value::as_str),
            ),
            (Some("FAILED"), Some(QUERY_EVALUATION_ERROR)),
            "case {case:?}: expected the expression's own failure, got {ended:?}"
        );

        let events = history(&emulator, &execution, json!({})).await;
        let types = event_types(&events);
        numbered_unbroken(&events, case);
        runs_in_order(&types, row.chain, case);

        // The state the failure left in flight records the aborted event of ITS kind,
        // once — and nothing at all where the model declares none for that kind.
        let aborted: Vec<&String> = types
            .iter()
            .filter(|kind| kind.ends_with(STATE_ABORTED_SUFFIX))
            .collect();
        match row.aborted {
            Some(expected) => assert_eq!(
                (count(&types, expected), aborted.len()),
                (1, 1),
                "case {case:?}: expected exactly one {expected} and no other aborted event, got \
                 {types:?}"
            ),
            None => assert!(
                aborted.is_empty(),
                "case {case:?}: expected no aborted event for a kind the model declares none for, \
                 got {aborted:?} in {types:?}"
            ),
        }
        // And it is never reported as LEFT: a state the teardown stopped did not finish
        // the turn it was entered for.
        assert!(
            !left(&events, row.in_flight),
            "case {case:?}: expected {:?} never to be left, got {types:?}",
            row.in_flight
        );
    }
}

/// The branch a sibling's hand-over sits in, and the one that fails two containers deep:
/// a `Map` whose iteration waits `waited` seconds and then misevaluates a `Task`'s
/// `Arguments`.
fn failing_map_branch(waited: u64) -> Value {
    json!({
        "StartAt": "Each",
        "States": {
            "Each": inline_map(json!({
                "StartAt": "Hold",
                "States": {
                    "Hold": { "Type": "Wait", "Seconds": waited, "Next": "BadTask" },
                    "BadTask": bad_task("Arguments"),
                },
            })),
        },
    })
}

/// The definition the recorded shape runs: a `Parallel` over the branch that hands work
/// to a worker and the branch that fails two containers deep.
fn handover_definition(activity: &str, waited: u64, handing_over_first: bool) -> String {
    let handing_over = json!({
        "StartAt": "Hand",
        "States": { "Hand": { "Type": "Task", "Resource": activity, "End": true } },
    });
    let failing = failing_map_branch(waited);
    let branches = match handing_over_first {
        true => vec![handing_over, failing],
        false => vec![failing, handing_over],
    };
    machine(
        "Fan",
        json!({ "Type": "Parallel", "Branches": branches, "End": true }),
    )
}

/// A failure two containers deep, beside a branch holding a CLAIMED activity task, writes
/// one history whose ids run in the order the events happened: the hand-over is scheduled
/// before it is started, both tasks in flight are reported aborted, and the teardown
/// precedes the states enclosing the failure reporting their own failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_two_containers_deep_aborts_both_tasks_in_flight_in_id_order() {
    let emulator = Emulator::new();
    // The rows differ along where the hand-over is listed and how long the failing
    // iteration waits before it misevaluates, so neither the order the branches are
    // walked in nor the instant the failure falls due decides the history's order.
    for (index, (waited, handing_over_first)) in [(1, false), (2, true)].into_iter().enumerate() {
        let case = format!("branch {index}: waits {waited}s, hand-over first {handing_over_first}");
        let case = case.as_str();
        let name = format!("handover-teardown-{index}");
        let activity = create_activity(&emulator, &name).await;
        let definition = handover_definition(&activity, waited, handing_over_first);
        let machine = create_machine(&emulator, &name, &definition).await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;

        // The hand-over really was made: a worker claims the task the branch scheduled,
        // which is what puts that task in flight when the failure reaches it.
        let (_token, input) = claimed(&emulator, case, &activity, None).await;
        assert_eq!(
            input,
            json!({}),
            "case {case:?}: expected the state's effective input on the task, got {input:?}"
        );

        let ended = settled(&emulator, case, &execution).await;
        assert_eq!(
            (
                ended.get("status").and_then(Value::as_str),
                ended.get("error").and_then(Value::as_str),
            ),
            (Some("FAILED"), Some(QUERY_EVALUATION_ERROR)),
            "case {case:?}: expected the expression's own failure, got {ended:?}"
        );

        let events = history(&emulator, &execution, json!({})).await;
        let types = event_types(&events);
        numbered_unbroken(&events, case);
        // The chain climbs from the evaluation that failed to the execution's own
        // outcome, with what was still in flight torn down on the way.
        runs_in_order(
            &types,
            &[
                EVALUATION_FAILED,
                MAP_ITERATION_FAILED,
                TASK_STATE_ABORTED,
                MAP_STATE_FAILED,
                PARALLEL_STATE_FAILED,
                EXECUTION_FAILED,
            ],
            case,
        );
        // BOTH tasks in flight are reported aborted: the one whose own field could not be
        // evaluated, and the one a worker was holding.
        assert_eq!(
            count(&types, TASK_STATE_ABORTED),
            2,
            "case {case:?}: expected the failing Task and the claimed one to be aborted, got \
             {types:?}"
        );
        // The hand-over's own events are in the order they happened: a task is scheduled
        // before a worker is handed it.
        assert_eq!(
            (
                count(&types, ACTIVITY_SCHEDULED),
                count(&types, ACTIVITY_STARTED)
            ),
            (1, 1),
            "case {case:?}: expected the hand-over scheduled and started once each, got {types:?}"
        );
        runs_in_order(&types, &[ACTIVITY_SCHEDULED, ACTIVITY_STARTED], case);
    }
}

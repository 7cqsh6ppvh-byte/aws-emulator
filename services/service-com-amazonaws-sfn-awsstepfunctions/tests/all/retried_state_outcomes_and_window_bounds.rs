// SPDX-License-Identifier: CC0-1.0

//! What a RETRIED state records, what each of its attempts is handed, the bound a
//! `Task`'s own window is held to, and what a failing `Parallel` branch stops.
//!
//! The rules under test, each driven end to end over this service's own wire protocol:
//!
//! 1. a compound state (`Parallel`, `Map`) whose `Retry` re-runs it records the STATE's
//!    failure ONCE — after the last attempt that `Retry` made — while every attempt
//!    records its own `<Type>StateStarted`: the history reports the failures that
//!    happened and not one per attempt;
//! 2. every attempt at a `Task` state re-evaluates that state's own members against the
//!    state's input, so an attempt-dependent payload (`$$.State.RetryCount`) differs
//!    between attempts — for an ACTIVITY task as much as for one whose work is a call,
//!    because an attempt is the state being run again;
//! 3. a window the language documents as a whole number of seconds (`TimeoutSeconds`,
//!    `HeartbeatSeconds`) is bounded at BOTH ends: a figure the definition STATES
//!    outside that range is refused where it is submitted, and one a `*Path` form
//!    resolves as the state runs fails that state rather than leaving the execution
//!    waiting at a window nothing could close;
//! 4. a `Parallel` branch that fails stops its siblings WITH the concurrent work nested
//!    inside them: every iteration of a sibling `Map` that was in flight records its own
//!    `MapIterationAborted` beside the aborted event of the state it was inside, and
//!    those events are recorded after the failure that stopped them.
//!
//! The harness is the one `state_machine_lifecycle` builds, the whole-history reader is
//! `execution_history`'s and the activity helpers are `activity_tasks`'; `tests/all.rs`
//! is this binary's crate root, so each is reached through `crate::<suite>`.

use serde_json::{json, Value};

use crate::activity_tasks::{activity_arn, create_activity, poll};
use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, error_code, settled_execution, start_execution, Emulator,
    ROLE_ARN, SETTLE_DEADLINE, SETTLE_POLL,
};

/// The largest a window the language documents as a whole number of seconds carries,
/// which is the published maximum of `TimeoutSeconds`, `HeartbeatSeconds` and a state
/// machine's own `TimeoutSeconds`.
const MAX_WINDOW_SECONDS: u64 = 99_999_999;

/// And the smallest: a window of no seconds at all admits no work.
const MIN_WINDOW_SECONDS: u64 = 1;

/// The error name the language reserves for a failure the interpreter itself raises,
/// which a field whose value the state could not use carries.
const RUNTIME_ERROR: &str = "States.Runtime";

/// The error a definition this service refuses is answered under.
const INVALID_DEFINITION: &str = "InvalidDefinition";

/// The `type` of each event, in the order the history answered them.
fn types(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("expected a type in {event:?}"))
                .to_string()
        })
        .collect()
}

/// How many events of `event_type` the history carries.
fn count(events: &[Value], event_type: &str) -> usize {
    types(events)
        .iter()
        .filter(|carried| *carried == event_type)
        .count()
}

/// Where the first event of `event_type` sits in the history; `None` for a type it
/// carries none of.
fn first(events: &[Value], event_type: &str) -> Option<usize> {
    types(events).iter().position(|carried| carried == event_type)
}

// ---------------------------------------------------------------------------
// Rule 1: a retried compound state fails once
// ---------------------------------------------------------------------------

/// One row: a definition whose compound state keeps failing under a `Retry`, and how
/// many starts and failures its history must carry.
struct Retried {
    case: &'static str,
    definition: Value,
    /// The state type's own `<Type>StateStarted`/`<Type>StateFailed`.
    started: &'static str,
    failed: &'static str,
    /// How many attempts the `Retry` makes, which is how many starts the state records.
    attempts: usize,
}

/// A branch, or a `Map` processor, of one `Fail` state.
fn failing() -> Value {
    json!({
        "StartAt": "Boom",
        "States": { "Boom": { "Type": "Fail", "Error": "Broke", "Cause": "on purpose" } },
    })
}

/// A retrier that answers for every error and makes `attempts` further attempts with no
/// interval between them.
fn retrier(attempts: usize) -> Value {
    json!([{ "ErrorEquals": ["States.ALL"], "MaxAttempts": attempts, "IntervalSeconds": 0 }])
}

/// A retried `Parallel` or `Map` state records ONE failure of its own, after the last
/// attempt its `Retry` made, however many attempts that is — while every attempt records
/// the start of its own work.
///
/// The rows differ along what the rule generalises over: the compound state TYPE
/// (`Parallel` and inline `Map`), the number of attempts the `Retry` makes (1, 2 and 4),
/// and whether a `Catch` takes the exhausted failure over or the execution ends on it.
#[tokio::test]
async fn a_retried_compound_state_records_one_failure_of_its_own() {
    let emulator = Emulator::new();
    let map_over = |extra: Value| {
        let Value::Object(extra) = extra else {
            panic!("the state members are an object")
        };
        let mut state = json!({
            "Type": "Map",
            "ItemsPath": "$.items",
            "ItemProcessor": failing(),
            "End": true,
        });
        let members = state.as_object_mut().expect("the state is an object");
        for (member, value) in extra {
            members.insert(member, value);
        }
        json!({ "StartAt": "Fan", "States": { "Fan": state } })
    };
    let parallel_over = |extra: Value| {
        let Value::Object(extra) = extra else {
            panic!("the state members are an object")
        };
        let mut state = json!({ "Type": "Parallel", "Branches": [failing()], "End": true });
        let members = state.as_object_mut().expect("the state is an object");
        for (member, value) in extra {
            members.insert(member, value);
        }
        json!({ "StartAt": "Fan", "States": { "Fan": state } })
    };

    let rows = vec![
        Retried {
            case: "a Parallel retried once",
            definition: parallel_over(json!({ "Retry": retrier(1) })),
            started: "ParallelStateStarted",
            failed: "ParallelStateFailed",
            attempts: 2,
        },
        Retried {
            case: "a Parallel retried four times into a catcher",
            definition: {
                let mut definition = parallel_over(json!({
                    "Retry": retrier(4),
                    "Catch": [{ "ErrorEquals": ["Broke"], "Next": "Report" }],
                    "Next": "Report",
                }));
                definition["States"]["Fan"]
                    .as_object_mut()
                    .expect("the state is an object")
                    .remove("End");
                definition["States"]["Report"] = json!({ "Type": "Pass", "End": true });
                definition
            },
            started: "ParallelStateStarted",
            failed: "ParallelStateFailed",
            attempts: 5,
        },
        Retried {
            case: "an inline Map retried twice",
            definition: map_over(json!({ "Retry": retrier(2) })),
            started: "MapStateStarted",
            failed: "MapStateFailed",
            attempts: 3,
        },
        Retried {
            case: "an inline Map retried once, one item at a time",
            definition: map_over(json!({ "Retry": retrier(1), "MaxConcurrency": 1 })),
            started: "MapStateStarted",
            failed: "MapStateFailed",
            attempts: 2,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Retried {
            case,
            definition,
            started,
            failed,
            attempts,
        } = row;
        let machine = create_machine(
            &emulator,
            &format!("retried-compound-{index}"),
            &definition.to_string(),
        )
        .await;
        let execution = start_execution(
            &emulator,
            &machine,
            "only",
            &json!({ "items": ["a", "b"] }).to_string(),
        )
        .await;
        settled_execution(&emulator, case, &execution).await;
        let events = history(&emulator, &execution, json!({})).await;
        assert_eq!(
            count(&events, started),
            attempts,
            "case {case:?}: expected {attempts} {started} events, got {:?}",
            types(&events)
        );
        assert_eq!(
            count(&events, failed),
            1,
            "case {case:?}: expected exactly one {failed}, got {:?}",
            types(&events)
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: every attempt is handed the document its own evaluation built
// ---------------------------------------------------------------------------

/// The task `activity_arn` has queued, polled for again until a worker is handed one or
/// the deadline passes: a retried attempt is scheduled for the instant its retrier's
/// interval reaches, so the wait is for the TASK and never for a span.
async fn claimed_eventually(emulator: &Emulator, case: &str, activity_arn: &str) -> (String, Value) {
    let deadline = ::tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let answered = poll(emulator, activity_arn, Some("w-1")).await;
        if let Some(token) = answered.get("taskToken").and_then(Value::as_str) {
            if !token.is_empty() {
                let input: Value = answered
                    .get("input")
                    .and_then(Value::as_str)
                    .map(|text| serde_json::from_str(text).expect("the input is JSON"))
                    .unwrap_or(Value::Null);
                return (token.to_string(), input);
            }
        }
        assert!(
            ::tokio::time::Instant::now() < deadline,
            "case {case:?}: expected a task of {activity_arn} to be handed out, last answer \
             {answered:?}"
        );
        ::tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// Each attempt at a `Task` state is handed the document that attempt's OWN evaluation
/// of the state's members built: the payload of an attempt that reads
/// `$$.State.RetryCount` differs between attempts, and an intrinsic inside it is run
/// again for each of them.
///
/// The rows differ along what the rule generalises over: how the payload depends on the
/// attempt (the count itself, an item the count picks out of the input, and a document
/// an intrinsic parses out of that item) and how many attempts the retrier makes.
#[tokio::test]
async fn every_attempt_at_a_task_is_handed_its_own_payload() {
    let emulator = Emulator::new();

    // (case, the state's Parameters, the inputs the attempts must be handed in order)
    let rows: Vec<(&str, Value, Vec<Value>)> = vec![
        (
            "the attempt count itself",
            json!({ "attempt.$": "$$.State.RetryCount" }),
            vec![json!({ "attempt": 0 }), json!({ "attempt": 1 })],
        ),
        (
            "an item the attempt count picks",
            json!({
                "size.$": "States.ArrayGetItem($.sizes, $$.State.RetryCount)",
                "attempt.$": "$$.State.RetryCount",
            }),
            vec![
                json!({ "size": "tiny", "attempt": 0 }),
                json!({ "size": "small", "attempt": 1 }),
            ],
        ),
        (
            "a document an intrinsic parses out of the item it picked",
            json!({
                "doc.$": "States.StringToJson(States.ArrayGetItem($.docs, $$.State.RetryCount))",
            }),
            vec![
                json!({ "doc": { "n": 1 } }),
                json!({ "doc": { "n": 2, "tag": "b" } }),
                json!({ "doc": { "n": 3 } }),
            ],
        ),
    ];

    for (index, (case, parameters, want)) in rows.into_iter().enumerate() {
        let name = format!("per-attempt-{index}");
        let activity = create_activity(&emulator, &name).await;
        let attempts = want.len() - 1;
        let definition = json!({
            "StartAt": "Work",
            "States": {
                "Work": {
                    "Type": "Task",
                    "Resource": activity,
                    "Parameters": parameters,
                    "Retry": [{
                        "ErrorEquals": ["WorkerSaidNo"],
                        "MaxAttempts": attempts,
                        "IntervalSeconds": 0,
                    }],
                    "End": true,
                },
            },
        });
        let machine = create_machine(&emulator, &name, &definition.to_string()).await;
        let execution = start_execution(
            &emulator,
            &machine,
            "only",
            &json!({
                "sizes": ["tiny", "small", "large"],
                "docs": ["{\"n\": 1}", "{\"n\": 2, \"tag\": \"b\"}", "{\"n\": 3}"],
            })
            .to_string(),
        )
        .await;
        let mut served: Vec<Value> = Vec::new();
        for _ in 0..want.len() {
            let (token, input) = claimed_eventually(&emulator, case, &activity).await;
            served.push(input);
            // Every attempt but the last is failed with the error the retrier names, so
            // the state makes the next one; the last closes the execution.
            emulator
                .ok(
                    "SendTaskFailure",
                    &json!({ "taskToken": token, "error": "WorkerSaidNo", "cause": "no" }),
                )
                .await;
        }
        assert_eq!(
            served, want,
            "case {case:?}: expected each attempt to be handed {want:?}, got {served:?}"
        );
        // And the activity really held one task per attempt: the execution ends on the
        // failure of the attempt no retrier answered for.
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected the exhausted retrier to fail the execution, got {described:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: a window is bounded at both ends
// ---------------------------------------------------------------------------

/// A figure the DEFINITION states in one of the language's window members is refused
/// where it is submitted when it lies outside the range the language documents, and
/// accepted on either published bound.
///
/// The rows differ along the member (`TimeoutSeconds` and `HeartbeatSeconds` of a `Task`
/// state, and a state machine's own `TimeoutSeconds`) and along the figure (each
/// published bound, and one past each of them).
#[tokio::test]
async fn a_stated_window_is_refused_outside_the_range_the_language_documents() {
    let emulator = Emulator::new();

    // (case, the member, the figure, whether the definition is accepted)
    let rows: Vec<(&str, &str, u64, bool)> = vec![
        ("the smallest window a Task may declare", "TimeoutSeconds", MIN_WINDOW_SECONDS, true),
        ("a Task window of no seconds at all", "TimeoutSeconds", 0, false),
        ("the largest window a Task may declare", "TimeoutSeconds", MAX_WINDOW_SECONDS, true),
        ("one past the largest", "TimeoutSeconds", MAX_WINDOW_SECONDS + 1, false),
        (
            "the largest heartbeat window",
            "HeartbeatSeconds",
            MAX_WINDOW_SECONDS,
            true,
        ),
        (
            "one past the largest heartbeat window",
            "HeartbeatSeconds",
            MAX_WINDOW_SECONDS + 1,
            false,
        ),
    ];

    for (index, (case, member, seconds, accepted)) in rows.into_iter().enumerate() {
        let activity = activity_arn("stated-window");
        let definition = json!({
            "StartAt": "Work",
            "States": {
                "Work": { "Type": "Task", "Resource": activity, member: seconds, "End": true },
            },
        });
        let (status, answered) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("stated-window-{index}"),
                    "definition": definition.to_string(),
                    "roleArn": ROLE_ARN,
                    "type": "STANDARD",
                }),
            )
            .await;
        match accepted {
            true => assert_eq!(
                status, 200,
                "case {case:?}: expected '{member}' of {seconds} to be accepted, got \
                 {status} {answered:?}"
            ),
            false => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected '{member}' of {seconds} to be refused, got \
                     {status} {answered:?}"
                );
                assert_eq!(
                    error_code(&answered),
                    INVALID_DEFINITION,
                    "case {case:?}: expected the definition refusal, got {answered:?}"
                );
            }
        }
    }

    // A state machine's own `TimeoutSeconds` is a window of the same kind, held to the
    // same range.
    for (case, seconds, accepted) in [
        ("the largest execution window", MAX_WINDOW_SECONDS, true),
        ("one past the largest execution window", MAX_WINDOW_SECONDS + 1, false),
    ] {
        let definition = json!({
            "StartAt": "Done",
            "TimeoutSeconds": seconds,
            "States": { "Done": { "Type": "Succeed" } },
        });
        let (status, answered) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("machine-window-{seconds}"),
                    "definition": definition.to_string(),
                    "roleArn": ROLE_ARN,
                    "type": "STANDARD",
                }),
            )
            .await;
        let expected = if accepted { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected} for a machine window of {seconds}, got \
             {status} {answered:?}"
        );
    }
}

/// A window a `*Path` form RESOLVES as the state runs is held to the same range: a
/// figure outside it fails the state that read it, naming the member the definition
/// wrote, rather than leaving the execution waiting at a window nothing could close —
/// and a figure inside it schedules the task.
///
/// The rows differ along the member (`TimeoutSecondsPath`, `HeartbeatSecondsPath`) and
/// along the figure the path resolves to (each published bound, and one past each).
#[tokio::test]
async fn a_resolved_window_outside_the_range_fails_the_state_that_read_it() {
    let emulator = Emulator::new();

    // (case, the member, the figure the path resolves to, whether the task is scheduled)
    let rows: Vec<(&str, &str, u64, bool)> = vec![
        ("the smallest resolved window", "TimeoutSecondsPath", MIN_WINDOW_SECONDS, true),
        ("a resolved window of no seconds", "TimeoutSecondsPath", 0, false),
        ("the largest resolved window", "TimeoutSecondsPath", MAX_WINDOW_SECONDS, true),
        (
            "one past the largest resolved window",
            "TimeoutSecondsPath",
            MAX_WINDOW_SECONDS + 1,
            false,
        ),
        (
            "one past the largest resolved heartbeat window",
            "HeartbeatSecondsPath",
            MAX_WINDOW_SECONDS + 1,
            false,
        ),
    ];

    for (index, (case, member, seconds, scheduled)) in rows.into_iter().enumerate() {
        let name = format!("resolved-window-{index}");
        let activity = create_activity(&emulator, &name).await;
        let definition = json!({
            "StartAt": "Dispatch",
            "States": {
                "Dispatch": {
                    "Type": "Task",
                    "Resource": activity,
                    member: "$.budget",
                    "End": true,
                },
            },
        });
        let machine = create_machine(&emulator, &name, &definition.to_string()).await;
        let execution = start_execution(
            &emulator,
            &machine,
            "only",
            &json!({ "budget": seconds }).to_string(),
        )
        .await;
        if scheduled {
            // The state read the window and handed its work over: the task is queued
            // under its activity and the execution is waiting at it.
            let (token, _) = claimed_eventually(&emulator, case, &activity).await;
            assert!(
                !token.is_empty(),
                "case {case:?}: expected the task of a window inside the range to be handed out"
            );
            let described = describe_execution(&emulator, &execution).await;
            assert_eq!(
                described.get("status").and_then(Value::as_str),
                Some("RUNNING"),
                "case {case:?}: expected the execution to be waiting at its task, got {described:?}"
            );
            continue;
        }
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected a window outside the range to fail the execution, got \
             {described:?}"
        );
        assert_eq!(
            described.get("error").and_then(Value::as_str),
            Some(RUNTIME_ERROR),
            "case {case:?}: expected {RUNTIME_ERROR}, got {described:?}"
        );
        let cause = described
            .get("cause")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            cause.contains(member) && cause.contains(&seconds.to_string()),
            "case {case:?}: expected the cause to name '{member}' and the value {seconds}, got \
             {cause:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4: a failing branch stops the concurrent work nested in its siblings
// ---------------------------------------------------------------------------

/// A `Parallel` branch that fails aborts a sibling `Map` WITH the iterations that were in
/// flight: each of them records its own `MapIterationAborted`, each state they were
/// inside records that type's own aborted event, and all of it is recorded after the
/// failure that stopped them.
///
/// The rows differ along how many iterations the sibling `Map` has in flight (two and
/// three) and along where the failing branch sits in the `Branches` array.
#[tokio::test]
async fn a_failing_branch_aborts_each_in_flight_iteration_of_a_sibling_map() {
    let emulator = Emulator::new();
    // The sibling branch: a `Map` whose every iteration parks in a `Wait` far longer than
    // this test runs, so an execution that reported an outcome at all is one whose state
    // did not wait for it.
    let waiting_map = json!({
        "StartAt": "Fan",
        "States": {
            "Fan": {
                "Type": "Map",
                "ItemProcessor": {
                    "StartAt": "Hold",
                    "States": {
                        "Hold": { "Type": "Wait", "Seconds": 600, "Next": "Done" },
                        "Done": { "Type": "Pass", "End": true },
                    },
                },
                "End": true,
            },
        },
    });
    let boom = json!({
        "StartAt": "Boom",
        "States": { "Boom": { "Type": "Fail", "Error": "Broke", "Cause": "on purpose" } },
    });

    // (case, the branches, the items the sibling Map is handed)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "the Map first, two iterations in flight",
            json!([waiting_map.clone(), boom.clone()]),
            json!(["a", "b"]),
        ),
        (
            "the failing branch first, three iterations in flight",
            json!([boom.clone(), waiting_map.clone()]),
            json!(["a", "b", "c"]),
        ),
    ];

    for (index, (case, branches, items)) in rows.into_iter().enumerate() {
        let iterations = items.as_array().expect("the items are an array").len();
        let definition = json!({
            "StartAt": "Fanout",
            "States": {
                "Fanout": {
                    "Type": "Parallel",
                    "Branches": branches,
                    "End": true,
                },
            },
        });
        let name = format!("sibling-abort-{index}");
        let machine = create_machine(&emulator, &name, &definition.to_string()).await;
        let execution =
            start_execution(&emulator, &machine, "only", &items.to_string()).await;
        let described = settled_execution(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("FAILED"),
            "case {case:?}: expected the failing branch to fail the state at the instant it \
             failed rather than waiting for the work it stopped, got {described:?}"
        );
        let events = history(&emulator, &execution, json!({})).await;
        let carried = types(&events);
        assert_eq!(
            (
                count(&events, "MapIterationAborted"),
                count(&events, "WaitStateAborted"),
                count(&events, "MapStateAborted"),
            ),
            (iterations, iterations, 1),
            "case {case:?}: expected every in-flight iteration and the state around it to be \
             aborted, got {carried:?}"
        );
        // Nothing the stop caught in flight is reported as having finished.
        assert_eq!(
            (
                count(&events, "WaitStateExited"),
                count(&events, "MapIterationSucceeded"),
            ),
            (0, 0),
            "case {case:?}: expected the stopped work to report no outcome of its own, got \
             {carried:?}"
        );
        // And the aborts are recorded AFTER the failure that stopped them, which is what
        // a reader follows the cancellation back to.
        let failed = first(&events, "FailStateEntered")
            .unwrap_or_else(|| panic!("case {case:?}: expected a FailStateEntered in {carried:?}"));
        let aborted = first(&events, "MapIterationAborted")
            .unwrap_or_else(|| panic!("case {case:?}: expected a MapIterationAborted"));
        assert!(
            failed < aborted,
            "case {case:?}: expected the aborts after the failure that caused them, got \
             {carried:?}"
        );
        assert_eq!(
            carried.last().map(String::as_str),
            Some("ExecutionFailed"),
            "case {case:?}: expected the history to end on ExecutionFailed, got {carried:?}"
        );
    }
}

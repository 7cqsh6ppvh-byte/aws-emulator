// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the instant a state reports itself ENTERED at, driven over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! ONE rule, asserted over a table: **the `State.EnteredTime` a definition reads for a
//! state is the instant the EXECUTION's own clock stands at when that state is entered —
//! the very instant the `<Type>StateEntered` event of the history carries for it, and the
//! instant the state's own current-time functions read — whether the state ran in the walk
//! that STARTED the execution or in one that CONTINUED it after a worker answered the task
//! it was suspended at.** An execution's clock is not this process's: every span a
//! definition asks for and every span the execution spent suspended is charged to it, so a
//! state reached after one of those spans is entered later than the execution started, and
//! the two readings of that instant — the context object a definition reads and the history
//! a caller reads — cannot disagree about it.
//!
//! The rows differ along what the rule generalises over: the query language the state reads
//! the context object in (JSONPath's `$$.State.EnteredTime` and JSONata's
//! `$states.context.State.EnteredTime`), and the walk the state ran in (one state before
//! the handed-over activity task, one after the worker's reply — the state whose entry
//! instant stands on the span the execution spent waiting). The JSONata row reads `$millis()`
//! in the same state as well, so the instant the context object reports and the instant the
//! language's clock reports are required to be one instant.
//!
//! No instant is written into a row: each one is read out of `GetExecutionHistory` and the
//! definition's own output, so the two readings of one execution cannot drift, and nothing
//! here asserts on how fast the host runs — the waits below are for the CONDITION (a task
//! to claim, an execution to leave `RUNNING`) under a generous deadline.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`,
//! `string`) is the one `state_machine_lifecycle` builds, the history reader is
//! `execution_history`'s and the activity helpers are `activity_tasks`'; `tests/all/main.rs`
//! picks this file up, so each is reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::activity_tasks::{claimed, create_activity};
use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, string, Emulator,
};

/// How often a condition is looked at again, and how long it is waited for at all. The
/// wait is for the CONDITION, so the deadline is generous and a host that gets there
/// quickly spends none of it.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(120);

/// The state the execution runs BEFORE the activity task, in the walk that starts it.
const BEFORE: &str = "Before";

/// The state the execution runs AFTER the worker's reply, in the walk that continues it.
const AFTER: &str = "After";

/// The event type a `Pass` state's entry is recorded under.
const PASS_ENTERED: &str = "PassStateEntered";

/// The record of `execution_arn` once it has left `RUNNING`, looked for again until it has
/// or [`DEADLINE`] passes.
async fn settled(emulator: &Emulator, case: &str, execution_arn: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = describe_execution(emulator, execution_arn).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the execution to settle, got {described:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The instant `rendered` names, in whole milliseconds since the Unix epoch: the
/// millisecond-precision ISO 8601 instant the Amazon States Language carries as text.
fn text_millis(case: &str, label: &str, rendered: &str) -> i64 {
    ::chrono::DateTime::parse_from_rfc3339(rendered)
        .unwrap_or_else(|why| {
            panic!("case {case:?}: expected {label} to be an instant, got {rendered:?}: {why}")
        })
        .timestamp_millis()
}

/// The instant the history event `event` carries, in whole milliseconds since the Unix
/// epoch: an `awsJson1_0` timestamp is epoch seconds with a fractional part.
fn event_millis(case: &str, event: &Value) -> i64 {
    let seconds = event
        .get("timestamp")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp on {event:?}"));
    (seconds * 1_000.0).round() as i64
}

/// The instant the history holds the ENTRY of the `Pass` state `name` at, in whole
/// milliseconds since the Unix epoch — the one entry such a state has.
fn entry_millis(case: &str, events: &[Value], name: &str) -> i64 {
    let entries: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(Value::as_str) == Some(PASS_ENTERED)
                && event
                    .get("stateEnteredEventDetails")
                    .and_then(|details| details.get("name"))
                    .and_then(Value::as_str)
                    == Some(name)
        })
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "case {case:?}: expected one entry of {name:?}, got {entries:?} in {events:?}"
    );
    event_millis(case, entries[0])
}

/// The two renderings are both held to the millisecond, and they are rendered by different
/// writers — a fixed-width ISO 8601 string and a number of seconds with a fraction — so the
/// pair is compared with the one millisecond of slack that leaves.
const MILLISECOND_SLACK: i64 = 1;

/// Assert the instant a definition READ for a state is the instant the history carries for
/// its entry.
fn assert_agrees(case: &str, state: &str, read: i64, recorded: i64) {
    assert!(
        (read - recorded).abs() <= MILLISECOND_SLACK,
        "case {case:?}: expected the State.EnteredTime {state:?} read ({read} ms) to be the \
         instant its {PASS_ENTERED} event carries ({recorded} ms)"
    );
}

/// The definition a row runs, in its own query language: a `Pass` state that records the
/// instant it was entered at, the activity `Task` the execution is suspended at, and a
/// second `Pass` state — reached only by the walk the worker's reply continues — that
/// records the same of itself.
///
/// The JSONata row records `$millis()` beside it, which is the language's own reading of
/// the instant the execution's clock stands at inside that state.
fn definition(language: &str, activity_arn: &str) -> String {
    match language {
        "JSONata" => json!({
            "QueryLanguage": "JSONata",
            "StartAt": BEFORE,
            "States": {
                BEFORE: {
                    "Type": "Pass",
                    "Output": "{% { 'before': $states.context.State.EnteredTime } %}",
                    "Next": "Work",
                },
                "Work": {
                    "Type": "Task",
                    "Resource": activity_arn,
                    "Output": "{% { 'before': $states.input.before } %}",
                    "Next": AFTER,
                },
                AFTER: {
                    "Type": "Pass",
                    "Output": "{% { 'before': $states.input.before, \
                                   'after': $states.context.State.EnteredTime, \
                                   'millis': $millis() } %}",
                    "End": true,
                },
            },
        })
        .to_string(),
        _ => json!({
            "StartAt": BEFORE,
            "States": {
                BEFORE: {
                    "Type": "Pass",
                    "Parameters": { "before.$": "$$.State.EnteredTime" },
                    "Next": "Work",
                },
                "Work": {
                    "Type": "Task",
                    "Resource": activity_arn,
                    "ResultPath": "$.work",
                    "Next": AFTER,
                },
                AFTER: {
                    "Type": "Pass",
                    "Parameters": {
                        "before.$": "$.before",
                        "after.$": "$$.State.EnteredTime",
                    },
                    "End": true,
                },
            },
        })
        .to_string(),
    }
}

/// RULE: the instant a state reads as its own `State.EnteredTime` is the instant its
/// `<Type>StateEntered` event carries, in the walk that starts the execution and in the one
/// that continues it alike — and the state's own clock functions read that same instant.
#[tokio::test]
async fn a_states_entered_time_is_the_instant_its_history_event_carries() {
    let emulator = Emulator::new();

    // (case, the query language the states read the context object in, whether the row
    //  reads the language's own clock beside it)
    let rows: [(&str, &str, bool); 2] = [
        ("JSONPath, which reads $$.State.EnteredTime", "JSONPath", false),
        (
            "JSONata, which reads $states.context.State.EnteredTime beside $millis()",
            "JSONata",
            true,
        ),
    ];

    for (index, (case, language, reads_the_clock)) in rows.into_iter().enumerate() {
        let activity = create_activity(&emulator, &format!("entered-time-{index}")).await;
        let machine = create_machine(
            &emulator,
            &format!("entered-time-{index}"),
            &definition(language, &activity),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;

        // The worker claims the task and answers it, which is what the execution's second
        // walk continues from: the state after it is entered on top of the span the
        // execution spent suspended.
        let (token, _input) = claimed(&emulator, case, &activity, Some("worker")).await;
        emulator
            .ok(
                "SendTaskSuccess",
                &json!({ "taskToken": token, "output": r#"{"done":true}"# }),
            )
            .await;

        let described = settled(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the run to succeed, got {described:?}"
        );
        let output: Value = serde_json::from_str(&string(&described, "output"))
            .unwrap_or_else(|why| panic!("case {case:?}: expected JSON output: {why}"));
        let events = history(&emulator, &execution, json!({})).await;

        for state in [BEFORE, AFTER] {
            let member = if state == BEFORE { "before" } else { "after" };
            let read = output
                .get(member)
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a {member} instant in {output:?}")
                });
            assert_agrees(
                case,
                state,
                text_millis(case, state, read),
                entry_millis(case, &events, state),
            );
        }

        if reads_the_clock {
            let millis = output
                .get("millis")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| panic!("case {case:?}: expected a millis in {output:?}"));
            let entered = entry_millis(case, &events, AFTER);
            assert!(
                (millis - entered).abs() <= MILLISECOND_SLACK,
                "case {case:?}: expected $millis() ({millis} ms) to read the instant the state \
                 it is evaluated in was entered at ({entered} ms)"
            );
        }
    }
}

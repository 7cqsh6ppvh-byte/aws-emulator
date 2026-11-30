// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the instant a state reached AFTER a `Wait` reports itself entered
//! at, driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes.
//!
//! ONE rule, asserted over a table: **the `State.EnteredTime` a definition reads for a
//! state is the instant the EXECUTION's own clock stood at when that state was entered —
//! the very instant the `<Type>StateEntered` event of its history carries for it — so two
//! states separated by a `Wait` report two instants at least that span apart, and an
//! instant the language's own clock takes inside a state is not earlier than that state's
//! entry.** A `Wait` state "delays the state machine from continuing for a specified
//! time", and the states after it are entered at the end of that span rather than at the
//! instant the execution started.
//!
//! The rows differ along what the rule generalises over: the query language the state
//! reads the context object in (JSONPath's `$$.State.EnteredTime` and JSONata's
//! `$states.context.State.EnteredTime`, which also reads `$millis()` beside it) and the
//! span the `Wait` holds the execution for.
//!
//! No instant is written into a row: each is read out of the definition's own output and
//! out of `GetExecutionHistory`, so the two readings of one execution cannot drift, and
//! nothing here asserts on how fast the host runs — the wait below is for the CONDITION
//! (the execution leaving `RUNNING`) under a generous deadline.
//!
//! `tests/all/entered_time_of_a_continued_state.rs` owns the same rule for the walk a
//! worker's reply continues; this file owns the walk the end of a `Wait` continues.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`,
//! `string`) is the one `state_machine_lifecycle` builds and the history reader is
//! `execution_history`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, string, Emulator,
};

/// How often the execution is looked at again, and how long it is waited for at all. The
/// wait is for the CONDITION, so the deadline is generous and a host that gets there
/// quickly spends none of it.
const POLL: Duration = Duration::from_millis(25);
/// See [`POLL`].
const DEADLINE: Duration = Duration::from_secs(120);

/// The state entered BEFORE the wait, and the one entered after it.
const FIRST: &str = "First";
const SECOND: &str = "Second";

/// The event type a `Pass` state's entry is recorded under.
const PASS_ENTERED: &str = "PassStateEntered";

/// The two renderings compared below are both held to the millisecond and written by
/// different writers — a fixed-width ISO 8601 string and a number of seconds with a
/// fraction — so the pair is compared with the one millisecond of slack that leaves.
const MILLISECOND_SLACK: i64 = 1;

/// The definition one row runs: a `Pass` state that records the instant it was entered
/// at, a `Wait` of `seconds`, and a second `Pass` — reached only once that span has run
/// out — that records the same of itself.
///
/// The JSONata row records `$millis()` beside it, which is the language's own reading of
/// the instant the execution's clock stands at inside that state.
fn definition(language: &str, seconds: u64) -> String {
    match language {
        "JSONata" => json!({
            "QueryLanguage": "JSONata",
            "StartAt": FIRST,
            "States": {
                FIRST: {
                    "Type": "Pass",
                    "Output": "{% { 'first': $states.context.State.EnteredTime } %}",
                    "Next": "Hold",
                },
                "Hold": { "Type": "Wait", "Seconds": seconds, "Next": SECOND },
                SECOND: {
                    "Type": "Pass",
                    "Output": "{% { 'first': $states.input.first, \
                                   'second': $states.context.State.EnteredTime, \
                                   'millis': $millis() } %}",
                    "End": true,
                },
            },
        })
        .to_string(),
        _ => json!({
            "StartAt": FIRST,
            "States": {
                FIRST: {
                    "Type": "Pass",
                    "Parameters": { "first.$": "$$.State.EnteredTime" },
                    "Next": "Hold",
                },
                "Hold": { "Type": "Wait", "Seconds": seconds, "Next": SECOND },
                SECOND: {
                    "Type": "Pass",
                    "Parameters": {
                        "first.$": "$.first",
                        "second.$": "$$.State.EnteredTime",
                    },
                    "End": true,
                },
            },
        })
        .to_string(),
    }
}

/// The record of `execution_arn` once it has left `RUNNING`, looked for again until it
/// has or [`DEADLINE`] passes.
///
/// The sleep between looks is the runtime's, not the thread's: the states after a `Wait`
/// are run by a task the service holds the span in, so a test that blocked the thread it
/// shares with that task would never see the continuation.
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
    let seconds = entries[0]
        .get("timestamp")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp on {:?}", entries[0]));
    (seconds * 1_000.0).round() as i64
}

/// RULE: each state's `State.EnteredTime` is the instant its own entry event carries, and
/// the `Wait` between the two states separates those two instants by at least its span.
#[tokio::test]
async fn a_state_after_a_wait_is_entered_at_the_end_of_that_wait() {
    let emulator = Emulator::new();

    // (case, the query language the states read the context object in, the span the
    //  `Wait` holds the execution for, whether the row reads the language's own clock)
    let rows: [(&str, &str, u64, bool); 3] = [
        ("JSONPath over a wait of one second", "JSONPath", 1, false),
        (
            "JSONata over a wait of one second, reading $millis() beside it",
            "JSONata",
            1,
            true,
        ),
        ("JSONPath over a wait of two seconds", "JSONPath", 2, false),
    ];

    for (index, (case, language, seconds, reads_the_clock)) in rows.into_iter().enumerate() {
        let machine = create_machine(
            &emulator,
            &format!("entered-after-a-wait-{index}"),
            &definition(language, seconds),
        )
        .await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;
        let described = settled(&emulator, case, &execution).await;
        assert_eq!(
            described.get("status").and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: expected the run to succeed, got {described:?}"
        );
        let output: Value = serde_json::from_str(&string(&described, "output"))
            .unwrap_or_else(|why| panic!("case {case:?}: expected JSON output: {why}"));
        let events = history(&emulator, &execution, json!({})).await;

        let mut read = Vec::new();
        for (state, member) in [(FIRST, "first"), (SECOND, "second")] {
            let rendered = output
                .get(member)
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a {member} instant in {output:?}")
                });
            let entered = text_millis(case, state, rendered);
            let recorded = entry_millis(case, &events, state);
            assert!(
                (entered - recorded).abs() <= MILLISECOND_SLACK,
                "case {case:?}: expected the State.EnteredTime {state:?} read ({entered} ms) to \
                 be the instant its {PASS_ENTERED} event carries ({recorded} ms)"
            );
            read.push(entered);
        }

        let held = i64::try_from(seconds * 1_000).expect("the span fits");
        assert!(
            read[1] - read[0] >= held,
            "case {case:?}: expected the state after the wait to be entered at least {held} ms \
             after the one before it, got {} ms and {} ms",
            read[0],
            read[1]
        );

        if reads_the_clock {
            let millis = output
                .get("millis")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| panic!("case {case:?}: expected a millis in {output:?}"));
            assert!(
                (millis - read[1]).abs() <= MILLISECOND_SLACK,
                "case {case:?}: expected $millis() ({millis} ms) to read the instant the state it \
                 is evaluated in was entered at ({} ms)",
                read[1]
            );
        }
    }
}

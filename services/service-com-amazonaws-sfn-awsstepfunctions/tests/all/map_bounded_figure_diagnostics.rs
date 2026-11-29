// SPDX-License-Identifier: CC0-1.0

//! How the Amazon States Language's numeric BOUNDS are stated in an `InvalidDefinition`
//! diagnostic, over the whole catalogue of bounded figures at once, driven over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: a figure written outside the range the language documents for it
//! is one `SCHEMA_VALIDATION_FAILED` error located at the figure itself, and the bound
//! the diagnostic states is rendered in the figure's OWN numeric type — a FRACTIONAL
//! field states a decimal and a count or a window of whole seconds states an integer. So
//! `ToleratedFailurePercentage`, which the model types `float` with range 0..100
//! (`smithy_query(query="shape",shape="ToleratedFailurePercentage")`, the same figure
//! `DescribeMapRun` reports), states `0.0` and `100.0`, while the counts beside it state
//! `0` and a retrier's `BackoffRate` states `1.0`.
//!
//! The rows are the catalogue: every figure the language bounds, each broken at an end it
//! declares, so one table pins the rendering per field rather than per suite. They differ
//! along the figure, along which end is broken, along whether the written value carries a
//! fractional part, and along the state type declaring the figure — and the value AT each
//! published bound is admitted, which is what makes the bound a bound rather than a
//! threshold.
//!
//! The harness (`Emulator`, `error_code`, `string`) is the one `state_machine_lifecycle`
//! builds; `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The name the one state of each definition below is declared under.
const STATE: &str = "S";

/// What a `Task` state's work names, for the rows whose figure a `Task` declares.
const RESOURCE: &str = "arn:aws:states:::aws-sdk:sfn:listStateMachines";

/// A definition of the one state `state`, with the members `machine` carries at its top
/// level.
fn one_state(state: Value, machine: Value) -> String {
    let mut definition = json!({ "StartAt": STATE, "States": { STATE: state } });
    for (member, value) in machine.as_object().expect("the row's machine members") {
        definition[member] = value.clone();
    }
    definition.to_string()
}

/// A `Map` state whose processor runs in DISTRIBUTED mode, which is the mode the
/// tolerated-failure figures are declared for, carrying `members` beside it.
fn map_state(members: Value) -> Value {
    let mut state = json!({
        "Type": "Map",
        "ItemProcessor": {
            "ProcessorConfig": { "Mode": "DISTRIBUTED" },
            "StartAt": "Item",
            "States": { "Item": { "Type": "Pass", "End": true } },
        },
        "End": true,
    });
    for (member, value) in members.as_object().expect("the row's Map members") {
        state[member] = value.clone();
    }
    state
}

/// A `Task` state carrying `members` beside the work it performs.
fn task_state(members: Value) -> Value {
    let mut state = json!({ "Type": "Task", "Resource": RESOURCE, "End": true });
    for (member, value) in members.as_object().expect("the row's Task members") {
        state[member] = value.clone();
    }
    state
}

/// The envelope every `InvalidDefinition` of this service states its subjects in.
fn refusal(subject: &str) -> String {
    format!("Invalid State Machine Definition: '{subject}'")
}

/// One subject: the code, the bound stated, and the position of the figure.
fn subject(bound: &str, location: &str) -> String {
    format!("SCHEMA_VALIDATION_FAILED: {bound} at {location}")
}

/// `CreateStateMachine` with `definition` under `name`.
async fn create(emulator: &Emulator, name: &str, definition: &str) -> (u16, Value) {
    emulator
        .call(
            "CreateStateMachine",
            &json!({ "name": name, "definition": definition, "roleArn": ROLE_ARN }),
        )
        .await
}

/// Every bounded figure of the language states its own bound in its own numeric type,
/// and the refused create stores nothing.
#[tokio::test]
async fn every_bounded_figure_states_its_bound_in_its_own_numeric_type() {
    let emulator = Emulator::new();

    // (case, the definition, the subject the refusal must state)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a percentage one whole point past its maximum",
            one_state(map_state(json!({ "ToleratedFailurePercentage": 101 })), json!({})),
            subject(
                "Maximum value is 100.0",
                "/States/S/ToleratedFailurePercentage",
            ),
        ),
        (
            // The field is a FLOAT, so a fraction past the bound is as invalid as a
            // whole point past it — and states the same decimal bound.
            "a percentage a fraction past its maximum",
            one_state(
                map_state(json!({ "ToleratedFailurePercentage": 100.5 })),
                json!({}),
            ),
            subject(
                "Maximum value is 100.0",
                "/States/S/ToleratedFailurePercentage",
            ),
        ),
        (
            "a percentage a fraction below its minimum",
            one_state(
                map_state(json!({ "ToleratedFailurePercentage": -0.5 })),
                json!({}),
            ),
            subject(
                "Minimum value is 0.0",
                "/States/S/ToleratedFailurePercentage",
            ),
        ),
        (
            "a tolerated-failure count below its minimum",
            one_state(map_state(json!({ "ToleratedFailureCount": -1 })), json!({})),
            subject("Minimum value is 0", "/States/S/ToleratedFailureCount"),
        ),
        (
            "a concurrency below its minimum",
            one_state(map_state(json!({ "MaxConcurrency": -2 })), json!({})),
            subject("Minimum value is 0", "/States/S/MaxConcurrency"),
        ),
        (
            "a wait of a negative number of seconds",
            one_state(
                json!({ "Type": "Wait", "Seconds": -1, "End": true }),
                json!({}),
            ),
            subject("Minimum value is 0", "/States/S/Seconds"),
        ),
        (
            "a task window of no seconds at all",
            one_state(task_state(json!({ "TimeoutSeconds": 0 })), json!({})),
            subject("Minimum value is 1", "/States/S/TimeoutSeconds"),
        ),
        (
            "a heartbeat window of no seconds at all",
            one_state(task_state(json!({ "HeartbeatSeconds": 0 })), json!({})),
            subject("Minimum value is 1", "/States/S/HeartbeatSeconds"),
        ),
        (
            // A RATE rather than a count: "The value must be greater than or equal to
            // 1.0", so the bound is stated as the decimal the language writes.
            "a retrier rate below its minimum",
            one_state(
                task_state(json!({
                    "Retry": [{ "ErrorEquals": ["States.ALL"], "BackoffRate": 0.5 }],
                })),
                json!({}),
            ),
            subject("Minimum value is 1.0", "/States/S/Retry[0]/BackoffRate"),
        ),
        (
            "a retrier interval below its minimum",
            one_state(
                task_state(json!({
                    "Retry": [{ "ErrorEquals": ["States.ALL"], "IntervalSeconds": -1 }],
                })),
                json!({}),
            ),
            subject("Minimum value is 0", "/States/S/Retry[0]/IntervalSeconds"),
        ),
        (
            "a retrier attempt count below its minimum",
            one_state(
                task_state(json!({
                    "Retry": [{ "ErrorEquals": ["States.ALL"], "MaxAttempts": -3 }],
                })),
                json!({}),
            ),
            subject("Minimum value is 0", "/States/S/Retry[0]/MaxAttempts"),
        ),
    ];

    for (index, (case, definition, stated)) in rows.into_iter().enumerate() {
        let name = format!("bounded-figure-{index}");
        let (status, body) = create(&emulator, &name, &definition).await;
        let code = error_code(&body);
        let expected = refusal(&stated);
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "InvalidDefinition", Some(expected.as_str())),
            "case {case:?}: expected {expected:?} for {definition}, got {status} {code} with \
             {body:?}"
        );

        // The refused create stored nothing, so the name it asked for still names no
        // state machine: a definition the language does not admit is not half-created.
        let (status, listed) = emulator
            .call("ListStateMachines", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to be served, got {status} with {listed:?}"
        );
        let held = listed
            .get("stateMachines")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(
            !held
                .iter()
                .any(|machine| machine.get("name").and_then(Value::as_str) == Some(name.as_str())),
            "case {case:?}: the refused create must store nothing, got {held:?}"
        );
    }
}

/// The value AT each published bound is admitted, and the definition is stored byte for
/// byte as it was written — so the figure's own type is what the bound is compared in
/// rather than what the diagnostic rounded it to.
#[tokio::test]
async fn the_value_at_each_published_bound_is_admitted_and_stored_verbatim() {
    let emulator = Emulator::new();

    // The rows are each end of each range, written as a caller writes it: a whole
    // number, the same number with a zero fraction, and a value inside the range.
    let rows: Vec<(&str, String)> = vec![
        (
            "the top of the percentage range as a whole number",
            one_state(
                map_state(json!({ "ToleratedFailurePercentage": 100 })),
                json!({}),
            ),
        ),
        (
            "the top of the percentage range with a fractional part",
            one_state(
                map_state(json!({ "ToleratedFailurePercentage": 100.0 })),
                json!({}),
            ),
        ),
        (
            "a fraction just inside the top of the percentage range",
            one_state(
                map_state(json!({ "ToleratedFailurePercentage": 99.5 })),
                json!({}),
            ),
        ),
        (
            "the bottom of the percentage range, beside the counts at theirs",
            one_state(
                map_state(json!({
                    "ToleratedFailurePercentage": 0,
                    "ToleratedFailureCount": 0,
                    "MaxConcurrency": 0,
                })),
                json!({}),
            ),
        ),
        (
            "a wait of no seconds, which is the bottom of its range",
            one_state(
                json!({ "Type": "Wait", "Seconds": 0, "End": true }),
                json!({}),
            ),
        ),
        (
            "the smallest window a task's own bounds admit",
            one_state(
                task_state(json!({ "TimeoutSeconds": 1, "HeartbeatSeconds": 1 })),
                json!({}),
            ),
        ),
        (
            "the smallest rate a retrier admits, with its counts at zero",
            one_state(
                task_state(json!({
                    "Retry": [{
                        "ErrorEquals": ["States.ALL"],
                        "BackoffRate": 1.0,
                        "IntervalSeconds": 0,
                        "MaxAttempts": 0,
                    }],
                })),
                json!({}),
            ),
        ),
    ];

    for (index, (case, definition)) in rows.into_iter().enumerate() {
        let name = format!("bound-admitted-{index}");
        let (status, created) = create(&emulator, &name, &definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the bound to be admitted for {definition}, got {status} with \
             {created:?}"
        );
        let machine = string(&created, "stateMachineArn");
        let described = emulator
            .ok("DescribeStateMachine", &json!({ "stateMachineArn": machine }))
            .await;
        assert_eq!(
            described.get("definition").and_then(Value::as_str),
            Some(definition.as_str()),
            "case {case:?}: expected the definition as written, got {described:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The CEILINGS the Amazon States Language publishes for a `Retry` retrier's figures, and
//! the value set its `JitterStrategy` advertises — driven over this service's own wire
//! protocol (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`)
//! through the production `MultiServiceRouter`.
//!
//! The rule under test: a figure the language documents a MAXIMUM for is refused where the
//! definition is submitted when it is written above that maximum, exactly as a figure
//! below its minimum is — one `SCHEMA_VALIDATION_FAILED` error located at the figure
//! itself, stating the bound as the language writes it. The maxima are the published ones:
//! `IntervalSeconds` and `MaxAttempts` 99999999, `MaxDelaySeconds` 31622400 (the Retry
//! field reference of the language's error-handling rules).
//!
//! The rows span what the rule generalises over: which figure is written, how far past the
//! bound it is (one past it, and far past it), the value exactly AT the bound (which is
//! inside the range, so it is created), WHICH retrier of the state declares it (so the
//! index in the location is the retrier's own) and which operation the definition is
//! submitted through — `CreateStateMachine`, `UpdateStateMachine` and
//! `ValidateStateMachineDefinition` all judge it, because one walk answers all three.
//!
//! The harness (`Emulator`, `error_code`, `string`) is the one `state_machine_lifecycle`
//! builds; `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{create_machine, error_code, Emulator, HELLO_DEFINITION, ROLE_ARN};

/// The published maximum of `IntervalSeconds` and of `MaxAttempts`: "IntervalSeconds
/// (Optional) … has a maximum value of 99999999", and the same figure for "MaxAttempts
/// (Optional) … has a maximum value of 99999999".
const MAX_INTERVAL_SECONDS: u64 = 99_999_999;

/// The published maximum of `MaxDelaySeconds`: "MaxDelaySeconds (Optional) … has a maximum
/// value of 31622400".
const MAX_DELAY_SECONDS: u64 = 31_622_400;

/// A definition whose one `Task` state declares `retriers`.
fn with_retriers(retriers: Value) -> String {
    json!({
        "StartAt": "S",
        "States": {
            "S": {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:sfn:listStateMachines",
                "Retry": retriers,
                "End": true,
            },
        },
    })
    .to_string()
}

/// One retrier carrying `members` beside the errors it takes over.
fn retrier(members: Value) -> Value {
    let mut entry = json!({ "ErrorEquals": ["States.ALL"] });
    for (member, value) in members.as_object().expect("the row's retrier members") {
        entry[member] = value.clone();
    }
    entry
}

/// The whole message an `InvalidDefinition` of this service states for one subject.
fn refusal(bound: &str, location: &str) -> String {
    format!("Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: {bound} at {location}'")
}

/// Every way a definition reaches the one walk: created, updated onto an existing state
/// machine, and validated on its own.
async fn refused_everywhere(emulator: &Emulator, case: &str, definition: &str, expected: &str) {
    let (status, answer) = emulator
        .call(
            "CreateStateMachine",
            &json!({
                "name": format!("retry-ceiling-{}", definition.len()),
                "definition": definition,
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
        (400, "InvalidDefinition", Some(expected)),
        "case {case:?}: expected the create to be refused with {expected:?}, got {status} with \
         {answer:?}"
    );

    let machine = create_machine(emulator, &format!("retry-host-{}", definition.len()), HELLO_DEFINITION)
        .await;
    let (status, answer) = emulator
        .call(
            "UpdateStateMachine",
            &json!({ "stateMachineArn": machine, "definition": definition }),
        )
        .await;
    assert_eq!(
        (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
        (400, "InvalidDefinition", Some(expected)),
        "case {case:?}: expected the update to be refused with {expected:?}, got {status} with \
         {answer:?}"
    );

    let validated = emulator
        .ok(
            "ValidateStateMachineDefinition",
            &json!({ "definition": definition }),
        )
        .await;
    assert_eq!(
        validated.get("result").and_then(Value::as_str),
        Some("FAIL"),
        "case {case:?}: expected a failing validation, got {validated:?}"
    );
}

/// A retrier figure above the maximum the language publishes for it is refused where the
/// definition is submitted, stating that maximum at the figure itself.
#[tokio::test]
async fn a_retrier_figure_above_its_published_maximum_is_refused() {
    let emulator = Emulator::new();

    // (case, the retriers, the bound stated, the location of the figure)
    let rows: Vec<(String, Value, String, String)> = vec![
        (
            "an interval one second past its maximum".to_string(),
            json!([retrier(json!({ "IntervalSeconds": MAX_INTERVAL_SECONDS + 1 }))]),
            format!("Maximum value is {MAX_INTERVAL_SECONDS}"),
            "/States/S/Retry[0]/IntervalSeconds".to_string(),
        ),
        (
            "an interval far past its maximum".to_string(),
            json!([retrier(json!({ "IntervalSeconds": 100_000_000_000_u64 }))]),
            format!("Maximum value is {MAX_INTERVAL_SECONDS}"),
            "/States/S/Retry[0]/IntervalSeconds".to_string(),
        ),
        (
            "an attempt count one past its maximum".to_string(),
            json!([retrier(json!({ "MaxAttempts": MAX_INTERVAL_SECONDS + 1 }))]),
            format!("Maximum value is {MAX_INTERVAL_SECONDS}"),
            "/States/S/Retry[0]/MaxAttempts".to_string(),
        ),
        (
            "a delay cap one second past its maximum".to_string(),
            json!([retrier(json!({ "MaxDelaySeconds": MAX_DELAY_SECONDS + 1 }))]),
            format!("Maximum value is {MAX_DELAY_SECONDS}"),
            "/States/S/Retry[0]/MaxDelaySeconds".to_string(),
        ),
        (
            // The delay cap's ceiling is its OWN, below the one the two figures above
            // carry: a value inside theirs is still outside this one.
            "a delay cap inside the interval ceiling but past its own".to_string(),
            json!([retrier(json!({ "MaxDelaySeconds": MAX_INTERVAL_SECONDS }))]),
            format!("Maximum value is {MAX_DELAY_SECONDS}"),
            "/States/S/Retry[0]/MaxDelaySeconds".to_string(),
        ),
        (
            // The SECOND retrier of the state: the location names the retrier that
            // carries the figure, so the index is read off the definition.
            "a figure in the second retrier of the state".to_string(),
            json!([
                retrier(json!({ "ErrorEquals": ["States.Timeout"], "IntervalSeconds": 2 })),
                retrier(json!({ "MaxAttempts": MAX_INTERVAL_SECONDS + 7 })),
            ]),
            format!("Maximum value is {MAX_INTERVAL_SECONDS}"),
            "/States/S/Retry[1]/MaxAttempts".to_string(),
        ),
    ];

    for (case, retriers, bound, location) in rows {
        let definition = with_retriers(retriers);
        let expected = refusal(&bound, &location);
        refused_everywhere(&emulator, &case, &definition, &expected).await;
    }
}

/// The value exactly AT each published maximum is admitted and stored, which is what makes
/// the ceiling a bound rather than a threshold.
#[tokio::test]
async fn the_value_at_each_published_retrier_maximum_is_admitted() {
    let emulator = Emulator::new();

    // (case, the retrier)
    let rows: Vec<(&str, Value)> = vec![
        (
            "every figure at its own maximum",
            retrier(json!({
                "IntervalSeconds": MAX_INTERVAL_SECONDS,
                "MaxAttempts": MAX_INTERVAL_SECONDS,
                "MaxDelaySeconds": MAX_DELAY_SECONDS,
                "BackoffRate": 2.0,
            })),
        ),
        (
            "every figure one inside its maximum",
            retrier(json!({
                "IntervalSeconds": MAX_INTERVAL_SECONDS - 1,
                "MaxAttempts": MAX_INTERVAL_SECONDS - 1,
                "MaxDelaySeconds": MAX_DELAY_SECONDS - 1,
            })),
        ),
    ];

    for (index, (case, entry)) in rows.into_iter().enumerate() {
        let definition = with_retriers(json!([entry]));
        let (status, answer) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("retry-at-bound-{index}"),
                    "definition": &definition,
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the figure at its bound to be admitted, got {status} with \
             {answer:?}"
        );
        let machine = answer
            .get("stateMachineArn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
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

/// A `JitterStrategy` outside the pair the language names advertises that pair in the
/// order the service states it.
///
/// The rows differ along what was written — a lowercase spelling of an admitted name, a
/// name the pair does not carry, and a value of another JSON type — because the set a
/// clause advertises is a property of the FIELD rather than of the value that missed it.
#[tokio::test]
async fn a_jitter_strategy_outside_the_pair_advertises_it_in_the_stated_order() {
    let emulator = Emulator::new();
    const STATED: &str = "Value should be one of the following: [NONE, FULL]";

    for (index, (case, written)) in [
        ("the lowercase spelling of an admitted name", json!("full")),
        ("a strategy neither name stands for", json!("HALF")),
        ("a value of another JSON type", json!(7)),
    ]
    .into_iter()
    .enumerate()
    {
        let definition = with_retriers(json!([retrier(json!({ "JitterStrategy": written }))]));
        let (status, answer) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("jitter-{index}"),
                    "definition": definition,
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        let expected = refusal(STATED, "/States/S/Retry[0]/JitterStrategy");
        assert_eq!(
            (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
            (400, "InvalidDefinition", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} with {answer:?}"
        );
    }
}

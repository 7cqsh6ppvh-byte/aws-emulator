// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a JSONata call whose SUBJECT the reading of the function's
//! signature takes from the expression's context item, driven over this service's own
//! wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: a function's signature is read as a whole, so a call whose
//! arguments the parameters cannot take in the order written is read as leaving the
//! first parameter out and carrying every argument onto a later one. A parameter left
//! out that way takes the expression's CONTEXT ITEM where the signature says it may —
//! and where that item is of a kind the parameter does not take, the parameter is
//! matched with NOTHING, so the call has no subject and produces no value. The field it
//! is written in is then reported as one whose expression returned nothing, not as one
//! that threw: the execution fails `States.QueryEvaluationError` with the cause ending
//! "returned nothing (undefined)." A call the signature cannot read at all is still
//! refused in the language's own terms, naming the argument position the reading
//! stopped at.
//!
//! Rows vary along what the reading does with the call: the KIND of the argument that
//! shifts the reading (a number, which a trailing numeric parameter can take, against a
//! boolean, an array and a null, which it cannot), whether the call writes any argument
//! at all, WHICH field of the state carries the expression, and — as the control — a
//! context item the parameter DOES take, which is the subject the call then computes
//! over.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `settled_execution`)
//! is the one `state_machine_lifecycle` builds; `tests/all/main.rs` picks this file up,
//! so each is reached through `crate::<suite>`. Every wait below is for the CONDITION an
//! execution has left `RUNNING`, through that one reader, rather than for a span.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// The ASL error name an expression that could not be evaluated fails under.
const QUERY_EVALUATION_ERROR: &str = "States.QueryEvaluationError";

/// The id of the history event the FIRST state of a definition is entered at: the events
/// are numbered from one, and an execution opens with its own `ExecutionStarted`.
const ENTERED_AT: i64 = 2;

/// The state every definition below carries its expression in.
const STATE: &str = "Rewrite";

/// The document every row reads, carrying one value per kind a row needs.
fn input() -> Value {
    json!({
        "text": "1-2-1",
        "find": "1",
        "with": 7,
        "flag": true,
        "nums": ["x"],
        "nothing": null,
        "repl": "x",
        "n": 121,
        "word": "word"
    })
}

/// The whole cause this service reports for the expression `expression`, written in the
/// field `field` of [`STATE`], that misevaluated for the reason `because`.
fn diagnosis(expression: &str, field: &str, because: &str) -> String {
    format!(
        "An error occurred while executing the state '{STATE}' (entered at the event id \
         #{ENTERED_AT}). The JSONata expression '{expression}' specified for the field \
         '{field}' {because}"
    )
}

/// What the diagnosis says of an expression that produced nothing at all.
const RETURNED_NOTHING: &str = "returned nothing (undefined).";

/// What it says of a call the signature does not read, which names the argument position
/// the reading stopped at.
fn no_signature_match(argument: usize, function: &str) -> String {
    format!(
        "threw an error during evaluation. T0410: Argument {argument} of function \
         \"{function}\" does not match function signature"
    )
}

/// What a row's field must come to.
enum Outcome {
    /// The call produced no value, so the field it is written in failed: the diagnosis
    /// names the field and says the expression returned nothing.
    Nothing,
    /// The signature did not read the call at all, so it was refused: the diagnosis
    /// carries the language's own account.
    Refused(String),
    /// The call computed, and the state put out this value.
    Produced(Value),
}

/// One row: the expression, the field of the state it is written in, and what that field
/// must come to.
struct Row {
    case: &'static str,
    expression: &'static str,
    field: &'static str,
    outcome: Outcome,
}

/// A one-state JSONata definition whose `Output` is the whole expression `expression`.
fn producing(expression: &str) -> String {
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": STATE,
        "States": {
            STATE: { "Type": "Pass", "Output": format!("{{% {expression} %}}"), "End": true },
        },
    })
    .to_string()
}

/// A one-state JSONata definition that ASSIGNS what `expression` produces to a variable,
/// so the expression is written in a field of the state's `Assign` block instead.
fn assigning(expression: &str) -> String {
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": STATE,
        "States": {
            STATE: {
                "Type": "Pass",
                "Assign": { "kept": format!("{{% {expression} %}}") },
                "Output": { "ok": true },
                "End": true,
            },
        },
    })
    .to_string()
}

/// The definition a row runs: the field it names says which of the two shapes carries
/// its expression.
fn definition(row: &Row) -> String {
    match row.field {
        "Output" => producing(row.expression),
        _ => assigning(row.expression),
    }
}

/// The output of a settled execution, as the document it carries.
fn output_of(described: &Value) -> Value {
    described
        .get("output")
        .and_then(Value::as_str)
        .map(|text| serde_json::from_str(text).expect("the output is JSON"))
        .unwrap_or(Value::Null)
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The reading cannot take the number as the replacement, so it leaves the
            // string parameter out and reads the call as (pattern, replacement, count)
            // over the context item — the state's whole input document, which is no
            // string, so the call has no subject.
            case: "a numeric replacement, which the trailing count parameter can take",
            expression: "$replace($states.input.text, $states.input.find, $states.input.with)",
            field: "Output",
            outcome: Outcome::Nothing,
        },
        Row {
            case: "the same call written in an Assign field",
            expression: "$replace($states.input.text, $states.input.find, $states.input.with)",
            field: "Assign/kept",
            outcome: Outcome::Nothing,
        },
        Row {
            // No parameter of the signature takes a boolean, so the reading cannot be
            // made at all and the call is refused at the position it stopped at.
            case: "a boolean replacement, which no parameter takes",
            expression: "$replace($states.input.text, $states.input.find, $states.input.flag)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(3, "replace")),
        },
        Row {
            case: "an array replacement, which no parameter takes",
            expression: "$replace($states.input.text, $states.input.find, $states.input.nums)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(3, "replace")),
        },
        Row {
            case: "a null replacement, which no parameter takes",
            expression: "$replace($states.input.text, $states.input.find, $states.input.nothing)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(3, "replace")),
        },
        Row {
            // With the count also written there is one argument more than the reading
            // can place, so it stops at that one.
            case: "a numeric replacement with the count written as well",
            expression:
                "$replace($states.input.text, $states.input.find, $states.input.with, 1)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(4, "replace")),
        },
        Row {
            // The two the recording shows refused: an argument of the wrong kind in
            // front of the parameters that take a string keeps the reading from
            // reaching the context item at all.
            case: "a subject of the wrong kind",
            expression: "$replace($states.input.n, $states.input.find, $states.input.repl)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(1, "replace")),
        },
        Row {
            case: "a pattern of the wrong kind",
            expression: "$replace($states.input.text, $states.input.flag, $states.input.repl)",
            field: "Output",
            outcome: Outcome::Refused(no_signature_match(2, "replace")),
        },
        Row {
            // Every other function whose first parameter the signature takes from the
            // context item answers the same way for a context item it is no value for.
            case: "a cast of a context item that is no number",
            expression: "$number()",
            field: "Output",
            outcome: Outcome::Nothing,
        },
        Row {
            case: "a rounding of a context item that is no number",
            expression: "$round()",
            field: "Output",
            outcome: Outcome::Nothing,
        },
        Row {
            case: "a raising of a context item that is no string",
            expression: "$uppercase()",
            field: "Assign/kept",
            outcome: Outcome::Nothing,
        },
        Row {
            // The control: a context item the parameter DOES take is the subject the
            // call computes over, so the same reading produces a value.
            case: "a replacement whose subject the context item supplies",
            expression: "$states.input.text.$replace($states.input.find, $states.input.repl)",
            field: "Output",
            outcome: Outcome::Produced(json!("x-2-x")),
        },
        Row {
            case: "a raising whose subject the context item supplies",
            expression: "$states.input.word.$uppercase()",
            field: "Output",
            outcome: Outcome::Produced(json!("WORD")),
        },
    ]
}

/// A call the signature admits only by taking its subject from a context item that is no
/// value for it produces nothing, and the field it is written in says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_whose_subject_the_context_item_is_no_value_for_produces_nothing() {
    let emulator = Emulator::new();
    let rows = rows();
    let text = input().to_string();
    // Every row's execution is started before any is read: each settles on the clock the
    // service owes it, so the rows settle together rather than one after another.
    let mut started = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let machine = create_machine(&emulator, &format!("context-{index}"), &definition(row)).await;
        started.push(start_execution(&emulator, &machine, "only", &text).await);
    }

    for (row, execution) in rows.iter().zip(started) {
        let case = row.case;
        let described = settled_execution(&emulator, case, &execution).await;
        let status = described.get("status").and_then(Value::as_str);
        match &row.outcome {
            Outcome::Produced(value) => {
                assert_eq!(
                    status,
                    Some("SUCCEEDED"),
                    "case {case:?}: expected the call to compute, got {described:?}"
                );
                let produced = output_of(&described);
                assert_eq!(
                    &produced, value,
                    "case {case:?}: expected {value}, got {produced}"
                );
            }
            Outcome::Nothing | Outcome::Refused(_) => {
                let because = match &row.outcome {
                    Outcome::Refused(account) => account.clone(),
                    _ => RETURNED_NOTHING.to_string(),
                };
                let expected = diagnosis(row.expression, row.field, &because);
                assert_eq!(
                    status,
                    Some("FAILED"),
                    "case {case:?}: expected the field to fail the execution, got {described:?}"
                );
                assert_eq!(
                    described.get("error").and_then(Value::as_str),
                    Some(QUERY_EVALUATION_ERROR),
                    "case {case:?}: expected {QUERY_EVALUATION_ERROR}, got {described:?}"
                );
                assert_eq!(
                    described.get("cause").and_then(Value::as_str),
                    Some(expected.as_str()),
                    "case {case:?}: expected cause {expected:?}, got {:?}",
                    described.get("cause")
                );
            }
        }
    }
}

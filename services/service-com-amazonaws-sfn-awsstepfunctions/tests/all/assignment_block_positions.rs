// SPDX-License-Identifier: CC0-1.0

//! WHERE the Amazon States Language declares a block of assignments, and that every one
//! of those positions is judged by the same rules.
//!
//! RULE: the language declares `Assign` at three positions — a state's own, a `Catch`
//! catcher's ("you can use Assign in a Catch block") and a `Choice` rule's ("you can use
//! Assign in a Choice rule") — and a block at ANY of them is one object of name-to-value
//! members: every name it assigns is a name the language admits for a variable, and every
//! member it reads from the state's data (one whose name ends in `.$`) holds a reference
//! path or an intrinsic invocation. A block breaking either rule is refused
//! `InvalidDefinition` where the definition is submitted, at the block that carries it,
//! and `ValidateStateMachineDefinition` reports `FAIL` for the same definition.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes.
//!
//! The harness (`Emulator`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::SCHEMA_VALIDATION_FAILED;
use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL,
};

use crate::definition_validation::{result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// What `CreateStateMachine` answers for `definition`: the status, the error code and the
/// message.
async fn created(emulator: &Emulator, name: &str, definition: &Value) -> (u16, String, String) {
    let body = json!({
        "name": name,
        "definition": definition.to_string(),
        "roleArn": ROLE_ARN,
    });
    let (status, answered) = emulator.call("CreateStateMachine", &body).await;
    let message = match status {
        200 => String::new(),
        _ => string(&answered, "message"),
    };
    (status, error_code(&answered), message)
}

/// The refusal message a definition carrying the one problem `detail` at `location` is
/// stated by.
fn refusal(detail: &str, location: &str) -> String {
    format!("{INVALID_STATE_MACHINE_DEFINITION}: '{SCHEMA_VALIDATION_FAILED}: {detail} at {location}'")
}

/// A definition whose states are `states`, starting at `start`.
fn machine(start: &str, states: Value) -> Value {
    json!({ "StartAt": start, "States": states })
}

/// A `Choice` state whose rules are `rules`, ending at a state that stops the execution.
fn choosing(rules: Value) -> Value {
    machine(
        "Route",
        json!({
            "Route": { "Type": "Choice", "Choices": rules, "Default": "Done" },
            "Done": { "Type": "Succeed" },
        }),
    )
}

/// Every position × rule the table spans: the case, the definition, the detail the
/// refusal states and the block it is located at.
///
/// The rows differ along the POSITION the block is written at (a state's own, the second
/// of two `Catch` catchers, the first and the second rule of a `Choice` state) and along
/// WHICH of the two rules the block breaks (a name the language does not admit, a member
/// read from the state's data holding no path) — so the table is the rule and not one
/// position.
fn rows() -> Vec<(&'static str, Value, String, String)> {
    let bad_name = |name: &str| {
        format!("Invalid variable name '{name}': the variable name contains invalid characters.")
    };
    let bad_reference = |field: &str| {
        format!(
            "The value for the field '{field}' must be a valid JSONPath or a valid intrinsic \
             function call"
        )
    };
    vec![
        (
            "a state's own block naming a variable the language does not admit",
            machine(
                "S",
                json!({ "S": { "Type": "Pass", "Assign": { "my-total": 1 }, "End": true } }),
            ),
            bad_name("my-total"),
            "/States/S/Assign".to_string(),
        ),
        (
            "a state's own block reading a member from no path",
            machine(
                "S",
                json!({ "S": { "Type": "Pass", "Assign": { "total.$": "seven" }, "End": true } }),
            ),
            bad_reference("total.$"),
            "/States/S/Assign".to_string(),
        ),
        (
            "the second catcher's block naming a variable the language does not admit",
            machine(
                "T",
                json!({
                    "T": {
                        "Type": "Task",
                        "Resource": "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
                        "Catch": [
                            { "ErrorEquals": ["States.Timeout"], "Next": "Done" },
                            { "ErrorEquals": ["States.ALL"], "Assign": { "1st": 1 }, "Next": "Done" },
                        ],
                        "End": true,
                    },
                    "Done": { "Type": "Succeed" },
                }),
            ),
            bad_name("1st"),
            "/States/T/Catch[1]/Assign".to_string(),
        ),
        (
            "the second catcher's block reading a member from no path",
            machine(
                "T",
                json!({
                    "T": {
                        "Type": "Task",
                        "Resource": "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
                        "Catch": [
                            { "ErrorEquals": ["States.Timeout"], "Next": "Done" },
                            {
                                "ErrorEquals": ["States.ALL"],
                                "Assign": { "why.$": "the cause" },
                                "Next": "Done",
                            },
                        ],
                        "End": true,
                    },
                    "Done": { "Type": "Succeed" },
                }),
            ),
            bad_reference("why.$"),
            "/States/T/Catch[1]/Assign".to_string(),
        ),
        (
            "the first Choice rule's block naming a variable the language does not admit",
            choosing(json!([
                {
                    "Variable": "$.n",
                    "NumericGreaterThan": 0,
                    "Assign": { "my total": 1 },
                    "Next": "Done",
                },
            ])),
            bad_name("my total"),
            "/States/Route/Choices[0]/Assign".to_string(),
        ),
        (
            "the second Choice rule's block naming the reserved context object",
            choosing(json!([
                { "Variable": "$.n", "NumericGreaterThan": 0, "Next": "Done" },
                {
                    "Variable": "$.n",
                    "NumericLessThan": 0,
                    "Assign": { "states": 1 },
                    "Next": "Done",
                },
            ])),
            bad_name("states"),
            "/States/Route/Choices[1]/Assign".to_string(),
        ),
        (
            "a Choice rule's block reading a member from no path",
            choosing(json!([
                {
                    "Variable": "$.n",
                    "NumericGreaterThan": 0,
                    "Assign": { "picked.$": "yes" },
                    "Next": "Done",
                },
            ])),
            bad_reference("picked.$"),
            "/States/Route/Choices[0]/Assign".to_string(),
        ),
        (
            "a Choice rule's block that is no object of variables at all",
            choosing(json!([
                {
                    "Variable": "$.n",
                    "NumericGreaterThan": 0,
                    "Assign": ["total"],
                    "Next": "Done",
                },
            ])),
            "'Assign' must be a JSON object of variables".to_string(),
            "/States/Route/Choices[0]/Assign".to_string(),
        ),
    ]
}

/// Every one of those blocks is refused where the definition is submitted, stating the
/// rule it broke at the block that broke it.
#[tokio::test]
async fn every_position_the_language_declares_assignments_at_is_judged() {
    let emulator = Emulator::new();
    for (index, (case, definition, detail, location)) in rows().iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("assign-block-{index}"), definition).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {message:?}"
        );
        let expected = refusal(detail, location);
        assert_eq!(
            &message, &expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }
}

/// And `ValidateStateMachineDefinition` reports `FAIL` for each of them, at the same
/// position and under the same code: one walk answers both, so a create and a validation
/// cannot disagree about a block of assignments.
#[tokio::test]
async fn a_validation_fails_for_every_one_of_those_blocks() {
    let emulator = Emulator::new();
    for (case, definition, detail, location) in rows() {
        let body = json!({ "definition": definition.to_string() });
        let answered = validate(&emulator, case, &body).await;
        assert_eq!(
            result_of(&answered),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {answered:?}"
        );
        let reported: Vec<(String, String, String)> = answered
            .get("diagnostics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|diagnostic| {
                let member = |name: &str| {
                    diagnostic
                        .get(name)
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                };
                (member("code"), member("location"), member("message"))
            })
            .collect();
        assert!(
            reported.contains(&(
                SCHEMA_VALIDATION_FAILED.to_string(),
                location.clone(),
                detail.clone(),
            )),
            "case {case:?}: expected {SCHEMA_VALIDATION_FAILED} {detail:?} at {location:?}, got \
             {reported:?}"
        );
    }
}

/// The counterpart: a block the language admits at each of those positions creates the
/// state machine, so the rule refuses what breaks it and nothing beside it.
///
/// The rows differ along the position again, and along the form of the member: a literal
/// value, a member read from a reference path, and one read from an intrinsic invocation.
#[tokio::test]
async fn a_block_the_language_admits_is_created_at_every_one_of_those_positions() {
    // (case, the definition)
    let rows: Vec<(&str, Value)> = vec![
        (
            "a state's own block assigning a literal",
            machine(
                "S",
                json!({ "S": { "Type": "Pass", "Assign": { "total": 1 }, "End": true } }),
            ),
        ),
        (
            "a state's own block reading a reference path",
            machine(
                "S",
                json!({ "S": { "Type": "Pass", "Assign": { "total.$": "$.n" }, "End": true } }),
            ),
        ),
        (
            "a catcher's block reading an intrinsic invocation",
            machine(
                "T",
                json!({
                    "T": {
                        "Type": "Task",
                        "Resource": "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
                        "Catch": [{
                            "ErrorEquals": ["States.ALL"],
                            "Assign": { "pair.$": "States.Array($.n, $.n)" },
                            "Next": "Done",
                        }],
                        "End": true,
                    },
                    "Done": { "Type": "Succeed" },
                }),
            ),
        ),
        (
            "a Choice rule's block assigning a literal",
            choosing(json!([
                {
                    "Variable": "$.n",
                    "NumericGreaterThan": 0,
                    "Assign": { "picked": true },
                    "Next": "Done",
                },
            ])),
        ),
        (
            "a Choice rule's block reading a reference path",
            choosing(json!([
                {
                    "Variable": "$.n",
                    "NumericGreaterThan": 0,
                    "Assign": { "picked.$": "$.n" },
                    "Next": "Done",
                },
            ])),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, definition)) in rows.iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("assign-admitted-{index}"), definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the definition to be created, got {status} {code} with \
             {message:?}"
        );
    }
}

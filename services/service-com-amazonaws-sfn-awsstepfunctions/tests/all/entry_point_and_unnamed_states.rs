// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH states a definition refusal reports as not reachable,
//! driven over this service's own wire protocol through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: the transition graph is read from both ends, and the end that
//! reports a STATE reports the state NOTHING in the definition names — neither the
//! machine's `StartAt` nor a transition of any state it declares. A state the definition
//! does name is not reported, however the transitions that name it run, so a chain or a
//! cycle of states is reported at its HEAD alone and not state by state. Both halves of
//! the graph are reported under the one code the Amazon States Language gives the
//! transition graph's problems, `MISSING_TRANSITION_TARGET`
//! (`smithy_query(query="shape",shape="ValidateStateMachineDefinitionDiagnostic")`
//! documents the codes), and a create carrying one is refused with
//! `InvalidDefinition` (HTTP 400) whose message states every problem the definition
//! carries, comma-separated inside one pair of quotes.
//!
//! The rows span what the rule generalises over: how many states the definition
//! declares beside the unnamed one, whether the unnamed state leads to further states (a
//! chain of two, a chain of three), how many unnamed heads there are, whether the
//! machine's own `StartAt` resolves at all, and the controls — a definition whose states
//! are all named, which is created, and a group of states that name one another, which
//! reports nothing.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, Emulator, ROLE_ARN};

/// The envelope every definition refusal of this service carries.
const ENVELOPE_OPEN: &str = "Invalid State Machine Definition: '";

/// The code the Amazon States Language reports both halves of the transition graph's
/// problems under.
const MISSING_TRANSITION_TARGET: &str = "MISSING_TRANSITION_TARGET";

/// The clause a refusal states for a transition target no state declares: the field the
/// language calls `Next` whichever member declared the transition, and where it was
/// written.
fn missing_target(target: &str, location: &str) -> String {
    format!("{MISSING_TRANSITION_TARGET}: Missing 'Next' target: {target} at {location}")
}

/// The clause a refusal states for a state nothing names.
fn not_reachable(state: &str) -> String {
    format!("{MISSING_TRANSITION_TARGET}: State \"{state}\" is not reachable. at /States/{state}")
}

/// Submit `definition` as a create and answer the clauses the refusal states, in order.
async fn refused_clauses(emulator: &Emulator, case: &str, index: usize, definition: &Value) -> String {
    let (status, body) = emulator
        .call(
            "CreateStateMachine",
            &json!({
                "name": format!("unnamed-states-{index}"),
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidDefinition"),
        "case {case:?}: expected 400 InvalidDefinition, got {status} with {body:?}"
    );
    let message = body
        .get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    message
        .strip_prefix(ENVELOPE_OPEN)
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the definition envelope, got {message:?}")
        })
        .to_string()
}

/// RULE: a refusal reports the state nothing names, and only that state.
#[tokio::test]
async fn a_refusal_reports_the_state_nothing_names_and_only_that_state() {
    let emulator = Emulator::new();

    // (case, the definition, the clauses the refusal must state, in order)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            // An entry point naming a state the definition does not declare, with the
            // work it was meant to enter written as a chain: the head of that chain is
            // the state nothing names, and the state the head names is not reported.
            "an entry point naming nothing, over a chain of two states",
            json!({
                "StartAt": "Bootstrap",
                "States": {
                    "Normalize": { "Type": "Pass", "Next": "Report" },
                    "Report": { "Type": "Succeed" },
                },
            }),
            vec![
                missing_target("Bootstrap", "/StartAt"),
                not_reachable("Normalize"),
            ],
        ),
        (
            "an entry point naming nothing, over a chain of three states",
            json!({
                "StartAt": "Bootstrap",
                "States": {
                    "Normalize": { "Type": "Pass", "Next": "Enrich" },
                    "Enrich": { "Type": "Pass", "Next": "Report" },
                    "Report": { "Type": "Succeed" },
                },
            }),
            vec![
                missing_target("Bootstrap", "/StartAt"),
                not_reachable("Normalize"),
            ],
        ),
        (
            "an entry point naming nothing, over a single state",
            json!({
                "StartAt": "Bootstrap",
                "States": { "Normalize": { "Type": "Pass", "End": true } },
            }),
            vec![
                missing_target("Bootstrap", "/StartAt"),
                not_reachable("Normalize"),
            ],
        ),
        (
            // Two heads nothing names, each reported in the order the definition
            // DECLARES them, and neither of the states they name.
            "two chains nothing names",
            json!({
                "StartAt": "Start",
                "States": {
                    "Start": { "Type": "Succeed" },
                    "FirstHead": { "Type": "Pass", "Next": "FirstTail" },
                    "FirstTail": { "Type": "Succeed" },
                    "SecondHead": { "Type": "Pass", "Next": "SecondTail" },
                    "SecondTail": { "Type": "Succeed" },
                },
            }),
            vec![not_reachable("FirstHead"), not_reachable("SecondHead")],
        ),
        (
            // A state a `Choice` rule names is a state something names; the state the
            // rule's neighbour never names is the one reported.
            "a state no rule of a Choice names",
            json!({
                "StartAt": "Decide",
                "States": {
                    "Decide": {
                        "Type": "Choice",
                        "Choices": [{ "Variable": "$.n", "NumericEquals": 1, "Next": "Taken" }],
                        "Default": "Done",
                    },
                    "Taken": { "Type": "Succeed" },
                    "Done": { "Type": "Succeed" },
                    "NeverNamed": { "Type": "Succeed" },
                },
            }),
            vec![not_reachable("NeverNamed")],
        ),
    ];

    for (index, (case, definition, expected)) in rows.into_iter().enumerate() {
        let stated = refused_clauses(&emulator, case, index, &definition).await;
        let expected = expected.join(", ");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the clauses {expected:?}, got {stated:?}"
        );
    }
}

/// The controls: a definition every state of which something names is CREATED, and the
/// states of a group that name one another are not reported — so the rule above cannot
/// pass against a handler that reports every state or none.
#[tokio::test]
async fn a_definition_every_state_of_which_is_named_is_created() {
    let emulator = Emulator::new();

    // (case, the definition)
    let rows: Vec<(&str, Value)> = vec![
        (
            "a chain the entry point enters",
            json!({
                "StartAt": "Normalize",
                "States": {
                    "Normalize": { "Type": "Pass", "Next": "Report" },
                    "Report": { "Type": "Succeed" },
                },
            }),
        ),
        (
            "a pair of states that name each other, beside the entry point",
            json!({
                "StartAt": "Start",
                "States": {
                    "Start": { "Type": "Succeed" },
                    "Island": { "Type": "Pass", "Next": "Shore" },
                    "Shore": { "Type": "Pass", "Next": "Island" },
                },
            }),
        ),
        (
            "a state only a Catch catcher names",
            json!({
                "StartAt": "Work",
                "States": {
                    "Work": {
                        "Type": "Task",
                        "Resource": "arn:aws:lambda:us-west-2:000000000000:function:probe",
                        "Catch": [{ "ErrorEquals": ["States.ALL"], "Next": "Recover" }],
                        "End": true,
                    },
                    "Recover": { "Type": "Succeed" },
                },
            }),
        ),
    ];

    for (index, (case, definition)) in rows.into_iter().enumerate() {
        let (status, body) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("named-states-{index}"),
                    "definition": definition.to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the definition to be accepted, got {status} with {body:?}"
        );
        let arn = body
            .get("stateMachineArn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !arn.is_empty(),
            "case {case:?}: expected the created machine to report its ARN, got {body:?}"
        );
        // Read back through the implemented describe, so the create is proved by what a
        // later caller sees rather than by its own answer.
        let (status, described) = emulator
            .call("DescribeStateMachine", &json!({ "stateMachineArn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the machine to be readable, got {status} with {described:?}"
        );
        assert_eq!(
            described.get("definition").and_then(Value::as_str),
            Some(definition.to_string().as_str()),
            "case {case:?}: expected the stored definition to be read back, got {described:?}"
        );
    }
}

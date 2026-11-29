// SPDX-License-Identifier: CC0-1.0

//! The MESSAGE `TestState` refuses a definition with, driven over this service's own wire
//! protocol (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`)
//! through the production `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. a definition defect `TestState` finds is stated in the SAME envelope every state
//!    machine definition of this service is refused in — `Invalid State Machine
//!    Definition: '<code>: <detail> at <position>'` — because the single state the
//!    operation "accepts the definition of" is judged as the one state of a state
//!    machine: the position is therefore inside that machine, under the synthetic name
//!    the operation declares the state as, so a client parses a refusal of one state
//!    exactly as it parses a refusal of a whole definition;
//! 2. a member the state object does not carry AT ALL is the request's own object
//!    missing it, reported as that member on its own with no position: there is no
//!    definition around it to place it in;
//! 3. the same state WITHOUT the offending member is tested rather than refused, so what
//!    rule 1 reports is the member and not the state type.
//!
//! The rows differ along what rule 1 generalises over: the member the language does not
//! declare there (`Assign` on the two types that end an execution, the `Task`-only
//! `Resource` on three other types), the state TYPE carrying it, and whether the request
//! named a `stateName` — a definition sent WITH one is a state machine definition, whose
//! refusal states the same envelope and the state's own declared name.
//!
//! The harness (`Emulator`, `error_code`, `string`) is the one `state_machine_lifecycle`
//! builds; `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The name `TestState` declares the ONE state a request sends alone under, which is
/// where its diagnostics are located.
const SYNTHETIC_STATE: &str = "StateName";

/// The envelope every `InvalidDefinition` of this service states its subjects in.
fn refusal(subject: &str) -> String {
    format!("Invalid State Machine Definition: '{subject}'")
}

/// The subject a schema defect states: the code, the detail, and the position.
fn unsupported(member: &str, location: &str) -> String {
    format!("SCHEMA_VALIDATION_FAILED: Field '{member}' is not supported at {location}")
}

/// `TestState` with `definition` and the members `extra` carries beside it.
async fn test_state(emulator: &Emulator, definition: &Value, extra: Value) -> (u16, Value) {
    let mut request = json!({ "definition": definition.to_string(), "input": "{}" });
    for (member, value) in extra.as_object().expect("the row's members") {
        request[member] = value.clone();
    }
    emulator.call("TestState", &request).await
}

/// A member the language does not declare for the state's type is refused in the
/// definition envelope, located inside the machine the single state is judged as.
#[tokio::test]
async fn an_unsupported_member_is_refused_in_the_definition_envelope() {
    let emulator = Emulator::new();

    // (case, the state sent alone, the member the refusal must name). The rows differ
    // along the member and along the state TYPE that does not declare it: `Assign` is a
    // field of every type except the two that end an execution, and `Resource` is the
    // `Task` type's own.
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "Assign on a Succeed state",
            json!({ "QueryLanguage": "JSONata", "Type": "Succeed", "Assign": { "x": 1 } }),
            "Assign",
        ),
        (
            "Assign on a Fail state",
            json!({
                "QueryLanguage": "JSONata",
                "Type": "Fail",
                "Error": "Boom",
                "Cause": "the row fails on purpose",
                "Assign": { "x": 1 },
            }),
            "Assign",
        ),
        (
            "Resource on a Pass state",
            json!({
                "Type": "Pass",
                "Resource": "arn:aws:lambda:us-west-2:000000000000:function:nothing",
                "End": true,
            }),
            "Resource",
        ),
        (
            "Resource on a Wait state",
            json!({
                "Type": "Wait",
                "Seconds": 1,
                "Resource": "arn:aws:lambda:us-west-2:000000000000:function:nothing",
                "End": true,
            }),
            "Resource",
        ),
        (
            "Resource on a Succeed state",
            json!({
                "Type": "Succeed",
                "Resource": "arn:aws:lambda:us-west-2:000000000000:function:nothing",
            }),
            "Resource",
        ),
    ];

    for (case, state, member) in &rows {
        let (status, body) = test_state(&emulator, state, json!({})).await;
        let code = error_code(&body);
        let expected = refusal(&unsupported(member, &format!("/States/{SYNTHETIC_STATE}")));
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "InvalidDefinition", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} {code} with {body:?}"
        );
    }

    // The same member inside a FULL definition, named by `stateName`: the envelope and
    // the sentence are the same, and the position is the state's own declared name — so
    // the two forms of the request are parsed the same way.
    for (case, state, member) in &rows {
        let definition = json!({
            "StartAt": "Only",
            "States": { "Only": state },
        });
        let (status, body) = test_state(
            &emulator,
            &definition,
            json!({ "stateName": "Only", "roleArn": ROLE_ARN }),
        )
        .await;
        let code = error_code(&body);
        let expected = refusal(&unsupported(member, "/States/Only"));
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "InvalidDefinition", Some(expected.as_str())),
            "case {case:?} named by stateName: expected {expected:?}, got {status} {code} with \
             {body:?}"
        );
    }
}

/// A state object carrying no `Type` at all is the request's own object missing a
/// member: one sentence naming it, with no position and no envelope.
#[tokio::test]
async fn a_member_the_state_object_lacks_is_named_on_its_own() {
    let emulator = Emulator::new();

    // The rows differ along which required member is missing: the one every state owes,
    // and the one the type it declares owes.
    for (case, state, member) in [
        ("a state object with no Type", json!({ "End": true }), "Type"),
        ("an empty state object", json!({}), "Type"),
        (
            "a Task state with no work to perform",
            json!({ "Type": "Task", "End": true }),
            "Resource",
        ),
        (
            "a Choice state with no rules",
            json!({ "Type": "Choice" }),
            "Choices",
        ),
    ] {
        let (status, body) = test_state(&emulator, &state, json!({})).await;
        let code = error_code(&body);
        let expected = format!("Missing required field: '{member}'");
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "InvalidDefinition", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} {code} with {body:?}"
        );
    }
}

/// The control: the same shapes WITHOUT the member the language does not declare there
/// are tested, each reaching the status its own type computes — so the refusals above
/// are about the member and not about the state.
#[tokio::test]
async fn the_same_state_without_the_member_is_tested() {
    let emulator = Emulator::new();

    for (case, state, status_wanted) in [
        (
            "a Succeed state",
            json!({ "QueryLanguage": "JSONata", "Type": "Succeed" }),
            "SUCCEEDED",
        ),
        (
            "a Fail state",
            json!({
                "QueryLanguage": "JSONata",
                "Type": "Fail",
                "Error": "Boom",
                "Cause": "the row fails on purpose",
            }),
            "FAILED",
        ),
        (
            "a Pass state",
            json!({ "Type": "Pass", "End": true }),
            "SUCCEEDED",
        ),
        (
            "a Wait state",
            json!({ "Type": "Wait", "Seconds": 1, "End": true }),
            "SUCCEEDED",
        ),
    ] {
        let (status, body) = test_state(&emulator, &state, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the state to be tested, got {status} with {body:?}"
        );
        assert_eq!(
            string(&body, "status"),
            status_wanted,
            "case {case:?}: expected the status its own type computes, got {body:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE a `Task` state's `Resource` that is no resource ARN is refused by.
//!
//! RULE: a `Task` state's `Resource` identifies the task to execute as an ARN, and text
//! that identifies one in none of the forms the Amazon States Language defines is a defect
//! of the language's SCHEMA: every operation that judges a definition refuses it
//! `InvalidDefinition` under `SCHEMA_VALIDATION_FAILED`, by ONE FIXED sentence — "Value is
//! not a valid resource ARN" — whose only variable neighbour is the place the offending
//! member sits at, which the refusal states after it. The sentence quotes NOTHING of the
//! submitted document: the value that broke the rule never reaches the caller through it,
//! however that value is written.
//!
//! WHICH forms the language defines, and that a well-formed ARN naming an integration this
//! emulator makes no call for is created, is `task_resource_forms`'s table; this suite is
//! about the sentence and about what it does not carry, over values that differ along WHAT
//! makes each no resource ARN: a resource named by its bare name, a bare action word, an
//! ARN of another service's resource, an ARN of this service naming no action, a value
//! carrying the quoting a sentence would have to escape, and one far longer than any
//! sentence would quote in full.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes.
//!
//! The harness (`Emulator`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The name the one state of every definition below is declared under.
const STATE: &str = "Add";

/// The state name `TestState` reports the ONE state its request carries under, which is
/// where the location of a diagnostic about that state is rooted.
const SINGLE_STATE: &str = "StateName";

/// The code every defect of the Amazon States Language's own schema is reported under,
/// written out rather than read off this service's own constant.
const SCHEMA_VALIDATION_FAILED: &str = "SCHEMA_VALIDATION_FAILED";

/// The one sentence such a `Resource` is stated by, written out rather than read off this
/// service's own constant, so a change to the constant cannot keep this test green.
const NOT_A_RESOURCE_ARN: &str = "Value is not a valid resource ARN";

/// The wrapper every refusal of a definition is stated inside.
const INVALID_DEFINITION: &str = "Invalid State Machine Definition";

/// Every value the rule refuses, each differing from the others along WHAT makes it no
/// resource ARN.
///
/// The first row is the one a recording of this API carries — a Lambda function named by
/// its NAME rather than by its ARN — and the rest span the neighbouring ways a value can
/// name no task: a bare action word, an ARN of another service's resource, an ARN of this
/// service's own namespace naming no action to call, a value carrying the quote and the
/// marks a sentence quoting it would have to escape, and a value longer than any sentence
/// would carry in full.
fn refused() -> Vec<(&'static str, String)> {
    vec![
        (
            "a function named by its name rather than by its ARN",
            "sim2real-xsvc-fn-44dd8b1fe014".to_string(),
        ),
        ("a bare action word", "sendMessage".to_string()),
        (
            "an ARN of another service's resource",
            "arn:aws:sqs:us-west-2:000000000000:orders".to_string(),
        ),
        (
            "an ARN of this service naming no action of a service",
            "arn:aws:states:::sqs".to_string(),
        ),
        (
            "a value carrying the quoting a sentence would escape",
            "it's \"not\" an arn".to_string(),
        ),
        ("a value longer than a sentence would quote", "x".repeat(600)),
    ]
}

/// A one-state definition whose `Task` state names `resource` as its work.
fn calling(resource: &str) -> Value {
    json!({
        "StartAt": STATE,
        "States": { STATE: { "Type": "Task", "Resource": resource, "End": true } },
    })
}

/// The whole refusal such a definition earns: the wrapper, the code, the sentence and the
/// place the member sits at.
fn refusal(location: &str) -> String {
    format!("{INVALID_DEFINITION}: '{SCHEMA_VALIDATION_FAILED}: {NOT_A_RESOURCE_ARN} at {location}'")
}

/// `CreateStateMachine` refuses every such `Resource` with the one sentence, and quotes no
/// part of the value that broke the rule.
#[tokio::test]
async fn a_create_states_the_one_sentence_and_quotes_no_part_of_the_value() {
    let emulator = Emulator::new();
    let expected = refusal(&format!("/States/{STATE}/Resource"));
    for (index, (case, resource)) in refused().iter().enumerate() {
        let (status, answered) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("not-an-arn-{index}"),
                    "definition": calling(resource).to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        let code = error_code(&answered);
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {answered:?}"
        );
        let message = string(&answered, "message");
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
        // The value is the caller's own text: a sentence that does not carry it cannot
        // carry any part of it either, so the whole value and its head are both absent.
        let head: String = resource.chars().take(8).collect();
        assert!(
            !message.contains(resource.as_str()) && !message.contains(&head),
            "case {case:?}: expected the message to quote none of {resource:?}, got {message:?}"
        );
    }
}

/// `ValidateStateMachineDefinition` reports the same rule as ONE error diagnostic: the
/// schema code, the sentence as the whole message, and the member's own location.
#[tokio::test]
async fn a_validation_reports_one_diagnostic_whose_message_is_the_sentence() {
    let emulator = Emulator::new();
    for (case, resource) in refused() {
        let answered = validate(
            &emulator,
            case,
            &json!({ "definition": calling(&resource).to_string() }),
        )
        .await;
        assert_eq!(
            result_of(&answered),
            "FAIL",
            "case {case:?}: expected FAIL, got {answered:?}"
        );
        let reported: Vec<(String, String, String, String)> = diagnostics(&answered)
            .iter()
            .map(|diagnostic| {
                let member = |name: &str| {
                    diagnostic
                        .get(name)
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                };
                (
                    member("severity"),
                    member("code"),
                    member("location"),
                    member("message"),
                )
            })
            .collect();
        let expected = vec![(
            "ERROR".to_string(),
            SCHEMA_VALIDATION_FAILED.to_string(),
            format!("/States/{STATE}/Resource"),
            NOT_A_RESOURCE_ARN.to_string(),
        )];
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}

/// `TestState` states the same sentence for the one state its request carries, at that
/// state's own position, and states it whether or not the request carries the `roleArn` a
/// `Task` state's work would be performed as.
#[tokio::test]
async fn test_state_states_the_same_sentence_at_the_single_state() {
    let emulator = Emulator::new();
    let expected = refusal(&format!("/States/{SINGLE_STATE}/Resource"));
    // (case, the members the request carries beside the state under test)
    let carried: Vec<(&str, Value)> = vec![
        ("no role at all", json!({})),
        (
            "the role the work would be performed as",
            json!({ "roleArn": ROLE_ARN }),
        ),
    ];
    for (case, resource) in refused() {
        for (role, members) in &carried {
            let state = json!({ "Type": "Task", "Resource": resource, "End": true });
            let mut body = json!({ "definition": state.to_string() });
            for (member, value) in members.as_object().expect("the members of a request") {
                body[member] = value.clone();
            }
            let (status, answered) = emulator.call("TestState", &body).await;
            let code = error_code(&answered);
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidDefinition"),
                "case {case:?} with {role:?}: expected 400 InvalidDefinition, got {status} {code} \
                 with {answered:?}"
            );
            let message = string(&answered, "message");
            assert_eq!(
                message, expected,
                "case {case:?} with {role:?}: expected the message {expected:?}, got {message:?}"
            );
        }
    }
}

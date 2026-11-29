// SPDX-License-Identifier: CC0-1.0

//! A misspelled member of the request a `Task` state's payload template builds, judged
//! where the definition is SUBMITTED.
//!
//! RULE: a `Task` state's service integration performs one API operation, and the
//! document the state's payload template builds IS that operation's request — so the
//! members that request may carry are the invoked operation's own input members, which
//! are a fact of the invoked model rather than of the Amazon States Language. That set is
//! closed: a field naming none of those members is refused `InvalidDefinition` where the
//! definition is submitted, located at the template that carries it, and a field that is
//! a NEAR MISS of one of them (one edit away, or the same name in another case) is that
//! member mistyped, so the refusal names the member it was meant to be as well.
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
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};

use crate::definition_validation::{result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The name the one state of every definition below is declared under.
const STATE: &str = "Work";

/// A one-state definition whose `Task` state calls `resource` with `parameters`.
fn calling(resource: &str, parameters: Value) -> Value {
    json!({
        "StartAt": STATE,
        "States": {
            STATE: {
                "Type": "Task",
                "Resource": resource,
                "Parameters": parameters,
                "End": true,
            },
        },
    })
}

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

/// The one subject of such a refusal: the code, the sentence and the template it was
/// found at.
fn subject(field: &str, meant: Option<&str>) -> String {
    let stated = format!(
        "{SCHEMA_VALIDATION_FAILED}: The field \"{field}\" is not supported by Step Functions"
    );
    let hint = match meant {
        Some(meant) => format!(". Did you mean '{meant}'?"),
        None => String::new(),
    };
    format!("{stated}{hint} at /States/{STATE}/Parameters")
}

/// The refusal message a definition whose template carries `field` — and nothing else
/// wrong — is stated by.
fn refusal(field: &str, meant: Option<&str>) -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: '{}'",
        subject(field, meant)
    )
}

/// Every field the rule reports: the integration, the request it builds, the field that
/// names no member of the invoked operation, and the member that field was meant to be
/// where it is a near miss of one.
///
/// The rows differ along the INTEGRATION whose request is built (a queue's send, a
/// function's invocation, a topic's publish, an item written to a table, this service's
/// own nested execution, an event publication), along the integration FAMILY that names
/// it (the optimized one, and the AWS SDK one, whose request is the same operation's),
/// along WHAT was mistyped (a character dropped, one added, one substituted, two
/// transposed, the case of a character inside the name) and along whether the field is a
/// near miss of a member at all — a field no member is one edit from names no member
/// either, and is reported without a member to suggest.
/// The member sets are the invoked models' own, each read by the `smithy_query` the table
/// stating them names (`state::integration::ADMITTED_PARAMETERS`).
fn unsupported() -> Vec<(&'static str, &'static str, Value, &'static str, Option<&'static str>)> {
    vec![
        (
            "a dropped character in a queue send's body",
            "arn:aws:states:::sqs:sendMessage",
            json!({ "QueueUrl": "https://example.invalid/q", "MessageBdy": "hi" }),
            "MessageBdy",
            Some("MessageBody"),
        ),
        (
            "an added character in a queue send's destination",
            "arn:aws:states:::sqs:sendMessage",
            json!({ "QueueUrll": "https://example.invalid/q", "MessageBody": "hi" }),
            "QueueUrll",
            Some("QueueUrl"),
        ),
        (
            "a substituted character in a function invocation's name",
            "arn:aws:states:::lambda:invoke",
            json!({ "FunctionNane": "greet", "Payload": {} }),
            "FunctionNane",
            Some("FunctionName"),
        ),
        (
            "two transposed characters in a function invocation's payload",
            "arn:aws:states:::lambda:invoke",
            json!({ "FunctionName": "greet", "Paylaod": {} }),
            "Paylaod",
            Some("Payload"),
        ),
        (
            "the case of a character inside a publish's message",
            "arn:aws:states:::sns:publish",
            json!({ "TopicArn": "arn:aws:sns:us-west-2:000000000000:news", "MEssage": "hi" }),
            "MEssage",
            Some("Message"),
        ),
        (
            "a dropped character in an item write's table",
            "arn:aws:states:::dynamodb:putItem",
            json!({ "TabeName": "orders", "Item": {} }),
            "TabeName",
            Some("TableName"),
        ),
        (
            "a misspelling through the AWS SDK integration family",
            "arn:aws:states:::aws-sdk:dynamodb:putItem",
            json!({ "TableName": "orders", "Itm": {} }),
            "Itm",
            Some("Item"),
        ),
        (
            "a misspelling of a nested execution's own member",
            "arn:aws:states:::states:startExecution",
            json!({
                "StateMachineArnn": "arn:aws:states:us-west-2:000000000000:stateMachine:child",
                "Input": {},
            }),
            "StateMachineArnn",
            Some("StateMachineArn"),
        ),
        (
            "a misspelling of an event publication's entries",
            "arn:aws:states:::events:putEvents",
            json!({ "Entires": [] }),
            "Entires",
            Some("Entries"),
        ),
        (
            "a field no member of the queue's send is a near miss of",
            "arn:aws:states:::sqs:sendMessage",
            json!({ "QueueUrl": "https://example.invalid/q", "MessageBody": "hi", "Trace": true }),
            "Trace",
            None,
        ),
        (
            "a member of ANOTHER operation of the same service",
            "arn:aws:states:::dynamodb:getItem",
            json!({ "TableName": "orders", "Key": {}, "Item": {} }),
            "Item",
            None,
        ),
    ]
}

/// Every such field is refused where the definition is submitted, naming the member it
/// was meant to be where it is a near miss of one.
///
/// A row whose field drops a member the invoked operation REQUIRES earns a second subject
/// for the member the request then owes, which is the other half of the same rule
/// (`state::integration::REQUIRED_PARAMETERS`), so the subject this rule states is
/// asserted inside the message and the whole message is pinned for a row that earns it
/// alone.
#[tokio::test]
async fn a_field_naming_no_member_of_the_invoked_api_is_refused() {
    let emulator = Emulator::new();
    for (index, (case, resource, parameters, field, meant)) in unsupported().iter().enumerate() {
        let definition = calling(resource, parameters.clone());
        let (status, code, message) =
            created(&emulator, &format!("unsupported-{index}"), &definition).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {message:?}"
        );
        let stated = subject(field, *meant);
        assert!(
            message.contains(&stated),
            "case {case:?}: expected the message to state {stated:?}, got {message:?}"
        );
    }

    // The whole message, for a misspelling of a member the invoked operation does not
    // require: this rule's subject and nothing beside it.
    let definition = calling(
        "arn:aws:states:::sqs:sendMessage",
        json!({ "QueueUrl": "https://example.invalid/q", "MessageBody": "hi", "DelaySecnds": 1 }),
    );
    let (status, code, message) = created(&emulator, "misspelled-alone", &definition).await;
    let expected = refusal("DelaySecnds", Some("DelaySeconds"));
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidDefinition"),
        "case \"one misspelling alone\": expected 400 InvalidDefinition, got {status} {code} with \
         {message:?}"
    );
    assert_eq!(
        message, expected,
        "case \"one misspelling alone\": expected the message {expected:?}, got {message:?}"
    );
}

/// And `ValidateStateMachineDefinition` reports `FAIL` for each of them, so what a create
/// refuses and what a validation reports cannot disagree.
#[tokio::test]
async fn a_validation_fails_for_every_unsupported_field() {
    let emulator = Emulator::new();
    for (case, resource, parameters, _field, _meant) in unsupported() {
        let body = json!({ "definition": calling(resource, parameters).to_string() });
        let answered = validate(&emulator, case, &body).await;
        assert_eq!(
            result_of(&answered),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {answered:?}"
        );
    }
}

/// The counterpart: a request whose every field names a member the invoked API admits is
/// built, and so is one whose integration this service states no member set for.
///
/// The rows differ along WHY the field is not reported: it is a member the operation
/// admits (under the invoked model's spelling and under the integration's), it is a member
/// written for evaluation (`"<name>.$"`), it is nested inside a member rather than a
/// member itself, or the integration is one no member set is stated for at all —
/// including one of a service this emulator makes no call for.
#[tokio::test]
async fn a_request_whose_fields_the_api_admits_is_built_as_the_definition_wrote_it() {
    // (case, the Resource, the request the template builds)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "every member the operation admits",
            "arn:aws:states:::sqs:sendMessage",
            json!({
                "QueueUrl": "https://example.invalid/q",
                "MessageBody": "hi",
                "DelaySeconds": 1,
                "MessageGroupId": "g",
            }),
        ),
        (
            "a member under the invoked model's own spelling",
            "arn:aws:states:::states:startExecution",
            json!({
                "stateMachineArn": "arn:aws:states:us-west-2:000000000000:stateMachine:child",
                "input": {},
            }),
        ),
        (
            "a member written for evaluation",
            "arn:aws:states:::sqs:sendMessage",
            json!({ "QueueUrl.$": "$.queue", "MessageBody.$": "$.body" }),
        ),
        (
            "a field NESTED inside a member rather than a member itself",
            "arn:aws:states:::dynamodb:putItem",
            json!({ "TableName": "orders", "Item": { "TabeName": { "S": "x" } } }),
        ),
        (
            "an integration no member set is stated for",
            "arn:aws:states:::codebuild:startBuild",
            json!({ "ProjectNam": "nightly" }),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, resource, parameters)) in rows.iter().enumerate() {
        let definition = calling(resource, parameters.clone());
        let (status, code, message) =
            created(&emulator, &format!("placed-{index}"), &definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the definition to be created, got {status} {code} with \
             {message:?}"
        );
        let body = json!({ "definition": definition.to_string() });
        let answered = validate(&emulator, case, &body).await;
        assert_eq!(
            result_of(&answered),
            VALIDATION_RESULT_OK,
            "case {case:?}: expected {VALIDATION_RESULT_OK}, got {answered:?}"
        );
    }
}

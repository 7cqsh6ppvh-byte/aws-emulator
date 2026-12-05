// SPDX-License-Identifier: CC0-1.0

//! A `Task` state's `Resource` that is no resource ARN naming a task, judged where the
//! definition is SUBMITTED.
//!
//! RULE: every form the Amazon States Language defines for a `Task` state's `Resource`
//! is an ARN naming work to do, so a value outside those forms — text written outside
//! the shape every ARN has, and an ARN that names no task — is a defect of the language's
//! SCHEMA: it is refused `InvalidDefinition` whose message states the schema code and the
//! ONE fixed sentence that breach is worded with, placed at the JSON path of the field
//! that carries it — `Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value
//! is not a valid resource ARN at /States/<state>/Resource'`. The path of the field is
//! the only part of the message that varies: none of the submitted value is quoted back.
//!
//! This suite drives the rule over the CLASS of values that are no ARN at all — the class
//! a definition naming a function by its NAME rather than by its ARN falls in — over the
//! paths the field can sit at, and over every operation that judges a definition.
//! `task_resource_forms.rs` is the same rule asked of which FORMS the language admits,
//! and the last test below holds the two halves to the one sentence.
//!
//! Driven end to end over this service's own wire protocol through the production
//! router, so what is asserted is what a signed SDK request observes, and asked of every
//! operation that judges a definition: `CreateStateMachine`, `UpdateStateMachine`,
//! `ValidateStateMachineDefinition` and `TestState`.
//!
//! The harness (`Emulator`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::{
    NOT_A_RESOURCE_ARN_MESSAGE, SCHEMA_VALIDATION_FAILED,
};
use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL,
};

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{create_machine, error_code, string, Emulator, ROLE_ARN};

/// The name the one state of the definitions below is declared under, unless the row
/// varies it.
const STATE: &str = "Add";

/// The name `TestState` declares the one state a request sends alone under, which is
/// where its diagnostics are located (`test_state_definition_refusal_envelope.rs`).
const SYNTHETIC_STATE: &str = "StateName";

/// A definition whose single `Task` state, declared as `state`, names `resource` as its
/// work.
fn calling_at(state: &str, resource: &str) -> Value {
    json!({
        "StartAt": state,
        "States": { state: { "Type": "Task", "Resource": resource, "End": true } },
    })
}

/// A definition whose single `Task` state is declared under [`STATE`].
fn calling(resource: &str) -> Value {
    calling_at(STATE, resource)
}

/// The whole message such a refusal states: the service's envelope over the one subject
/// the broken schema earns, at `location`.
fn refusal(location: &str) -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: \
         '{SCHEMA_VALIDATION_FAILED}: {NOT_A_RESOURCE_ARN_MESSAGE} at {location}'"
    )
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

/// Every `Resource` that is no resource ARN at all, each row differing from the others
/// along WHAT puts it outside the shape of one.
///
/// The shape of an ARN is `arn:<partition>:<namespace>:<region>:<account>:<resource>`,
/// so the rows span: text with no ARN structure whatever (a function's bare name — the
/// class a definition that names a function by name instead of by ARN falls in — a name
/// with a qualifier after it, a bare action word, a URL), text that begins the structure
/// and stops short of it (the literal alone, and one, two and three fields of it), text
/// that carries every field with one of the three that must be named left empty
/// (partition, namespace, resource), and text that is an ARN but for the case of the
/// literal or a character before it.
fn not_resource_arns() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a function named by its bare name", "sim2real-xsvc-fn"),
        ("a function name with digits and hyphens", "order-sink-01b2c3"),
        ("a function name with a qualifier after it", "greet:live"),
        ("a bare word that reads like an action", "sendMessage"),
        (
            "the URL a function is invoked at",
            "https://lambda.us-west-2.amazonaws.com/2015-03-31/functions/greet/invocations",
        ),
        ("the ARN literal on its own", "arn"),
        ("the ARN literal and nothing after it", "arn:"),
        ("a partition and no more", "arn:aws"),
        ("a namespace and no more", "arn:aws:lambda"),
        ("a region and no more", "arn:aws:lambda:us-west-2"),
        (
            "every field but the account and the resource",
            "arn:aws:lambda:us-west-2:000000000000",
        ),
        ("an empty partition", "arn::states:::sqs:sendMessage"),
        (
            "an empty namespace",
            "arn:aws::us-west-2:000000000000:function:greet",
        ),
        (
            "an empty resource part",
            "arn:aws:lambda:us-west-2:000000000000:",
        ),
        ("an empty resource part of this service", "arn:aws:states:::"),
        (
            "the ARN literal in upper case",
            "ARN:aws:states:::sqs:sendMessage",
        ),
        (
            "a character before the ARN literal",
            " arn:aws:states:::sqs:sendMessage",
        ),
    ]
}

/// A `Resource` that is no resource ARN is refused where the definition is submitted,
/// with the schema code, the fixed sentence and the field's path — and with none of the
/// submitted value in the message.
#[tokio::test]
async fn a_task_resource_that_is_no_resource_arn_breaks_the_fields_schema() {
    let emulator = Emulator::new();
    let expected = refusal(&format!("/States/{STATE}/Resource"));
    for (index, (case, resource)) in not_resource_arns().iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("no-arn-{index}"), &calling(resource)).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {code} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(resource),
            "case {case:?}: expected the message to quote none of {resource:?}, got {message:?}"
        );
    }
}

/// The ONLY part of the message that varies is the path of the field: the same value is
/// refused with the same sentence at whatever path the `Resource` carrying it sits.
///
/// The rows differ along what the path is built from: the name the state is declared
/// under (an ordinary one, one carrying a space, one carrying a character a path segment
/// also uses) and the nesting the state sits in (the machine itself, a `Map`'s item
/// processor, a `Parallel` branch).
#[tokio::test]
async fn the_path_of_the_field_is_the_only_variable_part() {
    let emulator = Emulator::new();
    let resource = "sim2real-xsvc-fn";
    let task = json!({ "Type": "Task", "Resource": resource, "End": true });

    // (case, the definition submitted, the path the subject must be placed at)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a state of the machine itself",
            calling_at("Add", resource),
            "/States/Add/Resource".to_string(),
        ),
        (
            "a state name carrying a space",
            calling_at("Add The Thing", resource),
            "/States/Add The Thing/Resource".to_string(),
        ),
        (
            "a state of a Map's item processor",
            json!({
                "StartAt": "M",
                "States": {
                    "M": {
                        "Type": "Map",
                        "ItemProcessor": {
                            "StartAt": "Add",
                            "States": { "Add": task.clone() },
                        },
                        "End": true,
                    },
                },
            }),
            "/States/M/ItemProcessor/States/Add/Resource".to_string(),
        ),
        (
            "a state of a Parallel branch",
            json!({
                "StartAt": "P",
                "States": {
                    "P": {
                        "Type": "Parallel",
                        "Branches": [{ "StartAt": "Add", "States": { "Add": task } }],
                        "End": true,
                    },
                },
            }),
            "/States/P/Branches[0]/States/Add/Resource".to_string(),
        ),
    ];

    for (index, (case, definition, location)) in rows.iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("no-arn-at-{index}"), definition).await;
        let expected = refusal(location);
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, "InvalidDefinition", expected.as_str()),
            "case {case:?}: expected {expected:?}, got {status} {code} with {message:?}"
        );
    }
}

/// Every operation that judges a definition reports the same breach: a create and an
/// update refuse it in the one envelope, a validation reports it as one `ERROR`
/// diagnostic carrying the same code, sentence and path, and `TestState` refuses the
/// state it is sent alone inside the machine it judges it as.
#[tokio::test]
async fn every_operation_that_judges_a_definition_reports_the_same_breach() {
    let emulator = Emulator::new();
    let resource = "order-sink-01b2c3";
    let location = format!("/States/{STATE}/Resource");
    let expected = refusal(&location);

    // A create refuses it, and created nothing: an update of a state machine that WAS
    // created with a well-formed definition refuses the same document the same way.
    let (status, code, message) = created(&emulator, "judged", &calling(resource)).await;
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (400, "InvalidDefinition", expected.as_str()),
        "case \"a create\": expected {expected:?}, got {status} {code} with {message:?}"
    );

    let function = "arn:aws:lambda:us-west-2:000000000000:function:order-sink-01b2c3";
    let well_formed = calling(function).to_string();
    let arn = create_machine(&emulator, "judged", &well_formed).await;

    // The created definition is what a read answers, so the update below acts on a state
    // machine whose definition is the well-formed one.
    let (status, answered) = emulator
        .call("DescribeStateMachine", &json!({ "stateMachineArn": &arn }))
        .await;
    assert_eq!(
        (status, string(&answered, "definition").as_str()),
        (200, well_formed.as_str()),
        "case \"the created definition read back\": got {status} with {answered:?}"
    );

    let (status, answered) = emulator
        .call(
            "UpdateStateMachine",
            &json!({ "stateMachineArn": &arn, "definition": calling(resource).to_string() }),
        )
        .await;
    assert_eq!(
        (
            status,
            error_code(&answered).as_str(),
            string(&answered, "message").as_str()
        ),
        (400, "InvalidDefinition", expected.as_str()),
        "case \"an update\": expected {expected:?}, got {status} with {answered:?}"
    );

    // And the refused update changed nothing: the definition the create stored is still
    // what a read answers.
    let (status, answered) = emulator
        .call("DescribeStateMachine", &json!({ "stateMachineArn": &arn }))
        .await;
    assert_eq!(
        (status, string(&answered, "definition").as_str()),
        (200, well_formed.as_str()),
        "case \"the definition after a refused update\": got {status} with {answered:?}"
    );

    // A validation reports the same subject as one diagnostic of its own.
    let answered = validate(
        &emulator,
        "a validation",
        &json!({ "definition": calling(resource).to_string() }),
    )
    .await;
    assert_eq!(
        result_of(&answered),
        VALIDATION_RESULT_FAIL,
        "case \"a validation\": expected {VALIDATION_RESULT_FAIL}, got {answered:?}"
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
                member("message"),
                member("location"),
            )
        })
        .collect();
    assert_eq!(
        reported,
        vec![(
            "ERROR".to_string(),
            SCHEMA_VALIDATION_FAILED.to_string(),
            NOT_A_RESOURCE_ARN_MESSAGE.to_string(),
            location.clone(),
        )],
        "case \"a validation\": expected one error at the Resource, got {answered:?}"
    );

    // `TestState` judges the single state it is sent as the one state of a machine, so
    // the same subject is placed at the name that operation declares it under.
    let (status, answered) = emulator
        .call(
            "TestState",
            &json!({
                "definition": json!({ "Type": "Task", "Resource": resource, "End": true })
                    .to_string(),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    let stated = refusal(&format!("/States/{SYNTHETIC_STATE}/Resource"));
    assert_eq!(
        (
            status,
            error_code(&answered).as_str(),
            string(&answered, "message").as_str()
        ),
        (400, "InvalidDefinition", stated.as_str()),
        "case \"a test of one state\": expected {stated:?}, got {status} with {answered:?}"
    );
}

/// The rule is ONE sentence for both halves of it: a value that IS a resource ARN and
/// names work in none of the language's forms is stated with the same subject — the same
/// code, the same sentence, the same place — as text that is no ARN at all, and quotes
/// none of the submitted value either.
///
/// The rows differ along what kind of ARN names no task: another service's resource, a
/// resource of the service a task may invoke a function of, this service's own namespace
/// naming no action to call, and an activity ARN carrying no name.
#[tokio::test]
async fn a_well_formed_arn_naming_no_task_states_the_same_sentence() {
    let emulator = Emulator::new();
    let expected = refusal(&format!("/States/{STATE}/Resource"));

    // (case, the Resource the definition names)
    let rows: Vec<(&str, &str)> = vec![
        (
            "another service's resource",
            "arn:aws:sqs:us-west-2:000000000000:orders",
        ),
        (
            "a resource of the service a task may invoke a function of",
            "arn:aws:lambda:us-west-2:000000000000:layer:shared",
        ),
        (
            "this service's namespace naming no action",
            "arn:aws:states:::sqs",
        ),
        (
            "an activity ARN carrying no name",
            "arn:aws:states:us-west-2:000000000000:activity:",
        ),
    ];

    for (index, (case, resource)) in rows.iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("arn-no-task-{index}"), &calling(resource)).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, "InvalidDefinition", expected.as_str()),
            "case {case:?}: expected {expected:?}, got {status} {code} with {message:?}"
        );
        assert!(
            !message.contains(resource),
            "case {case:?}: expected the message to quote none of {resource:?}, got {message:?}"
        );
    }
}

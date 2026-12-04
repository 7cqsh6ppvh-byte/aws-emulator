// SPDX-License-Identifier: CC0-1.0

//! How the refusal of an EXPRESS definition that asks for an integration pattern only the
//! STANDARD workflow type performs is RENDERED, byte for byte, driven end to end over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production router.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > Where the unsupported pattern is a DIAGNOSTIC of the submitted document, its sentence
//! > is closed by its own space, so the subject the refusal quotes reads
//! > `<code>: <sentence>  at <location>` — two spaces before the place, where every other
//! > diagnostic of a definition has one — and the same sentence reported as the CAUSE of an
//! > execution that failed at the state ends at its last word.
//!
//! One rendering per operation that reads a definition: `CreateStateMachine` and
//! `UpdateStateMachine` quote the subject inside their `InvalidDefinition` message, and
//! `ValidateStateMachineDefinition` reports the same `message` and `location` as members of
//! its own diagnostic — one walk answers all three, so none of them can render the sentence
//! differently.
//!
//! The rows differ along what the rule generalises over: the PATTERN asked for (the callback
//! pattern and the run-a-job pattern, whose one sentence this service words both rules with),
//! the integration it is asked of (a queue, a function, a container task, a query of a
//! service not mounted beside this one), the revision of the pattern, the name of the
//! offending state and how deeply that state is nested — the last of which is what moves the
//! place the subject states.
//!
//! The harness (`Emulator`, `create_machine`, `error_code`, `string`, `ROLE_ARN`) is the one
//! `state_machine_lifecycle` builds, the validation readers are `definition_validation`'s and
//! the EXPRESS create is `sync_execution`'s; `tests/all/main.rs` picks this file up, so each
//! is reached through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::{
    express_pattern_diagnostic, EXPRESS_CALLBACK_UNSUPPORTED, EXPRESS_RUN_A_JOB_UNSUPPORTED,
    RUNTIME_ERROR, SCHEMA_VALIDATION_FAILED,
};
use service_com_amazonaws_sfn_awsstepfunctions::state::INVALID_STATE_MACHINE_DEFINITION;

use crate::definition_validation::{members, validate};
use crate::state_machine_lifecycle::{create_machine, error_code, string, Emulator, ROLE_ARN};
use crate::sync_execution::create_express;

/// One row: the case, the definition to submit, the sentence the refusal must state and the
/// place it must state it at.
struct Row {
    case: &'static str,
    definition: Value,
    stated: String,
    location: String,
}

/// A one-state definition whose `Task` state `state` names `resource`.
fn one_task(state: &str, resource: &str) -> Value {
    json!({
        "StartAt": state,
        "States": { state: { "Type": "Task", "Resource": resource, "End": true } },
    })
}

/// The same `Task` state inside one branch of a `Parallel` state named `parallel`, which is
/// what moves the place the subject states one level down.
fn task_in_a_branch(parallel: &str, state: &str, resource: &str) -> Value {
    json!({
        "StartAt": parallel,
        "States": {
            parallel: {
                "Type": "Parallel",
                "Branches": [one_task(state, resource)],
                "End": true,
            }
        },
    })
}

/// The whole message such a refusal carries: this service's envelope around one subject.
fn refusal(subject: &str) -> String {
    format!("{INVALID_STATE_MACHINE_DEFINITION}: '{subject}'")
}

/// One subject of such a refusal: the code, the detail, and the place it was found. The
/// detail and the place are joined by the ` at ` clause every subject ends with, so a
/// detail closing with its own space is what renders two.
fn subject(detail: &str, location: &str) -> String {
    format!("{SCHEMA_VALIDATION_FAILED}: {detail} at {location}")
}

/// The definitions both tests below span.
fn rows() -> Vec<Row> {
    // (case, the state name, the Resource, the sentence)
    let flat: Vec<(&'static str, &'static str, &'static str, &'static str)> = vec![
        (
            "a queue through the callback pattern",
            "AwaitApproval",
            "arn:aws:states:::sqs:sendMessage.waitForTaskToken",
            EXPRESS_CALLBACK_UNSUPPORTED,
        ),
        (
            "a function through the callback pattern, at a state of another name",
            "HandOverTheToken",
            "arn:aws:states:::lambda:invoke.waitForTaskToken",
            EXPRESS_CALLBACK_UNSUPPORTED,
        ),
        (
            "this service's own nested execution through the callback pattern",
            "AskTheChild",
            "arn:aws:states:::states:startExecution.waitForTaskToken",
            EXPRESS_CALLBACK_UNSUPPORTED,
        ),
        (
            "a container task through the run-a-job pattern",
            "RunTask",
            "arn:aws:states:::ecs:runTask.sync",
            EXPRESS_RUN_A_JOB_UNSUPPORTED,
        ),
        (
            "a query of a service not mounted beside this one, through the pattern's second \
             revision",
            "RunQuery",
            "arn:aws:states:::athena:startQueryExecution.sync:2",
            EXPRESS_RUN_A_JOB_UNSUPPORTED,
        ),
    ];
    let mut rows: Vec<Row> = flat
        .iter()
        .map(|(case, state, resource, stated)| Row {
            case,
            definition: one_task(state, resource),
            stated: express_pattern_diagnostic(stated),
            location: format!("/States/{state}/Resource"),
        })
        .collect();
    // The same defect one level down, which the place states and the rendering does not
    // depend on.
    rows.push(Row {
        case: "the callback pattern inside a Parallel branch",
        definition: task_in_a_branch("Fork", "AwaitApproval", "arn:aws:states:::sqs:sendMessage.waitForTaskToken"),
        stated: express_pattern_diagnostic(EXPRESS_CALLBACK_UNSUPPORTED),
        location: "/States/Fork/Branches[0]/States/AwaitApproval/Resource".to_string(),
    });
    rows
}

/// RULE: `CreateStateMachine` and `UpdateStateMachine` refuse such a definition
/// `InvalidDefinition`, quoting the subject with the sentence closed by its own space.
#[tokio::test]
async fn the_create_quotes_the_recorded_subject_literally() {
    // The RECORDED subject, written out rather than built from this service's own
    // constants: the sentence, the TWO spaces that separate it from the place, and the JSON
    // pointer naming the offending state of the submitted definition.
    const RECORDED: &str = "SCHEMA_VALIDATION_FAILED: Express state machine does not support \
                            '.waitForTaskToken' service integration  at \
                            /States/AwaitApproval/Resource";

    let emulator = Emulator::new();
    let definition = one_task(
        "AwaitApproval",
        "arn:aws:states:::states:startExecution.waitForTaskToken",
    );
    let (status, body) = emulator
        .call(
            "CreateStateMachine",
            &json!({
                "name": "express-pattern-recorded",
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
                "type": "EXPRESS",
            }),
        )
        .await;
    let (code, message) = (error_code(&body), string(&body, "message"));
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidDefinition"),
        "case \"the recorded definition\": expected 400 InvalidDefinition, got {status} {code} \
         with {message:?}"
    );
    let expected = format!("{INVALID_STATE_MACHINE_DEFINITION}: '{RECORDED}'");
    assert_eq!(
        message, expected,
        "case \"the recorded definition\": expected {expected:?}, got {message:?}"
    );
}

/// RULE: `CreateStateMachine` and `UpdateStateMachine` refuse such a definition
/// `InvalidDefinition`, quoting the subject with the sentence closed by its own space.
#[tokio::test]
async fn the_create_and_the_update_quote_the_sentence_the_service_closes_it_with() {
    let emulator = Emulator::new();
    // One EXPRESS state machine the update rows submit the refused definition TO, created
    // from a definition that asks for no pattern at all.
    let standing = create_express(
        &emulator,
        "express-pattern-rendering-standing",
        &json!({"StartAt": "Done", "States": {"Done": {"Type": "Pass", "End": true}}}).to_string(),
    )
    .await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let expected = refusal(&subject(&row.stated, &row.location));

        let (status, body) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("express-pattern-rendering-{index}"),
                    "definition": row.definition.to_string(),
                    "roleArn": ROLE_ARN,
                    "type": "EXPRESS",
                }),
            )
            .await;
        let (code, message) = (error_code(&body), string(&body, "message"));
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition from the create, got {status} {code} \
             with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the create to answer {expected:?}, got {message:?}"
        );

        let (status, body) = emulator
            .call(
                "UpdateStateMachine",
                &json!({
                    "stateMachineArn": &standing,
                    "definition": row.definition.to_string(),
                }),
            )
            .await;
        let (code, message) = (error_code(&body), string(&body, "message"));
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition from the update, got {status} {code} \
             with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the update to answer {expected:?}, got {message:?}"
        );
    }
}

/// RULE: `ValidateStateMachineDefinition` reports the SAME sentence and place as members of
/// its own diagnostic, for every definition the writes above refuse.
#[tokio::test]
async fn the_validation_reports_the_same_sentence_and_place() {
    let emulator = Emulator::new();
    for row in rows() {
        let case = row.case;
        let validated = validate(
            &emulator,
            case,
            &json!({ "definition": row.definition.to_string(), "type": "EXPRESS" }),
        )
        .await;
        assert_eq!(
            members(&validated, "message"),
            vec![row.stated.clone()],
            "case {case:?}: expected the one diagnostic to state {:?}, got {validated:?}",
            row.stated
        );
        assert_eq!(
            members(&validated, "location"),
            vec![row.location.clone()],
            "case {case:?}: expected the diagnostic to be located at {:?}, got {validated:?}",
            row.location
        );
    }
}

/// RULE: the same sentence as the CAUSE of an execution that failed at the state ends at its
/// last word — the space belongs to the document's diagnostic alone.
///
/// The one definition whose pattern an EXPRESS create ACCEPTS and the execution then fails at
/// is this service's own nested execution through the run-a-job pattern, so that is what the
/// rows here run; they differ along the revision of the pattern and the name of the state.
#[tokio::test]
async fn an_execution_that_failed_at_the_state_states_the_sentence_unclosed() {
    let child = r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}"#;
    let emulator = Emulator::new();
    let child_arn = create_machine(&emulator, "express-pattern-rendering-child", child).await;

    // (case, the state name, the Resource)
    let rows: [(&str, &str, &str); 2] = [
        (
            "a nested execution through the run-a-job pattern",
            "CallChild",
            "arn:aws:states:::states:startExecution.sync",
        ),
        (
            "the same integration through the pattern's second revision, at another state",
            "RunTheChildWorkflow",
            "arn:aws:states:::states:startExecution.sync:2",
        ),
    ];

    for (index, (case, state, resource)) in rows.into_iter().enumerate() {
        let definition = json!({
            "StartAt": state,
            "States": {
                state: {
                    "Type": "Task",
                    "Resource": resource,
                    "Parameters": { "StateMachineArn": &child_arn, "Input": {} },
                    "End": true,
                }
            },
        })
        .to_string();
        let machine = create_express(
            &emulator,
            &format!("express-pattern-rendering-run-{index}"),
            &definition,
        )
        .await;
        let answered = emulator
            .ok(
                "StartSyncExecution",
                &json!({ "stateMachineArn": machine, "name": "run" }),
            )
            .await;
        assert_eq!(
            (
                answered.get("status").and_then(Value::as_str),
                answered.get("error").and_then(Value::as_str),
            ),
            (Some("FAILED"), Some(RUNTIME_ERROR)),
            "case {case:?}: expected the run to fail with {RUNTIME_ERROR}, got {answered:?}"
        );
        let cause = string(&answered, "cause");
        assert!(
            cause.contains(EXPRESS_RUN_A_JOB_UNSUPPORTED),
            "case {case:?}: expected the cause to state {EXPRESS_RUN_A_JOB_UNSUPPORTED:?}, got \
             {cause:?}"
        );
        assert!(
            !cause.contains(&express_pattern_diagnostic(EXPRESS_RUN_A_JOB_UNSUPPORTED)),
            "case {case:?}: expected the cause to close the sentence at its last word, got \
             {cause:?}"
        );
    }
}

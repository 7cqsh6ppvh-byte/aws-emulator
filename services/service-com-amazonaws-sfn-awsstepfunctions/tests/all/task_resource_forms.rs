// SPDX-License-Identifier: CC0-1.0

//! Which `Resource` a `Task` state may name, judged where the definition is SUBMITTED.
//!
//! RULE: a `Task` state's `Resource` "uniquely identifies the specific task to execute",
//! and the Amazon States Language fixes the FORMS that identifier takes — a service
//! integration written in this service's own namespace
//! (`arn:<partition>:states:::[aws-sdk:]<service>:<action>`, optionally followed by one
//! of the integration patterns the language defines), an activity of this service, or a
//! function invoked directly. Text outside those forms identifies no task for any
//! execution's data, so it is a defect of the submitted document rather than a failure of
//! one run: it is refused `InvalidDefinition` as the defect of the language's schema it is
//! (`SCHEMA_VALIDATION_FAILED`), by the one fixed sentence the service states such a value
//! with, at the `Resource` that carries it, by every operation that judges a definition —
//! `CreateStateMachine`, `ValidateStateMachineDefinition` and `TestState`, the last of
//! them BEFORE the members the request itself owes.
//!
//! What the rule does NOT judge is which service and which action a well-formed
//! integration ARN names: that is the published integration catalogue's fact, not the
//! language's, so a definition naming an integration this emulator makes no call for —
//! or one Amazon Web Services publishes for no service at all — is created, and the
//! state reports what was not run when an execution reaches it
//! (`task_integrations.rs`, `unmade_integration_status_change_error.rs` and
//! `s3_sdk_task_integration.rs` pin that half).
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes.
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
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The name the one state of every definition below is declared under.
const STATE: &str = "Work";

/// A one-state definition whose `Task` state names `resource` as its work.
fn calling(resource: &str) -> Value {
    json!({
        "StartAt": STATE,
        "States": { STATE: { "Type": "Task", "Resource": resource, "End": true } },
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

/// The refusal message a definition carrying the one problem is refused for is stated by:
/// the service's envelope over that one subject. Nothing of the submitted `Resource` is in
/// it — the sentence is fixed, and the place the member sits at is its only variable part.
fn refusal() -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: '{SCHEMA_VALIDATION_FAILED}: {}'",
        detail()
    )
}

/// The one subject of such a refusal: the code, the sentence and the place it was found.
fn detail() -> String {
    format!("{NOT_A_RESOURCE_ARN_MESSAGE} at /States/{STATE}/Resource")
}

/// Every `Resource` the rule refuses, each differing from the others along WHAT makes it
/// no identifier of a task.
///
/// The forms themselves are the Amazon States Language's own for a `Task` state's
/// `Resource` (the service-integration ARN, the activity ARN and the function ARN), so
/// each row below is outside all three: text that is no ARN at all, an ARN of another
/// service's resource, an ARN of this service naming no action to call, an empty action,
/// an empty service, the AWS SDK family's segment naming no operation, an
/// integration pattern the language does not define — asked of the three patterns'
/// neighbours (a misspelling, a near miss of the run-a-job one, a second revision the
/// language does not publish) — and an integration written at a Region and an account,
/// which the language leaves empty for work this service performs.
fn refused() -> Vec<(&'static str, &'static str)> {
    vec![
        ("text that is no ARN at all", "sendMessage"),
        ("a bare word that reads like an action", "putItem"),
        (
            "an ARN of another service's resource",
            "arn:aws:sqs:us-west-2:000000000000:orders",
        ),
        (
            "an ARN of a resource of the service a task may invoke a function of",
            "arn:aws:lambda:us-west-2:000000000000:layer:shared",
        ),
        (
            "an ARN of this service naming no action of its service",
            "arn:aws:states:::sqs",
        ),
        (
            "an ARN of this service naming an empty action",
            "arn:aws:states:::sqs:",
        ),
        (
            "an ARN of this service naming an empty service",
            "arn:aws:states:::",
        ),
        (
            "the AWS SDK family's own segment naming no operation",
            "arn:aws:states:::aws-sdk:lambda",
        ),
        (
            "an activity ARN carrying no name",
            "arn:aws:states:us-west-2:000000000000:activity:",
        ),
        (
            "an integration pattern the language does not define",
            "arn:aws:states:::sqs:sendMessage.waitForever",
        ),
        (
            "a misspelling of the callback pattern",
            "arn:aws:states:::sqs:sendMessage.waitForTaskTokens",
        ),
        (
            "a near miss of the run-a-job pattern",
            "arn:aws:states:::ecs:runTask.synch",
        ),
        (
            "a revision of the run-a-job pattern the language does not publish",
            "arn:aws:states:::ecs:runTask.sync:3",
        ),
        ("no ARN partition at all", "arn::states:::sqs:sendMessage"),
        (
            "an integration written as a resource of an account in a Region",
            "arn:aws:states:us-west-2:000000000000:sqs:sendMessage",
        ),
    ]
}

/// Every `Resource` the rule admits, each a task identified in one of the forms the
/// language defines.
///
/// The rows span the three forms and what varies inside each: the optimized integration
/// family and the AWS SDK one, each of the three integration patterns the language
/// defines, an activity with and without a pattern after its name, a function by its bare
/// ARN and by a qualified one, this service's own HTTP task, a partition other than the
/// commercial one — and, deliberately, integrations this emulator makes no call for and
/// a service Amazon Web Services publishes no optimized integration for, which the form
/// rule does not judge.
fn admitted() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "an optimized integration this emulator calls",
            "arn:aws:states:::sqs:sendMessage",
        ),
        (
            "an optimized integration of a service with no wire facts carried",
            "arn:aws:states:::codebuild:startBuild",
        ),
        (
            "an optimized integration of a service that publishes none",
            "arn:aws:states:::s3:getObject",
        ),
        (
            "the callback pattern of an optimized integration",
            "arn:aws:states:::sqs:sendMessage.waitForTaskToken",
        ),
        (
            "the run-a-job pattern of an optimized integration",
            "arn:aws:states:::ecs:runTask.sync",
        ),
        (
            "the second revision of the run-a-job pattern",
            "arn:aws:states:::states:startExecution.sync:2",
        ),
        (
            "the AWS SDK integration family",
            "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
        ),
        (
            "the callback pattern of the AWS SDK family",
            "arn:aws:states:::aws-sdk:lambda:invoke.waitForTaskToken",
        ),
        (
            "this service's own HTTP task",
            "arn:aws:states:::http:invoke",
        ),
        (
            "an activity of this service",
            "arn:aws:states:us-west-2:000000000000:activity:handoff",
        ),
        (
            "an activity whose worker answers a task token",
            "arn:aws:states:us-west-2:000000000000:activity:handoff.waitForTaskToken",
        ),
        (
            "a function invoked directly",
            "arn:aws:lambda:us-west-2:000000000000:function:greet",
        ),
        (
            "a function invoked at a qualifier",
            "arn:aws:lambda:us-west-2:000000000000:function:greet:live",
        ),
        (
            "an integration in another partition",
            "arn:aws-us-gov:states:::sqs:sendMessage",
        ),
    ]
}

// ---------------------------------------------------------------------------
// Where the definition is submitted
// ---------------------------------------------------------------------------

/// A `Resource` naming work in none of the language's forms is refused where the
/// definition is submitted, and one naming work in any of them is created — including
/// work this emulator makes no call for.
#[tokio::test]
async fn a_resource_outside_the_languages_forms_is_refused_where_it_is_written() {
    let emulator = Emulator::new();
    for (index, (case, resource)) in refused().iter().enumerate() {
        let (status, answered, message) =
            created(&emulator, &format!("form-refused-{index}"), &calling(resource)).await;
        assert_eq!(
            (status, answered.as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} {answered} with \
             {message:?}"
        );
        let expected = refusal();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }
    for (index, (case, resource)) in admitted().iter().enumerate() {
        let (status, code, message) =
            created(&emulator, &format!("form-made-{index}"), &calling(resource)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the definition to be created, got {status} {code} with \
             {message:?}"
        );
    }
}

/// `ValidateStateMachineDefinition` reports the same rule as one diagnostic: the schema
/// code, at the `Resource`, and `FAIL` — and `OK` for every admitted form, so what a
/// create refuses and what a validation reports cannot disagree.
#[tokio::test]
async fn a_validation_reports_the_resource_rule_as_its_own_diagnostic() {
    let emulator = Emulator::new();
    for (case, resource) in refused() {
        let body = json!({ "definition": calling(resource).to_string() });
        let answered = validate(&emulator, case, &body).await;
        assert_eq!(
            result_of(&answered),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {answered:?}"
        );
        let reported: Vec<(String, String, String)> = diagnostics(&answered)
            .iter()
            .map(|diagnostic| {
                let member = |name: &str| {
                    diagnostic
                        .get(name)
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                };
                (member("severity"), member("code"), member("location"))
            })
            .collect();
        assert_eq!(
            reported,
            vec![(
                "ERROR".to_string(),
                SCHEMA_VALIDATION_FAILED.to_string(),
                format!("/States/{STATE}/Resource"),
            )],
            "case {case:?}: expected one {SCHEMA_VALIDATION_FAILED} error at the Resource, got \
             {answered:?}"
        );
    }
    for (case, resource) in admitted() {
        let body = json!({ "definition": calling(resource).to_string() });
        let answered = validate(&emulator, case, &body).await;
        assert_eq!(
            result_of(&answered),
            VALIDATION_RESULT_OK,
            "case {case:?}: expected {VALIDATION_RESULT_OK}, got {answered:?}"
        );
    }
}

/// `TestState` judges the same rule, and judges it BEFORE the members the request itself
/// owes: a `Task` state whose `Resource` names no task is refused `InvalidDefinition`
/// whether or not the request carries the `roleArn` a `Task` state's own work needs.
///
/// The rows differ along what the request carries beside the state: nothing, and the role
/// the state's work would be performed as — neither of which can make a `Resource`
/// identify a task it does not identify.
#[tokio::test]
async fn test_state_refuses_the_resource_before_the_members_the_request_owes() {
    let emulator = Emulator::new();
    let resource = "arn:aws:states:::sqs:sendMessage.waitForever";
    let state = json!({ "Type": "Task", "Resource": resource, "End": true });
    // (case, the members the request carries beside the state under test)
    let rows: Vec<(&str, Value)> = vec![
        ("no role at all", json!({})),
        (
            "the role the work would be performed as",
            json!({ "roleArn": ROLE_ARN }),
        ),
    ];
    for (case, carried) in rows {
        let mut body = json!({ "definition": state.to_string() });
        for (member, value) in carried.as_object().expect("the members of a request") {
            body[member] = value.clone();
        }
        let (status, answered) = emulator.call("TestState", &body).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "InvalidDefinition"),
            "case {case:?}: expected 400 InvalidDefinition, got {status} with {answered:?}"
        );
        let message = string(&answered, "message");
        assert!(
            message.contains(SCHEMA_VALIDATION_FAILED)
                && message.contains(NOT_A_RESOURCE_ARN_MESSAGE)
                && !message.contains(resource),
            "case {case:?}: expected the refusal to state {SCHEMA_VALIDATION_FAILED} and \
             {NOT_A_RESOURCE_ARN_MESSAGE:?} without quoting {resource:?}, got {message:?}"
        );
    }
}

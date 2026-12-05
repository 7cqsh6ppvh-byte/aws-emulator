// SPDX-License-Identifier: CC0-1.0

//! The operations the AWS SDK integration family does NOT serve, judged where the
//! definition is SUBMITTED.
//!
//! RULE: a `Task` state of the AWS SDK family calls ONE operation with the request its
//! payload template built and makes the document that call answered the task's result, so
//! an operation that cannot be called that way is no API of the family however well its
//! service and its action are spelled — an operation whose payload the called model binds
//! as an EVENT STREAM (a sequence of framed messages exchanged while the call is open
//! rather than one request document and one answer), and an operation that model marks
//! `deprecated`. A `Resource` naming one is a defect of the language's SCHEMA: it is
//! refused `InvalidDefinition` (HTTP 400) with the schema code and the sentence the
//! service states for a pair that names no API — `The resource provided <resource> is not
//! recognized. The value is not a valid resource ARN, or the resource is not available in
//! this region.` — at the `Resource` that carries it.
//!
//! The rows span what the rule generalises over: WHICH fact of the called model puts the
//! operation outside the family (a `deprecated` operation, a streamed REQUEST payload, a
//! streamed RESPONSE payload, both), WHICH service it belongs to (five of them, one of
//! which the tree states the APIs of and four it does not), and whether an integration
//! PATTERN is written after the action. The controls are the operations of those same
//! services that ARE served, which the rule must leave alone.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! and asked of all three operations that judge a submitted definition —
//! `CreateStateMachine`, `UpdateStateMachine` and `ValidateStateMachineDefinition`.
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

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ACCOUNT, REGION, ROLE_ARN};

/// The name the one state of every definition below is declared under.
const STATE: &str = "Work";

/// A one-state definition whose `Task` state names `resource` as its work.
fn calling(resource: &str) -> String {
    json!({
        "StartAt": STATE,
        "States": { STATE: { "Type": "Task", "Resource": resource, "End": true } },
    })
    .to_string()
}

/// The one subject such a refusal states: the sentence the service words a pair that
/// names no API of the family with, at the `Resource` that carried it.
fn detail(resource: &str) -> String {
    format!(
        "The resource provided {resource} is not recognized. The value is not a valid \
         resource ARN, or the resource is not available in this region. at \
         /States/{STATE}/Resource"
    )
}

/// The whole message a refusal of such a definition states.
fn refusal(resource: &str) -> String {
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: '{SCHEMA_VALIDATION_FAILED}: {}'",
        detail(resource)
    )
}

/// Every `Resource` of the family the rule refuses, each row differing from the others
/// along the fact of the CALLED model that puts the operation outside the family and
/// along the service it belongs to.
///
/// Source: each called service's own model, read through
/// `smithy_query(query="operation", operation=...)` on that service's `smithy-model`:
/// `InvokeAsync` is `deprecated` and binds a streaming blob request, while
/// `InvokeWithResponseStream`, `SubscribeToShard`, `SelectObjectContent`,
/// `InvokeModelWithResponseStream` and `ConverseStream` each bind a streaming response
/// payload, and `StartStreamTranscription` binds a stream in BOTH directions.
fn refused() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "a deprecated operation, whose request is streamed",
            "arn:aws:states:::aws-sdk:lambda:invokeAsync",
        ),
        (
            "an operation whose response is an event stream",
            "arn:aws:states:::aws-sdk:lambda:invokeWithResponseStream",
        ),
        (
            "an event-stream operation of a service the tree states no APIs for",
            "arn:aws:states:::aws-sdk:kinesis:subscribeToShard",
        ),
        (
            "an event-stream operation of a service whose APIs the tree states",
            "arn:aws:states:::aws-sdk:s3:selectObjectContent",
        ),
        (
            "an event-stream operation of a model-inference service",
            "arn:aws:states:::aws-sdk:bedrockruntime:invokeModelWithResponseStream",
        ),
        (
            "another of that service's streaming operations",
            "arn:aws:states:::aws-sdk:bedrockruntime:converseStream",
        ),
        (
            "an operation streamed in both directions",
            "arn:aws:states:::aws-sdk:transcribestreaming:startStreamTranscription",
        ),
        (
            "one of them with an integration pattern after the action",
            "arn:aws:states:::aws-sdk:lambda:invokeAsync.waitForTaskToken",
        ),
    ]
}

/// The operations of those same services that ARE served, which the rule leaves alone.
///
/// Each is the neighbour of a refused row: the same service, and an operation whose
/// request and answer are each ONE document — including Amazon S3's `getObject`, whose
/// body is a streaming BLOB rather than an event stream, so the family serves it.
fn served() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "the invocation beside the two excluded ones",
            "arn:aws:states:::aws-sdk:lambda:invoke",
        ),
        (
            "a read of the stream beside the subscription",
            "arn:aws:states:::aws-sdk:kinesis:getRecords",
        ),
        (
            "an object read, whose payload is a blob rather than an event stream",
            "arn:aws:states:::aws-sdk:s3:getObject",
        ),
        (
            "the inference call beside the streaming ones",
            "arn:aws:states:::aws-sdk:bedrockruntime:invokeModel",
        ),
        (
            "an excluded operation's name under ANOTHER service, which is that \
             service's own operation",
            "arn:aws:states:::aws-sdk:appsync:getDataSource",
        ),
    ]
}

/// A `Resource` naming an operation the family does not serve is refused where the
/// definition is submitted, with the schema code, the sentence and the field's place —
/// and nothing is created for it.
#[tokio::test]
async fn an_operation_the_family_does_not_serve_breaks_the_fields_schema() {
    let emulator = Emulator::new();
    for (index, (case, resource)) in refused().iter().enumerate() {
        let name = format!("unserved-{index}");
        let (status, body) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": &name,
                    "definition": calling(resource),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        let code = error_code(&body);
        let stated = string(&body, "message");
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, "InvalidDefinition", refusal(resource).as_str()),
            "case {case:?}: expected the definition to be refused, got {status} {code} with \
             body {body:?}"
        );
        // And the refusal is the whole answer: no state machine was created for it.
        let (status, body) = emulator
            .call("DescribeStateMachine", &json!({ "stateMachineArn": format!(
                "arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}"
            ) }))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "StateMachineDoesNotExist"),
            "case {case:?}: a refused create leaves no state machine, got {status} with \
             {body:?}"
        );
    }
}

/// The served operations of the same services are created, so the rule refuses nothing
/// the family publishes.
#[tokio::test]
async fn the_served_operations_of_the_same_services_are_created() {
    let emulator = Emulator::new();
    for (index, (case, resource)) in served().iter().enumerate() {
        let (status, body) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("served-{index}"),
                    "definition": calling(resource),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the definition to be created, got {status} with body \
             {body:?}"
        );
        assert!(
            body.get("stateMachineArn").and_then(Value::as_str).is_some(),
            "case {case:?}: expected a stateMachineArn, got {body:?}"
        );
    }
}

/// Every operation that judges a submitted definition answers for the same rule: an
/// update is refused exactly as a create is, and a verification reports the same subject
/// at the same place rather than passing a definition a create would refuse.
#[tokio::test]
async fn every_operation_that_judges_a_definition_reads_the_same_rule() {
    let emulator = Emulator::new();
    let serves = calling("arn:aws:states:::aws-sdk:lambda:invoke");
    let machine = emulator
        .ok(
            "CreateStateMachine",
            &json!({ "name": "judged", "definition": &serves, "roleArn": ROLE_ARN }),
        )
        .await;
    let machine = string(&machine, "stateMachineArn");

    for (case, resource) in refused() {
        let definition = calling(resource);
        // UpdateStateMachine: the same refusal, so a machine cannot be moved onto a
        // definition a create would not have accepted.
        let (status, body) = emulator
            .call(
                "UpdateStateMachine",
                &json!({ "stateMachineArn": &machine, "definition": &definition }),
            )
            .await;
        let code = error_code(&body);
        let stated = string(&body, "message");
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, "InvalidDefinition", refusal(resource).as_str()),
            "case {case:?}: expected the update to be refused, got {status} {code} with body \
             {body:?}"
        );

        // ValidateStateMachineDefinition: the same subject, in its own shape.
        let validated = validate(&emulator, case, &json!({ "definition": &definition })).await;
        assert_eq!(
            result_of(&validated),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected {VALIDATION_RESULT_FAIL}, got {validated:?}"
        );
        let stated: Vec<String> = diagnostics(&validated)
            .iter()
            .map(|diagnostic| {
                format!(
                    "{}: {} at {}",
                    string(diagnostic, "code"),
                    string(diagnostic, "message"),
                    string(diagnostic, "location")
                )
            })
            .collect();
        let expected = format!("{SCHEMA_VALIDATION_FAILED}: {}", detail(resource));
        assert!(
            stated.contains(&expected),
            "case {case:?}: expected {expected:?} among {stated:?}"
        );
    }

    // And the served neighbour verifies clean, over the same reader.
    let validated = validate(&emulator, "the served neighbour", &json!({ "definition": serves }))
        .await;
    assert_eq!(
        (result_of(&validated), diagnostics(&validated).len()),
        (VALIDATION_RESULT_OK, 0),
        "expected a clean verification for the served operation, got {validated:?}"
    );
}

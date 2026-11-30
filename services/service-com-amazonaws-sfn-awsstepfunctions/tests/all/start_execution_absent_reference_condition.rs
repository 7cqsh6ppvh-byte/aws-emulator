// SPDX-License-Identifier: CC0-1.0

//! Which CONDITION an asynchronous `StartExecution` states for a state-machine ARN this
//! service resolves nothing for, driven over this service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`) through the
//! production `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request
//! observes.
//!
//! ONE rule, asserted over a table: **the refusal names the resource the ARN of the
//! request IDENTIFIES — a version-qualified ARN identifies one published version, so an
//! ARN whose version this service holds no record for is the VERSION answering for
//! nothing (`State Machine Version Does Not Exist: '<the ARN as submitted>'`), while every
//! form that names no version (an unqualified ARN, and a qualifier that is an alias NAME)
//! is the state machine's own condition (`State Machine Does Not Exist: '<the ARN as
//! submitted>'`)** — both under the one modelled `StateMachineDoesNotExist`
//! (`smithy_query(query="operation", operation="StartExecution")` declares it a client
//! error at HTTP 400 whose only member is the message), so the message is the only place a
//! caller reads which of the two conditions it got.
//!
//! The rows differ along what the rule generalises over: the FORM of the qualifier (a
//! version number, an alias name, none at all), HOW the version came to be absent (it was
//! published and then deleted, it was never published, its state machine never existed),
//! the version NUMBER itself, and whether the state machine behind the ARN exists.
//!
//! `DescribeStateMachine` states the same two conditions by the same rule
//! (`tests/all/absent_version_read_condition.rs` owns that), and the SYNCHRONOUS start
//! words every form as the state machine
//! (`tests/all/sync_start_absent_reference_condition.rs` owns that).
//!
//! The harness (`Emulator`, `create_machine`, `error_code`, `string`) is the one
//! `state_machine_lifecycle` builds; `tests/all/main.rs` picks this file up, so it is
//! reached through `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::{
    resource_error_message, STATE_MACHINE_DOES_NOT_EXIST, STATE_MACHINE_VERSION_DOES_NOT_EXIST,
};

use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// Publish the state machine's current revision as its next version, answering that
/// version's ARN.
async fn publish(emulator: &Emulator, machine: &str) -> String {
    let published = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": machine }),
        )
        .await;
    string(&published, "stateMachineVersionArn")
}

/// Update the state machine, so a second version can be published from a new revision.
async fn update(emulator: &Emulator, machine: &str) {
    emulator
        .ok(
            "UpdateStateMachine",
            &json!({
                "stateMachineArn": machine,
                "definition": r#"{"StartAt":"Hi","States":{"Hi":{"Type":"Pass","End":true}}}"#,
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
}

/// RULE: a start through a reference this service resolves nothing for is refused with
/// the condition of the resource that reference identifies, stated with the ARN exactly
/// as the request submitted it.
#[tokio::test]
async fn a_start_names_the_resource_its_arn_identifies() {
    let emulator = Emulator::new();

    // One state machine with two published versions, the FIRST of which is then deleted:
    // the version that is gone, a number nothing ever published, and an alias name
    // nothing was created under are all references of that same live state machine.
    let machine = create_machine(&emulator, "start-conditions", HELLO_DEFINITION).await;
    let deleted = publish(&emulator, &machine).await;
    update(&emulator, &machine).await;
    let live = publish(&emulator, &machine).await;
    emulator
        .ok(
            "DeleteStateMachineVersion",
            &json!({ "stateMachineVersionArn": &deleted }),
        )
        .await;
    let absent = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:start-never-created");

    // (case, the ARN submitted, the condition its refusal states)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a version that was published and then deleted",
            deleted.clone(),
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "a version number nothing ever published",
            format!("{machine}:4242"),
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "the version number right past the last published one",
            format!("{machine}:3"),
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "version 1 of a state machine that was never created",
            format!("{absent}:1"),
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "an alias name no alias was created under",
            format!("{machine}:no-such-alias"),
            STATE_MACHINE_DOES_NOT_EXIST,
        ),
        (
            "an alias name on a state machine that was never created",
            format!("{absent}:live"),
            STATE_MACHINE_DOES_NOT_EXIST,
        ),
        (
            "an unqualified ARN that names nothing",
            absent.clone(),
            STATE_MACHINE_DOES_NOT_EXIST,
        ),
    ];

    for (case, arn, condition) in &rows {
        let (status, body) = emulator
            .call(
                "StartExecution",
                &json!({ "stateMachineArn": arn, "input": "{}" }),
            )
            .await;
        let code = error_code(&body);
        let expected = resource_error_message(condition, arn);
        assert_eq!(
            (
                status,
                code.as_str(),
                body.get("message").and_then(Value::as_str)
            ),
            (400, "StateMachineDoesNotExist", Some(expected.as_str())),
            "case {case:?}: expected 400 StateMachineDoesNotExist with {expected:?}, got {status} \
             {code} with body {body:?}"
        );
    }

    // The positive control: the version that IS published still starts an execution, so
    // none of the rows above is an operation that refuses every qualified ARN.
    let started = emulator
        .ok(
            "StartExecution",
            &json!({ "stateMachineArn": &live, "name": "through-the-live-version", "input": "{}" }),
        )
        .await;
    assert!(
        started.get("executionArn").is_some(),
        "the published version still starts an execution, got {started:?}"
    );
}

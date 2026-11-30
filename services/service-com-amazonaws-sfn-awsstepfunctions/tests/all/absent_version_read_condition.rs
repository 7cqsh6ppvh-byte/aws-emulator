// SPDX-License-Identifier: CC0-1.0

//! Which CONDITION a `StateMachineDoesNotExist` names, driven over this service's own
//! wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: the refusal names the resource the ARN of the request
//! IDENTIFIES. `DescribeStateMachine` "returns the details for a state machine version if
//! the `stateMachineArn` you specify is a state machine version ARN"
//! (`smithy_query(query="operation", operation="DescribeStateMachine")`), so a
//! version-qualified ARN it holds no published version for is the VERSION answering for
//! nothing — `State Machine Version Does Not Exist: '<the ARN as submitted>'` — and the
//! asynchronous start of an execution through such an ARN, which starts that version,
//! names the version too. Every form of the ARN that names no version at all — an
//! unqualified ARN, and a qualifier that is an alias NAME — carries the state machine's
//! own condition.
//!
//! The rows span what the rule generalises over: which version number the ARN carries,
//! how that version came to be absent (deleted, never published, or belonging to a state
//! machine that is itself gone), which operation reads the ARN, and which other forms of
//! the ARN the version condition must NOT spread to.
//!
//! The harness (`Emulator`, `create_machine`, `error_code`, `string`) is the one
//! `state_machine_lifecycle` builds and the published versions come from
//! `state_machine_versions`' own `machine_with_versions`; `tests/all/main.rs` is this
//! binary's crate root, so both are reached through `crate::`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, ACCOUNT, HELLO_DEFINITION, REGION,
};
use crate::state_machine_versions::machine_with_versions;

/// The number of versions the table below publishes and then removes one at a time, so
/// the rule holds for the first version, a middle one and the last.
const PUBLISHED: u32 = 3;

/// `DescribeStateMachine` on `arn`, as `(status, body)`.
async fn describe(emulator: &Emulator, arn: &str) -> (u16, Value) {
    emulator
        .call("DescribeStateMachine", &json!({ "stateMachineArn": arn }))
        .await
}

/// Assert that `operation` on `arn` is the modelled `StateMachineDoesNotExist` stating
/// `condition` and then the ARN exactly as submitted.
async fn assert_condition(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
    arn: &str,
    condition: &str,
) {
    let (status, answered) = emulator.call(operation, body).await;
    let code = error_code(&answered);
    assert_eq!(
        (status, code.as_str()),
        (400, "StateMachineDoesNotExist"),
        "case {case:?}: expected 400 StateMachineDoesNotExist, got {status} {code} with body \
         {answered:?}"
    );
    let expected = format!("{condition}: '{arn}'");
    assert_eq!(
        answered.get("message").and_then(Value::as_str),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {answered:?}"
    );
}

/// A version that EXISTS describes itself, and the same ARN once its version is deleted
/// is refused as the version — whichever of the published numbers it is.
#[tokio::test]
async fn a_deleted_version_is_read_back_as_an_absent_version() {
    let emulator = Emulator::new();
    let machine = machine_with_versions(&emulator, "version-condition", PUBLISHED).await;

    for number in 1..=PUBLISHED {
        let version_arn = format!("{machine}:{number}");
        let case = format!("version {number} before its delete");

        // The round trip first: while the version exists this read answers from the
        // version's own record, which is what makes the refusal below an ABSENCE.
        let (status, body) = describe(&emulator, &version_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {version_arn} must describe, got {status} with body {body:?}"
        );
        assert_eq!(
            string(&body, "stateMachineArn"),
            version_arn,
            "case {case:?}: the version must report its own ARN, got {body:?}"
        );

        let (status, body) = emulator
            .call(
                "DeleteStateMachineVersion",
                &json!({ "stateMachineVersionArn": &version_arn }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: deleting {version_arn} must answer 200, got {status} with body \
             {body:?}"
        );

        let case = format!("version {number} after its delete");
        assert_condition(
            &emulator,
            &case,
            "DescribeStateMachine",
            &json!({ "stateMachineArn": &version_arn }),
            &version_arn,
            "State Machine Version Does Not Exist",
        )
        .await;
    }
}

/// Every other way a version-qualified ARN can name no version carries the same
/// condition, and the forms that name NO version carry the state machine's own.
#[tokio::test]
async fn the_condition_names_the_resource_the_arn_identifies() {
    let emulator = Emulator::new();
    let machine = machine_with_versions(&emulator, "condition-forms", 1).await;
    let live_version = format!("{machine}:1");
    let bare = create_machine(&emulator, "condition-bare", HELLO_DEFINITION).await;
    let absent_machine = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:never-created");

    // (case, operation, request body, the ARN the message quotes, the condition).
    let rows: Vec<(&str, &str, Value, String, &str)> = vec![
        (
            "a version number nothing ever published",
            "DescribeStateMachine",
            json!({ "stateMachineArn": format!("{machine}:4242") }),
            format!("{machine}:4242"),
            "State Machine Version Does Not Exist",
        ),
        (
            "version 1 of a state machine that never published any",
            "DescribeStateMachine",
            json!({ "stateMachineArn": format!("{bare}:1") }),
            format!("{bare}:1"),
            "State Machine Version Does Not Exist",
        ),
        (
            "a version of a state machine that was never created",
            "DescribeStateMachine",
            json!({ "stateMachineArn": format!("{absent_machine}:1") }),
            format!("{absent_machine}:1"),
            "State Machine Version Does Not Exist",
        ),
        (
            // An ALIAS name is a qualifier this read resolves no record for, so the
            // ARN reaches nothing but the state machine: the version condition does
            // not spread to it.
            "an alias name no alias was created under",
            "DescribeStateMachine",
            json!({ "stateMachineArn": format!("{machine}:no-such-alias") }),
            format!("{machine}:no-such-alias"),
            "State Machine Does Not Exist",
        ),
        (
            "an unqualified ARN that names nothing",
            "DescribeStateMachine",
            json!({ "stateMachineArn": &absent_machine }),
            absent_machine.clone(),
            "State Machine Does Not Exist",
        ),
        (
            // A START through a version-qualified ARN is a start of THAT version, so
            // its refusal names the version too; a qualifier that is an alias name
            // names no version and reaches nothing but the state machine.
            "a start through a version number nothing published",
            "StartExecution",
            json!({ "stateMachineArn": format!("{machine}:4242"), "input": "{}" }),
            format!("{machine}:4242"),
            "State Machine Version Does Not Exist",
        ),
        (
            "a start through an alias name no alias was created under",
            "StartExecution",
            json!({ "stateMachineArn": format!("{machine}:no-such-alias"), "input": "{}" }),
            format!("{machine}:no-such-alias"),
            "State Machine Does Not Exist",
        ),
        (
            "a start through an unqualified ARN that names nothing",
            "StartExecution",
            json!({ "stateMachineArn": &absent_machine, "input": "{}" }),
            absent_machine.clone(),
            "State Machine Does Not Exist",
        ),
    ];

    for (case, operation, body, arn, condition) in &rows {
        assert_condition(&emulator, case, operation, body, arn, condition).await;
    }

    // The positive control: the version that IS published still describes, so none of
    // the rows above are an operation that refuses everything.
    let (status, body) = describe(&emulator, &live_version).await;
    assert_eq!(
        (status, string(&body, "stateMachineArn")),
        (200, live_version.clone()),
        "the published version must still describe, got {status} with body {body:?}"
    );
}

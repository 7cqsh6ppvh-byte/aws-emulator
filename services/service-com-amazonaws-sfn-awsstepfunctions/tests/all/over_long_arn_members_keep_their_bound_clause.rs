// SPDX-License-Identifier: CC0-1.0

//! WHEN an over-long value in an ARN member of this service is reported as the BOUND it
//! broke, driven end to end over this service's own wire protocol (`awsJson1_0`, `POST /`
//! with `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: the request framework's constraint validation runs ahead of this
//! service's own ARN reading for a value there is no ARN to read — a value carrying no
//! `arn:` prefix is no ARN of any service, so what is wrong with it is its own `@length`
//! bound, and the refusal is the standard validation envelope (HTTP 400,
//! `ValidationException`, `1 validation error detected: Value '<the whole value>' at
//! '<member>' failed to satisfy constraint: Member must have length less than or equal to
//! <max>`). A value that IS an ARN and is malformed as one is the ARN diagnosis instead
//! (`InvalidArn`), whatever bound the same value also falls outside of, and a value inside
//! its bound reaches the handler's own reader, which states the prefix diagnosis.
//!
//! The rows span what the rule generalises over: the OPERATION and the MEMBER the value
//! sits in (`DeleteStateMachine`'s `stateMachineArn`, `DeleteStateMachineVersion`'s
//! `stateMachineVersionArn` and `DescribeMapRun`'s `mapRunArn`), the SHAPE whose maximum
//! was broken (`Arn` is `@length` 1..256 and `LongArn` 1..2000, plus the `PageToken` a
//! listing's `nextToken` targets, which is no ARN member at all:
//! `smithy_query(query="operation",operation="DeleteStateMachine,DescribeMapRun,DeleteStateMachineVersion,ListActivities")`),
//! and the CHARACTER the over-long value is made of. The three controls under them
//! are the boundaries: the same value one character SHORTER is served or reported as the
//! resource it names, a malformed value that IS an ARN keeps the ARN diagnosis even when it
//! is over the bound, and a short non-ARN reaches the handler's prefix diagnosis.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{create_machine, error_code, Emulator, HELLO_DEFINITION};

/// The error code the framework's constraint walk refuses with, which this service answers
/// a broken `@length` with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The error code this service's own ARN reading refuses with.
const INVALID_ARN: &str = "InvalidArn";

/// The `message` member of a response body.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The clause the framework states for a value past a member's `@length` maximum: the
/// whole submitted value, the member it sat at, and the bound it broke.
fn too_long(value: &str, member: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {max}"
    )
}

/// One row: how a failing assertion names it, the operation, the member the value sits in,
/// that member's published maximum, and the character the value is made of.
struct BoundCase {
    label: &'static str,
    operation: &'static str,
    member: &'static str,
    max: usize,
    filler: char,
}

/// The rows: a value one character past the maximum of each member's own shape, made of a
/// character no ARN prefix begins with.
fn bound_cases() -> Vec<BoundCase> {
    vec![
        BoundCase {
            label: "a state machine ARN member, one character past its maximum",
            operation: "DeleteStateMachine",
            member: "stateMachineArn",
            max: 256,
            filler: 'q',
        },
        BoundCase {
            label: "a state machine VERSION ARN member, one character past its maximum",
            operation: "DeleteStateMachineVersion",
            member: "stateMachineVersionArn",
            max: 2_000,
            filler: 'v',
        },
        BoundCase {
            label: "a map run ARN member, one character past its maximum",
            operation: "DescribeMapRun",
            member: "mapRunArn",
            max: 2_000,
            filler: 'q',
        },
        BoundCase {
            // The same rule on a member that is no ARN at all, so the rule is not keyed to
            // the ARN members: a bound is a bound.
            label: "a page token, one character past its maximum",
            operation: "ListActivities",
            member: "nextToken",
            max: 1_024,
            filler: 'Q',
        },
    ]
}

/// RULE: a value past its member's `@length` maximum that carries no `arn:` prefix is
/// reported as the bound it broke, with the whole value quoted — for every operation and
/// member that carries one.
#[tokio::test]
async fn an_over_long_value_that_is_no_arn_is_reported_as_its_bound() {
    let emulator = Emulator::new();

    for case in bound_cases() {
        let label = case.label;
        let value: String = std::iter::repeat_n(case.filler, case.max + 1).collect();
        let (status, body) = emulator
            .call(case.operation, &json!({ case.member: &value }))
            .await;
        let answered = error_code(&body);
        assert_eq!(
            (status, answered.as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {label:?}: expected 400 {VALIDATION_EXCEPTION}, got {status} {answered} with \
             body {body:?}"
        );
        let expected = too_long(&value, case.member, case.max);
        let stated = message(&body);
        assert_eq!(
            stated, expected,
            "case {label:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// The boundary BELOW the rule: the same value one character shorter breaks no bound, so it
/// reaches the handler, whose own reader states the prefix diagnosis for a value that is no
/// ARN.
#[tokio::test]
async fn the_same_value_inside_its_bound_reaches_the_handlers_own_reader() {
    let emulator = Emulator::new();

    for case in bound_cases() {
        // The page token is not an ARN member, so its in-bounds refusal is its own
        // suite's (`refusal_vocabulary`); this boundary is about the ARN members.
        if case.member == "nextToken" {
            continue;
        }
        let label = case.label;
        let value: String = std::iter::repeat_n(case.filler, case.max).collect();
        let (status, body) = emulator
            .call(case.operation, &json!({ case.member: &value }))
            .await;
        let answered = error_code(&body);
        assert_eq!(
            (status, answered.as_str()),
            (400, INVALID_ARN),
            "case {label:?}: expected 400 {INVALID_ARN} inside the bound, got {status} \
             {answered} with body {body:?}"
        );
        let expected = format!("Invalid Arn: 'Invalid ARN prefix: {value}'");
        let stated = message(&body);
        assert_eq!(
            stated, expected,
            "case {label:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// The boundary BESIDE the rule: a value that IS an ARN and is malformed as one is the ARN
/// diagnosis even when it is over its member's bound, because there an ARN was read.
#[tokio::test]
async fn an_over_long_value_that_is_a_malformed_arn_keeps_the_arn_diagnosis() {
    let emulator = Emulator::new();
    create_machine(&emulator, "bound-order", HELLO_DEFINITION).await;

    // An execution ARN whose resource path names no execution, padded past `Arn`'s
    // maximum: the ARN reading is what the service runs first for a value it can read as
    // an ARN.
    let prefix = "arn:aws:states:us-east-1:000000000000:execution:";
    let padded: String = std::iter::repeat_n('e', 256).collect();
    let value = format!("{prefix}{padded}");
    assert!(
        value.len() > 256,
        "the case needs a value past the bound, got {} characters",
        value.len()
    );
    let (status, body) = emulator
        .call("DescribeExecution", &json!({ "executionArn": &value }))
        .await;
    let answered = error_code(&body);
    assert_eq!(
        (status, answered.as_str()),
        (400, INVALID_ARN),
        "expected 400 {INVALID_ARN} for a malformed ARN past its bound, got {status} \
         {answered} with body {body:?}"
    );
    let expected = format!("Invalid Arn: 'Resource path not valid: {value}'");
    let stated = message(&body);
    assert_eq!(stated, expected, "expected {expected:?}, got {stated:?}");
}

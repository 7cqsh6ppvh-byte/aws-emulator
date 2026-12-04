// SPDX-License-Identifier: CC0-1.0

//! WHICH stage judges a value in an ARN member of this service first — the modelled
//! constraint walk, or this service's own ARN reading — driven end to end over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: the ARN reading that runs AHEAD of a request's modelled
//! constraints is this service's EXECUTION addressing, and only that. In the member an
//! operation names an execution by, a value that is an ARN — or that is empty, and so
//! carries no text to measure either — is answered with the modelled `InvalidArn` and the
//! diagnosis the ARN reading states, whatever bound the same value also falls outside of.
//! In every OTHER ARN member of this service the constraint walk runs first, so a value
//! outside the member's modelled `@length` is answered with the standard validation
//! envelope naming that member and the bound it broke, and the ARN is read by the handler
//! only once the walk has let the request through.
//!
//! The rows span what the rule generalises over: the operation, the member and the
//! resource kind it addresses (an execution, a Map Run, a state machine, a state machine
//! version, an alias, an activity, a taggable resource), the modelled shape whose bound is
//! in play (`Arn` is `@length` 1..256 and `LongArn` 1..2000:
//! `smithy_query(query="operation",operation="DescribeExecution,DescribeMapRun,DeleteStateMachine,DeleteStateMachineVersion,DescribeStateMachineAlias,DescribeActivity,ListTagsForResource,GetExecutionHistory")`),
//! and the CLASS of value submitted — empty, over the maximum and no ARN at all, over the
//! maximum and an ARN this service does not own, and that same malformed ARN INSIDE the
//! bound, which is the control that reaches the handler's own reader on every member.
//!
//! The harness (`Emulator`, `error_code`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, Emulator, ACCOUNT, REGION};

/// The error code this service's own ARN reading refuses with, and the one the modelled
/// constraint walk refuses with: a client branches on these, so each case says which it
/// expects.
const INVALID_ARN: &str = "InvalidArn";
/// See [`INVALID_ARN`].
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The member this service names an EXECUTION by: the one member whose ARN is read ahead
/// of the request's modelled constraints.
const EXECUTION_MEMBER: &str = "executionArn";

/// The `message` member of a response body.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The clause the constraint walk states for a value past a member's `@length` maximum.
fn too_long(value: &str, member: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {max}"
    )
}

/// The clause the constraint walk states for a value short of a member's `@length`
/// minimum, which for every ARN shape of this model is one character.
fn too_short(value: &str, member: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length greater than or equal to 1"
    )
}

/// The whole message the modelled `InvalidArn` carries for a value that carries no ARN
/// prefix at all — nothing, for an empty member.
fn prefix_diagnosis(submitted: &str) -> String {
    format!("Invalid Arn: 'Invalid ARN prefix: {submitted}'")
}

/// The whole message the modelled `InvalidArn` carries for an ARN whose SERVICE field names
/// another service.
fn foreign_service_diagnosis() -> String {
    "Invalid Arn: 'Invalid ARN service: lambda, expected states'".to_string()
}

/// One ARN member of this service, and the operation a request of it is made through.
struct Member {
    operation: &'static str,
    member: &'static str,
    /// The modelled `@length` maximum of the member's target shape.
    maximum: usize,
}

/// The members this rule is asserted over: one per resource kind this service addresses,
/// across both ARN shapes the model declares.
fn members() -> Vec<Member> {
    vec![
        Member { operation: "DescribeExecution", member: EXECUTION_MEMBER, maximum: 256 },
        Member { operation: "GetExecutionHistory", member: EXECUTION_MEMBER, maximum: 256 },
        Member { operation: "DescribeMapRun", member: "mapRunArn", maximum: 2_000 },
        Member { operation: "DeleteStateMachine", member: "stateMachineArn", maximum: 256 },
        Member {
            operation: "DeleteStateMachineVersion",
            member: "stateMachineVersionArn",
            maximum: 2_000,
        },
        Member {
            operation: "DescribeStateMachineAlias",
            member: "stateMachineAliasArn",
            maximum: 256,
        },
        Member { operation: "DescribeActivity", member: "activityArn", maximum: 256 },
        Member { operation: "ListTagsForResource", member: "resourceArn", maximum: 256 },
    ]
}

/// Whether `member` is the one this service reads as an ARN ahead of the constraint walk.
fn screened_first(member: &str) -> bool {
    member == EXECUTION_MEMBER
}

/// An ARN of ANOTHER service, padded past `maximum` so the value breaks the member's bound
/// as well as being malformed as an ARN of this service.
fn foreign_arn_past(maximum: usize) -> String {
    let prefix = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:");
    let padding = "f".repeat(maximum + 1 - prefix.chars().count());
    let value = format!("{prefix}{padding}");
    assert!(
        value.chars().count() == maximum + 1,
        "the case needs a value one character past {maximum}, got {}",
        value.chars().count()
    );
    value
}

/// Call `row.operation` with `value` in its ARN member and answer `(status, code, message)`.
async fn answered(emulator: &Emulator, row: &Member, value: &str) -> (u16, String, String) {
    let (status, body) = emulator
        .call(row.operation, &json!({ row.member: value }))
        .await;
    (status, error_code(&body), message(&body))
}

/// RULE: a value outside the member's modelled `@length` is reported by that bound on every
/// ARN member of this service — and on the EXECUTION member only when there is no ARN in it
/// to read.
#[tokio::test]
async fn a_bound_broken_outside_the_execution_member_is_reported_by_that_bound() {
    let emulator = Emulator::new();

    for row in members() {
        let case = format!("{}.{}", row.operation, row.member);

        // 1. The EMPTY value: no ARN, and no text to measure either.
        let (status, code, stated) = answered(&emulator, &row, "").await;
        let (expected_code, expected_message) = match screened_first(row.member) {
            true => (INVALID_ARN, prefix_diagnosis("")),
            false => (VALIDATION_EXCEPTION, too_short("", row.member)),
        };
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, expected_code, expected_message.as_str()),
            "case {case:?}, the empty value: expected 400 {expected_code} \
             {expected_message:?}, got {status} {code} {stated:?}"
        );

        // 2. Past the maximum and no ARN at all: the bound is the whole answer, on every
        //    member, with the submitted value quoted whole.
        let plain = "z".repeat(row.maximum + 1);
        let (status, code, stated) = answered(&emulator, &row, &plain).await;
        let expected_message = too_long(&plain, row.member, row.maximum);
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, VALIDATION_EXCEPTION, expected_message.as_str()),
            "case {case:?}, a non-ARN past the maximum: expected 400 {VALIDATION_EXCEPTION} \
             and the length clause, got {status} {code} {stated:?}"
        );

        // 3. Past the maximum AND an ARN of another service: the execution member reports
        //    the ARN, every other member reports the bound.
        let foreign = foreign_arn_past(row.maximum);
        let (status, code, stated) = answered(&emulator, &row, &foreign).await;
        let (expected_code, expected_message) = match screened_first(row.member) {
            true => (INVALID_ARN, foreign_service_diagnosis()),
            false => (
                VALIDATION_EXCEPTION,
                too_long(&foreign, row.member, row.maximum),
            ),
        };
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, expected_code, expected_message.as_str()),
            "case {case:?}, a foreign ARN past the maximum: expected 400 {expected_code} \
             {expected_message:?}, got {status} {code} {stated:?}"
        );

        // 4. The control under all three: the same malformed ARN INSIDE the bound breaks no
        //    constraint, so it reaches the handler's own reader on every member, which
        //    states the one ARN diagnosis.
        let inside = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:f");
        let (status, code, stated) = answered(&emulator, &row, &inside).await;
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (400, INVALID_ARN, foreign_service_diagnosis().as_str()),
            "case {case:?}, a foreign ARN inside the bound: expected 400 {INVALID_ARN} and the \
             ARN diagnosis, got {status} {code} {stated:?}"
        );
    }
}

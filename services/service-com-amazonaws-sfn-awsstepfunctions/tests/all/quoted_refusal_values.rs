// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALUE half of this service's constraint clauses, driven over
//! its own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes in
//! `$.message`.
//!
//! Two rules are under test, each asserted over a table whose rows differ along what the
//! rule generalises over rather than on the one request that exposed it:
//!
//! 1. a clause about a `@length` maximum quotes the value the request carried IN FULL,
//!    however long it was — the value is the only place a refusal reports the offending
//!    input back, so a caller comparing the echo against what it sent has to find its own
//!    bytes there, and no rendering of the server's own (a prefix plus a byte count) may
//!    stand in for them. The rows span the length-bounded shapes this model declares and,
//!    per shape, the member's own maximum, one character past it and far past it;
//! 2. a clause about an enumerated member advertises the accepted values in the order this
//!    service states that enum's values in, which for `LogLevel` is not the order the
//!    model declares its members in.
//!
//! The harness (`Emulator`, `create_machine`) is the one `state_machine_lifecycle` builds
//! and `failure` is `error_messages`' own; `tests/all.rs` is this binary's crate root, so
//! each is reached through `crate::`.

use serde_json::{json, Value};

use crate::error_messages::failure;
use crate::state_machine_lifecycle::{create_machine, Emulator, HELLO_DEFINITION, ROLE_ARN};

/// A single state, so a `TestState` row is refused for the member it probes and not for
/// its definition.
const PASS_STATE: &str = r#"{"Type":"Pass","End":true}"#;

/// Every length-bounded input member these rows probe, with the MAXIMUM its target shape
/// declares.
///
/// Written out here, from the model, rather than derived: the point of a row is that the
/// number the clause states is the member's modelled bound.
/// `smithy_query(query="shape",shape="TraceHeader,Arn,PageToken,LongArn")` reports
/// `TraceHeader` `@length` 0..256 (with `@pattern` `^\p{ASCII}*$`, which an ASCII value
/// satisfies), `Arn` 1..256, `PageToken` 1..1024 and `LongArn` 1..2000;
/// `smithy_query(query="operation",operation="…")` reports which member of each operation
/// targets them. The last four rows name members the issue behind this suite did not cite,
/// so a rule keyed to the cited operations would fail here.
///
/// `(case, operation, member, the modelled maximum, the value's leading text)`
const BOUNDED_MEMBERS: &[(&str, &str, &str, usize, &str)] = &[
    (
        "an execution's trace header",
        "StartExecution",
        "traceHeader",
        256,
        "Root=1-00000000-000000000000000000000000;Sampled=0;Note=",
    ),
    (
        "a synchronous execution's trace header",
        "StartSyncExecution",
        "traceHeader",
        256,
        "Root=1-00000000-000000000000000000000000;Sampled=0;Pad=",
    ),
    (
        "the execution a state machine is read for",
        "DescribeStateMachineForExecution",
        "executionArn",
        256,
        "arn:aws:states:us-west-2:000000000000:execution:probe:",
    ),
    (
        "the state machine a delete names",
        "DeleteStateMachine",
        "stateMachineArn",
        256,
        "arn:aws:states:us-west-2:000000000000:stateMachine:",
    ),
    (
        "the role a tested state would assume",
        "TestState",
        "roleArn",
        256,
        "arn:aws:iam::000000000000:role/role-arn-length-padding-",
    ),
    (
        "a page token",
        "ListActivities",
        "nextToken",
        1024,
        "QQQQ",
    ),
    (
        "the version a delete names",
        "DeleteStateMachineVersion",
        "stateMachineVersionArn",
        2000,
        "arn:aws:states:us-west-2:000000000000:stateMachine:probe:",
    ),
    (
        "the Map Run a read names",
        "DescribeMapRun",
        "mapRunArn",
        2000,
        "arn:aws:states:us-west-2:000000000000:mapRun:probe/",
    ),
    // Members the issue behind this suite did not cite: the same shapes on other
    // operations, so the rule is about the bound and not about the recorded calls.
    (
        "the activity a read names",
        "DescribeActivity",
        "activityArn",
        256,
        "arn:aws:states:us-west-2:000000000000:activity:",
    ),
    (
        "another operation's page token",
        "ListStateMachines",
        "nextToken",
        1024,
        "ZZZZ",
    ),
    (
        "the Map Run an update names",
        "UpdateMapRun",
        "mapRunArn",
        2000,
        "arn:aws:states:us-west-2:000000000000:mapRun:other/",
    ),
];

/// `prefix`, padded with `q` or cut, to exactly `characters` ASCII characters.
fn padded(prefix: &str, characters: usize) -> String {
    let mut value = prefix.to_string();
    value.truncate(characters);
    while value.len() < characters {
        value.push('q');
    }
    value
}

/// The request one row sends: `member` carrying `value`, beside whatever else the
/// operation needs so the only constraint it breaks is the one under test.
fn request(operation: &str, member: &str, value: &str, machine: &str) -> Value {
    let mut body = match operation {
        "StartExecution" | "StartSyncExecution" => json!({ "stateMachineArn": machine }),
        "TestState" => json!({ "definition": PASS_STATE }),
        _ => json!({}),
    };
    body[member] = json!(value);
    body
}

/// The whole message a `@length` maximum broken by `value` at `member` is refused with.
fn over_maximum(value: &str, member: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {max}"
    )
}

/// The clause of an over-long value quotes the WHOLE value the request carried, at every
/// length-bounded member of every operation.
///
/// Each member is probed one character past its modelled maximum — the smallest value the
/// bound refuses — and far past it, because the divergence this pins only appears once the
/// value is longer than the framework's own echo ceiling, and a fix that merely raised that
/// ceiling would pass the first length and fail the second.
#[tokio::test]
async fn a_length_clause_quotes_the_whole_submitted_value() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "quoted-values", HELLO_DEFINITION).await;

    for (case, operation, member, max, prefix) in BOUNDED_MEMBERS {
        for characters in [max + 1, max + 1 + 1_777] {
            let case = format!("{case} of {characters} characters");
            let value = padded(prefix, characters);
            let body = request(operation, member, &value, &machine);
            let (status, code, message) = failure(&emulator, &case, operation, &body).await;
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected a 400 ValidationException, got {status} {code:?} \
                 with {message:?}"
            );
            let expected = over_maximum(&value, member, *max);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the clause to quote all {characters} characters \
                 ({expected:?}), got {message:?}"
            );
            assert!(
                message.contains(&value),
                "case {case:?}: expected the submitted value back in the clause, got \
                 {message:?}"
            );
        }
    }
}

/// A value AT a member's modelled maximum breaks that bound for nothing, so no clause
/// about its length is stated at all — which is what distinguishes "refused and quoted"
/// from "refused whatever the length".
///
/// The published bound itself, one row per member, beside the two rows past it above.
#[tokio::test]
async fn a_value_at_the_modelled_maximum_earns_no_length_clause() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "at-the-maximum", HELLO_DEFINITION).await;

    for (case, operation, member, max, prefix) in BOUNDED_MEMBERS {
        let case = format!("{case} of exactly {max} characters");
        let value = padded(prefix, *max);
        let body = request(operation, member, &value, &machine);
        let (_, parsed) = emulator.call(operation, &body).await;
        let message = parsed
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !message.contains("Member must have length less than or equal to"),
            "case {case:?}: expected no length clause for a value at the maximum, got \
             {message:?}"
        );
    }
}

/// The accepted values of `LogLevel` are advertised in the order this service states them,
/// on every operation and at every member that targets the enum.
///
/// RECORDED order; the model declares the members the other way round
/// (`smithy_query(query="shape",shape="LogLevel")` -> `ALL | ERROR | FATAL | OFF`), so a
/// renderer listing the model's own order — or a sorted one — fails here.
const LOG_LEVEL_SET: &str = "[ALL, FATAL, ERROR, OFF]";

/// A `loggingConfiguration.level` outside the enum is refused with the value set listed in
/// the order this service states it.
///
/// The rows differ along the operation carrying the configuration and along the rejected
/// value — a level of its own naming, one differing from an accepted value only in case,
/// one that is an accepted value of ANOTHER enum of this model, and the empty string —
/// because the bracketed list is fixed text and only the quoted value varies.
#[tokio::test]
async fn an_advertised_log_level_set_is_listed_in_the_order_the_service_states_it() {
    let emulator = Emulator::new();
    let machine = create_machine(&emulator, "log-level-order", HELLO_DEFINITION).await;

    // (case, the operation, the rejected level)
    let rows = [
        ("a level of its own naming", "UpdateStateMachine", "VERBOSE"),
        (
            "a level differing from an accepted value only in case",
            "UpdateStateMachine",
            "all",
        ),
        (
            "a value of another enum of this model",
            "UpdateStateMachine",
            "TRACE",
        ),
        ("a level that is the empty string", "UpdateStateMachine", ""),
        (
            "the same member on the operation that creates the machine",
            "CreateStateMachine",
            "VERBOSE",
        ),
    ];

    for (case, operation, level) in rows {
        let logging = json!({ "level": level });
        let body = if operation == "CreateStateMachine" {
            json!({
                "name": format!("log-level-{}", level.len()),
                "definition": HELLO_DEFINITION,
                "roleArn": ROLE_ARN,
                "loggingConfiguration": logging,
            })
        } else {
            json!({ "stateMachineArn": &machine, "loggingConfiguration": logging })
        };
        let (status, code, message) = failure(&emulator, case, operation, &body).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} {code:?} with \
             {message:?}"
        );
        let expected = format!(
            "1 validation error detected: Value '{level}' at 'loggingConfiguration.level' \
             failed to satisfy constraint: Member must satisfy enum value set: \
             {LOG_LEVEL_SET}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }
}

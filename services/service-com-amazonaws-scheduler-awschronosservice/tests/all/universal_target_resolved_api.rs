// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target is RESOLVED against the called service's own API when the schedule
//! is written, driven over the real `restJson1` front door on both operations that write
//! one.
//!
//! RULE: `Target$Arn` written as a universal target
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`) names the CALL each
//! occurrence makes, so EventBridge Scheduler resolves the pair against the named
//! service's API when the schedule is WRITTEN: an operation that service does not declare
//! is refused 400 `ValidationException` with `Invalid RequestJson provided. Reason The api
//! <operation> is not valid for the service aws-sdk:<service>.`, naming the operation and
//! the service token the submitted ARN carried. `Target$Input` is the request that
//! operation is invoked with, so it is resolved too: a stated payload that does not carry
//! a member the operation's request requires is refused 400 `ValidationException` with
//! `Invalid RequestJson provided. Reason Request payload is missing the following
//! field(s): <Member>[, <Member>…].`, naming the members it is missing as an AWS SDK
//! request document names them — the invoked model's member with its first character
//! upper-cased, so a payload keyed in that model's own wire form carries none of them.
//! Either refusal stores nothing: the schedule the refused create named does not resolve,
//! and the schedule a refused update named still carries what the last accepted write left
//! on it.
//!
//! WHICH operations a service has, and which members each one's request requires, are the
//! CALLED service's own model's facts, read from the tree's single statement of the APIs a
//! universal target may name (`service_common::universal_target_apis`), so the rows below
//! span several of its services rather than the one recorded operation. A service that
//! statement holds nothing for is not judged at all, and neither is an operation of one it
//! holds no required members for.
//!
//! What a universal target's two fields have to LOOK like, and the operations this service
//! supports no schedule for, are `tests/all/universal_target_invocation.rs` and
//! `tests/all/universal_target_supported_api.rs`.

use serde_json::{json, Value};

use crate::wire_harness::{call, error_code, error_message, scheduler_router};

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="CreateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The error code a schedule that was never stored is read back with
/// (`smithy_query(query="operation", operation="GetSchedule")`:
/// `ResourceNotFoundException`, `@httpError 404`).
const NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The expression the seeded schedule carries, which a refused update must leave on it.
const SEEDED_EXPRESSION: &str = "rate(1 hour)";

/// The target the seeded schedule carries, and the payload it hands it: a call this
/// emulator resolves, so a refused update is the only reason the stored target changes.
const SEEDED_TARGET: &str = "arn:aws:scheduler:::aws-sdk:sqs:sendMessage";
const SEEDED_INPUT: &str = r#"{"QueueUrl":"http://127.0.0.1/seeded","MessageBody":"seeded"}"#;

/// The universal target naming `service`'s `operation`.
fn universal_target(service: &str, operation: &str) -> String {
    format!("arn:aws:scheduler:::aws-sdk:{service}:{operation}")
}

/// A write body whose target names `arn` and hands it `input` — or states no `Input` at
/// all, which states no request document.
fn body(arn: &str, input: Option<&str>) -> Value {
    let mut target = json!({
        "Arn": arn,
        "RoleArn": "arn:aws:iam::000000000000:role/universal-target-role",
    });
    if let Some(input) = input {
        target["Input"] = json!(input);
    }
    json!({
        "ScheduleExpression": SEEDED_EXPRESSION,
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "DISABLED",
        "Target": target,
    })
}

/// What a row expects the write to answer.
#[derive(Debug, PartialEq, Eq)]
enum Expected {
    /// The write is served and the target round-trips.
    Served,
    /// The pair names no operation of the named service.
    NoSuchApi,
    /// The payload does not carry these members of the operation's request, in the order
    /// the refusal names them.
    Missing(&'static [&'static str]),
}

/// One row: the pair the target names, the payload it hands it, and what the write
/// answers.
struct Row {
    case: &'static str,
    service: &'static str,
    operation: &'static str,
    input: Option<&'static str>,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        case: "an operation the named service does not declare",
        service: "securityagent",
        operation: "renameAgentSpace",
        input: Some(r#"{"AgentSpaceId":"as-1","Name":"renamed"}"#),
        expected: Expected::NoSuchApi,
    },
    Row {
        case: "a plural of an operation that service does declare",
        service: "sqs",
        operation: "sendMessages",
        input: Some(r#"{"QueueUrl":"http://127.0.0.1/q","MessageBody":"m"}"#),
        expected: Expected::NoSuchApi,
    },
    Row {
        case: "an operation of ANOTHER service in the table",
        service: "dynamodb",
        operation: "sendMessage",
        input: Some(r#"{"TableName":"orders","Item":{}}"#),
        expected: Expected::NoSuchApi,
    },
    Row {
        case: "the operation that service does declare, with the member its request needs",
        service: "securityagent",
        operation: "updateAgentSpace",
        input: Some(r#"{"AgentSpaceId":"as-1","Name":"renamed","Description":"a note"}"#),
        expected: Expected::Served,
    },
    Row {
        case: "the same payload keyed as the invoked model's own wire form spells it",
        service: "securityagent",
        operation: "updateAgentSpace",
        input: Some(r#"{"agentSpaceId":"as-1","name":"renamed"}"#),
        expected: Expected::Missing(&["AgentSpaceId"]),
    },
    Row {
        case: "a payload carrying none of the one member the request requires",
        service: "securityagent",
        operation: "updateAgentSpace",
        input: Some(r#"{"Description":"only a note"}"#),
        expected: Expected::Missing(&["AgentSpaceId"]),
    },
    Row {
        case: "an operation of another service owing two members, with neither",
        service: "sqs",
        operation: "sendMessage",
        input: Some(r#"{"DelaySeconds":1}"#),
        expected: Expected::Missing(&["MessageBody", "QueueUrl"]),
    },
    Row {
        case: "the same operation with one of the two",
        service: "sqs",
        operation: "sendMessage",
        input: Some(r#"{"QueueUrl":"http://127.0.0.1/q"}"#),
        expected: Expected::Missing(&["MessageBody"]),
    },
    Row {
        case: "an operation owing three members, with one of them",
        service: "securityagent",
        operation: "batchExportFindings",
        input: Some(r#"{"AgentSpaceId":"as-1"}"#),
        expected: Expected::Missing(&["FindingIds", "IssueDestination"]),
    },
    Row {
        case: "an item write whose payload carries both members its request requires",
        service: "dynamodb",
        operation: "putItem",
        input: Some(r#"{"TableName":"orders","Item":{"pk":{"S":"a"}}}"#),
        expected: Expected::Served,
    },
    Row {
        // No request document is stated at all, so nothing of one is missing.
        case: "a target stating no Input",
        service: "securityagent",
        operation: "updateAgentSpace",
        input: None,
        expected: Expected::Served,
    },
    Row {
        // An operation of a service in the table whose required members it holds none of.
        case: "an operation nothing is claimed about the request of",
        service: "securityagent",
        operation: "updateIntegration",
        input: Some("{}"),
        expected: Expected::Served,
    },
    Row {
        // A service the shared statement holds no APIs for is not judged: AWS's universal
        // targets reach far more services than this emulator hosts.
        case: "an invented operation of a service the table holds nothing for",
        service: "sfn",
        operation: "frobnicate",
        input: Some("{}"),
        expected: Expected::Served,
    },
];

impl Expected {
    /// The whole `Message` this row's refusal carries, or `None` for a served row.
    fn message(&self, service: &str, operation: &str) -> Option<String> {
        match self {
            Self::Served => None,
            Self::NoSuchApi => Some(format!(
                "Invalid RequestJson provided. Reason The api {operation} is not valid for the \
                 service aws-sdk:{service}."
            )),
            Self::Missing(members) => Some(format!(
                "Invalid RequestJson provided. Reason Request payload is missing the following \
                 field(s): {}.",
                members.join(", ")
            )),
        }
    }
}

/// Every row: `CreateSchedule` resolves the universal target's pair and the request its
/// `Input` states, serving the write only where both resolve — and storing nothing for a
/// refused one, so the schedule it named answers `ResourceNotFoundException`.
#[tokio::test]
async fn a_create_resolves_the_universal_targets_api_and_request() {
    let router = scheduler_router();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let arn = universal_target(row.service, row.operation);
        let name = format!("resolved-create-{index}");
        let (status, answered) = call(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            Some(body(&arn, row.input)),
        )
        .await;
        let (read_status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;

        match row.expected.message(row.service, row.operation) {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected {arn} to be stored, got {status} {answered}"
                );
                assert_eq!(
                    (read_status, read["Target"]["Arn"].as_str()),
                    (200, Some(arn.as_str())),
                    "case {case:?}: expected the stored target to round-trip, got {read_status} \
                     {read}"
                );
            }
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, VALIDATION_EXCEPTION),
                    "case {case:?}: expected the modelled refusal for {arn}, got {status} \
                     {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    error_message(&answered)
                );
                assert_eq!(
                    (read_status, error_code(&read).as_str()),
                    (404, NOT_FOUND_EXCEPTION),
                    "case {case:?}: a refused create must store nothing, got {read_status} {read}"
                );
                assert_eq!(
                    error_message(&read),
                    format!("Schedule {name} does not exist."),
                    "case {case:?}: expected the schedule to be reported absent, got {read}"
                );
            }
        }
    }
}

/// Every row: `UpdateSchedule` resolves the same pair and the same request the same way,
/// so it is served exactly where the create is — and a refused update leaves the stored
/// target and payload as the accepted write left them.
#[tokio::test]
async fn an_update_resolves_the_universal_targets_api_and_request() {
    let router = scheduler_router();
    let name = "resolved-update";
    let (status, created) = call(
        &router,
        "POST",
        &format!("/schedules/{name}"),
        Some(body(SEEDED_TARGET, Some(SEEDED_INPUT))),
    )
    .await;
    assert_eq!(
        status, 200,
        "the seeding create answered {status} {created}"
    );

    for row in ROWS {
        let case = row.case;
        let arn = universal_target(row.service, row.operation);
        let (status, answered) = call(
            &router,
            "PUT",
            &format!("/schedules/{name}"),
            Some(body(&arn, row.input)),
        )
        .await;
        let (read_status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: GetSchedule answered {read_status} {read}"
        );

        match row.expected.message(row.service, row.operation) {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the update to be served, got {status} {answered}"
                );
                assert_eq!(
                    read["Target"]["Arn"].as_str(),
                    Some(arn.as_str()),
                    "case {case:?}: expected the update's own target to be stored, got {read}"
                );
                // Restore the seeded configuration, so each row's refusal is read against
                // the same stored write.
                let (status, restored) = call(
                    &router,
                    "PUT",
                    &format!("/schedules/{name}"),
                    Some(body(SEEDED_TARGET, Some(SEEDED_INPUT))),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: restoring the seeded schedule answered {status} {restored}"
                );
            }
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, VALIDATION_EXCEPTION),
                    "case {case:?}: expected the modelled refusal for {arn}, got {status} \
                     {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    error_message(&answered)
                );
                assert_eq!(
                    (
                        read["Target"]["Arn"].as_str(),
                        read["Target"]["Input"].as_str()
                    ),
                    (Some(SEEDED_TARGET), Some(SEEDED_INPUT)),
                    "case {case:?}: a refused update must change nothing, got {read}"
                );
            }
        }
    }
}

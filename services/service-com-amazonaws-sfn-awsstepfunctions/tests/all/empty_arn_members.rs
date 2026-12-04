// SPDX-License-Identifier: CC0-1.0

//! What this service answers for an ARN member a request left EMPTY, driven over its own
//! wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: the ARN reading that runs AHEAD of a request's modelled
//! constraints is this service's EXECUTION addressing, and only that. The member an
//! operation names an execution by is read as an ARN first, and an EMPTY member carries no
//! ARN at all — so what the service states about it is the ARN it could not read, the
//! modelled `InvalidArn` (client, HTTP 400) carrying the prefix diagnosis over the value
//! the request sent (`Invalid Arn: 'Invalid ARN prefix: '`). Every OTHER ARN member of
//! this service is subject to the constraint walk first, so the same empty value there is
//! reported by that member's own modelled length MINIMUM, in the standard validation
//! envelope.
//!
//! The rows span what the rule generalises over: which operation is called, which member
//! it names its resource in (an execution, a state machine, a Map Run, an activity, an
//! alias, a taggable resource), and whether the operation reads it as a read, a write or a
//! tagging call. Two CONTROL rows per member keep the rule about the empty value rather
//! than about ARN members in general: a value that is no ARN and is past the member's
//! `@length` maximum is still reported by that bound, and a well-formed ARN of this
//! service that names nothing is still the operation's own resource error.
//!
//! The harness (`Emulator`, `error_code`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, Emulator, ACCOUNT, REGION};

/// The whole message the modelled `InvalidArn` carries for a value whose ARN prefix is
/// what is missing: the service's ARN envelope over the prefix diagnosis, which quotes the
/// value the request sent — nothing, for an empty member.
fn prefix_diagnosis(submitted: &str) -> String {
    format!("Invalid Arn: 'Invalid ARN prefix: {submitted}'")
}

/// The member this service names an EXECUTION by, which is the one member read as an ARN
/// ahead of the request's modelled constraints
/// (`smithy_query(query="operation",operation="DescribeExecution,GetExecutionHistory,StopExecution")`
/// declares it on each of those).
const EXECUTION_MEMBER: &str = "executionArn";

/// The clause the framework states for a value short of a member's `@length` minimum: the
/// whole submitted value, the member it sat at, and the bound it broke.
fn too_short(value: &str, member: &str, min: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length greater than or equal to {min}"
    )
}

/// One member an operation addresses its resource by.
struct Addressed {
    operation: &'static str,
    member: &'static str,
    /// The modelled `@length` maximum of the member's target shape, which the control row
    /// is written one character past.
    maximum: usize,
    /// A well-formed ARN of this service of the kind this member takes, naming a resource
    /// no store here holds.
    absent: fn() -> String,
}

/// The members this rule is asserted over: one per resource kind this service addresses,
/// across the operations that read, write and tag them.
fn addressed() -> Vec<Addressed> {
    vec![
        Addressed {
            operation: "DescribeExecution",
            member: "executionArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:execution:absent-sm:absent-run"),
        },
        Addressed {
            operation: "GetExecutionHistory",
            member: "executionArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:execution:absent-sm:absent-run"),
        },
        Addressed {
            operation: "StopExecution",
            member: "executionArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:execution:absent-sm:absent-run"),
        },
        Addressed {
            operation: "DescribeStateMachine",
            member: "stateMachineArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:absent-sm"),
        },
        Addressed {
            operation: "DeleteStateMachine",
            member: "stateMachineArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:absent-sm"),
        },
        Addressed {
            operation: "ListTagsForResource",
            member: "resourceArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:absent-sm"),
        },
        Addressed {
            operation: "DescribeActivity",
            member: "activityArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:absent-activity"),
        },
        Addressed {
            operation: "DeleteActivity",
            member: "activityArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:absent-activity"),
        },
        Addressed {
            operation: "DescribeStateMachineAlias",
            member: "stateMachineAliasArn",
            maximum: 256,
            absent: || format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:absent-sm:live"),
        },
        Addressed {
            // A `LongArn` (1..2000) rather than an `Arn`, so the control row's bound is
            // the member's own.
            operation: "DescribeMapRun",
            member: "mapRunArn",
            maximum: 2_000,
            absent: || {
                format!(
                    "arn:aws:states:{REGION}:{ACCOUNT}:mapRun:absent-sm/mapLabel:\
                     0e6e0d0e-0000-4000-8000-00000000abcd"
                )
            },
        },
        Addressed {
            operation: "UpdateMapRun",
            member: "mapRunArn",
            maximum: 2_000,
            absent: || {
                format!(
                    "arn:aws:states:{REGION}:{ACCOUNT}:mapRun:absent-sm/mapLabel:\
                     0e6e0d0e-0000-4000-8000-00000000abcd"
                )
            },
        },
    ]
}

/// The request `row` makes with `value` at its ARN member, carrying whatever else the
/// operation models as required.
fn request(row: &Addressed, value: &str) -> Value {
    let mut body = json!({ row.member: value });
    if row.operation == "UntagResource" {
        body["tagKeys"] = json!(["k"]);
    }
    if row.operation == "TagResource" {
        body["tags"] = json!([{ "key": "k", "value": "v" }]);
    }
    if row.operation == "UpdateMapRun" {
        // "Either the max concurrency, the tolerated failure count, or the tolerated
        // failure percentage must be specified": the figure is sent so the control row
        // reaches the Map Run the ARN names rather than the missing-parameter refusal.
        body["maxConcurrency"] = json!(2);
    }
    body
}

/// An empty EXECUTION member is the modelled `InvalidArn` with the prefix diagnosis, and
/// an empty value in any other ARN member of this service is the clause about that
/// member's own modelled minimum — whichever operation carries it.
#[tokio::test]
async fn an_empty_arn_member_is_answered_by_whichever_stage_judges_it_first() {
    let emulator = Emulator::new();
    let diagnosis = prefix_diagnosis("");

    for row in addressed() {
        let case = format!("{}.{}", row.operation, row.member);
        // Every ARN shape of this model is `@length` 1..max, so the empty value breaks the
        // minimum of whichever member carries it.
        let clause = too_short("", row.member, 1);
        let (code, message) = match row.member == EXECUTION_MEMBER {
            true => ("InvalidArn", diagnosis.as_str()),
            false => ("ValidationException", clause.as_str()),
        };
        let (status, answer) = emulator.call(row.operation, &request(&row, "")).await;
        assert_eq!(
            (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
            (400, code, Some(message)),
            "case {case:?}: expected 400 {code} {message:?}, got {status} with {answer:?}"
        );
    }
}

/// The two readings beside it, over the same members: a value that is NO ARN and is past
/// the member's modelled maximum is reported by that bound, and a well-formed ARN naming
/// nothing reaches the operation, which answers for the resource rather than for the ARN.
#[tokio::test]
async fn a_value_with_a_bound_to_report_and_a_well_formed_arn_are_unchanged() {
    let emulator = Emulator::new();

    for row in addressed() {
        let case = format!("{}.{}", row.operation, row.member);
        let over_long = "z".repeat(row.maximum + 1);
        let (status, answer) = emulator.call(row.operation, &request(&row, &over_long)).await;
        let expected = format!(
            "1 validation error detected: Value '{over_long}' at '{}' failed to satisfy \
             constraint: Member must have length less than or equal to {}",
            row.member, row.maximum
        );
        assert_eq!(
            (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
            (400, "ValidationException", Some(expected.as_str())),
            "case {case:?}: expected the length clause, got {status} with {answer:?}"
        );

        let absent = (row.absent)();
        let (status, answer) = emulator.call(row.operation, &request(&row, &absent)).await;
        let code = error_code(&answer);
        // Whether the operation answers for an absent resource with an error or serves the
        // call (a delete is idempotent) is its own business; what this row asserts is that
        // the ARN was READ as well formed, so neither the ARN diagnosis nor a constraint
        // clause is what came back.
        assert!(
            status == 200 || status == 400,
            "case {case:?}: expected the call to be answered, got {status} with {answer:?}"
        );
        assert_ne!(
            code, "InvalidArn",
            "case {case:?}: expected a well-formed ARN to pass the ARN screen, got {answer:?}"
        );
        assert_ne!(
            code, "ValidationException",
            "case {case:?}: expected a well-formed ARN to pass the constraint walk, got \
             {answer:?}"
        );
    }
}

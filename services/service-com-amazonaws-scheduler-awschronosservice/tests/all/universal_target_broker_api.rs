// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an operation of the managed message-broker service, driven
//! over the real `restJson1` front door on BOTH operations that write a schedule.
//!
//! RULE: a universal target's `Target$Arn`
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`) names the CALL each
//! occurrence makes, so the operation has to be one there is a point in a schedule
//! making: an operation of the named service whose only effect is its own ANSWER is
//! refused where the schedule is WRITTEN, 400 `ValidationException` with `Invalid
//! RequestJson provided. Reason <operation> API is not supported.` naming the operation
//! the ARN carried, and an operation that changes what it addresses is accepted and
//! round-trips. The refusal is the whole of the call: a refused `CreateSchedule` leaves
//! no schedule for `GetSchedule` to find, and a refused `UpdateSchedule` leaves the
//! stored schedule's `Target$Arn`, `Target$Input` and `ScheduleExpression` as they were.
//!
//! WHICH operations of a service only read is that service's own fact, read from the
//! tree's single statement of the APIs a universal target may name
//! (`service_common::universal_target_apis`), so the table walks every KIND of reading
//! that service models — a broker, a configuration, a configuration revision, a user and
//! the resources shared to a broker, the two catalogue reads of its engine types and
//! instance options, and all five of its listings — beside the writes it models, which
//! create, delete, update, reboot and promote. An operation that service's model does not
//! declare at all names no call either, and is refused in the sentence that states that.

use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{call, error_code, error_message, scheduler_router};

/// The expression the seeded schedule carries, which a refused update must leave on it.
const SEEDED_EXPRESSION: &str = "rate(1 hour)";

/// The expression an attempted update carries, so an update that was applied anyway is
/// visible on the stored schedule as well as in the answer.
const UPDATED_EXPRESSION: &str = "rate(2 hours)";

/// What this service answers a write whose universal target names one operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The operation changes what it addresses: the schedule is written.
    Accepted,
    /// The operation's only effect is its own answer: no schedule is invoked for one.
    OnlyReads,
    /// The named service's model declares no such operation.
    Undeclared,
}

/// The universal target naming the message-broker service's `operation`.
fn universal_target(operation: &str) -> String {
    format!("arn:aws:scheduler:::aws-sdk:{BROKER_SERVICE}:{operation}")
}

/// The SDK service id the managed message-broker service is named by, which is the
/// service field of every target below.
const BROKER_SERVICE: &str = "mq";

/// A write body whose target names `arn`, hands it `input` as the request the call is
/// made with, and fires on `expression`.
fn body(arn: &str, input: &str, expression: &str) -> serde_json::Value {
    serde_json::json!({
        "ScheduleExpression": expression,
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "DISABLED",
        "Target": {
            "Arn": arn,
            "RoleArn": "arn:aws:iam::000000000000:role/r",
            "Input": input
        }
    })
}

/// The refusal an operation this service supports no schedule for carries.
fn unsupported(operation: &str) -> String {
    format!("Invalid RequestJson provided. Reason {operation} API is not supported.")
}

/// The refusal a pair naming no operation of the service carries.
fn not_valid(operation: &str) -> String {
    format!(
        "Invalid RequestJson provided. Reason The api {operation} is not valid for the \
         service aws-sdk:{BROKER_SERVICE}."
    )
}

/// The sentence a row expects, or `None` for a row the service accepts.
fn refusal(expected: Expected, operation: &str) -> Option<String> {
    match expected {
        Expected::Accepted => None,
        Expected::OnlyReads => Some(unsupported(operation)),
        Expected::Undeclared => Some(not_valid(operation)),
    }
}

/// `Target$Input` the seeded schedule carries: the request its own call is made with.
fn seeded_input() -> String {
    serde_json::json!({
        "ResourceArn": "arn:aws:mq:eu-west-2:000000000000:configuration:c-1",
        "Tags": { "owner": "platform" }
    })
    .to_string()
}

/// `Target$Input` an attempted update carries, which differs from [`seeded_input`] in
/// every member, so a stored payload that survived the refusal is told from one replaced.
fn updated_input() -> String {
    serde_json::json!({ "MaxResults": 5 }).to_string()
}

/// The member `member` of the stored schedule's target, or an empty string.
fn target_member(read: &serde_json::Value, member: &str) -> String {
    read.get("Target")
        .and_then(|target| target.get(member))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The stored schedule's `ScheduleExpression`, or an empty string.
fn expression_of(read: &serde_json::Value) -> String {
    read.get("ScheduleExpression")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create the schedule every row's update is applied to: a target naming a WRITE of the
/// broker service, the payload that call is made with, and the expression it fires on.
async fn seeded(router: &MultiServiceRouter, name: &str) {
    let (status, answer) = call(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(body(
            &universal_target("createTags"),
            &seeded_input(),
            SEEDED_EXPRESSION,
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateSchedule {name} must succeed, got {status} {answer}"
    );
}

#[tokio::test]
async fn a_universal_target_naming_a_broker_reading_operation_is_refused() {
    // (case, the operation the target names, what the service answers a write naming it)
    // Source: the operations of `services/service-com-amazonaws-mq-mq/smithy-model/
    // com-amazonaws-mq-mq.json`, read through
    // `smithy_query(query="digest")` — every kind of reading it models, and the
    // writes beside them.
    let rows: [(&str, &str, Expected); 25] = [
        ("a broker read", "describeBroker", Expected::OnlyReads),
        ("a configuration read", "describeConfiguration", Expected::OnlyReads),
        (
            "a configuration revision read",
            "describeConfigurationRevision",
            Expected::OnlyReads,
        ),
        ("a user read", "describeUser", Expected::OnlyReads),
        (
            "a read of what is shared to a broker",
            "describeSharedResources",
            Expected::OnlyReads,
        ),
        (
            "the engine-type catalogue",
            "describeBrokerEngineTypes",
            Expected::OnlyReads,
        ),
        (
            "the instance-option catalogue",
            "describeBrokerInstanceOptions",
            Expected::OnlyReads,
        ),
        ("a broker listing", "listBrokers", Expected::OnlyReads),
        ("a configuration listing", "listConfigurations", Expected::OnlyReads),
        (
            "a configuration revision listing",
            "listConfigurationRevisions",
            Expected::OnlyReads,
        ),
        ("a tag listing", "listTags", Expected::OnlyReads),
        ("a user listing", "listUsers", Expected::OnlyReads),
        // The operations that change what they address.
        ("a tag written", "createTags", Expected::Accepted),
        ("a tag removed", "deleteTags", Expected::Accepted),
        ("a configuration created", "createConfiguration", Expected::Accepted),
        ("a configuration updated", "updateConfiguration", Expected::Accepted),
        ("a configuration deleted", "deleteConfiguration", Expected::Accepted),
        ("a broker created", "createBroker", Expected::Accepted),
        ("a broker updated", "updateBroker", Expected::Accepted),
        ("a broker deleted", "deleteBroker", Expected::Accepted),
        ("a broker rebooted", "rebootBroker", Expected::Accepted),
        ("a replica promoted", "promote", Expected::Accepted),
        ("a user created", "createUser", Expected::Accepted),
        ("a user updated", "updateUser", Expected::Accepted),
        // A name the service's own model does not declare names no call at all.
        ("an operation no model declares", "renameBroker", Expected::Undeclared),
    ];

    let router = scheduler_router();
    let held = "held.broker_schedule";
    seeded(&router, held).await;

    for (index, (case, operation, expected)) in rows.iter().enumerate() {
        let name = format!("broker-{index}");
        let arn = universal_target(operation);
        let refusal = refusal(*expected, operation);
        let (status, answer) = call(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            Some(body(&arn, &seeded_input(), SEEDED_EXPRESSION)),
        )
        .await;
        let (read_status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;

        if let Some(refusal) = refusal.clone() {
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case:?}: CreateSchedule must refuse {arn} 400 ValidationException, \
                 got {status} {answer}"
            );
            assert_eq!(
                error_message(&answer),
                refusal,
                "case {case:?}: expected {refusal:?}, got {:?}",
                error_message(&answer)
            );
            assert_eq!(
                (read_status, error_code(&read).as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?}: a refused create persists nothing, got {read_status} {read}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: CreateSchedule must accept {arn}, got {status} {answer}"
            );
            assert_eq!(
                target_member(&read, "Arn"),
                arn,
                "case {case:?}: the target must round-trip, got {read}"
            );
        }

        // The same rule on the other write path, where a refusal also has to leave the
        // stored schedule as it was.
        let (status, answer) = call(
            &router,
            "PUT",
            &format!("/schedules/{held}"),
            Some(body(&arn, &updated_input(), UPDATED_EXPRESSION)),
        )
        .await;
        let (_, held_read) = call(&router, "GET", &format!("/schedules/{held}"), None).await;
        if let Some(refusal) = refusal {
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case:?}: UpdateSchedule must refuse {arn} 400 ValidationException, \
                 got {status} {answer}"
            );
            assert_eq!(
                error_message(&answer),
                refusal,
                "case {case:?}: expected the same sentence from the update, got {:?}",
                error_message(&answer)
            );
            assert_eq!(
                (
                    target_member(&held_read, "Arn"),
                    target_member(&held_read, "Input"),
                    expression_of(&held_read)
                ),
                (
                    universal_target("createTags"),
                    seeded_input(),
                    SEEDED_EXPRESSION.to_string()
                ),
                "case {case:?}: a refused update leaves the stored schedule alone, \
                 got {held_read}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: UpdateSchedule must accept {arn}, got {status} {answer}"
            );
            assert_eq!(
                (
                    target_member(&held_read, "Arn"),
                    target_member(&held_read, "Input"),
                    expression_of(&held_read)
                ),
                (arn, updated_input(), UPDATED_EXPRESSION.to_string()),
                "case {case:?}: an accepted update must be applied, got {held_read}"
            );
            // Put the held schedule back the way the refused rows read it.
            let (status, answer) = call(
                &router,
                "PUT",
                &format!("/schedules/{held}"),
                Some(body(
                    &universal_target("createTags"),
                    &seeded_input(),
                    SEEDED_EXPRESSION,
                )),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: restoring the held schedule, got {status} {answer}"
            );
        }
    }
}

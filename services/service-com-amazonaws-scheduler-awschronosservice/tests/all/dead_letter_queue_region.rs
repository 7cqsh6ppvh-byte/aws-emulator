// SPDX-License-Identifier: CC0-1.0

//! WHERE a schedule's dead-letter queue has to live: the Region the write was made in.
//!
//! `Target$DeadLetterConfig` is "an object that contains information about an Amazon SQS
//! queue that EventBridge Scheduler uses as a dead-letter queue for your schedule"
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#DeadLetterConfig")`), and its
//! `Arn` carries a modelled `@pattern ^arn:aws[a-z-]*:sqs:[a-z0-9\-]+:\d{12}:[a-zA-Z0-9\-_]+$`
//! — which fixes the FORM of the ARN and admits every Region label there is. The failed
//! events of a schedule are delivered by this service in the Region the schedule lives in, so
//! a queue in another Region could never receive them: a write naming one is refused with HTTP
//! 400 `ValidationException`, the modelled error type on the wire, and a message naming the
//! ARN as submitted and the Region the request was made in. Nothing is stored.
//!
//! The rows differ along what the rule generalises over: the Region the request is made in,
//! the Region the queue is in, the partition, the account that holds the queue and the queue's
//! own name. Both operations that write a schedule are held to it, so an update cannot move a
//! stored schedule onto a dead-letter queue a create would have refused.
//!
//! Every request goes through the shared [`crate::wire_harness`], the real restJson1 front
//! door.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{
    account_id, call_in, error_code, error_message, request, scheduler_router,
};

/// The execution role every write below names; it carries the modelled `@pattern` for
/// `Target$RoleArn`, so nothing in these cases is refused for the role.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// How the service states that a dead-letter queue is somewhere its failed events could never
/// reach. Spelled out here rather than read from the crate, so the text is asserted against a
/// literal and not against itself.
fn denied_outside_the_region(dead_letter_arn: &str, region: &str) -> String {
    format!(
        "Access to the resource '{dead_letter_arn}' is denied. You must specify a dead-letter \
         resource in the current region '{region}'."
    )
}

/// An SQS queue ARN inside `DeadLetterConfig$Arn`'s modelled expression.
fn queue_arn(partition: &str, region: &str, account: &str, name: &str) -> String {
    format!("arn:{partition}:sqs:{region}:{account}:{name}")
}

/// A write body whose target names `dead_letter_arn` as its dead-letter queue, and whose own
/// target is a queue in `region` — so the only thing a refusal can be about is the
/// dead-letter member.
fn write_body(region: &str, dead_letter_arn: &str) -> Value {
    json!({
        "ScheduleExpression": "rate(10 minutes)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "Target": {
            "Arn": queue_arn("aws", region, account_id(), "target-queue"),
            "RoleArn": ROLE,
            "DeadLetterConfig": { "Arn": dead_letter_arn }
        }
    })
}

/// Dispatch and answer `(status, the x-amzn-errortype header, parsed body)`: the modelled
/// error type travels in that header, which is what an SDK reads the error shape from.
async fn call_reading_error_type(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    region: &str,
    body: Option<Value>,
) -> (u16, String, Value) {
    let response = router.dispatch(request(method, uri, region, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, error_type, parsed)
}

/// One refused write: the case, the Region the request is made in, and the dead-letter queue
/// it names there.
struct Foreign {
    case: &'static str,
    /// The Region the request is signed for, which is the Region the schedule lives in.
    region: &'static str,
    /// The dead-letter ARN, built per row so the queue's Region, partition, account and name
    /// all vary.
    dead_letter: String,
}

/// Dead-letter queues OUTSIDE the Region the write is made in, spanning the ways an ARN can
/// name another place: a neighbouring Region, the Region the emulator falls back to, a Region
/// of another partition, and a queue held by another account in another Region. The queue
/// NAMES differ too, so no row's refusal can be keyed to one.
fn queues_outside_the_requests_region() -> Vec<Foreign> {
    vec![
        Foreign {
            case: "a queue one Region away",
            region: "eu-west-2",
            dead_letter: queue_arn("aws", "eu-west-1", account_id(), "dlq"),
        },
        Foreign {
            case: "a queue across the Atlantic",
            region: "eu-west-2",
            dead_letter: queue_arn("aws", "us-east-1", account_id(), "failed-events"),
        },
        Foreign {
            case: "a request made in another Region, naming a queue in the first",
            region: "ap-southeast-2",
            dead_letter: queue_arn("aws", "eu-west-2", account_id(), "dead_letter_queue"),
        },
        Foreign {
            case: "a queue of another partition",
            region: "eu-west-2",
            dead_letter: queue_arn("aws-cn", "cn-north-1", account_id(), "dlq-cn"),
        },
        Foreign {
            case: "a queue another account holds, in another Region",
            region: "us-east-1",
            dead_letter: queue_arn("aws", "us-west-2", "111122223333", "shared-dlq"),
        },
    ]
}

/// Dead-letter queues the rule must ADMIT: one in the Region the write is made in, held by
/// this account or by another, named in either of the ARN forms the member's expression
/// admits.
fn queues_inside_the_requests_region() -> Vec<Foreign> {
    vec![
        Foreign {
            case: "a queue in the Region the request is made in",
            region: "eu-west-2",
            dead_letter: queue_arn("aws", "eu-west-2", account_id(), "dlq"),
        },
        Foreign {
            case: "a queue another account holds in that same Region",
            region: "eu-west-2",
            dead_letter: queue_arn("aws", "eu-west-2", "111122223333", "shared-dlq"),
        },
        Foreign {
            case: "a request made in another Region, naming a queue there",
            region: "ap-southeast-2",
            dead_letter: queue_arn("aws", "ap-southeast-2", account_id(), "dlq-ap"),
        },
    ]
}

#[tokio::test]
async fn a_create_naming_a_dead_letter_queue_elsewhere_is_refused_and_stores_nothing() {
    let router = scheduler_router();

    for (index, row) in queues_outside_the_requests_region().into_iter().enumerate() {
        let name = format!("foreign-dlq-create-{index}");
        let (status, error_type, body) = call_reading_error_type(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            row.region,
            Some(write_body(row.region, &row.dead_letter)),
        )
        .await;
        let message = error_message(&body);
        let expected = denied_outside_the_region(&row.dead_letter, row.region);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {:?}: expected a validation refusal, got {status} {body}",
            row.case
        );
        assert!(
            error_type.contains("ValidationException"),
            "case {:?}: expected the modelled error type on the wire, got {error_type:?}",
            row.case
        );
        assert_eq!(
            message, expected,
            "case {:?}: expected {expected:?}, got {message:?}",
            row.case
        );

        // The refused create stored nothing: the schedule answers as one this account does
        // not hold.
        let (status, read) =
            call_in(&router, "GET", &format!("/schedules/{name}"), row.region, None).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, "ResourceNotFoundException"),
            "case {:?}: a refused create must store nothing, got {status} {read}",
            row.case
        );
        assert_eq!(
            error_message(&read),
            format!("Schedule {name} does not exist."),
            "case {:?}: expected the schedule reported missing by name, got {read}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_update_naming_a_dead_letter_queue_elsewhere_is_refused_and_changes_nothing() {
    let router = scheduler_router();

    for (index, row) in queues_outside_the_requests_region().into_iter().enumerate() {
        // The schedule is seeded, and then updated, in the Region the row's request is made
        // in, naming a queue of that Region — so what varies is only the queue the update
        // would move it onto.
        let name = format!("foreign-dlq-update-{index}");
        let kept = queue_arn("aws", row.region, account_id(), "kept-dlq");
        let (status, created) = call_in(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            row.region,
            Some(write_body(row.region, &kept)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: the seeding create answered {status} {created}",
            row.case
        );

        let (status, error_type, body) = call_reading_error_type(
            &router,
            "PUT",
            &format!("/schedules/{name}"),
            row.region,
            Some(write_body(row.region, &row.dead_letter)),
        )
        .await;
        let message = error_message(&body);
        let expected = denied_outside_the_region(&row.dead_letter, row.region);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {:?}: expected a validation refusal, got {status} {body}",
            row.case
        );
        assert!(
            error_type.contains("ValidationException"),
            "case {:?}: expected the modelled error type on the wire, got {error_type:?}",
            row.case
        );
        assert_eq!(
            message, expected,
            "case {:?}: expected {expected:?}, got {message:?}",
            row.case
        );

        // The refused update changed nothing: the schedule keeps the queue the last accepted
        // write left on it.
        let (status, read) =
            call_in(&router, "GET", &format!("/schedules/{name}"), row.region, None).await;
        assert_eq!(
            (status, read["Target"]["DeadLetterConfig"]["Arn"].as_str()),
            (200, Some(kept.as_str())),
            "case {:?}: a refused update must leave the dead-letter queue alone, got {read}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_dead_letter_queue_in_the_requests_region_is_stored_and_read_back() {
    let router = scheduler_router();

    for (index, row) in queues_inside_the_requests_region().into_iter().enumerate() {
        let name = format!("local-dlq-{index}");
        let (status, created) = call_in(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            row.region,
            Some(write_body(row.region, &row.dead_letter)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateSchedule answered {status} {created}",
            row.case
        );

        let (status, read) =
            call_in(&router, "GET", &format!("/schedules/{name}"), row.region, None).await;
        assert_eq!(
            (
                status,
                read["Target"]["DeadLetterConfig"]["Arn"].as_str()
            ),
            (200, Some(row.dead_letter.as_str())),
            "case {:?}: expected the dead-letter queue read back as submitted, got {read}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_schedule_naming_no_dead_letter_queue_is_stored() {
    let router = scheduler_router();
    let region = "eu-west-2";
    // (case, the target the schedule names) — a target carrying no DeadLetterConfig at all,
    // which is the member left out entirely, and one carrying an empty configuration.
    let rows: [(&str, Value); 2] = [
        (
            "no DeadLetterConfig member at all",
            json!({
                "Arn": queue_arn("aws", region, account_id(), "target-queue"),
                "RoleArn": ROLE
            }),
        ),
        (
            "a DeadLetterConfig naming no queue",
            json!({
                "Arn": queue_arn("aws", region, account_id(), "target-queue"),
                "RoleArn": ROLE,
                "DeadLetterConfig": {}
            }),
        ),
    ];

    for (index, (case, target)) in rows.into_iter().enumerate() {
        let name = format!("no-dlq-{index}");
        let (status, created) = call_in(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            region,
            Some(json!({
                "ScheduleExpression": "rate(10 minutes)",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "Target": target
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        let (status, read) =
            call_in(&router, "GET", &format!("/schedules/{name}"), region, None).await;
        assert_eq!(
            (status, read["Name"].as_str()),
            (200, Some(name.as_str())),
            "case {case:?}: the created schedule must read back, got {status} {read}"
        );
    }
}

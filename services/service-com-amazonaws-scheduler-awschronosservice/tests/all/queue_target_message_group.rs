// SPDX-License-Identifier: CC0-1.0

//! WHAT a QUEUE target's templated parameters have to state, driven over the real
//! `restJson1` front door on both operations that write a schedule.
//!
//! RULE: `SqsParameters` is "the templated target type for the Amazon SQS `SendMessage` API
//! operation. Contains the message group ID to use when the target is a FIFO queue", and its
//! single member `MessageGroupId` is "the FIFO message group ID to use as the target"
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#SqsParameters")`) — so a
//! schedule whose target names a queue states a message group EXACTLY when that queue is a
//! FIFO one. A FIFO queue's target that states none could never deliver (Amazon SQS refuses
//! a `SendMessage` to a FIFO queue that names no `MessageGroupId`), and a standard queue's
//! target that states one states a value its own invocation has nothing to do with: either
//! write is refused 400 `ValidationException`, nothing is stored, and the schedule the
//! refused name asked for is neither readable nor listed.
//!
//! Which queue a target names is its ARN: the vendor says it is a queue at all, and the
//! resource field is the queue's NAME, whose `.fifo` suffix is what makes a queue a FIFO one
//! ("a FIFO queue name must end with the `.fifo` suffix", Amazon SQS `CreateQueue`).
//!
//! The table spans the class rather than one recorded case: the rows differ along the kind of
//! queue, along WHERE in the name the suffix falls (at the end, inside, twice, as the whole
//! name, and the letters without the dot), along the partition, Region and account the ARN
//! carries, along the parameters the write states (none at all, a block stating no group, a
//! group, and a group at the member's own `@length` maximum) — and, in the last test, along
//! the target kinds that name no queue at all, which this rule says nothing about.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, emulator, given_execution_role_for, given_queue, scheduler as invoked,
    seconds_from_now, sqs, POLL_INTERVAL,
};
use crate::wire_harness::{call, error_code, error_message, scheduler_router};

/// The execution role every target below is invoked with.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// The group every schedule below is written in, so the listing a refused write must stay
/// out of holds nothing but this suite's own schedules.
const GROUP: &str = "queue-target-group";

/// `MessageGroupId`'s own `@length` maximum (`smithy_query(query="shape",
/// shape="com.amazonaws.scheduler#SqsParameters")`: `MessageGroupId` is `length 1..128`),
/// so one row states a group as long as the member takes.
const LONGEST_MESSAGE_GROUP_ID: usize = 128;

/// How many seconds ahead the delivery test's one-time occurrence falls: the instant the
/// schedule's own expression names, which an occurrence is never performed before.
const OCCURRENCE_IN: u64 = 4;

/// How long the delivery test waits for the message it expects. The occurrence is
/// [`OCCURRENCE_IN`] seconds ahead; the rest is generous room for the clock's tick and the
/// delivery, and the wait ends as soon as the message is there.
const PATIENCE: Duration = Duration::from_secs(80);

/// `MessageGroupId` as Amazon SQS's own `ReceiveMessage` reports it: the message system
/// attribute a FIFO send records on the message ("the `MessageGroupId`… is available to the
/// consumer of the message").
const MESSAGE_GROUP_ID_ATTRIBUTE: &str = "MessageGroupId";

/// What a row's write states for `Target.SqsParameters`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parameters {
    /// No block at all.
    Absent,
    /// The block, stating no message group: `MessageGroupId` is optional in the model.
    WithoutGroup,
    /// The block, stating this message group.
    Group(&'static str),
    /// The block, stating a group as long as the member takes.
    LongestGroup,
}

/// What the rule says a write stating those parameters for that queue earns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// Stored, and read back carrying exactly the block the write stated.
    Accepted,
    /// Refused: the queue requires parameters the write states no value in.
    RefusedAsUnspecified,
    /// Refused: the write states a member that means nothing for this queue.
    RefusedAsNotValid,
}

/// One row: the queue a target names, what the write states for it, and what the rule says.
struct Row {
    case: &'static str,
    queue_arn: &'static str,
    parameters: Parameters,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        case: "a standard queue with no parameters",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders",
        parameters: Parameters::Absent,
        expected: Expected::Accepted,
    },
    Row {
        case: "a standard queue whose block states no group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders",
        parameters: Parameters::WithoutGroup,
        expected: Expected::Accepted,
    },
    Row {
        case: "a standard queue whose block states a group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders",
        parameters: Parameters::Group("tenant-a"),
        expected: Expected::RefusedAsNotValid,
    },
    Row {
        case: "a FIFO queue whose block states a group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo",
        parameters: Parameters::Group("tenant-a"),
        expected: Expected::Accepted,
    },
    Row {
        case: "a FIFO queue whose block states a group as long as the member takes",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo",
        parameters: Parameters::LongestGroup,
        expected: Expected::Accepted,
    },
    Row {
        case: "a FIFO queue with no parameters",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo",
        parameters: Parameters::Absent,
        expected: Expected::RefusedAsUnspecified,
    },
    Row {
        case: "a FIFO queue whose block states no group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo",
        parameters: Parameters::WithoutGroup,
        expected: Expected::RefusedAsUnspecified,
    },
    Row {
        case: "a FIFO queue of another partition, Region and account, stating a group",
        queue_arn: "arn:aws-cn:sqs:cn-north-1:111122223333:nightly-roll-up.fifo",
        parameters: Parameters::Group("cn-tenant"),
        expected: Expected::Accepted,
    },
    Row {
        case: "a FIFO queue of another partition, Region and account, stating none",
        queue_arn: "arn:aws-cn:sqs:cn-north-1:111122223333:nightly-roll-up.fifo",
        parameters: Parameters::Absent,
        expected: Expected::RefusedAsUnspecified,
    },
    Row {
        // The suffix makes the kind, so one carried anywhere but at the end does not.
        case: "a queue whose name carries .fifo inside it, with no parameters",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.archive",
        parameters: Parameters::Absent,
        expected: Expected::Accepted,
    },
    Row {
        case: "a queue whose name carries .fifo inside it, stating a group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.archive",
        parameters: Parameters::Group("tenant-a"),
        expected: Expected::RefusedAsNotValid,
    },
    Row {
        case: "a queue whose name ends in the suffix's letters without its dot",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders-fifo",
        parameters: Parameters::Group("tenant-a"),
        expected: Expected::RefusedAsNotValid,
    },
    Row {
        case: "a FIFO queue whose name carries the suffix twice, stating a group",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.fifo",
        parameters: Parameters::Group("tenant-a"),
        expected: Expected::Accepted,
    },
    Row {
        case: "a FIFO queue whose name carries the suffix twice, stating none",
        queue_arn: "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.fifo",
        parameters: Parameters::Absent,
        expected: Expected::RefusedAsUnspecified,
    },
];

/// The sentence a target that states no value in the parameters its queue REQUIRES is
/// refused with. `member` is the block as the API spells it.
fn must_be_specified(member: &str) -> String {
    format!("Parameters not valid due to the following reason: Parameters {member} must be specified.")
}

/// The sentence a target stating a member that means nothing for the queue it names is
/// refused with.
fn not_valid_for_the_target(member: &str) -> String {
    format!("Parameters {member} not valid for the target.")
}

/// The sentence the rule says `expected` is stated in, or `None` for a write it admits.
fn expected_refusal(expected: Expected) -> Option<String> {
    match expected {
        Expected::Accepted => None,
        Expected::RefusedAsUnspecified => Some(must_be_specified("SqsParameters")),
        Expected::RefusedAsNotValid => Some(not_valid_for_the_target("MessageGroupId")),
    }
}

/// The `Target.SqsParameters` the row's write carries, or `None` for a row stating no block.
fn parameters_body(parameters: Parameters) -> Option<Value> {
    match parameters {
        Parameters::Absent => None,
        Parameters::WithoutGroup => Some(json!({})),
        Parameters::Group(group) => Some(json!({ "MessageGroupId": group })),
        Parameters::LongestGroup => Some(json!({
            "MessageGroupId": "g".repeat(LONGEST_MESSAGE_GROUP_ID)
        })),
    }
}

/// A write body whose target names `arn` and carries `parameters`, in this suite's group.
fn write_body(arn: &str, parameters: Parameters) -> Value {
    let mut target = json!({ "Arn": arn, "RoleArn": ROLE, "Input": "{\"k\":\"v\"}" });
    if let Some(block) = parameters_body(parameters) {
        target["SqsParameters"] = block;
    }
    json!({
        "GroupName": GROUP,
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        // DISABLED, because what is under test is what the write ACCEPTS: a schedule whose
        // occurrences nothing here is watching for has no reason to be invoked.
        "State": "DISABLED",
        "Target": target
    })
}

/// This suite's group, created once per router.
async fn given_group(router: &MultiServiceRouter) {
    let (status, body) = call(router, "POST", &format!("/schedule-groups/{GROUP}"), None).await;
    assert_eq!(status, 200, "setup: CreateScheduleGroup got {status} {body}");
}

/// `POST /schedules/{name}`.
async fn create(router: &MultiServiceRouter, name: &str, body: Value) -> (u16, Value) {
    call(router, "POST", &format!("/schedules/{name}"), Some(body)).await
}

/// `PUT /schedules/{name}`.
async fn update(router: &MultiServiceRouter, name: &str, body: Value) -> (u16, Value) {
    call(router, "PUT", &format!("/schedules/{name}"), Some(body)).await
}

/// `GET /schedules/{name}?groupName=…`, in this suite's group.
async fn read(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/schedules/{name}?groupName={GROUP}"),
        None,
    )
    .await
}

/// The names `ListSchedules` reports for this suite's group.
async fn listed(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(
        router,
        "GET",
        &format!("/schedules?ScheduleGroup={GROUP}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "ListSchedules got {status} {body}");
    body["Schedules"]
        .as_array()
        .unwrap_or_else(|| panic!("no Schedules list in {body}"))
        .iter()
        .map(|schedule| schedule["Name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Every row, through `CreateSchedule`: a write whose parameters agree with its queue is
/// stored and reads back carrying exactly the block it stated; one that disagrees is refused
/// with the rule's own sentence and stores nothing at all — the name it asked for resolves to
/// nothing and the group does not list it.
#[tokio::test]
async fn a_queue_targets_message_group_is_matched_against_its_queue_on_create() {
    let router = scheduler_router();
    given_group(&router).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("created-{index}");
        let (status, answer) = create(
            &router,
            &name,
            write_body(row.queue_arn, row.parameters),
        )
        .await;

        match expected_refusal(row.expected) {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the parameters agree with the queue, so the write must be \
                     accepted, got {status} {answer}"
                );
                // ...and it is really stored, carrying the block the write stated.
                let (status, stored) = read(&router, &name).await;
                assert_eq!(
                    (status, stored["Target"].get("SqsParameters")),
                    (200, parameters_body(row.parameters).as_ref()),
                    "case {case:?}: expected the block read back unchanged, got {status} {stored}"
                );
                assert!(
                    listed(&router).await.contains(&name),
                    "case {case:?}: expected the group to list {name:?}, got {:?}",
                    listed(&router).await
                );
            }
            Some(expected) => {
                let message = error_message(&answer);
                assert_eq!(
                    (status, error_code(&answer).as_str(), message.as_str()),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: expected the write refused, got {status} {answer}"
                );
                // Nothing was stored: the name resolves to nothing...
                let (status, missing) = read(&router, &name).await;
                assert_eq!(
                    (
                        status,
                        error_code(&missing).as_str(),
                        error_message(&missing).as_str()
                    ),
                    (
                        404,
                        "ResourceNotFoundException",
                        format!("Schedule {name} does not exist.").as_str()
                    ),
                    "case {case:?}: a refused write must store nothing, got {status} {missing}"
                );
                // ...and the group does not list it either.
                let names = listed(&router).await;
                assert!(
                    !names.contains(&name),
                    "case {case:?}: expected the group not to list {name:?}, got {names:?}"
                );
            }
        }
    }
}

/// Every row, through `UpdateSchedule`: an update cannot move a stored schedule onto
/// parameters a create would have refused, and the refused update leaves the stored target
/// exactly as it was.
#[tokio::test]
async fn an_update_cannot_move_a_schedule_onto_parameters_a_create_would_have_refused() {
    let router = scheduler_router();
    given_group(&router).await;

    let name = "retargeted";
    let baseline_queue = "arn:aws:sqs:eu-west-2:000000000000:orders.fifo";
    let baseline = Parameters::Group("baseline-tenant");
    let (status, answer) = create(&router, name, write_body(baseline_queue, baseline)).await;
    assert_eq!(
        status, 200,
        "setup: a FIFO queue target stating a group must be accepted, got {status} {answer}"
    );

    for row in ROWS {
        let case = row.case;
        let (status, answer) = update(&router, name, write_body(row.queue_arn, row.parameters)).await;
        match expected_refusal(row.expected) {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the parameters agree with the queue, so the update must be \
                     applied, got {status} {answer}"
                );
                let (status, stored) = read(&router, name).await;
                assert_eq!(
                    (status, stored["Target"].get("SqsParameters")),
                    (200, parameters_body(row.parameters).as_ref()),
                    "case {case:?}: expected the applied block read back, got {status} {stored}"
                );
                // Back to the baseline, so the next row's refusal is judged against it.
                let (status, restored) =
                    update(&router, name, write_body(baseline_queue, baseline)).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: restoring the baseline got {status} {restored}"
                );
            }
            Some(expected) => {
                let message = error_message(&answer);
                assert_eq!(
                    (status, error_code(&answer).as_str(), message.as_str()),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: expected the update refused, got {status} {answer}"
                );
                // The refused update left the live schedule exactly as it was.
                let (status, stored) = read(&router, name).await;
                assert_eq!(
                    (
                        status,
                        stored["Target"]["Arn"].as_str(),
                        stored["Target"].get("SqsParameters")
                    ),
                    (
                        200,
                        Some(baseline_queue),
                        parameters_body(baseline).as_ref()
                    ),
                    "case {case:?}: expected the stored target untouched, got {status} {stored}"
                );
            }
        }
    }
}

/// A target that names NO queue is subject to nothing here: it is accepted carrying no
/// message group, whatever kind of resource — or call — it names.
///
/// The rows are the other target kinds this model's `Target` describes, plus a UNIVERSAL
/// target, whose ARN names this service and an API operation of its own and whose `Input`
/// already IS that call's request.
#[tokio::test]
async fn a_target_that_names_no_queue_takes_no_message_group() {
    let router = scheduler_router();
    given_group(&router).await;

    // (case, the target ARN, the payload that kind of target takes)
    let rows: [(&str, &str, &str); 6] = [
        (
            "a function",
            "arn:aws:lambda:eu-west-2:000000000000:function:fn",
            "{\"k\":\"v\"}",
        ),
        (
            "a state machine",
            "arn:aws:states:eu-west-2:000000000000:stateMachine:sm",
            "{\"k\":\"v\"}",
        ),
        (
            // A topic's name carries the FIFO suffix exactly as a queue's does, and it is
            // not a queue: nothing here is claimed about it.
            "a FIFO topic",
            "arn:aws:sns:eu-west-2:000000000000:orders.fifo",
            "anything at all",
        ),
        (
            "a data stream",
            "arn:aws:kinesis:eu-west-2:000000000000:stream/s",
            "anything at all",
        ),
        (
            "a pipeline",
            "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/p",
            "anything at all",
        ),
        (
            "a universal target naming the queue API's own SendMessage",
            "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
            "{\"QueueUrl\":\"https://example/q\",\"MessageBody\":\"m\"}",
        ),
    ];

    for (index, (case, arn, input)) in rows.into_iter().enumerate() {
        let name = format!("not-a-queue-{index}");
        let mut body = write_body(arn, Parameters::Absent);
        body["Target"]["Input"] = json!(input);
        let (status, answer) = create(&router, &name, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a target that names no queue must be accepted with no message \
             group, got {status} {answer}"
        );
        let (status, stored) = read(&router, &name).await;
        assert_eq!(
            (status, stored["Target"].get("SqsParameters")),
            (200, None),
            "case {case:?}: expected no block on the stored target, got {status} {stored}"
        );
    }
}

/// The other half of the rule: a queue target whose parameters AGREE with its queue really
/// delivers, and it delivers under exactly the group the schedule stated — end to end with
/// Amazon SQS and IAM mounted beside EventBridge Scheduler on ONE engine, so the delivery is
/// asserted where a client observes it, in the message the target queue holds.
///
/// The rows differ along the kind of queue and along the group the schedule states: a FIFO
/// queue's message carries the group as its own system attribute, and a standard queue's
/// carries none at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queue_target_delivers_under_exactly_the_group_its_queue_takes() {
    // (case, the queue's name, the message group the schedule states for it)
    let rows: [(&str, &str, Option<&str>); 3] = [
        (
            "a FIFO queue, whose target states a message group",
            "delivering-orders.fifo",
            Some("tenant-a"),
        ),
        (
            "a FIFO queue, whose target states another group",
            "delivering-roll-ups.fifo",
            Some("tenant-b"),
        ),
        (
            "a standard queue, whose target states none",
            "delivering-plain",
            None,
        ),
    ];

    for (index, (case, queue, group)) in rows.into_iter().enumerate() {
        let emulator = emulator();
        let (url, arn) = given_target_queue(&emulator, case, queue).await;
        let role = given_execution_role_for(
            &emulator,
            case,
            &format!("delivering-role-{index}"),
            &[&arn],
        )
        .await;
        let payload = format!("{{\"delivered\":\"{index}\"}}");
        let mut target = json!({
            "Arn": arn,
            "RoleArn": role,
            "Input": payload,
            "RetryPolicy": { "MaximumRetryAttempts": 0 },
        });
        if let Some(group) = group {
            target["SqsParameters"] = json!({ "MessageGroupId": group });
        }
        let (status, created) = invoked(
            &emulator,
            "POST",
            &format!("/schedules/delivering-{index}"),
            Some(json!({
                "ScheduleExpression": format!(
                    "at({})",
                    at_expression_body(seconds_from_now(OCCURRENCE_IN))
                ),
                "ScheduleExpressionTimezone": "UTC",
                "FlexibleTimeWindow": { "Mode": "OFF" },
                "State": "ENABLED",
                "Target": target,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        let held = delivered_once(&emulator, &url).await;
        let message = held
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: nothing reached the queue at {url}"));
        assert_eq!(
            message["Body"].as_str(),
            Some(payload.as_str()),
            "case {case:?}: expected the schedule's own Input {payload:?}, got {message}"
        );
        // The group the schedule stated is the group the message was sent under — and a
        // queue whose target states none carries no such attribute at all.
        assert_eq!(
            message["Attributes"]
                .get(MESSAGE_GROUP_ID_ATTRIBUTE)
                .and_then(Value::as_str),
            group,
            "case {case:?}: expected the message group {group:?}, got {message}"
        );
    }
}

/// The row's target queue, created, and the `(url, ARN)` a client and a schedule name it by.
///
/// A name ending in `.fifo` is created as a FIFO queue, with content-based deduplication:
/// "if you specify an Amazon SQS FIFO queue as a target, the queue must have content-based
/// deduplication enabled" (`smithy_query(query="shape",
/// shape="com.amazonaws.scheduler#SqsParameters")`), because a schedule's target states no
/// deduplication id of its own.
async fn given_target_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    if !name.ends_with(".fifo") {
        return given_queue(router, case, name).await;
    }
    let (status, created) = sqs(
        router,
        "CreateQueue",
        &json!({
            "QueueName": name,
            "Attributes": { "FifoQueue": "true", "ContentBasedDeduplication": "true" }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue answered {status} {created}"
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let (status, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {attributes}"
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// The messages the queue at `url` holds once it holds one, with the message SYSTEM
/// attributes each carries — the group a FIFO send recorded among them — or whatever it
/// holds once [`PATIENCE`] has run out: the wait is for the CONDITION, and ends as soon as
/// the delivery is there.
async fn delivered_once(router: &MultiServiceRouter, url: &str) -> Vec<Value> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (status, received) = sqs(
            router,
            "ReceiveMessage",
            &json!({
                "QueueUrl": url,
                "MaxNumberOfMessages": 10,
                "VisibilityTimeout": 0,
                "MessageSystemAttributeNames": ["All"],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "receive {url}: ReceiveMessage answered {status} {received}"
        );
        let held: Vec<Value> = received["Messages"].as_array().cloned().unwrap_or_default();
        if !held.is_empty() || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

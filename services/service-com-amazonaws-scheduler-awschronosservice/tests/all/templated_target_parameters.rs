// SPDX-License-Identifier: CC0-1.0

//! WHICH templated parameter block a schedule's target may carry, driven over the real
//! `restJson1` front door on both operations that write a schedule.
//!
//! The rule this suite spans: `Target` "supports templated target that invoke common API
//! operations, as well as universal targets … You can only specify one templated or
//! universal target for a schedule", and each templated block states the ONE API operation
//! it templates (`smithy_query(query="shape", shape="com.amazonaws.scheduler#Target")`) —
//! Amazon ECS `RunTask` for `EcsParameters`, EventBridge `PutEvents` for
//! `EventBridgeParameters`, the event bus v2 `PutEvents` and `PutRawEvents` for
//! `EventBridgePutEventsV2Parameters` and `EventBridgePutRawEventsParameters`, Amazon
//! Kinesis `PutRecord` for `KinesisParameters`, Amazon SageMaker `StartPipelineExecution`
//! for `SageMakerPipelineParameters` and Amazon SQS `SendMessage` for `SqsParameters`. Which
//! of those operations an occurrence makes is decided by `Target$Arn`, so a block whose
//! operation belongs to another service is NOT SUPPORTED on that target: the write is
//! refused 400 `ValidationException` with "Parameters <member> not supported for the
//! target.", nothing is stored, and the same block on the target its own operation belongs
//! to is accepted and read back.
//!
//! The table spans every templated block this model declares against every target kind in
//! it, so no row is the one a report cited; the members every target kind may carry
//! (`Input`, `RetryPolicy`, `DeadLetterConfig`) are not templated blocks and are driven as
//! the negative control.
//!
//! The boundary's own field validation is answered FIRST, which the last test pins: a block
//! that both breaks a modelled bound and does not belong to the target is reported as the
//! broken bound.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire_harness::{call, clause, envelope, error_code, error_message, scheduler_router};

/// The execution role every target below is invoked with.
const ROLE: &str = "arn:aws:iam::000000000000:role/r";

/// The task definition an ECS block runs.
const TASK_DEFINITION: &str = "arn:aws:ecs:eu-west-2:000000000000:task-definition/roll-up:1";

/// A STANDARD queue, which takes no message group at all: the queue of [`TARGETS`] is a FIFO
/// one, whose target has to state one, so the row that carries no templated block names this
/// queue instead.
const STANDARD_QUEUE: &str = "arn:aws:sqs:eu-west-2:000000000000:q";

/// A target ARN of each kind this model's templated blocks are about, plus the two kinds
/// that take no templated block at all (a function, and a universal target, which names an
/// API operation rather than a resource).
const TARGETS: &[(&str, &str)] = &[
    ("an ECS cluster", "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly"),
    (
        "an event bus",
        "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
    ),
    (
        "a data stream",
        "arn:aws:kinesis:eu-west-2:000000000000:stream/s",
    ),
    (
        "a pipeline",
        "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/p",
    ),
    ("a queue", "arn:aws:sqs:eu-west-2:000000000000:q.fifo"),
    (
        "a function",
        "arn:aws:lambda:eu-west-2:000000000000:function:fn",
    ),
    (
        "a universal target",
        "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
    ),
];

/// Every templated block of this model: the member name the API spells it with, the target
/// ARN whose service its own API operation belongs to, and the block's own body.
fn blocks() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "EcsParameters",
            "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly",
            json!({ "TaskDefinitionArn": TASK_DEFINITION }),
        ),
        (
            "EventBridgeParameters",
            "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
            json!({ "DetailType": "Roll-Up", "Source": "orders.nightly" }),
        ),
        (
            "EventBridgePutEventsV2Parameters",
            "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
            json!({ "DetailType": "Roll-Up", "Source": "orders.nightly" }),
        ),
        (
            "EventBridgePutRawEventsParameters",
            "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
            json!({ "Metadata": { "tenant": "a" } }),
        ),
        (
            "KinesisParameters",
            "arn:aws:kinesis:eu-west-2:000000000000:stream/s",
            json!({ "PartitionKey": "series" }),
        ),
        (
            "SageMakerPipelineParameters",
            "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/p",
            json!({ "PipelineParameterList": [{ "Name": "day", "Value": "mon" }] }),
        ),
        (
            "SqsParameters",
            "arn:aws:sqs:eu-west-2:000000000000:q.fifo",
            json!({ "MessageGroupId": "orders" }),
        ),
    ]
}

/// The sentence a block that does not belong to its target is refused with.
fn not_supported(member: &str) -> String {
    format!("Parameters {member} not supported for the target.")
}

/// A write body whose target names `arn` and carries `block` under `member`, or no
/// templated block at all when `member` is `None`.
fn write_body(arn: &str, block: Option<(&str, Value)>) -> Value {
    let mut target = json!({ "Arn": arn, "RoleArn": ROLE });
    if let Some((member, body)) = block {
        target[member] = body;
    }
    json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        // DISABLED, because what is under test is what the write ACCEPTS: a schedule whose
        // occurrences nothing here is watching for has no reason to be invoked.
        "State": "DISABLED",
        "Target": target
    })
}

/// `POST /schedules/{name}`.
async fn create(router: &MultiServiceRouter, name: &str, body: Value) -> (u16, Value) {
    call(router, "POST", &format!("/schedules/{name}"), Some(body)).await
}

/// `PUT /schedules/{name}`.
async fn update(router: &MultiServiceRouter, name: &str, body: Value) -> (u16, Value) {
    call(router, "PUT", &format!("/schedules/{name}"), Some(body)).await
}

#[tokio::test]
async fn a_templated_block_is_refused_on_every_target_its_operation_does_not_belong_to() {
    let router = scheduler_router();

    for (index, (member, own_arn, body)) in blocks().into_iter().enumerate() {
        for (target_index, &(kind, arn)) in TARGETS.iter().enumerate() {
            let case = format!("{member} on {kind}");
            let name = format!("block-{index}-{target_index}");
            let (status, answer) =
                create(&router, &name, write_body(arn, Some((member, body.clone())))).await;

            if arn == own_arn {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the block templates a call on this target, so it must \
                     be accepted, got {status} {answer}"
                );
                // ...and it is really stored: the block comes back off the record.
                let (status, read) =
                    call(&router, "GET", &format!("/schedules/{name}"), None).await;
                assert_eq!(
                    (status, read["Target"].get(member)),
                    (200, Some(&body)),
                    "case {case:?}: expected the block read back unchanged, got {read}"
                );
                continue;
            }

            let message = error_message(&answer);
            assert_eq!(
                (status, error_code(&answer).as_str(), message.as_str()),
                (400, "ValidationException", not_supported(member).as_str()),
                "case {case:?}: expected the block refused, got {status} {answer}"
            );
            // Nothing was stored, so the name the refused write asked for is still free.
            let (status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;
            assert_eq!(
                (status, error_code(&read).as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?}: a refused write must store nothing, got {status} {read}"
            );
        }
    }
}

#[tokio::test]
async fn an_update_cannot_move_a_schedule_onto_a_block_a_create_would_have_refused() {
    let router = scheduler_router();
    let name = "retargeted";
    let queue = "arn:aws:sqs:eu-west-2:000000000000:q.fifo";
    let (status, answer) = create(
        &router,
        name,
        write_body(queue, Some(("SqsParameters", json!({ "MessageGroupId": "orders" })))),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: a queue target with its own block must be accepted, got {status} {answer}"
    );

    // Every block that does not belong to a queue target, through UpdateSchedule.
    for (member, own_arn, body) in blocks() {
        if own_arn == queue {
            continue;
        }
        let case = format!("UpdateSchedule moving a queue target onto {member}");
        let (status, answer) = update(
            &router,
            name,
            write_body(queue, Some((member, body.clone()))),
        )
        .await;
        let message = error_message(&answer);
        assert_eq!(
            (status, error_code(&answer).as_str(), message.as_str()),
            (400, "ValidationException", not_supported(member).as_str()),
            "case {case:?}: expected the update refused, got {status} {answer}"
        );
    }

    // The refused updates left the live schedule exactly as the create stored it.
    let (status, read) = call(&router, "GET", &format!("/schedules/{name}"), None).await;
    assert_eq!(
        (
            status,
            read["Target"]["SqsParameters"].clone(),
            read["Target"].get("EcsParameters")
        ),
        (200, json!({ "MessageGroupId": "orders" }), None),
        "expected the stored target untouched, got {status} {read}"
    );
}

#[tokio::test]
async fn a_target_carrying_no_templated_block_is_accepted_on_every_target_kind() {
    let router = scheduler_router();

    for (index, &(kind, arn)) in TARGETS.iter().enumerate() {
        let name = format!("bare-{index}");
        // A FIFO queue's target has to state a message group — a requirement about the
        // target's own parameters rather than about which block it may carry, pinned in
        // `tests/all/queue_target_message_group.rs` — so the queue driven with no block at
        // all here is a STANDARD one, which takes none.
        let arn = match arn.ends_with(".fifo") {
            true => STANDARD_QUEUE,
            false => arn,
        };
        let mut body = write_body(arn, None);
        // The members every target kind may carry: not templated blocks, so none of them
        // is subject to the rule. A UNIVERSAL target's `Input` is the REQUEST its named
        // call is made with, so its row states one that call could be made from.
        body["Target"]["Input"] = if arn.starts_with("arn:aws:scheduler:") {
            json!("{\"QueueUrl\":\"https://example/q\",\"MessageBody\":\"m\"}")
        } else {
            json!("{\"k\":\"v\"}")
        };
        body["Target"]["RetryPolicy"] = json!({ "MaximumRetryAttempts": 0 });
        body["Target"]["DeadLetterConfig"] =
            json!({ "Arn": "arn:aws:sqs:eu-west-2:000000000000:dlq" });
        let (status, answer) = create(&router, &name, body).await;
        assert_eq!(
            status, 200,
            "case {kind:?}: a target with no templated block must be accepted, got \
             {status} {answer}"
        );
    }
}

#[tokio::test]
async fn the_modelled_bound_of_a_block_is_reported_before_the_block_itself() {
    let router = scheduler_router();
    // `PlacementStrategies` is `@length max 5` (`smithy_query(query="shape",
    // shape="com.amazonaws.scheduler#PlacementStrategies")`), so six entries break a
    // modelled bound — and the block is on a QUEUE target, which does not take it at all.
    // Field validation is answered first, so the bound is what the refusal states.
    let strategies: Vec<Value> = (0..6)
        .map(|index| json!({ "type": "spread", "field": format!("f{index}") }))
        .collect();
    let rendered: Vec<String> = (0..6)
        .map(|index| format!("PlacementStrategy(type=spread, field=f{index})"))
        .collect();
    let (status, answer) = create(
        &router,
        "bound-first",
        write_body(
            "arn:aws:sqs:eu-west-2:000000000000:q",
            Some((
                "EcsParameters",
                json!({
                    "TaskDefinitionArn": TASK_DEFINITION,
                    "PlacementStrategy": strategies
                }),
            )),
        ),
    )
    .await;
    let expected = envelope(&[clause(
        &format!("[{}]", rendered.join(", ")),
        "target.ecsParameters.placementStrategy",
        "Member must have length less than or equal to 5",
    )]);
    let message = error_message(&answer);
    assert_eq!(
        (status, error_code(&answer).as_str(), message.as_str()),
        (400, "ValidationException", expected.as_str()),
        "case \"a broken bound on a block the target does not take\": got {status} {answer}"
    );
}

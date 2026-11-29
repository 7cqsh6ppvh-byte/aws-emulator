// SPDX-License-Identifier: CC0-1.0

//! Whether a mapping's own poller is still there AFTER it has delivered: "Lambda reads items
//! from the event source and invokes the function" (`CreateEventSourceMapping`) is what a
//! mapping does for as long as it reports `Enabled`, and not once.
//!
//! RULE: a mapping that reports `Enabled` reads its source on its own cadence, pass after pass,
//! so an arrival that lands LONG after the one it already delivered is handed over too — with
//! no call of this service in between to re-arm anything.
//!
//! This is the half of the poller's life no suite could assert while it drove the passes
//! itself: here the passes are the mapping's own, and what is under test is that the poller
//! which finished an invocation is still the one reading the queue when the next message
//! arrives. [`crate::sqs_event_source_poller_is_the_mappings_own`] states the whole rule over
//! one window; this one spaces the arrivals out, which is what tells a poller that kept going
//! from a poller that delivered once.
//!
//! Lambda, IAM and Amazon SQS run on ONE engine and every observation is made over the wire.
//! The rows differ along what the rule generalises over: how many arrivals follow the first one
//! and whether each is sent on its own or as a pair.

use std::collections::BTreeSet;
use std::time::Instant;

use base64::Engine as _;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{allow, given_role, logs_only, QUEUE_READS};
use crate::event_source_mappings::{
    await_function_active, call, call_sqs, create_queue, send_message, LOOK_AGAIN, MAPPINGS_URI,
    STATE_ENABLED,
};
use crate::sqs_event_source_poller_is_the_mappings_own::{
    await_state, undriven_emulator, HANDLER, RUNTIME, SINK_VARIABLE, WATCH_BUDGET,
};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The relay this suite runs: it forwards the body of each record it was handed to the queue
/// its environment names, with the SDK its managed runtime supplies.
fn relay_handler() -> String {
    format!(
        r#"
import os

import boto3

QUEUES = boto3.client("sqs")
SINK_URL = os.environ["{SINK_VARIABLE}"]


def lambda_handler(event, context):
    for record in event["Records"]:
        QUEUES.send_message(QueueUrl=SINK_URL, MessageBody=record["body"])
    return {{"relayed": len(event["Records"])}}
"#
    )
}

/// Take and delete everything the queue `url` addresses hands over right now.
async fn taken(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, answered) = call_sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ReceiveMessage to answer 200, got {status} {answered}"
    );
    let handed = answered["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::with_capacity(handed.len());
    for message in &handed {
        let (status, deleted) = call_sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteMessage to answer 200, got {status} {deleted}"
        );
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
    }
    bodies
}

/// Watch the sink until every body in `wanted` has been relayed, making no call of Lambda while
/// it waits.
async fn relayed(router: &MultiServiceRouter, case: &str, sink_url: &str, wanted: &[String]) {
    let expected: BTreeSet<String> = wanted.iter().cloned().collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let deadline = Instant::now() + WATCH_BUDGET;
    loop {
        seen.extend(taken(router, case, sink_url).await);
        if expected.is_subset(&seen) {
            assert_eq!(
                seen, expected,
                "case {case:?}: the relay forwards exactly the bodies the mapping handed it"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping's own poller must hand over every arrival, and of \
             {expected:?} only {seen:?} was relayed"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: the arrivals that follow the first one, each group sent together and waited for
/// before the next group is sent.
struct Row {
    case: &'static str,
    slug: &'static str,
    /// How many messages each group holds, group by group.
    groups: &'static [usize],
}

/// The rows: one further arrival on its own, and two further groups of which one is a pair.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one arrival after the one already delivered",
            slug: "kept-poller-one",
            groups: &[1, 1],
        },
        Row {
            case: "two further groups, the last of them a pair",
            slug: "kept-poller-groups",
            groups: &[1, 1, 2],
        },
    ]
}

/// RULE: a mapping reporting `Enabled` reads its source pass after pass, so an arrival that
/// lands long after a delivered one is handed over too, with no call of this service in
/// between.
#[tokio::test]
async fn a_mapping_keeps_polling_after_it_has_delivered() {
    for row in rows() {
        let case = row.case;
        let router = undriven_emulator();
        let (sink_url, sink_arn) =
            create_queue(&router, case, &format!("{}-sink", row.slug), &json!({})).await;
        let (source_url, source_arn) =
            create_queue(&router, case, &format!("{}-source", row.slug), &json!({})).await;
        let role_arn = given_role(
            &router,
            case,
            &format!("{}-role", row.slug),
            Some(json!([
                logs_only(),
                allow("sqs", &QUEUE_READS, &source_arn),
                allow("sqs", &["SendMessage"], &sink_arn),
            ])),
        )
        .await;
        let function = format!("{}-relay", row.slug);
        let created = call(
            &router,
            "POST",
            FUNCTIONS_URI,
            &json!({
                "FunctionName": function,
                "Role": role_arn,
                "Runtime": RUNTIME,
                "Handler": HANDLER,
                "Environment": { "Variables": { SINK_VARIABLE: sink_url } },
                "Code": {
                    "ZipFile": base64::engine::general_purpose::STANDARD
                        .encode(package(&relay_handler())),
                },
            }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected CreateFunction to answer 201, got {} {}",
            created.status,
            created.text()
        );
        await_function_active(&router, case, &function).await;

        let mapping = call(
            &router,
            "POST",
            MAPPINGS_URI,
            &json!({
                "FunctionName": function,
                "EventSourceArn": source_arn,
                "BatchSize": 10,
            }),
        )
        .await;
        assert_eq!(
            mapping.status,
            202,
            "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
            mapping.status,
            mapping.text()
        );
        let uuid = mapping
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: the created mapping reports no UUID"));
        await_state(&router, case, &uuid, STATE_ENABLED).await;

        // Each group is sent only once the one before it has been relayed, so every group but
        // the first lands on a poller that has already finished a pass and an invocation — and
        // the only calls made in between are the queues' own.
        for (group, count) in row.groups.iter().copied().enumerate() {
            let bodies: Vec<String> = (0..count)
                .map(|index| format!("{}-{group}-{index}", row.slug))
                .collect();
            for body in &bodies {
                send_message(&router, case, &source_url, body, None).await;
            }
            relayed(&router, case, &sink_url, &bodies).await;
        }

        // And the source is left drained: every message of every group was processed and
        // deleted.
        let left = taken(&router, case, &source_url).await;
        assert_eq!(
            left,
            Vec::<String>::new(),
            "case {case:?}: every message an invocation processed is deleted from the source, \
             and it still holds {left:?}"
        );
    }
}

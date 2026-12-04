// SPDX-License-Identifier: CC0-1.0

//! The EXECUTION ENVIRONMENT the first delivery of a queue event source mapping is served in,
//! when nothing waits for that environment to stand: `CreateQueue`, `CreateFunction` polled
//! until the function reports `Active`, `CreateEventSourceMapping` polled until the mapping
//! reports `Enabled`, `SendMessage`, and the handler's own forward read back off a sink queue.
//!
//! The RULE pinned here is the one [`crate::first_run_joins_its_environment_build`] states over
//! `Invoke`, read through a mapping's own data plane instead: **the half of an execution
//! environment that reads no function's configuration is stood up while the function is being
//! PROVISIONED, standing it up outlasts the window the function reports that provisioning in,
//! and the first run of the function is served in THAT environment — waiting for what is left
//! of the one build where it is still in flight — rather than standing a second interpreter up
//! beside it.**
//!
//! The sibling [`crate::chain_latency_probe`] drives the same chain but WAITS for a standing
//! environment before it wires the mapping up; what is reached only here is the sequence a
//! client really makes, which is to wire the queue to the function as soon as the function
//! reports ready, and the delivery that follows it.
//!
//! Nothing here asserts a SPAN: what is read is which environment served the delivery (the
//! pool's own readings, through
//! [`crate::first_run_joins_its_environment_build::served_by_the_pool`]) and what the handler
//! was handed, both of which are facts rather than timings.
//!
//! The suite RUNS a handler, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::time::Duration;

use serde_json::json;

use crate::event_source_mappings::{
    await_mapping_state, create_mapping, create_queue, create_running_function, forwarded_records,
    router_with_queues, send_message, STATE_ENABLED,
};
use crate::first_run_joins_its_environment_build::{served_by_the_pool, FUNCTION_TIMEOUT};
use crate::invoke_request_id::one_invocation_stream_at_a_time;

/// How long the sink queue is read for the record the delivery forwarded. Patience rather than
/// a weakened expectation: the assertions below are unchanged by it.
const SINK_BUDGET: Duration = Duration::from_secs(60);

/// The handler the delivery runs: it forwards every record it is handed to the queue its
/// environment names, so what this suite reads back is the record a running handler was given.
const FORWARDING_HANDLER: &str = r#"
import json
import os

import boto3

SINK_URL = os.environ["SINK_URL"]


def lambda_handler(event, context):
    client = boto3.client("sqs")
    forwarded = []
    for record in event["Records"]:
        client.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(record))
        forwarded.append(record["messageId"])
    return {"forwarded": forwarded}
"#;

/// RULE: the first delivery a queue mapping makes to a function that has just become ready is
/// served in the execution environment that function's provisioning was already standing up,
/// and the record the handler is handed is the record the queue held.
#[tokio::test]
async fn a_mappings_first_delivery_is_served_in_the_environment_already_being_stood_up() {
    let _stream = one_invocation_stream_at_a_time().await;
    let case = "the first delivery of a queue mapping wired up as soon as the function is ready";
    let router = router_with_queues();
    let (source_url, source_arn) =
        create_queue(&router, case, "first-delivery-source", &json!({})).await;
    let (sink_url, _) = create_queue(&router, case, "first-delivery-sink", &json!({})).await;
    let served_before = served_by_the_pool();
    create_running_function(
        &router,
        case,
        "first-delivery-fn",
        FORWARDING_HANDLER,
        FUNCTION_TIMEOUT,
        &json!({ "SINK_URL": sink_url }),
    )
    .await;
    // Nothing waits for the environment to stand: a client wires the mapping up as soon as the
    // function reports ready, which is the sequence the rule is about.
    let created = create_mapping(
        &router,
        &json!({
            "FunctionName": "first-delivery-fn",
            "EventSourceArn": source_arn,
            "BatchSize": 1,
            "Enabled": true,
        }),
    )
    .await;
    let uuid = created.string("UUID").unwrap_or_else(|| {
        panic!(
            "case {case:?}: the create must report the mapping's UUID, got {}",
            created.text()
        )
    });
    await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

    let body = r#"{"kind":"first"}"#;
    send_message(&router, case, &source_url, body, None).await;
    let records = forwarded_records(&router, &sink_url, 1, SINK_BUDGET).await;
    assert!(
        records.contains_key(body),
        "case {case:?}: expected the handler to be handed the message the queue held and to \
         forward it, got {records:?}"
    );
    let served = served_by_the_pool();
    assert!(
        served > served_before,
        "case {case:?}: expected the delivery to be served in the execution environment this \
         process was already standing up for the function, so more than {served_before} runs to \
         have been served out of the pool, got {served}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! Whether one mapping's PARTITIONS are read independently of each other.
//!
//! RULE: a Kafka topic's records are divided over its PARTITIONS, each read from a position of
//! its own, and "Lambda reads items from the event source and invokes the function" per
//! partition — so the batch of one partition is handed to the function while the batch of every
//! other partition is, and what the function takes to answer for one partition is no part of
//! what another partition's records wait for. The order Apache Kafka guarantees is the order
//! INSIDE one partition, which that partition's own batches keep; nothing about a topic's
//! records makes one partition's delivery wait for another's.
//!
//! What this asserts is the independence itself rather than how long anything took, so no clock
//! is read here: the handler of each partition's batch announces that it has arrived and then
//! waits for the OTHER partitions' announcements, which can only be there if their invocations
//! are in flight beside its own. Each run records whether it saw them, and a run that is made
//! only after another has returned records that it did not. Every value asserted is one the
//! handler wrote out of the batch it was handed.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;
use std::time::Instant;

use crate::event_source_mapping_role_access::{allow, given_role, logs_only};
use crate::event_source_mappings::{create_running_function_as, LOOK_AGAIN};
use crate::msk_mapping_catch_up_and_header_bytes::{
    dynamodb, emulator, given_enabled, given_table, published_bootstrap, sent, Client,
    CLUSTER_ARN_VARIABLE, CLUSTER_READS, FUNCTION_TIMEOUT, KEY_ATTRIBUTE, SINK_TABLE_VARIABLE,
    TRIM_HORIZON,
};
use crate::msk_event_source_mapping_delivery::given_cluster;

/// How many partitions the topic holds, which is how many batches one pass of the mapping
/// gathers and therefore how many invocations have to be in flight together.
const PARTITIONS: i32 = 3;

/// The `BatchSize` the mapping reads with, and how many records each partition holds: a full
/// batch per partition, so the mapping's FIRST pass gathers one batch for every partition and
/// none of them is still gathering.
const BATCH_SIZE: usize = 1;

/// The reads and writes the handler's own execution role grants it: it announces its arrival and
/// records its verdict with `PutItem`, and looks for the other partitions' announcements with
/// `GetItem`.
const SINK_CALLS: [&str; 2] = ["PutItem", "GetItem"];

/// The environment variables the handler is told how many partitions to wait for, and how long
/// to wait for them, through.
const PARTITIONS_VARIABLE: &str = "PARTITIONS";
/// See [`PARTITIONS_VARIABLE`].
const BARRIER_VARIABLE: &str = "BARRIER_SECONDS";

/// How long one run waits for the other partitions' announcements before it records that it
/// never saw them. It is the handler's own GUARD and not a bound on the test: a run that is in
/// flight beside the others sees them at once, and this is only what a run that was made ALONE
/// spends before it says so, which is what makes the failure a verdict instead of a hang.
const BARRIER_SECONDS: &str = "10";

/// The attribute the handler records its verdict under, and the two values it writes there.
const VERDICT_ATTRIBUTE: &str = "met";
/// See [`VERDICT_ATTRIBUTE`].
const MET: &str = "true";

/// The handler every batch below runs: it announces that the batch of its partition has arrived,
/// waits for the other partitions' announcements, and records whether they were there.
fn handler_source() -> String {
    format!(
        r##"
import os
import time

import boto3

TABLE = os.environ["{SINK_TABLE_VARIABLE}"]
PARTITIONS = int(os.environ["{PARTITIONS_VARIABLE}"])
WAITING = float(os.environ["{BARRIER_VARIABLE}"])
CLIENT = boto3.client("dynamodb")


def _write(key, value):
    CLIENT.put_item(
        TableName=TABLE,
        Item={{"{KEY_ATTRIBUTE}": {{"S": key}}, "{VERDICT_ATTRIBUTE}": {{"S": value}}}},
    )


def _held(key):
    answered = CLIENT.get_item(
        TableName=TABLE, Key={{"{KEY_ATTRIBUTE}": {{"S": key}}}}, ConsistentRead=True
    )
    return "Item" in answered


def lambda_handler(event, context):
    held = sorted({{record["partition"] for group in event["records"].values() for record in group}})
    if len(held) != 1:
        raise ValueError("one batch carries one partition, got " + repr(held))
    partition = held[0]
    _write("arrived#%d" % partition, "{MET}")
    others = ["arrived#%d" % other for other in range(PARTITIONS) if other != partition]
    deadline = time.monotonic() + WAITING
    while True:
        together = all(_held(key) for key in others)
        if together or time.monotonic() >= deadline:
            break
        time.sleep(0.05)
    _write("barrier#%d" % partition, "{MET}" if together else "alone")
    return {{"partition": partition}}
"##
    )
}

/// The verdict the handler of `partition` recorded, once it has recorded one.
async fn verdict(router: &MultiServiceRouter, case: &str, table: &str, partition: i32) -> String {
    let deadline = Instant::now() + crate::msk_mapping_catch_up_and_header_bytes::BUDGET;
    loop {
        let read = dynamodb(
            router,
            case,
            "GetItem",
            &json!({
                "TableName": table,
                "Key": { KEY_ATTRIBUTE: { "S": format!("barrier#{partition}") } },
                "ConsistentRead": true,
            }),
        )
        .await;
        if let Some(met) = read["Item"][VERDICT_ATTRIBUTE]["S"].as_str() {
            return met.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping must hand the batch of partition {partition} to its \
             function, whose handler records what it saw, but it recorded nothing"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: the batch of one partition is handed to the function while the batches of the mapping's
/// other partitions are, so a run serving one partition finds the runs serving the others in
/// flight beside it.
#[tokio::test]
async fn the_batches_of_one_mappings_partitions_are_handed_over_together() {
    let case = "the partitions of one MSK mapping";
    let router = emulator();
    let cluster = given_cluster(&router, case, "msk-parallel-cluster").await;
    let address = published_bootstrap(&router, case, &cluster).await;
    let mut client = Client::dial(case, &address).await;
    let topic = "msk-parallel-topic";
    client.create_topic(case, topic, PARTITIONS).await;
    client
        .await_topic(case, topic, usize::try_from(PARTITIONS).unwrap_or(1))
        .await;

    let table = "msk-parallel-sink";
    let function = "msk-parallel-fn";
    let table_arn = given_table(&router, case, table).await;
    let role = given_role(
        &router,
        case,
        "msk-parallel-role",
        Some(json!([
            logs_only(),
            allow("kafka", &CLUSTER_READS, &cluster),
            allow("dynamodb", &SINK_CALLS, &table_arn),
        ])),
    )
    .await;
    create_running_function_as(
        &router,
        case,
        function,
        &role,
        &handler_source(),
        FUNCTION_TIMEOUT,
        &json!({
            SINK_TABLE_VARIABLE: table,
            CLUSTER_ARN_VARIABLE: cluster.clone(),
            PARTITIONS_VARIABLE: PARTITIONS.to_string(),
            BARRIER_VARIABLE: BARRIER_SECONDS,
        }),
    )
    .await;

    // Every partition holds its whole batch BEFORE the mapping exists, so the mapping's first
    // pass gathers one full batch for each of them and none is still gathering: what the pass
    // then does with those batches is the whole of what this asserts.
    for partition in 0..PARTITIONS {
        let one = sent(
            "one record of this partition",
            partition,
            Some(format!("key-{partition}").as_bytes()),
            Some(format!("value-{partition}").as_bytes()),
            &[],
        );
        client
            .produce(case, topic, partition, &[&one])
            .await;
    }

    given_enabled(
        &router,
        case,
        &json!({
            "FunctionName": function,
            "EventSourceArn": cluster,
            "Topics": [topic],
            "StartingPosition": TRIM_HORIZON,
            "BatchSize": BATCH_SIZE,
            "Enabled": true,
        }),
    )
    .await;

    for partition in 0..PARTITIONS {
        let recorded = verdict(&router, case, table, partition).await;
        assert_eq!(
            recorded, MET,
            "case {case:?}: the run serving partition {partition} must find the runs serving the \
             mapping's other partitions in flight beside it, it recorded {recorded:?}"
        );
    }
}

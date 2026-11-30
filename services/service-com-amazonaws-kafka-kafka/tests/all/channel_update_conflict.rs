// SPDX-License-Identifier: CC0-1.0

//! What happens to a SECOND destination change submitted straight after the first,
//! driven end to end over the same `MultiServiceRouter` the emulator serves from.
//!
//! RULE, asserted over a table of inputs rather than for one recorded request: an
//! accepted `UpdateChannel` APPLIES the change — its output carries a
//! `ChannelArn` and a `ClusterOperationArn` and no status at all
//! (`smithy_query(query="operation",operation="UpdateChannel")`) and the stored
//! destination already carries the new value — so the channel keeps the `ACTIVE`
//! status it was accepted in, the cluster operation the call answered reports a
//! finished operation to the FIRST read of it, and a further update of the same
//! channel is accepted in turn, each under its own operation, with the value the
//! last accepted call carried standing. An update is refused only for a channel
//! that is not `ACTIVE` — HTTP 400 `BadRequestException` naming the status the
//! channel is in — which is the status a create or a delete really does leave it
//! in, and a refused call leaves no trace.
//!
//! The rows differ along what the rule generalises over: the destination kind, the
//! value the first accepted update carries (each published bound of the documented
//! range and a value between them, from
//! `smithy_query(query="shape",shape="S3DestinationUpdate")`: "Allowed range: 300
//! to 900"), the value the calls behind it carry, and how many of them follow
//! inside the one window.
//!
//! Every wait here polls for the CONDITION under a deadline far longer than any
//! span the service owes a transition, never for a fixed time, so nothing below
//! depends on how fast the host runs. The harness — `Emulator`, `Reply`, `pct`,
//! `poll_until_channel_active`, `poll_until_operation_complete` — is the shared one
//! in `all/kafka_harness.rs`.

use serde_json::{json, Value};
use service_com_amazonaws_kafka_kafka::state::{
    MAX_DATA_FRESHNESS_SECONDS, MIN_DATA_FRESHNESS_SECONDS,
};

use crate::kafka_harness::{
    pct, poll_until_channel_active, poll_until_operation_complete, ChannelDestination,
    ClusterRequest, Emulator, Reply, REGION,
};

/// The role a channel assumes to write to its destination; any role ARN does.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/msk-channel-races";
/// The dead-letter bucket every row below points at.
const DLQ_BUCKET_ARN: &str = "arn:aws:s3:::msk-race-dlq";
/// The destination bucket the S3 rows deliver into.
const RECORDS_BUCKET_ARN: &str = "arn:aws:s3:::msk-race-records";

/// One row: the channel to create, the value the first accepted update carries, the
/// value each call behind it carries, and how many of those follow.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    name: &'static str,
    destination: ChannelDestination,
    /// The `dataFreshnessInSeconds` the create submits.
    created: i32,
    /// The value the first accepted update asks for.
    accepted: i32,
    /// The value every call made straight behind it asks for — different from
    /// `accepted`, so a lost write is visible as the wrong one of the two.
    behind: i32,
    /// How many of those calls are made, back to back.
    overlaps: usize,
}

/// The rows: both destination kinds, the published bounds of the documented range
/// and a value between them as the first accepted value, a different value behind
/// it, and one row that makes more than one call back to back.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "s3 at the documented floor, one call behind",
            name: "race-s3-floor",
            destination: ChannelDestination::S3,
            created: 600,
            accepted: MIN_DATA_FRESHNESS_SECONDS,
            behind: MAX_DATA_FRESHNESS_SECONDS,
            overlaps: 1,
        },
        Row {
            case: "s3 between the bounds, two calls behind",
            name: "race-s3-middle",
            destination: ChannelDestination::S3,
            created: MIN_DATA_FRESHNESS_SECONDS,
            accepted: 450,
            behind: 601,
            overlaps: 2,
        },
        Row {
            case: "iceberg at the documented ceiling, one call behind",
            name: "race-iceberg-ceiling",
            destination: ChannelDestination::Iceberg,
            created: 450,
            accepted: MAX_DATA_FRESHNESS_SECONDS,
            behind: MIN_DATA_FRESHNESS_SECONDS,
            overlaps: 1,
        },
    ]
}

/// The `CreateChannel` body this row submits.
fn channel_body(row: &Row) -> Value {
    let destination = match row.destination {
        ChannelDestination::S3 => json!({
            "dataFreshnessInSeconds": row.created,
            "deadLetterQueueS3": { "bucketArn": DLQ_BUCKET_ARN },
            "serviceExecutionRoleArn": ROLE_ARN,
            "storage": {
                "bucketArn": RECORDS_BUCKET_ARN,
                "compressionType": "NONE",
                "storageClass": "STANDARD",
                "outputPrefix": "records/",
            },
        }),
        ChannelDestination::Iceberg => json!({
            "dataFreshnessInSeconds": row.created,
            "appendOnly": true,
            "deadLetterQueueS3": { "bucketArn": DLQ_BUCKET_ARN },
            "destinationTableList": [{
                "destinationDatabaseName": "records",
                "destinationTableName": "events",
                "partitionSpec": {
                    "partitionStrategy": "TIME_HOUR",
                    "sourceList": [{ "sourceName": "event_time" }],
                },
            }],
            "schemaEvolution": { "enableSchemaEvolution": true },
            "serviceExecutionRoleArn": ROLE_ARN,
            "tableCreation": { "enableTableCreation": true },
        }),
    };
    let mut body = json!({
        "channelName": row.name,
        "topicConfigurationList": [{
            "recordConverter": { "valueConverter": "JSON" },
            "topicArn": format!("arn:aws:kafka:{REGION}:000000000000:topic/races/orders"),
        }],
    });
    body[row.destination.configuration_member()] = destination;
    body
}

/// `UpdateChannel` on `channel_arn`, asking `destination` for `seconds`.
async fn update_channel(
    emulator: &Emulator,
    cluster_arn: &str,
    channel_arn: &str,
    destination: ChannelDestination,
    seconds: i32,
) -> Reply {
    emulator
        .call(
            "PUT",
            &format!(
                "/v1/clusters/{}/channels/{}",
                pct(cluster_arn),
                pct(channel_arn)
            ),
            Some(json!({ destination.update_member(): { "dataFreshnessInSeconds": seconds } })),
        )
        .await
}

/// What the service answers an `UpdateChannel` on a channel whose status is
/// `status`: fixed text, with the status the channel's own record is in between its
/// two halves.
fn not_updatable_message(status: &str) -> String {
    format!("Channel cannot be updated in state {status}. Channel must be in ACTIVE state to be updated.")
}

/// The channel this row describes, created under `cluster_arn` and settled, with
/// its ARN handed back.
async fn settled_channel(emulator: &Emulator, cluster_arn: &str, row: &Row) -> String {
    let created = emulator.create_channel(cluster_arn, channel_body(row)).await;
    assert_eq!(
        created.status, 200,
        "case {}: expected CreateChannel to be accepted, got {} {}",
        row.case, created.status, created.body
    );
    let arn = created
        .at("/channelArn")
        .as_str()
        .unwrap_or_else(|| panic!("case {}: CreateChannel returned no channelArn", row.case))
        .to_string();
    poll_until_channel_active(emulator, cluster_arn, &arn, row.case).await;
    arn
}

/// The entry `ListChannels` reports for `channel_arn`, which must be exactly one.
async fn listed_channel(emulator: &Emulator, cluster_arn: &str, channel_arn: &str, case: &str) -> Value {
    let listed = emulator.list_channels(cluster_arn, "").await;
    let entries: Vec<Value> = listed
        .at("/channels")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.get("channelArn").and_then(Value::as_str) == Some(channel_arn))
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "case {case}: expected the listing to hold the channel exactly once, got {}",
        listed.body
    );
    entries[0].clone()
}

/// A read of one cluster operation, which is what a caller polls after an accepted
/// channel lifecycle call.
async fn describe_operation(emulator: &Emulator, operation_arn: &str) -> Reply {
    emulator
        .call("GET", &format!("/v1/operations/{}", pct(operation_arn)), None)
        .await
}

/// The operation ARN an accepted `UpdateChannel` answered, which is what the caller
/// polls.
fn operation_of(accepted: &Reply, case: &str) -> String {
    accepted
        .at("/clusterOperationArn")
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: UpdateChannel returned no operation ARN"))
        .to_string()
}

/// RULE: an accepted `UpdateChannel` applies the change, so the FIRST read after it
/// reports an `ACTIVE` channel carrying the new value and the operation it answered
/// reports a finished operation; every call made straight behind it is accepted in
/// turn under its own operation, and the value the last accepted call carried is
/// the one every reader sees.
#[tokio::test]
async fn updates_made_back_to_back_are_each_applied_with_the_last_value_standing() {
    let emulator = Emulator::new();
    let cluster = emulator.create_ok(&ClusterRequest::named("racing")).await;

    for row in rows() {
        let channel = settled_channel(&emulator, &cluster, &row).await;

        let accepted =
            update_channel(&emulator, &cluster, &channel, row.destination, row.accepted).await;
        assert_eq!(
            accepted.status, 200,
            "case {}: expected UpdateChannel to be accepted, got {} {}",
            row.case, accepted.status, accepted.body
        );
        let operation = operation_of(&accepted, row.case);

        // The FIRST read after the accepting call: the value is already stored and
        // the channel never left the status it was accepted in.
        let described = emulator.describe_channel(&cluster, &channel).await;
        assert_eq!(
            (
                described.at("/status").as_str(),
                described.at(row.destination.freshness_pointer()).as_i64(),
            ),
            (Some("ACTIVE"), Some(i64::from(row.accepted))),
            "case {}: expected the first read after the update to report an ACTIVE channel at \
             the accepted value, got {}",
            row.case,
            described.body
        );
        // And the operation that call answered has ended by the first read of it:
        // there is no work left behind it to report as running.
        let reported = describe_operation(&emulator, &operation).await;
        assert_eq!(
            (
                reported.status,
                reported
                    .at("/clusterOperationInfo/operationState")
                    .as_str(),
            ),
            (200, Some("UPDATE_COMPLETE")),
            "case {}: expected the first read of the update's operation to report it finished, \
             got {} {}",
            row.case,
            reported.status,
            reported.body
        );

        // The listing agrees with the read of the one channel: the same status, and
        // no operation in flight, which `ChannelInfo$ClusterOperationArn` is
        // reported for exactly while the channel is not settled.
        let listed = listed_channel(&emulator, &cluster, &channel, row.case).await;
        assert_eq!(
            (
                listed.get("status").and_then(Value::as_str),
                listed.get("clusterOperationArn").and_then(Value::as_str),
            ),
            (Some("ACTIVE"), None),
            "case {}: expected the listing to report a settled channel under no in-flight \
             operation, got {listed}",
            row.case
        );

        // Every call made straight behind it is accepted in turn, each under an
        // operation of its own, and each is observable on the read that follows it.
        let mut operations = vec![operation.clone()];
        for attempt in 1..=row.overlaps {
            let case = format!("{} (behind {attempt})", row.case);
            let behind =
                update_channel(&emulator, &cluster, &channel, row.destination, row.behind).await;
            assert_eq!(
                behind.status, 200,
                "case {case}: expected the update behind the first to be accepted, got {} {}",
                behind.status, behind.body
            );
            let later = operation_of(&behind, &case);
            assert!(
                !operations.contains(&later),
                "case {case}: every accepted update is its own operation, got {later:?} again"
            );
            operations.push(later);
            let described = emulator.describe_channel(&cluster, &channel).await;
            assert_eq!(
                (
                    described.at("/status").as_str(),
                    described.at(row.destination.freshness_pointer()).as_i64(),
                ),
                (Some("ACTIVE"), Some(i64::from(row.behind))),
                "case {case}: expected the read after it to report an ACTIVE channel at the \
                 value that call carried, got {}",
                described.body
            );
        }

        // The value the LAST accepted call carried stands, and so does every
        // operation's completion: nothing was lost between the calls.
        let settled = poll_until_channel_active(&emulator, &cluster, &channel, row.case).await;
        assert_eq!(
            settled.at(row.destination.freshness_pointer()).as_i64(),
            Some(i64::from(row.behind)),
            "case {}: expected the last accepted value to stand, got {}",
            row.case,
            settled.body
        );
        for operation in &operations {
            poll_until_operation_complete(&emulator, operation, row.case).await;
        }
    }
}

/// RULE, from the other side: the status the refusal names is the channel's OWN,
/// read from its record at the instant the call is served — so the gate that takes
/// an update of a channel in service refuses a channel on its way out naming
/// `DELETING`, and nothing in the sentence comes from the request.
#[tokio::test]
async fn the_refusal_names_whichever_non_terminal_status_the_channel_holds() {
    let emulator = Emulator::new();
    let cluster = emulator.create_ok(&ClusterRequest::named("stated")).await;

    let row = Row {
        case: "a channel on its way out",
        name: "state-deleting",
        destination: ChannelDestination::S3,
        created: 600,
        accepted: 450,
        behind: 900,
        overlaps: 1,
    };
    let channel = settled_channel(&emulator, &cluster, &row).await;
    let stored = emulator.describe_channel(&cluster, &channel).await;
    let deleted = emulator
        .call(
            "DELETE",
            &format!("/v1/clusters/{}/channels/{}", pct(&cluster), pct(&channel)),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "case {}: expected DeleteChannel to be accepted, got {} {}",
        row.case, deleted.status, deleted.body
    );
    let refused =
        update_channel(&emulator, &cluster, &channel, row.destination, row.accepted).await;
    assert_eq!(
        (
            refused.status,
            refused.error_code(),
            refused.error_message()
        ),
        (
            400,
            "BadRequestException",
            not_updatable_message("DELETING").as_str()
        ),
        "case {}: expected the refusal to name the status the channel is in, got {} {}",
        row.case,
        refused.status,
        refused.body
    );
    let after = emulator.describe_channel(&cluster, &channel).await;
    assert_eq!(
        after.at(row.destination.freshness_pointer()).as_i64(),
        stored.at(row.destination.freshness_pointer()).as_i64(),
        "case {}: a refused update must leave the stored value alone, got {}",
        row.case,
        after.body
    );
}

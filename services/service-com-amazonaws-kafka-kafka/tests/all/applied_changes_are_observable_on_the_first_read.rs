// SPDX-License-Identifier: CC0-1.0

//! WHAT a caller has to wait for before it can observe a change this service has
//! accepted, driven end to end over the same `MultiServiceRouter` the emulator
//! serves from (the shared `kafka_harness`).
//!
//! RULE under test, over a TABLE of inputs rather than one recorded request: a
//! non-terminal status, and the span a reader waits it out over, stand for work the
//! answering call LEFT BEHIND. Where there is no such work, there is nothing to
//! wait for and the FIRST read after the call already reports the terminal answer:
//!
//! * an accepted `UpdateChannel` writes the submitted `DataFreshnessInSeconds`
//!   onto the stored destination before it answers — its output carries a
//!   `ChannelArn` and a `ClusterOperationArn` and no status at all — so the first
//!   `DescribeChannel` after it reports an `ACTIVE` channel at the new value and
//!   both readers of the `ClusterOperationArn` it answered report a finished
//!   operation with its end time, rather than a state and a duration for work
//!   nothing is doing;
//! * the topics a replication flow's TARGET cluster reports are derived, as they
//!   are read, from the source topics the flow covers — no record is written for
//!   one and nothing runs to carry one over — so the first `ListTopics` on the
//!   target after a source topic's create already reports it, and the first read
//!   after the source topic is deleted no longer does.
//!
//! The spans that remain are the ones whose work the answering call really did
//! leave behind, and this suite waits them out rather than assuming them away: a
//! created cluster and a created channel are polled into service, a created
//! replicator reports the non-terminal status its create minted it in, a flow
//! carries nothing until that replicator is replicating, and a deleted topic is
//! polled out of its cluster.
//!
//! The rows differ along what the rule generalises over: for the channel half, the
//! destination kind and the value asked for (each published bound of the documented
//! range and a value between them, from
//! `smithy_query(query="shape",shape="S3DestinationUpdate")`: "Allowed range: 300
//! to 900") and how many changes are made in a row; for the replication half, the
//! naming configuration, the selection pattern, the topic name and its partition
//! count.
//!
//! Every wait here polls for the CONDITION under a deadline far longer than any
//! span the service owes a transition, never for a fixed time, so nothing below
//! depends on how fast the host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_kafka_kafka::state::{
    MAX_DATA_FRESHNESS_SECONDS, MIN_DATA_FRESHNESS_SECONDS,
};

use crate::kafka_harness::{
    msk_cluster_alias, pct, poll_until_active, poll_until_channel_active, ChannelDestination,
    ClusterRequest, Emulator, Reply,
};

/// The role a channel or a replicator is created with; `ServiceExecutionRoleArn` is
/// a plain `__string` in the model, so the service stores it verbatim.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/msk-first-read";
/// The dead-letter bucket the channel rows point at.
const DLQ_BUCKET_ARN: &str = "arn:aws:s3:::msk-first-read-dlq";
/// The bucket the S3 channel rows deliver into.
const RECORDS_BUCKET_ARN: &str = "arn:aws:s3:::msk-first-read-records";

/// How long a poll looks for the condition it waits on before the suite calls it a
/// failure: far longer than any span this service owes a transition, so the
/// deadline says nothing about how fast the host runs.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between looks.
const PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// One channel row: the destination kind, the value the create submits, and the
/// values the updates behind it ask for, in order.
struct ChannelRow {
    case: &'static str,
    name: &'static str,
    destination: ChannelDestination,
    /// The `dataFreshnessInSeconds` the create submits.
    created: i32,
    asked: &'static [i32],
}

/// The channel rows: both destination kinds, the published bounds of the documented
/// range and a value between them, and a row that makes three changes in a row.
const CHANNEL_ROWS: &[ChannelRow] = &[
    ChannelRow {
        case: "s3, one change to the documented ceiling",
        name: "first-read-s3-ceiling",
        destination: ChannelDestination::S3,
        created: 300,
        asked: &[MAX_DATA_FRESHNESS_SECONDS],
    },
    ChannelRow {
        case: "s3, three changes in a row across the range",
        name: "first-read-s3-walk",
        destination: ChannelDestination::S3,
        created: 600,
        asked: &[MIN_DATA_FRESHNESS_SECONDS, 450, MAX_DATA_FRESHNESS_SECONDS],
    },
    ChannelRow {
        case: "iceberg, one change to the documented floor",
        name: "first-read-iceberg-floor",
        destination: ChannelDestination::Iceberg,
        created: 450,
        asked: &[MIN_DATA_FRESHNESS_SECONDS],
    },
];

/// The `CreateChannel` body a channel row submits, streaming a topic of
/// `cluster_arn`.
fn channel_body(row: &ChannelRow, cluster_arn: &str) -> Value {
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
            "topicArn": topic_arn(cluster_arn, "orders"),
        }],
    });
    body[row.destination.configuration_member()] = destination;
    body
}

/// The ARN a topic named `topic` has on the cluster `cluster_arn`.
fn topic_arn(cluster_arn: &str, topic: &str) -> String {
    let (prefix, identity) = cluster_arn
        .split_once(":cluster/")
        .unwrap_or_else(|| panic!("{cluster_arn} is not a cluster ARN"));
    format!("{prefix}:topic/{identity}/{topic}")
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

/// RULE: an accepted `UpdateChannel` is applied by the call that accepted it, so
/// the FIRST read after it reports an `ACTIVE` channel at the new value and the
/// operation it answered reports a finished operation to both of this service's
/// cluster-operation readers — while the channel's own CREATE, whose work the
/// service really does leave behind, is still waited out.
#[tokio::test]
async fn an_accepted_channel_change_is_observable_on_the_first_read_after_it() {
    let emulator = Emulator::new();
    let cluster = emulator
        .create_ok(&ClusterRequest::named("first-read-channels"))
        .await;
    poll_until_active(&emulator, &cluster, "the channels' cluster").await;

    for row in CHANNEL_ROWS {
        let created = emulator
            .create_channel(&cluster, channel_body(row, &cluster))
            .await;
        assert_eq!(
            created.status, 200,
            "case {}: expected CreateChannel to be accepted, got {} {}",
            row.case, created.status, created.body
        );
        let channel = created
            .at("/channelArn")
            .as_str()
            .unwrap_or_else(|| panic!("case {}: CreateChannel returned no channelArn", row.case))
            .to_string();
        // The create's own work IS left behind, so the channel is waited out into
        // service before anything is changed on it.
        poll_until_channel_active(&emulator, &cluster, &channel, row.case).await;

        let mut operations: Vec<String> = Vec::new();
        for asked in row.asked {
            let case = format!("{} ({asked})", row.case);
            let accepted =
                update_channel(&emulator, &cluster, &channel, row.destination, *asked).await;
            assert_eq!(
                accepted.status, 200,
                "case {case}: expected UpdateChannel to be accepted, got {} {}",
                accepted.status, accepted.body
            );
            let operation = accepted
                .at("/clusterOperationArn")
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: UpdateChannel returned no operation ARN"))
                .to_string();
            assert!(
                !operations.contains(&operation),
                "case {case}: every accepted change is its own operation, got {operation:?} again"
            );
            operations.push(operation.clone());

            // The FIRST read after the accepting call.
            let described = emulator.describe_channel(&cluster, &channel).await;
            assert_eq!(
                (
                    described.at("/status").as_str(),
                    described.at(row.destination.freshness_pointer()).as_i64(),
                ),
                (Some("ACTIVE"), Some(i64::from(*asked))),
                "case {case}: expected an ACTIVE channel at the accepted value on the first \
                 read after the change, got {}",
                described.body
            );

            // And the FIRST read of the operation that call answered, through both
            // readers of one stored record.
            for (reader, uri) in [
                ("DescribeClusterOperation", format!("/v1/operations/{}", pct(&operation))),
                (
                    "DescribeClusterOperationV2",
                    format!("/api/v2/operations/{}", pct(&operation)),
                ),
            ] {
                let reported = emulator.call("GET", &uri, None).await;
                assert_eq!(
                    (
                        reported.status,
                        reported
                            .at("/clusterOperationInfo/operationState")
                            .as_str(),
                    ),
                    (200, Some("UPDATE_COMPLETE")),
                    "case {case} ({reader}): expected a finished operation on the first read of \
                     it, got {} {}",
                    reported.status,
                    reported.body
                );
                assert!(
                    reported
                        .at("/clusterOperationInfo/endTime")
                        .as_str()
                        .is_some(),
                    "case {case} ({reader}): a finished operation must report its end time, got \
                     {}",
                    reported.body
                );
            }
        }

        // The value the LAST accepted change carried is the one that stands.
        let last = row
            .asked
            .last()
            .copied()
            .unwrap_or_else(|| panic!("case {}: a row must ask for a value", row.case));
        let described = emulator.describe_channel(&cluster, &channel).await;
        assert_eq!(
            described.at(row.destination.freshness_pointer()).as_i64(),
            Some(i64::from(last)),
            "case {}: expected the last accepted value to stand, got {}",
            row.case,
            described.body
        );
    }
}

/// One replication row: how the flow names what it carries, which topics it
/// selects, and the source topic the row creates.
struct ReplicationRow {
    case: &'static str,
    name: &'static str,
    /// `ReplicationTopicNameConfiguration$Type`, or `None` where the flow omits it.
    naming: Option<&'static str>,
    /// `TopicReplication$TopicsToReplicate`.
    patterns: &'static [&'static str],
    topic: &'static str,
    partitions: i64,
}

/// The replication rows: the two naming configurations and the default, a wildcard,
/// an exact name and a prefix pattern, and topic names and partition counts that
/// differ.
const REPLICATION_ROWS: &[ReplicationRow] = &[
    ReplicationRow {
        case: "a flow that configures no naming, selecting everything",
        name: "first-read-default",
        naming: None,
        patterns: &[".*"],
        topic: "orders",
        partitions: 1,
    },
    ReplicationRow {
        case: "a prefixing flow selecting an exact name",
        name: "first-read-prefixed",
        naming: Some("PREFIXED_WITH_SOURCE_CLUSTER_ALIAS"),
        patterns: &["payments.eu"],
        topic: "payments.eu",
        partitions: 3,
    },
    ReplicationRow {
        case: "a flow naming topics identically, selecting a prefix",
        name: "first-read-identical",
        naming: Some("IDENTICAL"),
        patterns: &["audit-.*"],
        topic: "audit-2026",
        partitions: 2,
    },
];

/// The name a row's flow gives its topic on the target cluster: the source topic's
/// own name, prefixed with the source cluster's alias (the shared harness's
/// spelling of it) unless the flow asks for identical names.
fn replicated_name(row: &ReplicationRow, source: &str) -> String {
    if row.naming == Some("IDENTICAL") {
        row.topic.to_string()
    } else {
        format!("{}.{}", msk_cluster_alias(source), row.topic)
    }
}

/// The topic names `ListTopics` reports for a cluster, in the order it pages them.
async fn topic_names(emulator: &Emulator, cluster_arn: &str, case: &str) -> Vec<String> {
    let reply = emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}/topics", pct(cluster_arn)),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case}: expected ListTopics to return 200, got {} {}",
        reply.status, reply.body
    );
    reply
        .at("/topics")
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: ListTopics reported no topics list"))
        .iter()
        .map(|topic| {
            topic["topicName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a listed topic carries no topicName"))
                .to_string()
        })
        .collect()
}

/// A `CreateReplicator` body for one flow between `source` and `target`, carrying
/// the row's selection and naming.
fn replicator_body(row: &ReplicationRow, source: &str, target: &str) -> Value {
    let mut settings = json!({ "topicsToReplicate": row.patterns });
    if let Some(naming) = row.naming {
        settings["topicNameConfiguration"] = json!({ "type": naming });
    }
    json!({
        "replicatorName": row.name,
        "serviceExecutionRoleArn": ROLE_ARN,
        "kafkaClusters": [
            {
                "amazonMskCluster": { "mskClusterArn": source },
                "vpcConfig": { "subnetIds": ["subnet-a", "subnet-b", "subnet-c"] },
            },
            {
                "amazonMskCluster": { "mskClusterArn": target },
                "vpcConfig": { "subnetIds": ["subnet-a", "subnet-b", "subnet-c"] },
            },
        ],
        "replicationInfoList": [{
            "sourceKafkaClusterArn": source,
            "targetKafkaClusterArn": target,
            "targetCompressionType": "NONE",
            "topicReplication": settings,
            "consumerGroupReplication": { "consumerGroupsToReplicate": [".*"] },
        }],
    })
}

/// Poll `DescribeReplicator` until the replicator `arn` names is replicating, and
/// hand that read back: the replicator's own provisioning IS work the create left
/// behind, so this is a span a caller waits out.
async fn poll_until_replicating(emulator: &Emulator, arn: &str, case: &str) -> Reply {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let reply = emulator
            .call(
                "GET",
                &format!("/replication/v1/replicators/{}", pct(arn)),
                None,
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected DescribeReplicator to resolve, got {} {}",
            reply.status, reply.body
        );
        if reply.at("/replicatorState").as_str() == Some("RUNNING") {
            return reply;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: the replicator never reported RUNNING, last read {}",
            reply.body
        );
        std::thread::sleep(PROBE_INTERVAL);
    }
}

/// RULE: a replicating flow's target cluster reports the source topics it covers as
/// they are read, so the FIRST `ListTopics` after a source topic's create already
/// reports it and the first read after its delete no longer does — while the
/// REPLICATOR's own provisioning, which its create really does leave behind, is
/// waited out, and before it nothing is carried.
#[tokio::test]
async fn a_replicated_topic_is_reported_on_the_first_read_after_its_source_is_created() {
    let emulator = Emulator::new();

    for row in REPLICATION_ROWS {
        let source = emulator
            .create_ok(&ClusterRequest::named(&format!("src-{}", row.name)))
            .await;
        let target = emulator
            .create_ok(&ClusterRequest::named(&format!("dst-{}", row.name)))
            .await;
        poll_until_active(&emulator, &source, row.case).await;
        poll_until_active(&emulator, &target, row.case).await;

        let created = emulator
            .call(
                "POST",
                "/replication/v1/replicators",
                Some(replicator_body(row, &source, &target)),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {}: expected CreateReplicator to be accepted, got {} {}",
            row.case, created.status, created.body
        );
        let replicator = created
            .at("/replicatorArn")
            .as_str()
            .unwrap_or_else(|| panic!("case {}: CreateReplicator returned no ARN", row.case))
            .to_string();
        assert_eq!(
            created.at("/replicatorState").as_str(),
            Some("CREATING"),
            "case {}: a created replicator reports the status its create left behind, got {}",
            row.case,
            created.body
        );

        // Nothing is carried while the replicator is still being stood up: that
        // span is the one a reader of the target waits out.
        let early = topic_names(&emulator, &target, row.case).await;
        assert!(
            early.is_empty(),
            "case {}: expected the target to report nothing before its replicator is \
             replicating, got {early:?}",
            row.case
        );
        poll_until_replicating(&emulator, &replicator, row.case).await;

        let accepted = emulator
            .call(
                "POST",
                &format!("/v1/clusters/{}/topics", pct(&source)),
                Some(json!({
                    "topicName": row.topic,
                    "partitionCount": row.partitions,
                    "replicationFactor": 2,
                })),
            )
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {}: expected CreateTopic to be accepted, got {} {}",
            row.case, accepted.status, accepted.body
        );

        // The FIRST read of the target after that create.
        let name = replicated_name(row, &source);
        let carried = topic_names(&emulator, &target, row.case).await;
        assert!(
            carried.contains(&name),
            "case {}: expected the target to report {name:?} on the first read after the \
             source topic's create, got {carried:?}",
            row.case
        );
        let described = emulator
            .call(
                "GET",
                &format!("/v1/clusters/{}/topics/{}", pct(&target), pct(&name)),
                None,
            )
            .await;
        assert_eq!(
            (
                described.status,
                described.at("/partitionCount").as_i64(),
                described.at("/topicArn").as_str().map(|arn| arn.to_string()),
            ),
            (
                200,
                Some(row.partitions),
                Some(topic_arn(&target, &name))
            ),
            "case {}: expected the replicated topic to carry the source topic's partitions under \
             the target cluster's identity, got {} {}",
            row.case,
            described.status,
            described.body
        );

        // The replica follows its source: once the source topic's own create is
        // done, the target reports it as serving too — and never before.
        let deadline = Instant::now() + CONDITION_DEADLINE;
        loop {
            let on_source = emulator
                .call(
                    "GET",
                    &format!(
                        "/v1/clusters/{}/topics/{}",
                        pct(&source),
                        pct(row.topic)
                    ),
                    None,
                )
                .await;
            if on_source.at("/status").as_str() == Some("ACTIVE") {
                let on_target = emulator
                    .call(
                        "GET",
                        &format!("/v1/clusters/{}/topics/{}", pct(&target), pct(&name)),
                        None,
                    )
                    .await;
                assert_eq!(
                    on_target.at("/status").as_str(),
                    Some("ACTIVE"),
                    "case {}: expected the replica of a created topic to be reported as serving, \
                     got {}",
                    row.case,
                    on_target.body
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {}: the source topic never reported ACTIVE, last read {}",
                row.case,
                on_source.body
            );
            std::thread::sleep(PROBE_INTERVAL);
        }

        // And the withdrawal is derived the same way: once the source topic is gone
        // from the source cluster, the target reports it no longer. The source
        // topic's removal IS work its delete left behind, so it is polled for.
        let deleted = emulator
            .call(
                "DELETE",
                &format!("/v1/clusters/{}/topics/{}", pct(&source), pct(row.topic)),
                None,
            )
            .await;
        assert_eq!(
            deleted.status, 200,
            "case {}: expected DeleteTopic to be accepted, got {} {}",
            row.case, deleted.status, deleted.body
        );
        let deadline = Instant::now() + CONDITION_DEADLINE;
        loop {
            let on_source = topic_names(&emulator, &source, row.case).await;
            if !on_source.iter().any(|held| held == row.topic) {
                // The same read of the target, taken straight after the one that
                // showed the source topic gone: no further span stands between the
                // two clusters.
                let on_target = topic_names(&emulator, &target, row.case).await;
                assert!(
                    !on_target.contains(&name),
                    "case {}: expected the target to stop reporting {name:?} as soon as the \
                     source topic is gone, got {on_target:?}",
                    row.case
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {}: the deleted source topic never left its cluster, last read \
                 {on_source:?}",
                row.case
            );
            std::thread::sleep(PROBE_INTERVAL);
        }
    }
}

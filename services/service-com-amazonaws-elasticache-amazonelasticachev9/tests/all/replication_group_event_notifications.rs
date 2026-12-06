// SPDX-License-Identifier: CC0-1.0

//! The NOTIFICATION a REPLICATION GROUP's events are delivered as, end to end
//! with Amazon SNS mounted beside ElastiCache on ONE engine — the shape
//! `core/router/src/lib.rs` mounts them in — so every assertion is made where a
//! client sees it: on the topic the group's notification configuration names.
//!
//! The RULE asserted here is the one
//! [`crate::cluster_event_notifications`] asserts for a cache cluster, applied to
//! the other resource this service records events about under a source type of
//! its own: `NotificationConfiguration` is "a notification topic and its status.
//! Notification topics are used for publishing ElastiCache events to subscribers
//! using Amazon Simple Notification Service (SNS)", and
//! `NotificationTopicStatus` is "the status of the Amazon SNS notification topic
//! … notifications are sent only if the status is `active`". So while the
//! configuration `CreateReplicationGroup$NotificationTopicArn` asked for is
//! ACTIVE, every event this service records about that GROUP is also published to
//! that topic — as the published `ElastiCache:<Event>` name of the occurrence
//! keyed to the group it happened to — and `inactive` withholds the PUBLISH
//! alone: the event is still recorded in the group's own event log.
//!
//! A replication group reports no `NotificationConfiguration` of its own
//! (`ReplicationGroup` models none): the configuration a create asks for is the
//! one its MEMBER CLUSTERS carry and `DescribeCacheClusters` reports, so that is
//! where both the topic and the gate are read from.
//!
//! The first table spans the class rather than one request: the rows differ in the
//! SHAPE of the group (one shard of two clusters, three shards of two clusters
//! each), and each row's group is driven through both WORKS whose completion the
//! published event list names an event for (the provisioning itself, a failover of
//! one shard). The second drives the gate over the three statuses a configuration
//! passes through, with a cluster of its own on the same topic as the POSITIVE
//! CONTROL, so "nothing arrived" can never pass because the pipe was broken.

use crate::cache_cluster_lifecycle::create_cluster;
use crate::cluster_event_notifications::{
    assert_not_delivered, assert_served, await_event, events_on, given_topic,
};
use crate::harness::{
    params, poll_replication_group_available, poll_until, Emulator, Reply, REGION,
};

/// The cache node type every cache below runs on, out of the catalogue
/// `ListAllowedNodeTypeModifications` publishes.
const NODE_TYPE: &str = "cache.t3.micro";

/// The shard every failover below is called on: the first shard of a group, whose
/// `NodeGroupId` is the 4-digit identifier a group reports.
const SHARD: &str = "0001";

/// The published event names this suite waits for, spelled out here rather than
/// imported from the service crate, so a wrong constant in the implementation
/// cannot make this suite pass.
const CREATE_GROUP_COMPLETE: &str = "ElastiCache:CreateReplicationGroupComplete";
/// See [`CREATE_GROUP_COMPLETE`].
const FAILOVER_COMPLETE: &str = "ElastiCache:FailoverComplete";
/// See [`CREATE_GROUP_COMPLETE`].
const NODES_REBOOTED: &str = "ElastiCache:CacheNodesRebooted";

/// The two documented values of `NotificationTopicStatus`: "valid values: active
/// | inactive".
const ACTIVE: &str = "active";
/// See [`ACTIVE`].
const INACTIVE: &str = "inactive";

/// Create one replication group wired to `topic`, and assert the create itself
/// was served.
async fn create_group(
    emulator: &Emulator,
    case: &str,
    id: &str,
    topic: &str,
    extra: &[(&str, &str)],
) {
    let mut pairs = params(&[
        ("ReplicationGroupId", id),
        (
            "ReplicationGroupDescription",
            "the group whose events reach a subscriber",
        ),
        ("CacheNodeType", NODE_TYPE),
        ("NotificationTopicArn", topic),
    ]);
    pairs.extend(params(extra));
    let created = emulator.call("CreateReplicationGroup", &pairs).await;
    assert_served(case, "CreateReplicationGroup", &created);
}

/// Call `TestFailover` on the shard [`SHARD`] of `id` until it is accepted, and
/// answer that reply.
///
/// Looked at again rather than waited out: a second test of one shard is refused
/// while the first is still being carried out, so the acceptance is a CONDITION
/// this waits for.
async fn failover_accepted(emulator: &Emulator, case: &str, id: &str) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        &format!("the failover of shard {SHARD} of {id} being accepted"),
        "TestFailover",
        &params(&[("ReplicationGroupId", id), ("NodeGroupId", SHARD)]),
        |reply| reply.status == 200,
    )
    .await
}

/// Every event `DescribeEvents` reports for the replication group `id`.
async fn group_events(emulator: &Emulator, case: &str, id: &str) -> Vec<String> {
    let reported = emulator
        .call(
            "DescribeEvents",
            &params(&[
                ("SourceIdentifier", id),
                ("SourceType", "replication-group"),
            ]),
        )
        .await;
    assert_served(case, "DescribeEvents", &reported);
    reported
        .all("Event/Message")
        .into_iter()
        .map(::std::string::ToString::to_string)
        .collect()
}

/// Wait until `DescribeEvents` reports an event of the group `id` whose message
/// carries `wording`, and answer every message it then reports.
///
/// The instant a publish is owed is the instant the event is RECORDED, so this is
/// what an absence leg waits for before reading the deliveries: the gate is on
/// the publish, never on the recording.
async fn recorded_event(emulator: &Emulator, case: &str, id: &str, wording: &str) -> Vec<String> {
    let reported = poll_until(
        emulator,
        REGION,
        case,
        &format!("the group {id} recording an event carrying {wording:?}"),
        "DescribeEvents",
        &params(&[
            ("SourceIdentifier", id),
            ("SourceType", "replication-group"),
        ]),
        |reply| {
            reply.status == 200
                && reply
                    .all("Event/Message")
                    .iter()
                    .any(|message| message.contains(wording))
        },
    )
    .await;
    reported
        .all("Event/Message")
        .into_iter()
        .map(::std::string::ToString::to_string)
        .collect()
}

/// The cache clusters the group `id` is made of, as its own shards report them
/// (`NodeGroupMember$CacheClusterId`) — the clusters that CARRY the group's
/// notification configuration.
async fn member_clusters(emulator: &Emulator, case: &str, id: &str) -> Vec<String> {
    let described = emulator
        .call(
            "DescribeReplicationGroups",
            &params(&[("ReplicationGroupId", id)]),
        )
        .await;
    assert_served(case, "DescribeReplicationGroups", &described);
    let mut members: Vec<String> = described
        .all("CacheClusterId")
        .into_iter()
        .map(::std::string::ToString::to_string)
        .collect();
    members.sort();
    members.dedup();
    assert!(
        !members.is_empty(),
        "case {case}: the group {id} must report the clusters it is made of, got {}",
        described.body
    );
    members
}

/// Move the notification configuration of the group `id` to `status`, and wait
/// until every member cluster of it reports that status beside the same topic:
/// "the status of the Amazon SNS notification topic" is all this call changes.
async fn set_group_notification_status(
    emulator: &Emulator,
    case: &str,
    id: &str,
    topic: &str,
    status: &str,
) {
    let modified = emulator
        .call(
            "ModifyReplicationGroup",
            &params(&[
                ("ReplicationGroupId", id),
                ("ApplyImmediately", "true"),
                ("NotificationTopicStatus", status),
            ]),
        )
        .await;
    assert_served(case, "ModifyReplicationGroup", &modified);
    for member in member_clusters(emulator, case, id).await {
        let described = poll_until(
            emulator,
            REGION,
            case,
            &format!("the member cluster {member} reporting TopicStatus {status:?}"),
            "DescribeCacheClusters",
            &params(&[("CacheClusterId", member.as_str())]),
            |reply| {
                reply.status == 200
                    && reply.text("NotificationConfiguration/TopicStatus") == Some(status)
            },
        )
        .await;
        assert_eq!(
            described.text("NotificationConfiguration/TopicArn"),
            Some(topic),
            "case {case}: expected {member} to keep the same topic bound at TopicStatus \
             {status:?}, got {}",
            described.body
        );
    }
}

/// One row of the delivery table: how the group is partitioned. Each row's group
/// is driven through BOTH works whose completion the published event list names
/// an event for, so the table spans the two axes over half the provisionings.
struct DeliveryCase {
    case: &'static str,
    /// The form pairs that decide how the group is partitioned.
    shape: &'static [(&'static str, &'static str)],
}

/// Every event of a replication group whose notification configuration is active
/// is published to that configuration's topic, whichever work made it happen and
/// however the group is partitioned.
#[tokio::test]
async fn every_replication_group_event_is_published_to_the_groups_topic() {
    let rows: [DeliveryCase; 2] = [
        DeliveryCase {
            case: "one shard of two clusters",
            shape: &[
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
        },
        DeliveryCase {
            case: "three shards of two clusters each",
            shape: &[
                ("NumNodeGroups", "3"),
                ("ReplicasPerNodeGroup", "1"),
                ("AutomaticFailoverEnabled", "true"),
            ],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let emulator = Emulator::with_sns();
        let id = format!("notified-group-{index}");
        let topic = given_topic(&emulator, &format!("{id}-events")).await;
        create_group(&emulator, row.case, &id, &topic, row.shape).await;

        // The completion of the provisioning reaches the topic with NO call of
        // this service at all: a client wired to the topic waits on its
        // subscriber rather than polling ElastiCache.
        await_event(&emulator, &topic, CREATE_GROUP_COMPLETE, &id).await;

        // And so does the completion of the node replacement a failover begins.
        poll_replication_group_available(&emulator, row.case, &id).await;
        failover_accepted(&emulator, row.case, &id).await;
        await_event(&emulator, &topic, FAILOVER_COMPLETE, &id).await;

        // The publish is ADDITIONAL to the recording: the group's own event log
        // carries both occurrences.
        let recorded = group_events(&emulator, row.case, &id).await;
        for wording in [
            "Replication group created",
            "Test Failover API called for node group",
        ] {
            assert!(
                recorded.iter().any(|message| message.contains(wording)),
                "case {}: the group's own log must record {wording:?}, got {recorded:?}",
                row.case
            );
        }
    }
}

/// `inactive` withholds the PUBLISH of a group's events and nothing else: they
/// are still recorded, the topic is still bound and still carries what anything
/// else publishes onto it, and `active` resumes delivery with no ARN re-supplied.
#[tokio::test]
async fn a_groups_event_delivery_follows_its_notification_topic_status() {
    let setup = "the group alerting path";
    let emulator = Emulator::with_sns();
    let topic = given_topic(&emulator, "group-gate-events").await;

    // A standalone cluster on the SAME topic, whose own configuration this suite
    // never touches: the positive control of the absence leg below, so an absence
    // is read at an instant the topic demonstrably delivered.
    let probe = "group-gate-probe";
    let created = create_cluster(
        &emulator,
        probe,
        &[
            ("Engine", "redis"),
            ("CacheNodeType", NODE_TYPE),
            ("NotificationTopicArn", &topic),
        ],
    )
    .await;
    assert_served(setup, "CreateCacheCluster", &created);

    let id = "group-gate";
    create_group(
        &emulator,
        setup,
        id,
        &topic,
        &[
            ("NumCacheClusters", "2"),
            ("AutomaticFailoverEnabled", "true"),
        ],
    )
    .await;
    // Active from the create: the provisioning's completion is delivered.
    await_event(&emulator, &topic, CREATE_GROUP_COMPLETE, id).await;
    poll_replication_group_available(&emulator, setup, id).await;

    // ---- deactivated: the failover is recorded and published to nothing ----
    let withheld = "the configuration deactivated";
    set_group_notification_status(&emulator, withheld, id, &topic, INACTIVE).await;
    poll_replication_group_available(&emulator, withheld, id).await;
    failover_accepted(&emulator, withheld, id).await;
    // The completion the clock owes is waited for on the group's own LOG, so the
    // absence is read once the instant a publish would have been made has passed.
    let recorded = recorded_event(
        &emulator,
        withheld,
        id,
        "status changed from modifying to available",
    )
    .await;
    assert!(
        recorded
            .iter()
            .any(|message| message.contains("Test Failover API called for node group")),
        "case {withheld}: an inactive configuration must not stop the recording, got {recorded:?}"
    );
    // The pipe is live at this instant: the probe cluster's own event arrives on
    // the same topic while the group's is withheld.
    let rebooted = emulator
        .call(
            "RebootCacheCluster",
            &params(&[
                ("CacheClusterId", probe),
                ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
            ]),
        )
        .await;
    assert_served(withheld, "RebootCacheCluster", &rebooted);
    await_event(&emulator, &topic, NODES_REBOOTED, probe).await;
    assert_not_delivered(withheld, &emulator, &topic, FAILOVER_COMPLETE);

    // ---- activated again, with no ARN re-supplied: delivery resumes ----
    let resumed = "the configuration activated again";
    set_group_notification_status(&emulator, resumed, id, &topic, ACTIVE).await;
    poll_replication_group_available(&emulator, resumed, id).await;
    failover_accepted(&emulator, resumed, id).await;
    await_event(&emulator, &topic, FAILOVER_COMPLETE, id).await;
    let delivered = events_on(&emulator, &topic);
    assert!(
        delivered
            .iter()
            .any(|(named, about)| named == FAILOVER_COMPLETE && about == id),
        "case {resumed}: delivery must resume onto the same topic, got {delivered:?}"
    );
}

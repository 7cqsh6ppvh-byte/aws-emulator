// SPDX-License-Identifier: CC0-1.0

//! WHICH topic a cache cluster's events are published to: the one its notification
//! configuration names when the event happens, however the configuration came to name it.
//!
//! The RULE asserted here: `NotificationConfiguration` is "a notification topic and its
//! status. Notification topics are used for publishing ElastiCache events to subscribers
//! using Amazon Simple Notification Service (SNS)", `NotificationTopicStatus` adds that
//! "notifications are sent only if the status is `active`", and the topic ARN is "the Amazon
//! Resource Name (ARN) of the Amazon SNS topic to which notifications are sent" on BOTH
//! `CreateCacheCluster` and `ModifyCacheCluster`. So each cluster event is published to the
//! topic the cluster's configuration names at that moment and to no other: a topic a modify
//! binds is published the events that follow the binding, not the ones that happened before
//! it was named; a topic a modify replaces is published nothing more; and a request that
//! binds a topic and asks for `inactive` in the same breath is published nothing at all,
//! while the configuration still reports that topic.
//!
//! The sibling suite [`crate::cluster_event_notifications`] pins the publish, the envelope a
//! subscriber receives and the status gate for a topic named AT THE CREATE, over tables of
//! events and statuses. What only this suite pins is the BINDING as a value that changes
//! under the cluster: which operation established it, and what a topic is owed before it was
//! the configured one and after it stopped being it. Its plumbing — the subscribed topic, the
//! deliveries read out of the store of the service that owns them, and the wait on those
//! deliveries alone — is that suite's, so there is one copy of it.
//!
//! The rows differ along what the rule generalises over: the operation that established the
//! configuration (a create, a later modify), the engine the cluster runs, and the status the
//! binding request asked for.

use crate::cache_cluster_lifecycle::{create_cluster, describe_cluster};
use crate::cluster_event_notifications::{
    assert_delivered, assert_not_delivered, assert_served, await_event, events_on, given_topic,
};
use crate::harness::{params, poll_until, Emulator, Reply, REGION};

/// The published event names this suite waits on. Spelled out here rather than imported from
/// the service crate, so a wrong constant in the implementation cannot make this suite pass.
const PROVISIONING_COMPLETE: &str = "ElastiCache:CacheClusterProvisioningComplete";
/// See [`PROVISIONING_COMPLETE`].
const NODES_REBOOTED: &str = "ElastiCache:CacheNodesRebooted";

/// The two documented values of `NotificationTopicStatus`: "valid values: active | inactive".
const ACTIVE: &str = "active";
/// See [`ACTIVE`].
const INACTIVE: &str = "inactive";

/// The status a settled cluster reports, out of `CacheClusterStatus`'s own value list.
const AVAILABLE: &str = "available";

/// Read the cluster `id` back until it reports [`AVAILABLE`], and answer that reply.
///
/// A read answers from the record as it stands, so a status the clock owes is reached by
/// looking again ([`poll_until`]) rather than by waiting a fixed time — and the same call is
/// the one that materialises the completion the clock made due.
async fn settled(emulator: &Emulator, case: &str, id: &str) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        &format!("the cluster {id} settling at {AVAILABLE}"),
        "DescribeCacheClusters",
        &params(&[("CacheClusterId", id), ("ShowCacheNodeInfo", "true")]),
        |reply| reply.text("CacheClusterStatus") == Some(AVAILABLE),
    )
    .await
}

/// Assert the cluster's notification configuration reports `arn` with `status`.
fn assert_configuration(case: &str, described: &Reply, arn: &str, status: &str) {
    for (member, expected) in [
        ("NotificationConfiguration/TopicArn", arn),
        ("NotificationConfiguration/TopicStatus", status),
    ] {
        assert_eq!(
            described.text(member),
            Some(expected),
            "case {case}: expected {member} to report {expected:?}, got {:?} in {}",
            described.text(member),
            described.body
        );
    }
}

/// `RebootCacheCluster` naming every cache node `described` reports for the cluster `id`.
async fn reboot(emulator: &Emulator, case: &str, id: &str, described: &Reply) {
    let nodes = described.all("CacheNodeId");
    assert!(
        !nodes.is_empty(),
        "case {case}: expected the cluster to report its cache nodes, got {}",
        described.body
    );
    let mut request = params(&[("CacheClusterId", id)]);
    for (index, node) in nodes.iter().enumerate() {
        request.push((
            format!("CacheNodeIdsToReboot.CacheNodeId.{}", index + 1),
            (*node).to_string(),
        ));
    }
    let rebooted = emulator.call("RebootCacheCluster", &request).await;
    assert_served(case, "RebootCacheCluster", &rebooted);
}

/// Bind `topic` to the cluster `id` through `ModifyCacheCluster`, asking for `status` when the
/// row names one.
async fn bind_topic(
    emulator: &Emulator,
    case: &str,
    id: &str,
    topic: &str,
    status: Option<&str>,
) {
    let mut request = params(&[
        ("CacheClusterId", id),
        ("NotificationTopicArn", topic),
        ("ApplyImmediately", "true"),
    ]);
    if let Some(status) = status {
        request.extend(params(&[("NotificationTopicStatus", status)]));
    }
    let modified = emulator.call("ModifyCacheCluster", &request).await;
    assert_served(case, "ModifyCacheCluster", &modified);
}

/// How the cluster of one row came to name the topic its events are owed.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// The create named it.
    AtCreate,
    /// A later modify named it, on a cluster created with no topic at all. The status it
    /// asks for, if any, is the row's own.
    ByModify(Option<&'static str>),
}

/// One row: how the binding was established, on which engine, what the configuration then
/// reports, and whether the cluster's next event is published to it.
struct Row {
    case: &'static str,
    bound: Bound,
    engine: &'static str,
    /// The `TopicStatus` the configuration reports once the binding is in place.
    reported: &'static str,
    /// Whether the reboot that follows the binding is published to the bound topic.
    delivered: bool,
}

/// The rows span what the rule generalises over: the operation that established the
/// configuration, the engine the cluster runs, and the status the binding asked for.
const ROWS: &[Row] = &[
    Row {
        case: "the topic named at the create",
        bound: Bound::AtCreate,
        engine: "redis",
        reported: ACTIVE,
        delivered: true,
    },
    Row {
        case: "the topic bound by a later modify",
        bound: Bound::ByModify(None),
        engine: "redis",
        reported: ACTIVE,
        delivered: true,
    },
    Row {
        case: "the topic bound by a later modify on a memcached cluster",
        bound: Bound::ByModify(None),
        engine: "memcached",
        reported: ACTIVE,
        delivered: true,
    },
    Row {
        case: "the topic bound and paused by one modify",
        bound: Bound::ByModify(Some(INACTIVE)),
        engine: "redis",
        reported: INACTIVE,
        delivered: false,
    },
];

/// RULE: a cluster event is published to the topic the cluster's configuration names when the
/// event happens — whether the create or a later modify named it — and only while that
/// configuration is active; a topic bound after an event is not told about it afterwards.
#[tokio::test]
async fn delivery_follows_the_configuration_however_it_was_bound() {
    let emulator = Emulator::with_sns();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let id = format!("bound-{index}");
        let topic = given_topic(&emulator, &format!("{id}-events")).await;

        // The create either names the topic or leaves the cluster with no configuration at
        // all, which is what the modify below then gives it.
        let mut extra = vec![("Engine", row.engine)];
        if matches!(row.bound, Bound::AtCreate) {
            extra.push(("NotificationTopicArn", topic.as_str()));
        }
        let created = create_cluster(&emulator, &id, &extra).await;
        assert_served(case, "CreateCacheCluster", &created);

        // The completion of the provisioning is the cluster's first event. It is published
        // only to a topic that was ALREADY configured when the clock made it due.
        let described = settled(&emulator, case, &id).await;
        if let Bound::ByModify(status) = row.bound {
            assert!(
                described
                    .all("NotificationConfiguration/TopicArn")
                    .is_empty(),
                "case {case}: expected no configuration before the modify, got {}",
                described.body
            );
            assert_not_delivered(case, &emulator, &topic, PROVISIONING_COMPLETE);
            bind_topic(&emulator, case, &id, &topic, status).await;
        } else {
            await_event(&emulator, &topic, PROVISIONING_COMPLETE, &id).await;
        }

        // The binding reads back, with the status the request asked for.
        let described = describe_cluster(&emulator, &id).await;
        assert_served(case, "DescribeCacheClusters", &described);
        assert_configuration(case, &described, &topic, row.reported);

        // One event after the binding: it is published to the bound topic exactly while that
        // configuration is active.
        let before = events_on(&emulator, &topic).len();
        reboot(&emulator, case, &id, &described).await;
        let settled_again = settled(&emulator, case, &id).await;
        assert_eq!(
            settled_again.text("CacheClusterStatus"),
            Some(AVAILABLE),
            "case {case}: expected the reboot to complete, got {}",
            settled_again.body
        );
        if row.delivered {
            await_event(&emulator, &topic, NODES_REBOOTED, &id).await;
            assert_delivered(case, &emulator, &topic, NODES_REBOOTED, &id);
        } else {
            let after = events_on(&emulator, &topic);
            assert_eq!(
                after.len(),
                before,
                "case {case}: expected nothing published while the configuration is \
                 {INACTIVE}, got {after:?}"
            );
            assert_not_delivered(case, &emulator, &topic, NODES_REBOOTED);
        }

        // An event that happened BEFORE the topic was named is never published to it: the
        // binding is not retroactive.
        if matches!(row.bound, Bound::ByModify(_)) {
            assert_not_delivered(case, &emulator, &topic, PROVISIONING_COMPLETE);
        }
    }
}

/// RULE: a modify that names another topic re-points the cluster's events onto it — the
/// cluster reports the new topic, its later events are published there, and the topic it
/// replaced is published nothing more.
#[tokio::test]
async fn a_modify_that_names_another_topic_re_points_the_delivery() {
    let emulator = Emulator::with_sns();
    let id = "re-pointed";
    let first = given_topic(&emulator, "re-pointed-first-events").await;
    let second = given_topic(&emulator, "re-pointed-second-events").await;

    let case = "the topic the create named";
    let created = create_cluster(
        &emulator,
        id,
        &[("Engine", "redis"), ("NotificationTopicArn", first.as_str())],
    )
    .await;
    assert_served(case, "CreateCacheCluster", &created);
    await_event(&emulator, &first, PROVISIONING_COMPLETE, id).await;
    let described = settled(&emulator, case, id).await;
    assert_configuration(case, &described, &first, ACTIVE);
    // Read once the first topic has been given everything it is owed, so what is compared
    // below is what arrived after the re-point rather than a publish still in flight.
    let held = events_on(&emulator, &first).len();

    let case = "the topic the modify named";
    bind_topic(&emulator, case, id, &second, None).await;
    let described = describe_cluster(&emulator, id).await;
    assert_served(case, "DescribeCacheClusters", &described);
    assert_configuration(case, &described, &second, ACTIVE);

    reboot(&emulator, case, id, &described).await;
    settled(&emulator, case, id).await;
    await_event(&emulator, &second, NODES_REBOOTED, id).await;

    // The replaced topic is published nothing more, and it never hears about the reboot.
    let after = events_on(&emulator, &first);
    assert_eq!(
        after.len(),
        held,
        "case {case}: expected the replaced topic published nothing more, got {after:?}"
    );
    assert_not_delivered(case, &emulator, &first, NODES_REBOOTED);
}

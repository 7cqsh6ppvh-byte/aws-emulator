// SPDX-License-Identifier: CC0-1.0

//! The completion a cache cluster's clock owes is published to the cluster's notification
//! topic WHATEVER ELSE the service is doing at the time.
//!
//! The RULE asserted here: `NotificationConfiguration` is "a notification topic and its
//! status. Notification topics are used for publishing ElastiCache events to subscribers
//! using Amazon Simple Notification Service (SNS)", so every cluster event of a cluster
//! whose configuration is active is published to that topic — including the events that are
//! the COMPLETION of work the service is still carrying out, which no call of the client's is
//! needed to bring about. A client wired to a topic waits on its subscriber rather than
//! calling ElastiCache again, so the publish cannot depend on a later call; and it cannot
//! depend on how many other calls the service happens to be serving either, because the
//! client does not control those at all.
//!
//! The sibling suite [`crate::cluster_event_notifications`] pins the publish, the envelope a
//! subscriber receives and the status gate; one of its cases already waits on the deliveries
//! alone, on an otherwise idle service. What only this suite pins is that the same completion
//! is published while the service is BUSY: the rows differ along how many other calls were
//! served between the one that started the work and the completion falling due — none, one,
//! and far more than any fixed number of waits a request could be given — so a delivery path
//! that quietly hands the work to "whoever calls next" fails here, while a client that never
//! calls again still gets its notification.
//!
//! It also pins what keeps the NEXT completion working: once everything owed has been
//! published, the store is back to watching nothing, so the watch cannot be used up. And it
//! pins the other half of "when it falls due": a cluster whose own completion stays
//! outstanding withholds nothing from another cluster's topic, and is itself published
//! nothing until its own instant arrives.

use crate::cache_cluster_lifecycle::{create_cluster, describe_cluster};
use crate::cluster_event_notifications::{
    assert_not_delivered, assert_served, await_event, given_topic,
};
use crate::harness::{params, Emulator, HELD_OUT_OF_REACH, LOOK_AGAIN_AFTER, SETTLE_DEADLINE};

/// The published event names the two completions of each row raise. Spelled out here rather
/// than imported from the service crate, so a wrong constant in the implementation cannot
/// make this suite pass.
const PROVISIONING_COMPLETE: &str = "ElastiCache:CacheClusterProvisioningComplete";
/// See [`PROVISIONING_COMPLETE`].
const NODES_REBOOTED: &str = "ElastiCache:CacheNodesRebooted";

/// The cache node a single-node cluster reports, which is the one each row reboots.
const FIRST_NODE: &str = "0001";

/// One row: how many other calls this service serves while the completion is pending.
struct Row {
    case: &'static str,
    other_calls: usize,
}

/// The rows span the load the rule has to hold under: an idle service, one other call, and
/// more calls in one span than any fixed per-process allowance a request could be handed —
/// which is the shape of the load a behavioural client puts on a running emulator.
const ROWS: &[Row] = &[
    Row {
        case: "an idle service",
        other_calls: 0,
    },
    Row {
        case: "one other call in the span",
        other_calls: 1,
    },
    Row {
        case: "many other calls in the span",
        other_calls: 150,
    },
];

/// Serve `count` further ElastiCache calls, each of which must be answered.
///
/// They are READS of this service, so they change nothing about the cluster whose completion
/// is pending: what they stand for is a service that is busy with other clients while the
/// clock works through that cluster's transition.
async fn serve_other_calls(emulator: &Emulator, case: &str, count: usize) {
    for _ in 0..count {
        let listed = emulator
            .call("DescribeCacheSubnetGroups", &params(&[]))
            .await;
        assert_served(case, "DescribeCacheSubnetGroups", &listed);
    }
}

/// Wait until the store is watching no completion at all, which is what it reports once
/// everything owed to a topic has been published.
///
/// Read by looking again until it holds: the watch is given back by the task that held it,
/// so it is a condition to wait for rather than a value to read once.
async fn watch_is_given_back(emulator: &Emulator, case: &str) {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let watching = emulator.with_state(|store| store.cluster_notifier_in_flight);
        if !watching {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the store to be watching nothing once every completion \
             had been published, and it still reports a watch in flight"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// RULE: the completion of work a cluster's own call started is published to the cluster's
/// notification topic once the clock makes it due, with no further call from the client and
/// whatever else the service is serving in the meantime.
#[tokio::test]
async fn a_completion_is_published_however_busy_the_service_is() {
    let emulator = Emulator::with_sns();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let id = format!("busy-{index}");
        let topic = given_topic(&emulator, &format!("{id}-events")).await;

        // The create starts the provisioning; nothing of this client's reads the cluster
        // again, so the completion's notification can only come from the service itself.
        let created = create_cluster(
            &emulator,
            &id,
            &[("Engine", "redis"), ("NotificationTopicArn", topic.as_str())],
        )
        .await;
        assert_served(case, "CreateCacheCluster", &created);
        serve_other_calls(&emulator, case, row.other_calls).await;
        await_event(&emulator, &topic, PROVISIONING_COMPLETE, &id).await;

        // And the same for the completion a later call starts: the reboot answers while the
        // nodes are still rebooting, the service goes on serving other calls, and the
        // notification arrives on its own.
        let rebooted = emulator
            .call(
                "RebootCacheCluster",
                &params(&[
                    ("CacheClusterId", &id),
                    ("CacheNodeIdsToReboot.CacheNodeId.1", FIRST_NODE),
                ]),
            )
            .await;
        assert_served(case, "RebootCacheCluster", &rebooted);
        serve_other_calls(&emulator, case, row.other_calls).await;
        await_event(&emulator, &topic, NODES_REBOOTED, &id).await;

        // Nothing is owed to a topic any more, so the store watches nothing — which is what
        // leaves the next completion a watcher of its own.
        watch_is_given_back(&emulator, case).await;

        // The cluster is where the two completions left it, and still reports the topic they
        // were published to.
        let described = describe_cluster(&emulator, &id).await;
        assert_served(case, "DescribeCacheClusters", &described);
        assert_eq!(
            described.text("NotificationConfiguration/TopicArn"),
            Some(topic.as_str()),
            "case {case:?}: expected the cluster to still report its topic, got {}",
            described.body
        );
    }
}

/// RULE: a completion is published when IT falls due — one cluster waiting on a completion of
/// its own, however long that one is outstanding and however many calls the service serves
/// meanwhile, withholds nothing from another cluster's topic.
///
/// The outstanding completion is held out of reach ([`HELD_OUT_OF_REACH`]) rather than raced,
/// so what this asserts does not depend on how fast the host runs: the cluster holding it is
/// still being provisioned for the whole test, and the burst of calls is served while it is.
#[tokio::test]
async fn an_outstanding_completion_elsewhere_withholds_nothing() {
    let case = "a completion outstanding on another cluster";
    let emulator = Emulator::with_sns();

    // The cluster whose own completion stays outstanding: created with a topic, then held in
    // the phase its create put it in.
    let held_topic = given_topic(&emulator, "outstanding-events").await;
    let held = "outstanding";
    let created = create_cluster(
        &emulator,
        held,
        &[
            ("Engine", "redis"),
            ("NotificationTopicArn", held_topic.as_str()),
        ],
    )
    .await;
    assert_served(case, "CreateCacheCluster", &created);
    emulator.with_state(|store| {
        let cluster = store
            .cache_clusters
            .get_mut(held)
            .unwrap_or_else(|| panic!("case {case:?}: the cluster just created must be stored"));
        let pending = cluster
            .pending_status
            .as_mut()
            .unwrap_or_else(|| panic!("case {case:?}: its provisioning must still be owed"));
        pending.due = std::time::SystemTime::now() + HELD_OUT_OF_REACH;
    });

    // The service goes on serving other clients while that one is outstanding.
    serve_other_calls(&emulator, case, ROWS[ROWS.len() - 1].other_calls).await;

    // The cluster whose completion DOES fall due, with a topic of its own. Nothing of this
    // client's reads it again: the notification can only come from the service.
    let due_topic = given_topic(&emulator, "falls-due-events").await;
    let due = "falls-due";
    let created = create_cluster(
        &emulator,
        due,
        &[
            ("Engine", "redis"),
            ("NotificationTopicArn", due_topic.as_str()),
        ],
    )
    .await;
    assert_served(case, "CreateCacheCluster", &created);
    await_event(&emulator, &due_topic, PROVISIONING_COMPLETE, due).await;

    // And the completion that has not fallen due is published to nothing: what is published
    // is what the clock has made due, never what is merely pending.
    assert_not_delivered(case, &emulator, &held_topic, PROVISIONING_COMPLETE);
}

// SPDX-License-Identifier: CC0-1.0

//! The documented ElastiCache -> SNS -> SQS alerting path, driven the way a client wires it:
//! one topic, one queue subscribed to it whose policy grants the SNS service principal the
//! send for that topic alone, and a cache cluster created with that topic as its
//! `NotificationTopicArn`.
//!
//! The RULE under test: **while a cache cluster's `NotificationConfiguration` names an Amazon
//! SNS topic and its `TopicStatus` is `active`, every cluster event ElastiCache records for
//! that cluster is ALSO published to that topic — so the subscribed queue's own
//! `ApproximateNumberOfMessages` reaches at least one and the message it gained is the SNS
//! envelope of that event (`Type` `Notification`, `TopicArn` the configured topic, `Message`
//! the published `ElastiCache:<Event>` name keyed to the cluster it happened to) — and the
//! `inactive` status suppresses the PUBLISH alone: the event is still recorded in the
//! cluster's own event log, and the topic itself still carries anything else published onto
//! it.**
//!
//! What only this suite pins, next to its siblings
//! [`crate::elasticache_cluster_event_reaches_its_subscribed_queue`] (which receives the
//! deliveries) and [`crate::elasticache_cluster_event_notification_raises_the_queues_depth`]
//! (which polls the depth), is both halves of that rule on ONE wiring, each read the way the
//! alerting pattern reads it:
//!
//! * the event log is read through a WINDOWED `DescribeEvents` — `StartTime` set just before
//!   the work, which is the read a client makes when it wants "what happened since" — so a
//!   withheld delivery is shown against the recording of the very same event rather than
//!   against the whole log;
//! * the absence leg carries a POSITIVE CONTROL: an ordinary `SNS:Publish` onto the same topic
//!   has to arrive on the same queue before the absence is read, so "nothing arrived" can
//!   never pass because the pipe was broken, and the absence is read at an instant the pipe
//!   demonstrably delivered rather than after a fixed wait;
//! * the subscription is created the way that pattern creates it, asking for the subscription
//!   ARN back, so the notifications are delivered to a subscription whose ARN the client holds
//!   rather than to one still reported as awaiting confirmation.
//!
//! The rows differ along what the rule generalises over: the status the configuration carries
//! when the event happens — active from creation, deactivated, and activated again with no ARN
//! re-supplied — with the same reboot raising the same event in each.

use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::autoscaling_notification_reaches_its_subscribed_queue::sqs;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    given_topic_with_subscriber, router, sns, Grant,
};
use crate::elasticache_cluster_event_reaches_its_subscribed_queue::{
    cluster_named, drain, elasticache, given_network, given_subnet_group, names_event,
    notification_status_reaches, reboot, settled,
};
use crate::query_wire::{element, elements};

/// The Region the whole wiring of this suite lives in, and the zones the cache subnet group
/// spans — one subnet each, minted through Amazon EC2's own operations.
const REGION: &str = "us-east-1";
/// See [`REGION`].
const ZONES: &[&str] = &["us-east-1a", "us-east-1b"];

/// The cluster this suite provisions: the engine it runs, the node type out of the catalogue
/// `ListAllowedNodeTypeModifications` publishes, and the port it serves.
const ENGINE: &str = "redis";
/// See [`ENGINE`].
const NODE_TYPE: &str = "cache.t3.micro";
/// See [`ENGINE`].
const PORT: &str = "6379";

/// The published event name the completion of a reboot raises. Spelled out here rather than
/// imported from the service crate, so a wrong constant in the implementation cannot make this
/// suite pass.
const NODES_REBOOTED: &str = "ElastiCache:CacheNodesRebooted";

/// The transient status a rebooting cluster reports, which is what the event its completion
/// records is worded with — the recording every row has to show.
const REBOOTING: &str = "rebooting cluster nodes";

/// The two documented values of `NotificationTopicStatus`: "notifications are sent only if the
/// status is `active`. Valid values: active | inactive".
const ACTIVE: &str = "active";
/// See [`ACTIVE`].
const INACTIVE: &str = "inactive";

/// The depth attribute a client watching its queue polls: what is waiting to be read.
const WAITING: &str = "ApproximateNumberOfMessages";

/// How long any one condition here is waited for, and how often it is looked at again.
/// Generous next to the spans this emulator's transitions and in-process deliveries take: every
/// wait is for the CONDITION, so what is asserted never depends on how fast the host is.
const DEADLINE: Duration = Duration::from_secs(90);
/// See [`DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// The ARN of the queue at `url`, as `GetQueueAttributes` reports it.
async fn queue_arn(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> String {
    let reported = sqs(
        router,
        case,
        region,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected QueueArn in {reported}"))
        .to_string()
}

/// What `GetQueueAttributes` reports for [`WAITING`] on the queue at `url`, reading nothing off
/// it: the depth a client polling the queue sees.
async fn waiting_depth(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> u64 {
    let reported = sqs(
        router,
        case,
        region,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": [WAITING]}),
    )
    .await;
    let text = reported["Attributes"][WAITING]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected {WAITING} in {reported}"))
        .to_string();
    text.parse::<u64>().unwrap_or_else(|error| {
        panic!("case {case:?}: expected {WAITING} as a count, got {text:?}: {error}")
    })
}

/// Wait until at least one message is waiting on the queue at `url`, reading nothing off it.
async fn depth_reaches_one(router: &MultiServiceRouter, case: &str, region: &str, url: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let waiting = waiting_depth(router, case, region, url).await;
        if waiting >= 1 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {WAITING} to reach at least 1 on the subscribed queue, got \
             {waiting}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// `at` as the ISO 8601 instant `DescribeEvents$StartTime` documents ("Example:
/// 2017-03-30T07:03:49.555Z").
fn iso(at: SystemTime) -> String {
    ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("an instant renders as ISO 8601")
}

/// The messages `DescribeEvents` reports for `cluster` in the window that opens at `since` —
/// "the identifier of the event source for which events are returned" narrowed to this cluster,
/// and `StartTime` bounding the window the way a client asking "what happened since" bounds it.
async fn events_since(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    cluster: &str,
    since: SystemTime,
) -> Vec<String> {
    let start = iso(since);
    let body = elasticache(
        router,
        case,
        region,
        "DescribeEvents",
        &[
            ("SourceIdentifier", cluster),
            ("SourceType", "cache-cluster"),
            ("StartTime", start.as_str()),
        ],
    )
    .await;
    elements(&body, "Message")
}

/// Wait until the windowed read above reports an event this row's reboot added — `already` is
/// what that window held before the reboot — and answer every message the window then holds.
async fn reboot_recorded_since(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    cluster: &str,
    since: SystemTime,
    already: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let recorded = events_since(router, case, region, cluster, since).await;
        if recorded.len() > already && recorded.iter().any(|message| message.contains(REBOOTING)) {
            return recorded;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the reboot of {cluster} among the events reported since the \
             window opened, got {recorded:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Publish `message` onto `topic` as any client would, and answer every envelope that had
/// arrived on the queue at `url` by the time that one did.
///
/// The POSITIVE CONTROL of the absence leg: this publish shares ElastiCache's path only in
/// ending on the same topic, so its arrival says the topic, the subscription, the queue's grant
/// and the queue itself are all live at that instant. Everything drained while waiting is
/// handed back, so a cluster notification that arrived meanwhile is seen rather than swallowed.
async fn published_probe_arrives(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    topic: &str,
    url: &str,
    message: &str,
) -> Vec<Value> {
    sns(
        router,
        case,
        region,
        "Publish",
        &[("TopicArn", topic), ("Message", message)],
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(router, case, region, url).await);
        if arrived
            .iter()
            .any(|envelope| envelope["Message"].as_str() == Some(message))
        {
            return arrived;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: a message published onto the topic never reached the subscribed \
             queue; what arrived was {arrived:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Drain until a notification naming `event` has arrived on the queue at `url`, and answer the
/// envelope it arrived in.
async fn notification_arrives(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
    event: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(router, case, region, url).await);
        if let Some(envelope) = arrived
            .iter()
            .find(|envelope| names_event(envelope, event))
            .cloned()
        {
            return envelope;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: no notification naming {event} reached the subscribed queue; what \
             arrived was {arrived:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Move the cluster's notification configuration to `status` and wait until it reports it,
/// asserting the topic it was bound to is still the one it names: "the status of the Amazon SNS
/// notification topic" is all this call changes.
async fn set_notification_status(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    cluster: &str,
    topic: &str,
    status: &str,
) {
    elasticache(
        router,
        case,
        region,
        "ModifyCacheCluster",
        &[
            ("CacheClusterId", cluster),
            ("ApplyImmediately", "true"),
            ("NotificationTopicStatus", status),
        ],
    )
    .await;
    let bound = notification_status_reaches(router, case, region, cluster, status).await;
    assert_eq!(
        bound.as_deref(),
        Some(topic),
        "case {case:?}: expected the same topic still bound at TopicStatus {status:?}, got \
         {bound:?}"
    );
}

/// One row: the status the cluster's notification configuration carries when the reboot
/// happens, and whether the event the reboot raises is published to the topic.
struct Row {
    case: &'static str,
    status: &'static str,
    published: bool,
}

/// The rows span the suppression gate: the status a created cluster's configuration starts in,
/// the status that withholds the delivery, and the return to the first with no ARN re-supplied.
/// The recording is asserted for every row, because the gate is on the publish alone.
const ROWS: &[Row] = &[
    Row {
        case: "the configuration a created cluster starts with",
        status: ACTIVE,
        published: true,
    },
    Row {
        case: "the configuration deactivated",
        status: INACTIVE,
        published: false,
    },
    Row {
        case: "the configuration activated again, with no ARN re-supplied",
        status: ACTIVE,
        published: true,
    },
];

/// RULE: a cluster event of a cluster whose notification configuration is active is published
/// to the configured topic — the subscribed queue's depth rises and it gains that event's SNS
/// envelope — while `inactive` withholds the publish alone: the event is still recorded in the
/// windowed event log and the topic still carries what anything else publishes onto it.
#[tokio::test]
async fn a_cluster_events_delivery_follows_its_notification_topic_status() {
    let setup = "the alerting path";
    let router = router();

    // ---- the topic and the queue subscribed to it, granting SNS the send for that topic ----
    let (topic, url) = given_topic_with_subscriber(
        &router,
        setup,
        REGION,
        "cache-cluster-alerting",
        Grant::ScopedToTopic,
    )
    .await;
    // The subscription the alerting pattern creates asks for its ARN back; an endpoint Amazon
    // SNS confirms itself answers with that ARN rather than with the pending-confirmation
    // placeholder, and a repeat of the same subscription is the same subscription.
    let endpoint = queue_arn(&router, setup, REGION, &url).await;
    let answered = sns(
        &router,
        setup,
        REGION,
        "Subscribe",
        &[
            ("TopicArn", topic.as_str()),
            ("Protocol", "sqs"),
            ("Endpoint", endpoint.as_str()),
            ("ReturnSubscriptionArn", "true"),
        ],
    )
    .await;
    let subscription = element(&answered, "SubscriptionArn");
    assert!(
        subscription.starts_with(&format!("{topic}:")),
        "case {setup:?}: expected the ARN of a subscription on {topic}, got {subscription:?}"
    );

    // The pipe is proved before ElastiCache is asked for anything, so every absence read below
    // is read against a queue that has already carried a delivery.
    let proof = "the pipe this suite publishes over";
    let proved = published_probe_arrives(&router, setup, REGION, &topic, &url, proof).await;
    let envelope = proved
        .iter()
        .find(|envelope| envelope["Message"].as_str() == Some(proof))
        .unwrap_or_else(|| panic!("case {setup:?}: checked just above"));
    assert_eq!(
        envelope["Type"].as_str(),
        Some("Notification"),
        "case {setup:?}: expected an SNS notification on the queue, got {envelope}"
    );
    assert_eq!(
        envelope["TopicArn"].as_str(),
        Some(topic.as_str()),
        "case {setup:?}: expected the notification to name the topic it was published on, got \
         {envelope}"
    );

    // ---- the network the cache is placed in, and the cluster wired to the topic at creation
    let network = given_network(&router, setup, REGION, "cache-alerting", ZONES).await;
    let group = "cache-alerting-subnets";
    given_subnet_group(&router, setup, REGION, group, &network).await;
    let cluster = "cache-alerting-cluster";
    elasticache(
        &router,
        setup,
        REGION,
        "CreateCacheCluster",
        &[
            ("CacheClusterId", cluster),
            ("Engine", ENGINE),
            ("CacheNodeType", NODE_TYPE),
            ("NumCacheNodes", "1"),
            ("Port", PORT),
            ("CacheSubnetGroupName", group),
            ("SecurityGroupIds.SecurityGroupId.1", &network.security_group),
            ("NotificationTopicArn", topic.as_str()),
        ],
    )
    .await;
    let body = settled(&router, setup, REGION, cluster).await;
    let nodes = elements(&body, "CacheNodeId");
    assert_eq!(
        nodes.len(),
        1,
        "case {setup:?}: expected one id per cache node, got {nodes:?}"
    );

    for row in ROWS {
        let case = row.case;
        set_notification_status(&router, case, REGION, cluster, &topic, row.status).await;
        settled(&router, case, REGION, cluster).await;
        // Everything the earlier legs left on the queue is taken off it, so what is read after
        // this row's reboot is what this row's event delivered.
        drain(&router, case, REGION, &url).await;

        // The window opens before the work, which is how a client asks for "what happened
        // since"; the reboot of every node the cluster reports is the work.
        let since = SystemTime::now();
        let already = events_since(&router, case, REGION, cluster, since)
            .await
            .len();
        reboot(&router, case, REGION, cluster, &nodes).await;

        if row.published {
            // The depth is read with nothing received: a client watching its queue sees the
            // event arrive without reading it, and without calling ElastiCache again.
            depth_reaches_one(&router, case, REGION, &url).await;
            let envelope = notification_arrives(&router, case, REGION, &url, NODES_REBOOTED).await;
            assert_eq!(
                envelope["Type"].as_str(),
                Some("Notification"),
                "case {case:?}: expected an SNS notification, got {envelope}"
            );
            assert_eq!(
                envelope["TopicArn"].as_str(),
                Some(topic.as_str()),
                "case {case:?}: expected the notification on the configured topic, got {envelope}"
            );
            assert_eq!(
                cluster_named(&envelope, NODES_REBOOTED).as_deref(),
                Some(cluster),
                "case {case:?}: expected the notification to name the cluster the event happened \
                 to, got {envelope}"
            );
            // The same event is in the cluster's own log: the publish is additional to the
            // recording, never instead of it.
            reboot_recorded_since(&router, case, REGION, cluster, since, already).await;
        } else {
            // The recording is waited for FIRST, so the absence below is read once the instant
            // a publish would have been made has passed.
            reboot_recorded_since(&router, case, REGION, cluster, since, already).await;
            let depth = waiting_depth(&router, case, REGION, &url).await;
            assert_eq!(
                depth, 0,
                "case {case:?}: expected the subscribed queue to gain nothing from the cluster's \
                 event, got {WAITING} {depth}"
            );
            // And the queue is still a queue this topic reaches: a message published onto it
            // after the reboot arrives, and nothing that arrived with it is the cluster's event.
            let probe = format!("the pipe is live while {case}");
            let arrived =
                published_probe_arrives(&router, case, REGION, &topic, &url, &probe).await;
            let withheld: Vec<&Value> = arrived
                .iter()
                .filter(|envelope| names_event(envelope, NODES_REBOOTED))
                .collect();
            assert!(
                withheld.is_empty(),
                "case {case:?}: expected an inactive configuration to be published nothing, got \
                 {withheld:?}"
            );
        }
    }
}

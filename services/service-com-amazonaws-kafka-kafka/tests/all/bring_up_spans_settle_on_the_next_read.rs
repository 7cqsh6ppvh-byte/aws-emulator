// SPDX-License-Identifier: CC0-1.0

//! The spans a client's BRING-UP of a cluster crosses, and what each of them
//! reports to the two readers that matter.
//!
//! RULE under test: a transition this service owes the clock is in flight for long
//! enough that its transient value stays OBSERVABLE to a client — the call that
//! starts it answers that value, and a caller that goes on working (reads the
//! resource, is refused the calls that state refuses, reads it again) still finds
//! the resource in it — and short enough that a client polling at an AWS-sized
//! cadence reads the terminal value on its next poll. A bring-up crosses SEVERAL of
//! these spans (a cluster's activation, the change an accepted cluster update
//! applies, a topic's activation and its removal), so each of them is bounded the
//! same way: a span inside a client's own request gap is a state machine with no
//! intermediate state, and a span past a poll interval is a lifecycle that outlasts
//! the budget the client has for the whole sequence.
//!
//! The rows span what the rule generalises over: WHICH transition of the bring-up is
//! in flight — the cluster's activation, the cluster change an accepted update
//! applies, a topic's activation, a topic's removal — since the rule is about every
//! span the sequence crosses rather than about any one of them.
//!
//! Nothing here waits out a span: the instant each transition is due is a STORED
//! field, so a row writes it ahead to hold the transient value and writes it to
//! `now` to make the transition due. The suite therefore says nothing about how
//! fast the host runs.

use std::time::Duration;

use serde_json::json;

use service_com_amazonaws_kafka_kafka::state::{
    CLOCK_OWED_SPAN, CLUSTER_ACTIVATION_DELAY, CLUSTER_UPDATE_DELAY, TOPIC_ACTIVATION_DELAY,
    TOPIC_DELETION_DELAY,
};

use crate::kafka_harness::{
    hold_until, pct, ClusterRequest, Emulator, Owed, CLIENT_CALL_SEQUENCE, CLIENT_POLL_INTERVAL,
    HELD_WINDOW,
};

/// How far ahead a row writes a stored due instant to HOLD a transition in flight:
/// the shared window of the harness's own hold helper.
const HELD: Duration = HELD_WINDOW;

/// RULE: every span a bring-up crosses outlasts the calls a client makes while it
/// is in flight, and fits inside that client's poll interval — the two bounds the
/// harness states once ([`CLIENT_CALL_SEQUENCE`], [`CLIENT_POLL_INTERVAL`]). A
/// transition the API answers with no status of its own is not one of them: an
/// accepted cluster update holds a caller in nothing
/// ([`CLUSTER_UPDATE_DELAY`]), so it is asserted to be exactly that.
#[test]
fn every_span_a_bring_up_crosses_is_observable_and_inside_a_poll_interval() {
    // One row per transition of the bring-up, each naming the span it takes.
    let rows: &[(&str, Duration)] = &[
        ("a cluster's activation", CLUSTER_ACTIVATION_DELAY),
        ("a topic's activation", TOPIC_ACTIVATION_DELAY),
        ("a topic's removal", TOPIC_DELETION_DELAY),
        ("the span itself", CLOCK_OWED_SPAN),
    ];
    for (case, span) in rows {
        assert!(
            *span >= CLIENT_CALL_SEQUENCE,
            "case {case:?}: expected a span of at least {CLIENT_CALL_SEQUENCE:?}, so the \
             transient value stays observable across the calls a client makes while the \
             transition is in flight, got {span:?}"
        );
        assert!(
            *span <= CLIENT_POLL_INTERVAL,
            "case {case:?}: expected a span of at most {CLIENT_POLL_INTERVAL:?}, so a client \
             polling at an AWS-sized cadence reads the terminal value on its next poll, got \
             {span:?}"
        );
    }
    assert_eq!(
        CLUSTER_UPDATE_DELAY,
        Duration::ZERO,
        "case {:?}: an update answers only the handle of the operation it filed and no status \
         of the cluster, so the change it carries is in effect for the caller's first read, \
         got {CLUSTER_UPDATE_DELAY:?}",
        "the change an accepted cluster update applies"
    );
}

/// RULE: while the stored instant is still ahead, the cluster reports the transient
/// value and refuses what that state refuses; once the instant is reached, the very
/// next read reports the terminal value.
#[tokio::test]
async fn a_cluster_held_in_creating_reports_creating_then_settles_on_the_next_read() {
    let case = "a cluster whose activation is held";
    let emulator = Emulator::new();
    let cluster = emulator.create_ok(&ClusterRequest::named("span-cluster")).await;
    hold_until(&emulator, Owed::ClusterActivation(&cluster), HELD);

    assert_eq!(
        reported_state(&emulator, &cluster).await,
        "CREATING",
        "case {case:?}: a cluster whose activation is still ahead must report CREATING"
    );
    // And the state refusals that go with it: a cluster that has no brokers yet
    // publishes no bootstrap address.
    let brokers = emulator.bootstrap_brokers(&cluster).await;
    assert_eq!(
        (brokers.status, brokers.error_code()),
        (400, "BadRequestException"),
        "case {case:?}: GetBootstrapBrokers must be refused while the cluster is CREATING, got \
         {} {}",
        brokers.status,
        brokers.body
    );

    hold_until(&emulator, Owed::ClusterActivation(&cluster), Duration::ZERO);
    assert_eq!(
        reported_state(&emulator, &cluster).await,
        "ACTIVE",
        "case {case:?}: the first read taken once the activation is due must report ACTIVE"
    );
}

/// RULE: the same two readings for a TOPIC's activation and for its removal — the
/// other two spans of the bring-up — so neither is read through a span of its own.
#[tokio::test]
async fn a_topic_held_in_creating_reports_creating_then_settles_on_the_next_read() {
    let case = "a topic whose activation is held";
    let emulator = Emulator::new();
    let cluster = emulator.create_ok(&ClusterRequest::named("span-topic")).await;
    hold_until(&emulator, Owed::ClusterActivation(&cluster), Duration::ZERO);
    assert_eq!(
        reported_state(&emulator, &cluster).await,
        "ACTIVE",
        "case {case:?}: the cluster must be ACTIVE before its topics are created"
    );

    let created = emulator
        .call(
            "POST",
            &format!("/v1/clusters/{}/topics", pct(&cluster)),
            Some(json!({
                "topicName": "orders",
                "partitionCount": 1,
                "replicationFactor": 1,
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateTopic must be accepted, got {} {}",
        created.status,
        created.error_message()
    );
    assert_eq!(
        created.at("/status").as_str(),
        Some("CREATING"),
        "case {case:?}: the create must answer the state it creates from, got {}",
        created.body
    );
    hold_until(&emulator, Owed::TopicActivation(&cluster, "orders"), HELD);
    assert_eq!(
        reported_topic_status(&emulator, &cluster, "orders").await,
        "CREATING",
        "case {case:?}: a topic whose activation is still ahead must report CREATING"
    );

    hold_until(
        &emulator,
        Owed::TopicActivation(&cluster, "orders"),
        Duration::ZERO,
    );
    assert_eq!(
        reported_topic_status(&emulator, &cluster, "orders").await,
        "ACTIVE",
        "case {case:?}: the first read taken once the activation is due must report ACTIVE"
    );

    // The removal is the fourth span, read the same way: the record stays readable
    // while its removal instant is ahead, and the next read after it is a not-found.
    let deleted = emulator
        .call(
            "DELETE",
            &format!(
                "/v1/clusters/{}/topics/{}",
                pct(&cluster),
                pct("orders")
            ),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: DeleteTopic must be accepted, got {} {}",
        deleted.status,
        deleted.error_message()
    );
    hold_until(&emulator, Owed::TopicRemoval(&cluster, "orders"), HELD);
    assert_eq!(
        reported_topic_status(&emulator, &cluster, "orders").await,
        "DELETING",
        "case {case:?}: a topic whose removal is still ahead must report DELETING"
    );

    hold_until(
        &emulator,
        Owed::TopicRemoval(&cluster, "orders"),
        Duration::ZERO,
    );
    let gone = emulator
        .call(
            "GET",
            &format!(
                "/v1/clusters/{}/topics/{}",
                pct(&cluster),
                pct("orders")
            ),
            None,
        )
        .await;
    assert_eq!(
        (gone.status, gone.error_code()),
        (404, "NotFoundException"),
        "case {case:?}: the first read taken once the removal is due must answer not-found, got \
         {} {}",
        gone.status,
        gone.body
    );
}

/// The state `DescribeClusterV2` reports for `arn`.
async fn reported_state(emulator: &Emulator, arn: &str) -> String {
    emulator
        .describe_v2(arn)
        .await
        .at("/clusterInfo/state")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The status `DescribeTopic` reports for one topic of `cluster`.
async fn reported_topic_status(emulator: &Emulator, cluster: &str, topic: &str) -> String {
    emulator
        .call(
            "GET",
            &format!("/v1/clusters/{}/topics/{}", pct(cluster), pct(topic)),
            None,
        )
        .await
        .at("/status")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

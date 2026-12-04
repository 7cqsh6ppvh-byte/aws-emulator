// SPDX-License-Identifier: CC0-1.0

//! Storing an Amazon SNS notification configuration CONFIRMS it on the topic it names,
//! whatever event types that configuration asks about.
//!
//! The RULE under test: `PutNotificationConfiguration` confirms the configuration it stored
//! by publishing one `autoscaling:TEST_NOTIFICATION` for the group onto the topic the call
//! named — owed because the configuration was made, not selected by the event types it names
//! — while those types still decide which LATER events of the group reach that topic, and a
//! topic no configuration of the group names is told nothing at all.
//!
//! The rows span what the rule generalises over: which event types the configuration names
//! (the test notification alone, one lifecycle event, the error counterparts alone, the whole
//! published catalog), whether those types include the event the group then produces, and how
//! many topics of one group are configured (a second topic is confirmed when IT is
//! configured, and a third, unnamed one is confirmed never).
//!
//! Amazon SNS and Amazon SQS are mounted BESIDE Auto Scaling and Amazon EC2 on the SAME
//! engine ([`crate::sns_notifications`], whose harness this suite reuses), so a confirmation
//! travels the real in-process callback, through the real topic, to a real queue subscribed
//! to it: nothing here reads the publisher's own state for the delivery.
//!
//! Every absence this suite asserts is read AFTER a delivery the same capacity change owed
//! another topic has been observed, so an empty queue is the selection and not a delivery
//! still in flight: no wait here is on the clock.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;

use crate::sns_notifications::{
    assert_notification, emulator, given_group, given_launch_source, given_topic_with_subscriber,
    put_notification_configuration, sqs, INSTANCE_LAUNCH, INSTANCE_TERMINATE, TEST_NOTIFICATION,
};
use crate::support::{query, tag_values, CONDITION_DEADLINE, LOOK_AGAIN_AT_THE_GROUP};

/// The `_ERROR` counterparts of the two lifecycle events, spelled out here rather than
/// imported, so a wrong constant in the implementation cannot make a row pass. They are
/// entries of the catalog `DescribeAutoScalingNotificationTypes` publishes, documented on
/// `NotificationConfiguration$NotificationType`
/// (`smithy_query(query="doc", shape="NotificationConfiguration", member="NotificationType")`).
const INSTANCE_LAUNCH_ERROR: &str = "autoscaling:EC2_INSTANCE_LAUNCH_ERROR";
const INSTANCE_TERMINATE_ERROR: &str = "autoscaling:EC2_INSTANCE_TERMINATE_ERROR";

/// Take every notification waiting on the queue at `url` right now, DELETING what it hands
/// over, so one message is counted once however often the queue is read.
async fn taken(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut notifications = Vec::with_capacity(messages.len());
    for message in &messages {
        let envelope: Value = serde_json::from_str(message["Body"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
        notifications.push(
            serde_json::from_str(envelope["Message"].as_str().unwrap_or_default())
                .unwrap_or(envelope),
        );
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    notifications
}

/// Look at the queue at `url` until it has delivered `wanted` notifications carrying
/// `event`, or the shared condition deadline passes.
///
/// Every wait in this suite is on that CONDITION: the deadline is only the backstop that
/// turns a notification which never arrives into a failed assertion.
async fn awaited(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    event: &str,
    wanted: usize,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + CONDITION_DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(
            taken(router, case, url)
                .await
                .into_iter()
                .filter(|notification| notification["Event"] == json!(event)),
        );
        if arrived.len() >= wanted || Instant::now() >= giving_up_at {
            return arrived;
        }
        tokio::time::sleep(LOOK_AGAIN_AT_THE_GROUP).await;
    }
}

/// Ask for `desired` capacity on the group `name`, which must be served.
async fn set_desired_capacity(router: &MultiServiceRouter, case: &str, name: &str, desired: i32) {
    let (status, body) = query(
        router,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", name),
            ("DesiredCapacity", &desired.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SetDesiredCapacity expected 200, got {status}: {body}"
    );
}

/// The instance ids the group `name` reports right now.
async fn group_instance_ids(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> BTreeSet<String> {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    tag_values(&body, "InstanceId").into_iter().collect()
}

#[tokio::test]
async fn a_stored_configuration_is_confirmed_whatever_events_it_names() {
    // (case, the event types the row's own topic is configured with, whether the launch the
    //  group then makes reaches that topic)
    let rows: &[(&str, &[&str], bool)] = &[
        (
            "a configuration naming the test notification alone",
            &[TEST_NOTIFICATION],
            false,
        ),
        (
            "a configuration naming one lifecycle event the group does not produce",
            &[INSTANCE_TERMINATE],
            false,
        ),
        (
            "a configuration naming the error counterparts alone",
            &[INSTANCE_LAUNCH_ERROR, INSTANCE_TERMINATE_ERROR],
            false,
        ),
        (
            "a configuration naming the launch event alone",
            &[INSTANCE_LAUNCH],
            true,
        ),
        (
            "a configuration naming every type of the service's own catalog",
            autoscaling::state::AUTO_SCALING_NOTIFICATION_TYPES,
            true,
        ),
    ];

    for (index, (case, configured, owed_the_launch)) in rows.iter().enumerate() {
        let (router, engine) = emulator();
        let subnet = given_launch_source(&router, &engine).await;
        let group = format!("confirmed-configuration-group-{index}");
        let arn = given_group(&router, case, &group, &subnet, 0).await;

        let (topic, url) =
            given_topic_with_subscriber(&router, case, &format!("configured-topic-{index}")).await;
        // A second topic of the SAME group, configured for the launch alone: what it
        // receives is the barrier every absence below is read against.
        let (watching_topic, watching_url) =
            given_topic_with_subscriber(&router, case, &format!("watching-topic-{index}")).await;
        let (unnamed_topic, unnamed_url) =
            given_topic_with_subscriber(&router, case, &format!("unnamed-topic-{index}")).await;

        // The configuration the row is about, and its confirmation.
        let (status, body) =
            put_notification_configuration(&router, case, &group, &topic, configured).await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutNotificationConfiguration expected 200, got {status}: {body}"
        );
        let confirmations = awaited(&router, case, &url, TEST_NOTIFICATION, 1).await;
        assert_eq!(
            confirmations.len(),
            1,
            "case {case:?}: {topic} must receive one {TEST_NOTIFICATION} for the configuration \
             naming {configured:?}, got {confirmations:?}"
        );
        assert_notification(case, &confirmations[0], TEST_NOTIFICATION, &group, &arn);

        // The second topic is confirmed when IT is configured, and not before: the topic the
        // row configured first received its own confirmation above and no second one.
        let (status, body) = put_notification_configuration(
            &router,
            case,
            &group,
            &watching_topic,
            &[INSTANCE_LAUNCH],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutNotificationConfiguration expected 200, got {status}: {body}"
        );
        let watching_confirmations =
            awaited(&router, case, &watching_url, TEST_NOTIFICATION, 1).await;
        assert_eq!(
            watching_confirmations.len(),
            1,
            "case {case:?}: {watching_topic} must receive one {TEST_NOTIFICATION} once it is \
             configured, got {watching_confirmations:?}"
        );

        // The capacity move the row's selection is then weighed against.
        set_desired_capacity(&router, case, &group, 1).await;
        let launches = awaited(&router, case, &watching_url, INSTANCE_LAUNCH, 1).await;
        assert_eq!(
            launches.len(),
            1,
            "case {case:?}: the topic configured for {INSTANCE_LAUNCH} must receive the launch, \
             got {launches:?}"
        );
        let held = group_instance_ids(&router, case, &group).await;
        let launched = launches[0]["EC2InstanceId"].as_str().unwrap_or_default();
        assert!(
            held.contains(launched),
            "case {case:?}: the launch must name an instance the group holds; named \
             {launched:?}, held {held:?}"
        );

        // Read only after that delivery: whether the row's own topic was told about the
        // launch is its configuration's selection, and nothing else.
        let selected: Vec<Value> = taken(&router, case, &url)
            .await
            .into_iter()
            .filter(|notification| notification["Event"] == json!(INSTANCE_LAUNCH))
            .collect();
        if *owed_the_launch {
            assert_eq!(
                selected.len(),
                1,
                "case {case:?}: {topic} is configured for {INSTANCE_LAUNCH} and must receive it, \
                 got {selected:?}"
            );
            assert_eq!(
                selected[0]["EC2InstanceId"],
                json!(launched),
                "case {case:?}: both topics must be told about the same instance, got {}",
                selected[0]
            );
        } else {
            assert!(
                selected.is_empty(),
                "case {case:?}: {topic} is configured for {configured:?} and must be told about \
                 no launch, got {selected:?}"
            );
        }

        // And the topic no configuration of this group names is told nothing at all — not
        // the confirmation of another topic's configuration, and not the launch.
        let withheld = taken(&router, case, &unnamed_url).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: {unnamed_topic} is configured for nothing and must receive nothing, \
             got {withheld:?}"
        );
    }
}

#[tokio::test]
async fn re_configuring_a_topic_confirms_the_configuration_that_replaced_it() {
    let case = "the same topic configured twice";
    let (router, engine) = emulator();
    let subnet = given_launch_source(&router, &engine).await;
    let group = "re-configured-group";
    let arn = given_group(&router, case, group, &subnet, 0).await;
    let (topic, url) = given_topic_with_subscriber(&router, case, "re-configured-topic").await;

    // (the event types each successive call names) — the first call creates the
    // configuration, the second REPLACES its types and the third replaces them again; each
    // one is a configuration this topic is confirmed for.
    let calls: &[&[&str]] = &[
        &[TEST_NOTIFICATION],
        &[INSTANCE_LAUNCH, INSTANCE_TERMINATE],
        &[INSTANCE_LAUNCH_ERROR],
    ];

    for (round, configured) in calls.iter().enumerate() {
        let (status, body) =
            put_notification_configuration(&router, case, group, &topic, configured).await;
        assert_eq!(
            status, 200,
            "case {case:?}: round {round}: PutNotificationConfiguration expected 200, got \
             {status}: {body}"
        );
        let confirmations = awaited(&router, case, &url, TEST_NOTIFICATION, 1).await;
        assert_eq!(
            confirmations.len(),
            1,
            "case {case:?}: round {round} naming {configured:?} must be confirmed on {topic}, \
             got {confirmations:?}"
        );
        assert_notification(case, &confirmations[0], TEST_NOTIFICATION, group, &arn);

        // What the group REPORTS for the topic is the types of the call that just ran: the
        // confirmation is a publication, not a configuration of its own.
        let (status, body) = query(
            &router,
            "DescribeNotificationConfigurations",
            &[("AutoScalingGroupNames.member.1", group)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: round {round}: DescribeNotificationConfigurations expected 200, got \
             {status}: {body}"
        );
        let mut reported = tag_values(&body, "NotificationType");
        reported.sort();
        reported.dedup();
        let mut wanted: Vec<String> = configured.iter().map(|event| (*event).to_string()).collect();
        wanted.sort();
        wanted.dedup();
        assert_eq!(
            reported, wanted,
            "case {case:?}: round {round} must leave {wanted:?} configured, got {reported:?}"
        );
    }
}

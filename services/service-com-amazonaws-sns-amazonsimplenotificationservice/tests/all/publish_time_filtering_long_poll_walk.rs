// SPDX-License-Identifier: CC0-1.0

//! What a client LONG-POLLING a subscribed Amazon SQS queue observes of publish-time
//! filtering, beat by beat, with Amazon SQS mounted on the same engine so every observation
//! is read where a consumer reads it.
//!
//! RULE under test: **a subscription's `FilterPolicy` decides ONE message's delivery at the
//! instant that message is published — "FilterPolicy – The simple JSON object that lets your
//! subscriber receive only a subset of messages, rather than receiving every message
//! published to the topic"
//! (`smithy_query(query="doc",shape="SubscribeInput",member="Attributes")`), applied by the
//! `Publish` that delivers the message "to each endpoint that is subscribed to the topic" —
//! so the policy in force at each publish governs that publish alone: a message it rejected
//! is dropped then and there, a later write of the attribute governs every publish after it
//! and releases nothing an earlier policy withheld, and nothing already delivered arrives
//! again. And every observation of that is ANSWERED: "if a message is available, the call
//! returns sooner than `WaitTimeSeconds`. If no messages are available and the wait time
//! expires, the call does not return a message list"
//! (`smithy_query(query="doc",shape="ReceiveMessageRequest",member="WaitTimeSeconds")`), so a
//! long-polling receive hands over what the queue holds and a queue holding nothing answers
//! with no messages — on a queue nothing has ever been delivered to, on one a publish was
//! withheld from, and on one a publish has just reached.
//!
//! What this suite adds to the crate's `filter_policy_relaxation` cover of the same rule is
//! the SHAPE a client observes it in: the queues are LONG-POLLED (`WaitTimeSeconds`) rather
//! than short-polled, every beat of the walk is a bounded run of such receives that has to
//! settle on its own, the unfiltered TWIN subscription tells a withheld delivery apart from a
//! publish nobody received, and the publish after the widening is a FRESH message of the
//! class the narrow policy had rejected.
//!
//! The rows differ along what the rule generalises over: the message property the policy
//! judges, the values published under it, and how the policy is widened afterwards (another
//! value added to its list, or the list replaced by a condition of another operator).

use serde_json::json;

use super::sqs_subscription_delivery::{element, emulator, given_queue, sns, sqs, Emulator};

/// The wait each receive below asks for, in seconds: enough to be a long poll rather than a
/// short one, so an empty answer is one the queue had nothing to hand over for a whole wait.
const WAIT_TIME_SECONDS: u32 = 1;

/// How many consecutive long-polling receives one beat of the walk makes. More than one, so a
/// beat that expects nothing is more than a single look, and bounded, so the beat settles.
const POLLS_PER_BEAT: usize = 2;

/// One row: the property the policy judges, the values published under it, and the widening
/// written after the withheld publish.
struct Row {
    case: &'static str,
    /// The message attribute the policy judges.
    property: &'static str,
    /// The value the narrow policy admits.
    admitted: &'static str,
    /// The value the narrow policy withholds and the widened one admits.
    withheld: &'static str,
    /// The policy in force for the first two publishes.
    narrow: &'static str,
    /// The policy written afterwards.
    widened: &'static str,
}

/// The rows: each judges a property of its own and is widened a different way.
const ROWS: &[Row] = &[
    Row {
        case: "another value added to the policy's list",
        property: "kind",
        admitted: "wanted",
        withheld: "unwanted",
        narrow: r#"{"kind": ["wanted"]}"#,
        widened: r#"{"kind": ["wanted", "unwanted"]}"#,
    },
    Row {
        case: "the list replaced by an anything-but condition",
        property: "region",
        admitted: "eu-west-1",
        withheld: "eu-north-1",
        narrow: r#"{"region": ["eu-west-1"]}"#,
        widened: r#"{"region": [{"anything-but": "ap-south-1"}]}"#,
    },
];

/// RULE (see the module docs): beat by beat, the policy in force at each publish decides that
/// publish alone, and every long poll of the walk is answered.
#[tokio::test]
async fn each_publish_is_decided_by_the_policy_in_force_and_every_long_poll_is_answered() {
    let emulator = emulator();
    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let topic = element(
            &sns(
                &emulator,
                "CreateTopic",
                &[("Name", &format!("polled-filtering-{at}"))],
            )
            .await,
            "TopicArn",
        );
        let (subject_url, subject_arn) =
            given_queue(&emulator, &format!("polled-subject-{at}")).await;
        let (twin_url, twin_arn) = given_queue(&emulator, &format!("polled-twin-{at}")).await;
        let subject = subscribe(
            &emulator,
            &topic,
            &subject_arn,
            &[
                ("FilterPolicy", row.narrow),
                ("RawMessageDelivery", "false"),
            ],
        )
        .await;
        subscribe(
            &emulator,
            &topic,
            &twin_arn,
            &[("RawMessageDelivery", "false")],
        )
        .await;

        // Beat 1: the queues nothing has been delivered to yet. A long poll of each answers
        // with no messages rather than holding the call open.
        for (which, url) in [("subject", &subject_url), ("twin", &twin_url)] {
            let held = drained(&emulator, url, POLLS_PER_BEAT).await;
            assert!(
                held.is_empty(),
                "case {case:?}: the fresh {which} queue must hand nothing over, got {held:?}"
            );
        }

        // Beat 2: the publish the narrow policy admits reaches the filtered subscription, and
        // the unfiltered twin with it.
        let warm = nonce("warm", at);
        publish(&emulator, &topic, &warm, (row.property, row.admitted)).await;
        for (which, url) in [("subject", &subject_url), ("twin", &twin_url)] {
            let held = drained(&emulator, url, POLLS_PER_BEAT).await;
            assert_eq!(
                held,
                vec![warm.clone()],
                "case {case:?}: the policy admits that publish, so the {which} queue must \
                 hand it over, got {held:?}"
            );
        }

        // Beat 3: the publish the narrow policy rejects reaches the twin alone — which is
        // what tells a withheld delivery apart from a fan-out nobody made.
        let held_back = nonce("withheld", at);
        publish(&emulator, &topic, &held_back, (row.property, row.withheld)).await;
        let twin_held = drained(&emulator, &twin_url, POLLS_PER_BEAT).await;
        assert_eq!(
            twin_held,
            vec![held_back.clone()],
            "case {case:?}: the unfiltered twin receives the publish the policy rejected, got \
             {twin_held:?}"
        );
        let withheld_from = drained(&emulator, &subject_url, POLLS_PER_BEAT).await;
        assert!(
            withheld_from.is_empty(),
            "case {case:?}: the policy rejects that publish, so the subject queue must hand \
             nothing over, got {withheld_from:?}"
        );

        // Beat 4: the widening is stored and releases no backlog — a rejected message was
        // dropped at its publish, so there is nothing to release.
        let written = sns(
            &emulator,
            "SetSubscriptionAttributes",
            &[
                ("SubscriptionArn", &subject),
                ("AttributeName", "FilterPolicy"),
                ("AttributeValue", row.widened),
            ],
        )
        .await;
        assert!(
            written.contains("SetSubscriptionAttributesResponse"),
            "case {case:?}: the widening must be accepted, got {written}"
        );
        let reported = reported_filter_policy(&emulator, &subject).await;
        assert_eq!(
            reported.as_deref(),
            Some(row.widened),
            "case {case:?}: the subscription must report the policy that was written, got \
             {reported:?}"
        );
        let released = drained(&emulator, &subject_url, POLLS_PER_BEAT).await;
        assert!(
            released.is_empty(),
            "case {case:?}: widening the policy must release no backlog, got {released:?}"
        );

        // Beat 5: a FRESH publish of the class the narrow policy had rejected is admitted
        // under the policy the subscription holds now, and nothing already published arrives
        // again.
        let probe = nonce("probe", at);
        publish(&emulator, &topic, &probe, (row.property, row.withheld)).await;
        let admitted = drained(&emulator, &subject_url, POLLS_PER_BEAT).await;
        assert_eq!(
            admitted,
            vec![probe.clone()],
            "case {case:?}: the publish after the widening must be delivered under it, and it \
             alone, got {admitted:?}"
        );
        let after = drained(&emulator, &subject_url, POLLS_PER_BEAT).await;
        assert!(
            after.is_empty(),
            "case {case:?}: neither the withheld nor the delivered message may arrive again, \
             got {after:?}"
        );
    }
}

/// The body one publish of the walk carries: a document naming the beat and the row, so what
/// a queue hands over says which publish it came from.
fn nonce(beat: &str, row: usize) -> String {
    format!("{{\"nonce\":\"{beat}-{row}\"}}")
}

/// The `FilterPolicy` the subscription `subscription` reports right now, or `None` when it
/// reports none.
///
/// Read out of the attribute MAP the response carries, by the entry whose key is the attribute:
/// the map holds several entries, so the first `<value>` of the document is not necessarily
/// this one's.
async fn reported_filter_policy(emulator: &Emulator, subscription: &str) -> Option<String> {
    let answered = sns(
        emulator,
        "GetSubscriptionAttributes",
        &[("SubscriptionArn", subscription)],
    )
    .await;
    let at = answered.find("<key>FilterPolicy</key>")? + "<key>FilterPolicy</key>".len();
    let rest = &answered[at..];
    let opened = rest.find("<value>")? + "<value>".len();
    let rest = &rest[opened..];
    let closed = rest.find("</value>")?;
    Some(crate::topics_subscriptions_publish::xml_unescape(
        &rest[..closed],
    ))
}

/// Subscribe the queue `queue_arn` to `topic` with `attributes` as the subscription's own,
/// answering the subscription's ARN.
async fn subscribe(
    emulator: &Emulator,
    topic: &str,
    queue_arn: &str,
    attributes: &[(&str, &str)],
) -> String {
    let mut params: Vec<(String, String)> = vec![
        ("TopicArn".to_string(), topic.to_string()),
        ("Protocol".to_string(), "sqs".to_string()),
        ("Endpoint".to_string(), queue_arn.to_string()),
        ("ReturnSubscriptionArn".to_string(), "true".to_string()),
    ];
    for (at, (name, value)) in attributes.iter().enumerate() {
        let entry = at + 1;
        params.push((format!("Attributes.entry.{entry}.key"), (*name).to_string()));
        params.push((
            format!("Attributes.entry.{entry}.value"),
            (*value).to_string(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    element(
        &sns(emulator, "Subscribe", &borrowed).await,
        "SubscriptionArn",
    )
}

/// Publish `body` to `topic` carrying the one `String` message attribute `(name, value)` the
/// subscriptions' policies judge.
async fn publish(emulator: &Emulator, topic: &str, body: &str, attribute: (&str, &str)) {
    sns(
        emulator,
        "Publish",
        &[
            ("TopicArn", topic),
            ("Message", body),
            ("MessageAttributes.entry.1.Name", attribute.0),
            ("MessageAttributes.entry.1.Value.DataType", "String"),
            ("MessageAttributes.entry.1.Value.StringValue", attribute.1),
        ],
    )
    .await;
}

/// What `polls` consecutive LONG-POLLING receives of the queue at `url` hand over, as the
/// published messages the notifications carry — each one deleted, so a later look finds only
/// later deliveries.
///
/// Every receive asks for [`WAIT_TIME_SECONDS`], so a hand-over is answered as soon as there
/// is one and an empty answer is one the queue had nothing to hand over for the whole wait.
async fn drained(emulator: &Emulator, url: &str, polls: usize) -> Vec<String> {
    let mut carried = Vec::new();
    for _ in 0..polls {
        let received = sqs(
            emulator,
            "ReceiveMessage",
            &json!({
                "QueueUrl": url,
                "MaxNumberOfMessages": 10,
                "WaitTimeSeconds": WAIT_TIME_SECONDS,
            }),
        )
        .await;
        for message in received["Messages"].as_array().cloned().unwrap_or_default() {
            carried.push(published_message(
                message["Body"].as_str().unwrap_or_default(),
            ));
            sqs(
                emulator,
                "DeleteMessage",
                &json!({
                    "QueueUrl": url,
                    "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
                }),
            )
            .await;
        }
    }
    carried
}

/// The published message the notification `body` carries.
fn published_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|envelope| {
            envelope
                .get("Message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.to_string())
}

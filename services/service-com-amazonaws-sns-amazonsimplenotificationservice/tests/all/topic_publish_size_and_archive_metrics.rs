// SPDX-License-Identifier: CC0-1.0

//! What a topic reports about the messages published to it BESIDE counting them: how large
//! each published message was, and how much archiving those publishes created — read where a
//! client reads them, through CloudWatch's own `GetMetricStatistics` and `ListMetrics`, with
//! SNS and CloudWatch mounted on ONE shared engine exactly as `core/router` assembles them.
//!
//! RULE 1 under test: every publish a topic ACCEPTS samples the byte size of the message it
//! carried — the size SNS measures a message at, its body's bytes beside the bytes of the
//! attributes published with it ("including each message's body and attributes", the
//! `PublishBatch` doc) — into the `AWS/SNS` series `PublishSize` under dimension `TopicName`,
//! in the unit `Bytes`. So a `Maximum` over a window is the largest message that window
//! published, its `Minimum` the smallest, its `SampleCount` how many were published and its
//! `Sum` their bytes in all, whatever the topic's type and however the publishes were made.
//!
//! RULE 2 under test: a topic whose `ArchivePolicy` keeps the messages published to it counts
//! each message its archive takes on into the `AWS/SNS` series
//! `NumberOfMessagesArchiveProcessing` under dimension `TopicName`, in `Count` — one
//! observation of 1 per archived message — while a topic that archives nothing carries NO
//! datapoint in it rather than a zero.
//!
//! Each rule has its own table, and the table spans what the rule generalises over: the size
//! of the published message (one byte, the recorded thousand, tens of thousands), how many
//! messages a window carries, whether they are published one at a time or as one batch,
//! whether a message carries attributes that count toward its size, whether the topic is
//! standard or FIFO, and — for rule 2 — whether the topic archives at all and for how long.
//! The recorded cases (three thousand-byte publishes, and three publishes to an archiving
//! FIFO topic) are ONE row each. Every row runs on its own emulator and its own topic, so the
//! totals it asserts are its own.
//!
//! Both series are published as part of serving the publishing call, so nothing here waits
//! for a clock: the read that follows the publish sees what the publish reported. The
//! namespace, dimension, metric names and units are read from the publication rule itself, so
//! the suite and the publisher cannot disagree about which series is meant, and the harness is
//! the sibling counter suite's rather than a second copy of it.

use serde_json::Value;
use service_com_amazonaws_sns_amazonsimplenotificationservice::state::topic_metrics::{
    BYTES_UNIT, COUNT_UNIT, NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING, NUMBER_OF_MESSAGES_PUBLISHED,
    PUBLISH_SIZE,
};

use crate::topic_notification_metrics::{
    datapoints, element, emulator, indexed_series, sns, total, Emulator,
};

/// The `DataType` every message attribute here declares, whose own bytes count toward the
/// size the message is measured at.
const STRING_DATA_TYPE: &str = "String";

/// The message group every FIFO publish below names: the rules under test are about the
/// topic, so one group is enough to make a FIFO publish well formed.
const GROUP: &str = "orders";

/// One message a row publishes: how many bytes its body carries, and the attribute published
/// with it when it carries one.
#[derive(Debug, Clone, Copy)]
struct Message {
    /// The length of the body, in bytes.
    body: usize,
    /// A message attribute published with it, as (name, value): its name, its declared type
    /// and its value all count toward the size SNS measures the message at.
    attribute: Option<(&'static str, &'static str)>,
}

impl Message {
    /// The size SNS measures this message at: the body's bytes beside the bytes of the name,
    /// type and value of each attribute published with it.
    fn size(self) -> f64 {
        let attributes = self
            .attribute
            .map_or(0, |(name, value)| {
                name.len() + STRING_DATA_TYPE.len() + value.len()
            });
        (self.body + attributes) as f64
    }
}

/// How a row's messages reach the topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// One `Publish` call each.
    OneAtATime,
    /// One `PublishBatch` call carrying them all.
    OneBatch,
}

/// A body of exactly `length` bytes that no other message of the row shares, so no publish is
/// deduplicated away: the first bytes spell the message's index, the rest is filler.
fn body_of(length: usize, at: usize) -> String {
    let mut body = format!("{at}:");
    body.truncate(length);
    while body.len() < length {
        body.push('a');
    }
    body
}

/// A FIFO or standard topic called `name`, archiving for `retention` days when a period is
/// given, and its ARN.
async fn given_topic(
    emulator: &Emulator,
    name: &str,
    fifo: bool,
    retention: Option<&str>,
) -> String {
    let mut params: Vec<(String, String)> = vec![("Name".to_string(), name.to_string())];
    if fifo {
        params.push(("Attributes.entry.1.key".to_string(), "FifoTopic".to_string()));
        params.push(("Attributes.entry.1.value".to_string(), "true".to_string()));
    }
    if let Some(days) = retention {
        // "ArchivePolicy – The policy that sets the retention period for messages stored in
        // the message archive of an Amazon SNS FIFO topic"
        // (`GetTopicAttributesResponse$Attributes` doc), whose member is stated in days.
        params.push((
            "Attributes.entry.2.key".to_string(),
            "ArchivePolicy".to_string(),
        ));
        params.push((
            "Attributes.entry.2.value".to_string(),
            format!(r#"{{"MessageRetentionPeriod":"{days}"}}"#),
        ));
    }
    let created = sns(emulator, "CreateTopic", &borrowed(&params)).await;
    element(&created, "TopicArn")
}

/// The parameter pairs as the awsQuery caller takes them.
fn borrowed(params: &[(String, String)]) -> Vec<(&str, &str)> {
    params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Publish `messages` to `topic`, as `how` says.
async fn publish_all(
    emulator: &Emulator,
    topic: &str,
    fifo: bool,
    messages: &[Message],
    how: How,
) {
    match how {
        How::OneAtATime => {
            for (at, message) in messages.iter().enumerate() {
                let mut params: Vec<(String, String)> = vec![
                    ("TopicArn".to_string(), topic.to_string()),
                    ("Message".to_string(), body_of(message.body, at)),
                ];
                if let Some((name, value)) = message.attribute {
                    params.push((
                        "MessageAttributes.entry.1.Name".to_string(),
                        name.to_string(),
                    ));
                    params.push((
                        "MessageAttributes.entry.1.Value.DataType".to_string(),
                        STRING_DATA_TYPE.to_string(),
                    ));
                    params.push((
                        "MessageAttributes.entry.1.Value.StringValue".to_string(),
                        value.to_string(),
                    ));
                }
                if fifo {
                    params.push(("MessageGroupId".to_string(), GROUP.to_string()));
                    params.push((
                        "MessageDeduplicationId".to_string(),
                        format!("dedup-{at}"),
                    ));
                }
                sns(emulator, "Publish", &borrowed(&params)).await;
            }
        }
        How::OneBatch => {
            let mut params: Vec<(String, String)> =
                vec![("TopicArn".to_string(), topic.to_string())];
            for (at, message) in messages.iter().enumerate() {
                let prefix = format!("PublishBatchRequestEntries.member.{}", at + 1);
                params.push((format!("{prefix}.Id"), format!("entry-{at}")));
                params.push((format!("{prefix}.Message"), body_of(message.body, at)));
                if let Some((name, value)) = message.attribute {
                    params.push((
                        format!("{prefix}.MessageAttributes.entry.1.Name"),
                        name.to_string(),
                    ));
                    params.push((
                        format!("{prefix}.MessageAttributes.entry.1.Value.DataType"),
                        STRING_DATA_TYPE.to_string(),
                    ));
                    params.push((
                        format!("{prefix}.MessageAttributes.entry.1.Value.StringValue"),
                        value.to_string(),
                    ));
                }
                if fifo {
                    params.push((format!("{prefix}.MessageGroupId"), GROUP.to_string()));
                    params.push((
                        format!("{prefix}.MessageDeduplicationId"),
                        format!("dedup-{at}"),
                    ));
                }
            }
            sns(emulator, "PublishBatch", &borrowed(&params)).await;
        }
    }
}

/// One statistic folded over every datapoint a series holds across the read window, so a
/// window that happened to straddle a minute boundary reports what a single one would.
fn folded(points: &[Value], statistic: &str) -> Option<f64> {
    let values: Vec<f64> = points
        .iter()
        .filter_map(|point| point.get(statistic).and_then(Value::as_f64))
        .collect();
    match statistic {
        "Maximum" => values.into_iter().reduce(f64::max),
        "Minimum" => values.into_iter().reduce(f64::min),
        _ => {
            if values.is_empty() {
                None
            } else {
                Some(values.into_iter().sum())
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// RULE 1: the size of each published message, sampled into `PublishSize` in `Bytes`.
// ---------------------------------------------------------------------------------------

/// One row of rule 1: the topic the messages go to, what is published and how.
struct SizeRow {
    case: &'static str,
    /// The topic's name, which is also the `TopicName` its series is dimensioned by.
    topic: &'static str,
    fifo: bool,
    messages: Vec<Message>,
    how: How,
}

/// A body-only message of `body` bytes.
const fn plain(body: usize) -> Message {
    Message {
        body,
        attribute: None,
    }
}

fn size_rows() -> Vec<SizeRow> {
    vec![
        SizeRow {
            // The recorded case: three thousand-byte publishes to a standard topic.
            case: "three 1000-byte messages published one at a time",
            topic: "size-recorded",
            fifo: false,
            messages: vec![plain(1000), plain(1000), plain(1000)],
            how: How::OneAtATime,
        },
        SizeRow {
            case: "a single one-byte message, the smallest body SNS accepts",
            topic: "size-one-byte",
            fifo: false,
            messages: vec![plain(1)],
            how: How::OneAtATime,
        },
        SizeRow {
            case: "messages of three different sizes, one at a time",
            topic: "size-mixed",
            fifo: false,
            messages: vec![plain(1), plain(300), plain(20_000)],
            how: How::OneAtATime,
        },
        SizeRow {
            case: "three messages of different sizes published as ONE batch",
            topic: "size-batched",
            fifo: false,
            messages: vec![plain(10), plain(2_000), plain(500)],
            how: How::OneBatch,
        },
        SizeRow {
            case: "a message whose attribute bytes count toward its size",
            topic: "size-with-attributes",
            fifo: false,
            messages: vec![Message {
                body: 16,
                attribute: Some(("probe", "a-probe-value")),
            }],
            how: How::OneAtATime,
        },
        SizeRow {
            case: "a FIFO topic's publishes are sampled the same way",
            topic: "size-fifo.fifo",
            fifo: true,
            messages: vec![plain(700), plain(4_096)],
            how: How::OneAtATime,
        },
        SizeRow {
            case: "a FIFO batch of a tiny and a large message",
            topic: "size-fifo-batched.fifo",
            fifo: true,
            messages: vec![plain(2), plain(65_536)],
            how: How::OneBatch,
        },
    ]
}

#[tokio::test]
async fn every_publish_samples_the_published_message_s_byte_size_into_publish_size() {
    for row in size_rows() {
        // One emulator per row, so the statistics each row asserts are its own.
        let emulator = emulator();
        let topic = given_topic(&emulator, row.topic, row.fifo, None).await;
        publish_all(&emulator, &topic, row.fifo, &row.messages, row.how).await;

        // The control: the publishes the row made were accepted and counted as such.
        let published = total(&emulator, row.topic, NUMBER_OF_MESSAGES_PUBLISHED).await;
        let expected_count = row.messages.len() as f64;
        assert_eq!(
            published,
            Some(expected_count),
            "case {:?}: {NUMBER_OF_MESSAGES_PUBLISHED} must total {expected_count}, got \
             {published:?}",
            row.case
        );

        let points = datapoints(&emulator, row.topic, PUBLISH_SIZE).await;
        assert!(
            !points.is_empty(),
            "case {:?}: {PUBLISH_SIZE} must hold a datapoint for a topic that published \
             {expected_count} messages, got none",
            row.case
        );
        for point in &points {
            assert_eq!(
                point.get("Unit").and_then(Value::as_str),
                Some(BYTES_UNIT),
                "case {:?}: a sampled size is published in {BYTES_UNIT}, got {point}",
                row.case
            );
        }

        let sizes: Vec<f64> = row.messages.iter().map(|message| message.size()).collect();
        let largest = sizes.iter().copied().reduce(f64::max);
        let smallest = sizes.iter().copied().reduce(f64::min);
        let total_bytes: f64 = sizes.iter().sum();
        for (statistic, expected) in [
            ("Maximum", largest),
            ("Minimum", smallest),
            ("Sum", Some(total_bytes)),
            ("SampleCount", Some(expected_count)),
        ] {
            let actual = folded(&points, statistic);
            assert_eq!(
                actual, expected,
                "case {:?}: {PUBLISH_SIZE} {statistic} must be {expected:?}, got {actual:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_topic_nothing_was_published_to_samples_no_size_at_all() {
    let emulator = emulator();
    // The topic EXISTS: what it lacks is traffic, so the size series has nothing to sample
    // and carries no datapoint rather than a zero.
    let topic_name = "size-idle";
    given_topic(&emulator, topic_name, false, None).await;

    let sampled = total(&emulator, topic_name, PUBLISH_SIZE).await;
    assert_eq!(
        sampled, None,
        "case {:?}: a topic nothing was published to samples no size, got {sampled:?}",
        "a topic created and never published to"
    );
    let indexed = indexed_series(&emulator, topic_name).await;
    assert!(
        indexed.is_empty(),
        "case {:?}: a topic nothing was published to reports no series, got {indexed:?}",
        "a topic created and never published to"
    );
}

// ---------------------------------------------------------------------------------------
// RULE 2: the archiving each published message created, counted into
// `NumberOfMessagesArchiveProcessing`.
// ---------------------------------------------------------------------------------------

/// One row of rule 2: the topic, whether and how long it archives, what is published and how,
/// and what the archive-processing series must then total — `None` where it must carry NO
/// datapoint.
struct ArchiveRow {
    case: &'static str,
    topic: &'static str,
    fifo: bool,
    /// The retention period the topic's `ArchivePolicy` states, in days, or `None` for a
    /// topic that carries no archive policy at all.
    retention: Option<&'static str>,
    messages: Vec<Message>,
    how: How,
    archived: Option<f64>,
}

fn archive_rows() -> Vec<ArchiveRow> {
    vec![
        ArchiveRow {
            // The recorded case: an archiving FIFO topic and three publishes.
            case: "an archiving FIFO topic, three publishes one at a time",
            topic: "archive-recorded.fifo",
            fifo: true,
            retention: Some("1"),
            messages: vec![plain(64), plain(64), plain(64)],
            how: How::OneAtATime,
            archived: Some(3.0),
        },
        ArchiveRow {
            case: "an archiving FIFO topic, one publish",
            topic: "archive-one.fifo",
            fifo: true,
            retention: Some("1"),
            messages: vec![plain(8)],
            how: How::OneAtATime,
            archived: Some(1.0),
        },
        ArchiveRow {
            case: "an archiving FIFO topic, three publishes as ONE batch",
            topic: "archive-batched.fifo",
            fifo: true,
            retention: Some("30"),
            messages: vec![plain(8), plain(16), plain(32)],
            how: How::OneBatch,
            archived: Some(3.0),
        },
        ArchiveRow {
            // The longest retention period an archive policy may state is 365 days (Amazon
            // SNS Developer Guide, "Message archiving and replay for FIFO topics"), which is
            // the same archive as far as this series is concerned.
            case: "an archive kept for the longest period a policy may state",
            topic: "archive-longest.fifo",
            fifo: true,
            retention: Some("365"),
            messages: vec![plain(4), plain(4)],
            how: How::OneAtATime,
            archived: Some(2.0),
        },
        ArchiveRow {
            case: "a FIFO topic carrying no archive policy archives nothing",
            topic: "archive-none.fifo",
            fifo: true,
            retention: None,
            messages: vec![plain(32), plain(32), plain(32)],
            how: How::OneAtATime,
            archived: None,
        },
        ArchiveRow {
            case: "a standard topic, which has no message archive",
            topic: "archive-standard",
            fifo: false,
            retention: None,
            messages: vec![plain(32), plain(32)],
            how: How::OneAtATime,
            archived: None,
        },
    ]
}

#[tokio::test]
async fn each_message_an_archive_takes_on_is_counted_as_archive_processing() {
    for row in archive_rows() {
        let emulator = emulator();
        let topic = given_topic(&emulator, row.topic, row.fifo, row.retention).await;
        publish_all(&emulator, &topic, row.fifo, &row.messages, row.how).await;

        // The control: every message of the row was published and counted.
        let published = total(&emulator, row.topic, NUMBER_OF_MESSAGES_PUBLISHED).await;
        let expected_count = row.messages.len() as f64;
        assert_eq!(
            published,
            Some(expected_count),
            "case {:?}: {NUMBER_OF_MESSAGES_PUBLISHED} must total {expected_count}, got \
             {published:?}",
            row.case
        );

        let actual = total(&emulator, row.topic, NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING).await;
        match row.archived {
            Some(expected) => assert_eq!(
                actual,
                Some(expected),
                "case {:?}: {NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING} must total {expected}, got \
                 {actual:?}",
                row.case
            ),
            None => assert_eq!(
                actual, None,
                "case {:?}: {NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING} must carry no datapoint at \
                 all, got {actual:?}",
                row.case
            ),
        }
    }
}

#[tokio::test]
async fn an_archived_message_is_one_observation_in_the_count_unit_and_both_series_are_indexed() {
    let emulator = emulator();
    let row = ArchiveRow {
        case: "an archiving FIFO topic, two publishes",
        topic: "archive-indexed.fifo",
        fifo: true,
        retention: Some("7"),
        messages: vec![plain(128), plain(256)],
        how: How::OneAtATime,
        archived: Some(2.0),
    };
    let topic = given_topic(&emulator, row.topic, row.fifo, row.retention).await;
    publish_all(&emulator, &topic, row.fifo, &row.messages, row.how).await;

    let points = datapoints(&emulator, row.topic, NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING).await;
    assert!(
        !points.is_empty(),
        "case {:?}: the archive-processing series must hold a datapoint",
        row.case
    );
    for point in &points {
        assert_eq!(
            point.get("Unit").and_then(Value::as_str),
            Some(COUNT_UNIT),
            "case {:?}: an archived message is counted in {COUNT_UNIT}, got {point}",
            row.case
        );
        assert_eq!(
            point.get("Maximum").and_then(Value::as_f64),
            Some(1.0),
            "case {:?}: one archived message is one observation of 1, got {point}",
            row.case
        );
    }

    // A client discovering what the topic reports finds both of this suite's series beside
    // the count of the publishes they describe.
    let indexed = indexed_series(&emulator, row.topic).await;
    for expected in [
        NUMBER_OF_MESSAGES_PUBLISHED,
        NUMBER_OF_MESSAGES_ARCHIVE_PROCESSING,
        PUBLISH_SIZE,
    ] {
        assert!(
            indexed.iter().any(|name| name == expected),
            "case {:?}: ListMetrics must index {expected}, got {indexed:?}",
            row.case
        );
    }
}

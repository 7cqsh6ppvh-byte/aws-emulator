// SPDX-License-Identifier: CC0-1.0

//! What an EVENT-MODE crawl does with a message on its event queue that is NO object-change
//! notification, when the Amazon S3 target also names a dead-letter queue.
//!
//! RULE: an event-mode crawl consumes the `EventQueueArn` of its Amazon S3 target and nothing
//! else — a body it cannot read as an object-change notification is DELETED from that queue by
//! the receive that read it, so it is not left behind as a message every later crawl reads
//! again; it contributes no folder, so the catalog gains nothing from it; the crawl is still
//! carried out, so the crawler comes back to `READY` with its last crawl `SUCCEEDED`; and the
//! `DlqEventQueueArn` queue beside it is NOT a queue the crawl publishes to, so it is left
//! holding nothing. A well-formed notification queued with such a body is processed exactly as
//! it would be on its own, and so is one queued after it.
//!
//! The rows differ along what the rule generalises over: WHICH form the unreadable body takes
//! (a body that is no JSON at all, an empty one, a JSON document that is no notification, a
//! `Records` envelope whose record carries no `s3` member, one whose record names no bucket, and
//! an EventBridge envelope with no `detail`), HOW MANY of them are queued, and WHERE a
//! well-formed change sits among them (none at all, after one, before one, between two).
//!
//! Every row then queues one further well-formed notification and crawls again, because the
//! question a dead-letter queue is configured to answer is whether a body the crawl could not
//! read breaks the crawls after it: the partition that change names has to appear, and the
//! dead-letter queue has to be empty still.
//!
//! The shared readings of this estate — the emulator with Amazon S3 and Amazon SQS on one
//! engine, the queue, the crawl and the catalog assertions — are
//! [`crate::crawler_event_mode_incremental_crawl`]'s, so the two suites cannot come to disagree
//! about what an event-mode crawl is; this one adds the dead-letter queue and the bodies the
//! crawl cannot read.
//!
//! The due instant a crawl's finish falls at is moved THROUGH THE STORE
//! ([`crate::crawler_runs::set_due_instant`]) rather than slept for, so every transition here is
//! deterministic.

use crate::crawler_event_mode_incremental_crawl::{
    assert_partitions, assert_settled_succeeded, crawl, emulator_with_s3_and_sqs,
    event_mode_policies, given_queue, pending_messages, put, sqs_client, Envelope, notification,
    CRAWLER, FIRST_PARTITION, INCLUDE_PATH, TABLE_A_DATA,
};
use crate::crawler_runs::{given_crawler_over, given_database, stage, DATABASE};
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

/// The child prefix of the include path every row's data sits under, which is the table the
/// crawl catalogues it as.
const TABLE: &str = "tablea";

/// A SECOND child prefix of the same include path, whose data shares no field with
/// [`TABLE_A_DATA`] — so the include path carries two datasets and each child prefix is a table
/// of its own, which is the shape the recorded flows crawl. Nothing any row queues names it.
const OTHER_TABLE: &str = "tableb";
/// See [`OTHER_TABLE`].
const OTHER_TABLE_DATA: &str = "sku,price,qty\nx-1,1.5,2\n";

/// The partition a row's own change adds, and the one the crawl AFTER it adds: two further days
/// of the same dataset.
const CHANGED_PARTITION: &str = "2024-01-02";
/// See [`CHANGED_PARTITION`].
const LATER_PARTITION: &str = "2024-01-03";

/// One FORM an unreadable body takes. Each is a body a caller really can put on the queue, and
/// none of them names an object: the crawl has to drain it and read no change out of it.
#[derive(Debug, Clone, Copy)]
enum Unreadable {
    /// Text that is no JSON document at all.
    NotJson,
    /// A body of nothing but whitespace (Amazon SQS refuses an empty `MessageBody`, so the
    /// emptiest body a caller can really queue is this one).
    Blank,
    /// A JSON document with no members at all.
    EmptyDocument,
    /// A JSON document that is no notification — the shape the recorded flow queues.
    NotANotification,
    /// The `Records` envelope with a record that carries no `s3` member.
    RecordWithoutS3,
    /// The `Records` envelope with a record whose `s3` names no bucket and no object.
    RecordWithoutObject,
    /// The EventBridge envelope of a change, with no `detail` at all.
    EventBridgeWithoutDetail,
}

impl Unreadable {
    /// The body this form is queued as.
    fn body(self) -> String {
        match self {
            Self::NotJson => "this is not an object change notification".to_string(),
            Self::Blank => " ".to_string(),
            Self::EmptyDocument => json!({}).to_string(),
            Self::NotANotification => {
                json!({ "not_an_s3_event": true, "marker": "unreadable-probe" }).to_string()
            }
            Self::RecordWithoutS3 => json!({
                "Records": [{ "eventSource": "aws:s3", "eventName": "ObjectCreated:Put" }],
            })
            .to_string(),
            Self::RecordWithoutObject => json!({
                "Records": [{ "eventSource": "aws:s3", "s3": { "configurationId": "one" } }],
            })
            .to_string(),
            Self::EventBridgeWithoutDetail => json!({
                "source": "aws.s3",
                "detail-type": "Object Created",
            })
            .to_string(),
        }
    }
}

/// One message a row queues ahead of its crawl.
#[derive(Debug, Clone, Copy)]
enum Queued {
    /// A body the crawl cannot read.
    Unreadable(Unreadable),
    /// A well-formed notification of the object written under this partition.
    Change(&'static str),
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The bodies queued on the event queue, in the order they are sent.
    queued: &'static [Queued],
    /// The partition values the table must hold after the crawl that consumed them.
    partitions: &'static [&'static str],
}

/// The rows: one per shape the rule has to hold in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one body that is no JSON document, alone on the queue",
            queued: &[Queued::Unreadable(Unreadable::NotJson)],
            partitions: &[FIRST_PARTITION],
        },
        Row {
            case: "a JSON document that is no notification, with a change queued after it",
            queued: &[
                Queued::Unreadable(Unreadable::NotANotification),
                Queued::Change(CHANGED_PARTITION),
            ],
            partitions: &[FIRST_PARTITION, CHANGED_PARTITION],
        },
        Row {
            case: "a blank body queued after the change",
            queued: &[
                Queued::Change(CHANGED_PARTITION),
                Queued::Unreadable(Unreadable::Blank),
            ],
            partitions: &[FIRST_PARTITION, CHANGED_PARTITION],
        },
        Row {
            case: "a change between two unreadable envelopes",
            queued: &[
                Queued::Unreadable(Unreadable::RecordWithoutS3),
                Queued::Change(CHANGED_PARTITION),
                Queued::Unreadable(Unreadable::EventBridgeWithoutDetail),
            ],
            partitions: &[FIRST_PARTITION, CHANGED_PARTITION],
        },
        Row {
            case: "every unreadable form at once and no change at all",
            queued: &[
                Queued::Unreadable(Unreadable::NotJson),
                Queued::Unreadable(Unreadable::Blank),
                Queued::Unreadable(Unreadable::EmptyDocument),
                Queued::Unreadable(Unreadable::NotANotification),
                Queued::Unreadable(Unreadable::RecordWithoutS3),
                Queued::Unreadable(Unreadable::RecordWithoutObject),
                Queued::Unreadable(Unreadable::EventBridgeWithoutDetail),
            ],
            partitions: &[FIRST_PARTITION],
        },
    ]
}

/// The key, relative to the bucket, of the object one partition's data sits in.
fn object_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{TABLE}/dt={partition}/data.csv")
}

/// The same, under the second child prefix.
fn other_object_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{OTHER_TABLE}/dt={partition}/data.csv")
}

/// The same key AS A NOTIFICATION SPELLS IT in the records envelope, where "the object key name
/// … is URL encoded" (Amazon S3 User Guide, *Event message structure*).
fn notified_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{TABLE}/dt%3D{partition}/data.csv")
}

/// Every message body waiting on the queue at `url`, taken off it — what a client reads a queue
/// it expects to be empty by.
async fn received(client: &aws_sdk_sqs::Client, case: &str, url: &str) -> Vec<String> {
    client
        .receive_message()
        .queue_url(url)
        .max_number_of_messages(10)
        // A short poll: what is asserted is what is waiting NOW, so nothing here waits for a
        // message to arrive.
        .wait_time_seconds(0)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the queue {url} must serve a receive: {error:?}"))
        .messages
        .unwrap_or_default()
        .into_iter()
        .filter_map(|message| message.body)
        .collect()
}

/// Assert the dead-letter queue holds nothing at all: nothing waiting, nothing in flight, and a
/// receive that hands nothing over.
async fn assert_dlq_empty(client: &aws_sdk_sqs::Client, case: &str, url: &str) {
    let (pending, in_flight) = pending_messages(client, url).await;
    assert_eq!(
        (pending.as_str(), in_flight.as_str()),
        ("0", "0"),
        "case {case:?}: expected the dead-letter queue to hold nothing, it reports {pending} \
         pending and {in_flight} in flight"
    );
    let bodies = received(client, case, url).await;
    assert!(
        bodies.is_empty(),
        "case {case:?}: expected the dead-letter queue to serve nothing, it served {bodies:?}"
    );
}

/// Create the crawler a row crawls with: one Amazon S3 target over the include path of `bucket`
/// naming `queue_arn` as its `EventQueueArn` and `dlq_arn` as its `DlqEventQueueArn`, under the
/// event-mode recrawl behaviour.
async fn given_crawler_with_a_dlq(
    router: &MultiServiceRouter,
    bucket: &str,
    queue_arn: &str,
    dlq_arn: &str,
) {
    given_crawler_over(
        router,
        CRAWLER,
        json!([{
            "Path": format!("s3://{bucket}/{INCLUDE_PATH}"),
            "EventQueueArn": queue_arn,
            "DlqEventQueueArn": dlq_arn,
        }]),
        event_mode_policies(),
    )
    .await;
}

/// RULE: a body an event-mode crawl cannot read as an object-change notification is drained from
/// the event queue, adds nothing to the catalog, leaves the dead-letter queue empty and does not
/// stop the crawl — nor the crawls after it — from being carried out.
#[tokio::test]
async fn an_unreadable_event_queue_message_is_drained_and_nothing_reaches_the_dead_letter_queue() {
    for (index, row) in rows().into_iter().enumerate() {
        // One emulator per row: each row stages its own bucket, queues and catalog, so no row
        // can see what another wrote.
        let (router, engine) = emulator_with_s3_and_sqs();
        let case = row.case;
        let bucket = format!("event-mode-dlq-lake-{index}");
        let queues = sqs_client(&router);
        let (queue_url, queue_arn) = given_queue(&router, &format!("dlq-events-{index}")).await;
        let (dlq_url, dlq_arn) = given_queue(&router, &format!("dlq-dead-letters-{index}")).await;
        stage(
            &router,
            &bucket,
            &[
                (&object_key(FIRST_PARTITION), TABLE_A_DATA),
                (&other_object_key(FIRST_PARTITION), OTHER_TABLE_DATA),
            ],
        )
        .await;
        given_database(&router, DATABASE).await;
        given_crawler_with_a_dlq(&router, &bucket, &queue_arn, &dlq_arn).await;

        // The first crawl of an event-mode crawler lists its whole target.
        let first = crawl(&router, &engine, case).await;
        assert_settled_succeeded(case, &first);
        assert_partitions(&router, case, TABLE, &[FIRST_PARTITION]).await;
        assert_partitions(&router, case, OTHER_TABLE, &[FIRST_PARTITION]).await;
        assert_dlq_empty(&queues, case, &dlq_url).await;

        // The row's own messages, with the objects behind the changes among them written first.
        for message in row.queued {
            if let Queued::Change(partition) = message {
                put(
                    &router,
                    &bucket,
                    &[(object_key(partition), TABLE_A_DATA)],
                )
                .await;
            }
        }
        for message in row.queued {
            let body = match message {
                Queued::Unreadable(form) => form.body(),
                Queued::Change(partition) => {
                    notification(&bucket, &notified_key(partition), Envelope::Records)
                }
            };
            queues
                .send_message()
                .queue_url(&queue_url)
                .message_body(body)
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: the body must be queued, got {error:?}")
                });
        }

        let second = crawl(&router, &engine, case).await;
        assert_settled_succeeded(case, &second);
        let (pending, in_flight) = pending_messages(&queues, &queue_url).await;
        assert_eq!(
            (pending.as_str(), in_flight.as_str()),
            ("0", "0"),
            "case {case:?}: expected the crawl to drain the event queue, it reports {pending} \
             pending and {in_flight} in flight"
        );
        assert_partitions(&router, case, TABLE, row.partitions).await;
        // The child prefix no message named is left exactly as the first crawl left it.
        assert_partitions(&router, case, OTHER_TABLE, &[FIRST_PARTITION]).await;
        assert_dlq_empty(&queues, case, &dlq_url).await;

        // ...and the crawl AFTER it still processes a well-formed change: a body the crawl could
        // not read is gone rather than read again, so the partition this change names appears.
        put(
            &router,
            &bucket,
            &[(object_key(LATER_PARTITION), TABLE_A_DATA)],
        )
        .await;
        queues
            .send_message()
            .queue_url(&queue_url)
            .message_body(notification(
                &bucket,
                &notified_key(LATER_PARTITION),
                Envelope::Records,
            ))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the later notification must be queued, got {error:?}")
            });

        let third = crawl(&router, &engine, case).await;
        assert_settled_succeeded(case, &third);
        let mut expected: Vec<&str> = row.partitions.to_vec();
        expected.push(LATER_PARTITION);
        assert_partitions(&router, case, TABLE, &expected).await;
        let (pending, in_flight) = pending_messages(&queues, &queue_url).await;
        assert_eq!(
            (pending.as_str(), in_flight.as_str()),
            ("0", "0"),
            "case {case:?}: expected the later crawl to drain the queue too, it reports \
             {pending} pending and {in_flight} in flight"
        );
        assert_dlq_empty(&queues, case, &dlq_url).await;
    }
}

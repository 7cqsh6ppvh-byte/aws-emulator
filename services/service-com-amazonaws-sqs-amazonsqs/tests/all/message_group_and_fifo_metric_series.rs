// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the `AWS/SQS` series that are about a queue's MESSAGE GROUPS, about a
//! FIFO queue alone, and about what a queue counts for a call that moved or deleted nothing —
//! asserted where a client reads them, through CloudWatch's own `GetMetricStatistics`, with
//! both services mounted on one shared engine exactly as `core/router` assembles them.
//!
//! The RULES under test, each asserted over a table spanning what it generalises over:
//!
//! 1. The age of the oldest message of a queue is counted from the instant THAT queue took the
//!    message in, so a queue a message was MOVED into reports how long it has held it and the
//!    span it spent in the queue it came from is no part of that. The rows span the two queue
//!    types a dead-letter pair can be, because the retention of a moved message restarts only
//!    on one of them while the age restarts on both.
//! 2. A queue whose messages are organised in message groups — a FIFO queue, or a fair queue —
//!    reports how many of those groups are holding a message that is with a consumer: one
//!    group holding several in-flight messages is one group, and a queue whose sends carry no
//!    group publishes no such series. The rows span none, one and two such groups, one group
//!    holding two of them, a fair queue and a queue with no group at all.
//! 3. A FAIR queue — a standard queue whose sends carry a message group — reports how many of
//!    its groups are NOISY, taking more than an even share of the messages its consumers are
//!    working on, and how much of its available backlog is waiting in the groups that are not.
//!    The rows span a queue nothing is being worked on, one group of two taking more than its
//!    share, two groups taking an even share of it, every message being worked on, a queue
//!    whose sends carry no group, and a FIFO queue — neither of the last two reports the split.
//! 4. A FIFO send the queue's deduplication suppressed delivered no message, so it is counted
//!    as a deduplicated send and NOT as a send. The rows span one suppressed resend, two of
//!    them, a batch whose entries share a token, a queue deduplicating on the body instead of
//!    on a token, sends that are not suppressed at all (which report the zero the counter owes)
//!    and a standard queue, which has no such series.
//! 5. Every successful delete of a receipt handle the queue minted is counted, including a
//!    repeat of a delete that already succeeded — which deletes nothing and succeeds. The rows
//!    span one delete, two and three repeats of the same handle, a batch whose entries repeat
//!    one handle, and a repeat split across a single delete and a batch.
//!
//! A gauge is read as the PEAK the window carried (`Maximum`) — what a client watching a queue
//! reads — or as the smallest reading it carried (`Minimum`), which is what the calls left the
//! queue standing at; a counter is read as its total (`Sum`), the traffic the window carried. A
//! reading is taken once a minute, so every step is followed by
//! [`sample_again`](super::queue_depth_metrics::sample_again), which makes the next minute's
//! reading due through the engine seam rather than waiting for the clock.

use std::time::Duration;

use serde_json::{json, Value};
// The namespace, dimension, metric names and units under test, read from this service's own
// publication rule so the suite and the publisher cannot disagree about which series is meant.
use service_com_amazonaws_sqs_amazonsqs::state::queue_depth_metrics::{
    APPROXIMATE_AGE_OF_OLDEST_MESSAGE, APPROXIMATE_NUMBER_OF_GROUPS_WITH_INFLIGHT_MESSAGES,
    APPROXIMATE_NUMBER_OF_MESSAGES_VISIBLE_IN_QUIET_GROUPS, APPROXIMATE_NUMBER_OF_NOISY_GROUPS,
    COUNT_UNIT, NUMBER_OF_DEDUPLICATED_SENT_MESSAGES, NUMBER_OF_MESSAGES_DELETED,
    NUMBER_OF_MESSAGES_SENT, QUEUE_NAME_DIMENSION, SECONDS_UNIT,
};
use smithy_server_runtime::MultiServiceRouter;

use super::queue_depth_metrics::{
    emulator_with_cloudwatch, enqueued_earlier, lapse_in_flight, read_series, sample_again,
};
use super::support::{all_attributes, attribute_count, create_ok, fifo_attributes, messages, ok};

/// How long the message is made to have stood in the queue it was sent to before a redrive
/// moves it, and how long in the queue the move put it in afterwards.
///
/// Far enough apart that a gauge reporting the wrong span cannot be read as the right one: the
/// age of the oldest message of the dead-letter queue has to report the second alone.
const AGED_IN_SOURCE: Duration = Duration::from_secs(600);
const AGED_IN_DEAD_LETTER: Duration = Duration::from_secs(120);

/// One row of the dead-letter table: a case name, the pair of queues it creates and whether
/// they are FIFO queues (a FIFO queue's dead-letter target is a FIFO queue, and a standard
/// queue's a standard one).
struct DeadLetterRow {
    case: &'static str,
    source_name: &'static str,
    dead_letter_name: &'static str,
    fifo: bool,
}

/// The dead-letter table: the same redrive over each queue type.
///
/// The retention of a moved message restarts only where the queue that took it in ENQUEUES it,
/// so a standard dead-letter queue keeps the message's original retention while a FIFO one
/// does not — and the AGE of the oldest message restarts on both, which is what these rows
/// assert together.
fn dead_letter_rows() -> Vec<DeadLetterRow> {
    vec![
        DeadLetterRow {
            case: "a standard queue reports the age of a redriven message from the move",
            source_name: "group-age-source",
            dead_letter_name: "group-age-dead-letter",
            fifo: false,
        },
        DeadLetterRow {
            case: "a FIFO queue reports the age of a redriven message from the move",
            source_name: "group-age-source.fifo",
            dead_letter_name: "group-age-dead-letter.fifo",
            fifo: true,
        },
    ]
}

#[tokio::test]
async fn the_age_of_the_oldest_message_of_a_queue_restarts_when_a_redrive_moves_it_there() {
    for row in dead_letter_rows() {
        let (router, engine) = emulator_with_cloudwatch();
        let attributes = if row.fifo {
            fifo_attributes(&[])
        } else {
            json!({})
        };
        let dead_letter = create_ok(&router, row.dead_letter_name, &attributes).await;
        let dead_letter_arn = all_attributes(&router, &dead_letter)
            .await
            .get("QueueArn")
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "case {}: the dead-letter queue reports no QueueArn",
                    row.case
                )
            });
        // One delivery is all the source queue allows, so the delivery that is not
        // acknowledged is the last one and the message is moved instead of handed over again.
        let mut source_attributes = attributes.clone();
        source_attributes["RedrivePolicy"] = json!(json!({
            "deadLetterTargetArn": dead_letter_arn,
            "maxReceiveCount": "1",
        })
        .to_string());
        let source = create_ok(&router, row.source_name, &source_attributes).await;

        send_one(
            &router,
            &source,
            "poisoned",
            row.fifo.then_some("g"),
            row.fifo.then_some("token"),
        )
        .await;
        // The message is made to have stood in the source queue for a span the clock would
        // have taken to pass, reached through the engine seam rather than by waiting for it.
        enqueued_earlier(&engine, &source, AGED_IN_SOURCE);
        sample_again(&router, &engine).await;
        let in_source = peak(
            &router,
            APPROXIMATE_AGE_OF_OLDEST_MESSAGE,
            queue_dimensions(row.source_name),
            SECONDS_UNIT,
            row.case,
        )
        .await;
        let aged = AGED_IN_SOURCE.as_secs_f64();
        assert!(
            in_source.is_some_and(|age| age >= aged),
            "case {}: expected the source queue to report an age of at least {aged}, got \
             {in_source:?}",
            row.case
        );

        let handed = ok(
            &router,
            "ReceiveMessage",
            json!({"QueueUrl": source, "MaxNumberOfMessages": 1}),
        )
        .await;
        assert_eq!(
            messages(&handed).len(),
            1,
            "case {}: expected the one delivery to hand the message over, got {handed}",
            row.case
        );
        // The visibility timeout lapses with nobody calling, so the next poll of the source
        // finds the message eligible to be MOVED rather than handed over again.
        lapse_in_flight(&engine, &source);
        let again = ok(
            &router,
            "ReceiveMessage",
            json!({"QueueUrl": source, "MaxNumberOfMessages": 1}),
        )
        .await;
        assert!(
            messages(&again).is_empty(),
            "case {}: the source queue must hand the message over no more, got {again}",
            row.case
        );
        let moved = attribute_count(&router, &dead_letter, "ApproximateNumberOfMessages").await;
        assert_eq!(
            moved, 1,
            "case {}: expected the message to stand in the dead-letter queue, got {moved}",
            row.case
        );

        // Time passes in the dead-letter queue too, and the age it reports is that span alone.
        enqueued_earlier(&engine, &dead_letter, AGED_IN_DEAD_LETTER);
        sample_again(&router, &engine).await;
        let in_dead_letter = peak(
            &router,
            APPROXIMATE_AGE_OF_OLDEST_MESSAGE,
            queue_dimensions(row.dead_letter_name),
            SECONDS_UNIT,
            row.case,
        )
        .await;
        let held = AGED_IN_DEAD_LETTER.as_secs_f64();
        assert!(
            in_dead_letter.is_some_and(|age| age >= held && age < aged),
            "case {}: expected the dead-letter queue to report the {held} seconds since the \
             move and not the {aged} the message spent in the source queue, got \
             {in_dead_letter:?}",
            row.case
        );
    }
}

/// One row of the in-flight-groups table: a case name, the queue it creates, what each group
/// is sent, how many deliveries it then takes and of what size, and the gauge that must
/// follow — `None` for a queue that publishes no such series.
struct InflightRow {
    case: &'static str,
    name: &'static str,
    fifo: bool,
    sent: Vec<(&'static str, usize)>,
    /// One `ReceiveMessage` per entry, each asking for that many messages.
    receives: Vec<i64>,
    expected: Option<f64>,
}

/// The in-flight-groups table: the gauge counts GROUPS, so a row holding two in-flight
/// messages of one group has to report the same as a row holding one.
fn inflight_rows() -> Vec<InflightRow> {
    vec![
        InflightRow {
            case: "a FIFO queue nothing has been delivered from holds no group in flight",
            name: "inflight-none.fifo",
            fifo: true,
            sent: vec![("alpha", 1)],
            receives: Vec::new(),
            expected: Some(0.0),
        },
        InflightRow {
            case: "one delivery puts one group in flight",
            name: "inflight-one.fifo",
            fifo: true,
            sent: vec![("alpha", 1), ("beta", 1)],
            receives: vec![1],
            expected: Some(1.0),
        },
        InflightRow {
            case: "a second delivery puts the other group in flight too",
            name: "inflight-two.fifo",
            fifo: true,
            sent: vec![("alpha", 1), ("beta", 1)],
            receives: vec![1, 1],
            expected: Some(2.0),
        },
        InflightRow {
            case: "one group holding two in-flight messages is one group",
            name: "inflight-one-group-two-messages.fifo",
            fifo: true,
            sent: vec![("alpha", 2)],
            receives: vec![10],
            expected: Some(1.0),
        },
        InflightRow {
            case: "a fair queue's groups are counted the same way",
            name: "inflight-fair",
            fifo: false,
            sent: vec![("alpha", 1), ("beta", 1)],
            receives: vec![1],
            expected: Some(1.0),
        },
        InflightRow {
            case: "a queue whose sends carry no group has no groups to count",
            name: "inflight-no-group",
            fifo: false,
            sent: vec![("", 2)],
            receives: vec![1],
            expected: None,
        },
    ]
}

#[tokio::test]
async fn a_queue_with_message_groups_reports_how_many_of_them_hold_an_inflight_message() {
    for row in inflight_rows() {
        let (router, engine) = emulator_with_cloudwatch();
        let attributes = if row.fifo {
            fifo_attributes(&[])
        } else {
            json!({})
        };
        let url = create_ok(&router, row.name, &attributes).await;
        for (group, count) in &row.sent {
            for index in 0..*count {
                let token = format!("{group}-{index}");
                send_one(
                    &router,
                    &url,
                    &format!("body-{group}-{index}"),
                    (!group.is_empty()).then_some(*group),
                    row.fifo.then_some(token.as_str()),
                )
                .await;
            }
        }
        for wanted in &row.receives {
            let handed = ok(
                &router,
                "ReceiveMessage",
                json!({"QueueUrl": url, "MaxNumberOfMessages": wanted}),
            )
            .await;
            assert!(
                !messages(&handed).is_empty(),
                "case {}: expected a delivery of up to {wanted} to hand something over, got \
                 {handed}",
                row.case
            );
        }
        sample_again(&router, &engine).await;

        let reported = peak(
            &router,
            APPROXIMATE_NUMBER_OF_GROUPS_WITH_INFLIGHT_MESSAGES,
            queue_dimensions(row.name),
            COUNT_UNIT,
            row.case,
        )
        .await;
        assert_eq!(
            reported, row.expected,
            "case {}: expected the groups-in-flight gauge to report {:?}, got {reported:?}",
            row.case, row.expected
        );
    }
}

/// What one row of the deduplication table sends.
enum Sends {
    /// One `SendMessage` per entry, carrying that body and that deduplication token.
    One(Vec<(&'static str, Option<&'static str>)>),
    /// One `SendMessageBatch` whose entries carry those bodies and tokens.
    Batch(Vec<(&'static str, Option<&'static str>)>),
}

/// One row of the deduplication table: a case name, the queue it creates, what it sends, and
/// the totals the sent and deduplicated-sent counters must then report — `None` for a series
/// the queue does not publish at all.
struct DeduplicationRow {
    case: &'static str,
    name: &'static str,
    attributes: Value,
    sends: Sends,
    expected_sent: Option<f64>,
    expected_deduplicated: Option<f64>,
}

/// The deduplication table. Each row sends the same body more than once, differing in whether
/// the queue deduplicates it and how the token the queue deduplicates by is arrived at.
fn deduplication_rows() -> Vec<DeduplicationRow> {
    vec![
        DeduplicationRow {
            case: "a resend under a token the queue admitted counts as deduplicated, not sent",
            name: "dedup-resend.fifo",
            attributes: fifo_attributes(&[]),
            sends: Sends::One(vec![("payload", Some("token")), ("payload", Some("token"))]),
            expected_sent: Some(1.0),
            expected_deduplicated: Some(1.0),
        },
        DeduplicationRow {
            case: "every suppressed resend is counted",
            name: "dedup-twice.fifo",
            attributes: fifo_attributes(&[]),
            sends: Sends::One(vec![
                ("payload", Some("token")),
                ("payload", Some("token")),
                ("payload", Some("token")),
            ]),
            expected_sent: Some(1.0),
            expected_deduplicated: Some(2.0),
        },
        DeduplicationRow {
            case: "sends under tokens of their own are all sent and none deduplicated",
            name: "dedup-distinct.fifo",
            attributes: fifo_attributes(&[]),
            sends: Sends::One(vec![("one", Some("token-1")), ("two", Some("token-2"))]),
            expected_sent: Some(2.0),
            // The counter of a FIFO queue reports what each period carried, and this one
            // carried no suppressed send.
            expected_deduplicated: Some(0.0),
        },
        DeduplicationRow {
            case: "a queue deduplicating on the body suppresses the second send of one body",
            name: "dedup-content.fifo",
            attributes: fifo_attributes(&[("ContentBasedDeduplication", "true")]),
            sends: Sends::One(vec![("payload", None), ("payload", None)]),
            expected_sent: Some(1.0),
            expected_deduplicated: Some(1.0),
        },
        DeduplicationRow {
            case: "two entries of one batch sharing a token are one send and one suppression",
            name: "dedup-batch.fifo",
            attributes: fifo_attributes(&[]),
            sends: Sends::Batch(vec![("payload", Some("token")), ("payload", Some("token"))]),
            expected_sent: Some(1.0),
            expected_deduplicated: Some(1.0),
        },
        DeduplicationRow {
            case: "a standard queue deduplicates nothing and publishes no such series",
            name: "dedup-standard",
            attributes: json!({}),
            sends: Sends::One(vec![("payload", None), ("payload", None)]),
            expected_sent: Some(2.0),
            expected_deduplicated: None,
        },
    ]
}

#[tokio::test]
async fn a_send_the_deduplication_suppressed_is_counted_as_deduplicated_and_not_as_sent() {
    for row in deduplication_rows() {
        let (router, engine) = emulator_with_cloudwatch();
        let fifo = row.name.ends_with(".fifo");
        let url = create_ok(&router, row.name, &row.attributes).await;
        match &row.sends {
            Sends::One(sends) => {
                for (body, token) in sends {
                    send_one(&router, &url, body, fifo.then_some("group"), *token).await;
                }
            }
            Sends::Batch(entries) => {
                let entries: Vec<Value> = entries
                    .iter()
                    .enumerate()
                    .map(|(index, (body, token))| {
                        let mut entry = json!({"Id": format!("e{index}"), "MessageBody": *body});
                        if fifo {
                            entry["MessageGroupId"] = json!("group");
                        }
                        if let Some(token) = token {
                            entry["MessageDeduplicationId"] = json!(*token);
                        }
                        entry
                    })
                    .collect();
                let answered = ok(
                    &router,
                    "SendMessageBatch",
                    json!({"QueueUrl": url, "Entries": entries}),
                )
                .await;
                let failed = answered.get("Failed").and_then(Value::as_array);
                assert!(
                    failed.is_none_or(|entries| entries.is_empty()),
                    "case {}: expected every entry to be accepted, got {answered}",
                    row.case
                );
            }
        }
        sample_again(&router, &engine).await;

        let sent = total(
            &router,
            NUMBER_OF_MESSAGES_SENT,
            queue_dimensions(row.name),
            COUNT_UNIT,
            row.case,
        )
        .await;
        assert_eq!(
            sent, row.expected_sent,
            "case {}: expected the sent counter to total {:?}, got {sent:?}",
            row.case, row.expected_sent
        );
        let deduplicated = total(
            &router,
            NUMBER_OF_DEDUPLICATED_SENT_MESSAGES,
            queue_dimensions(row.name),
            COUNT_UNIT,
            row.case,
        )
        .await;
        assert_eq!(
            deduplicated, row.expected_deduplicated,
            "case {}: expected the deduplicated-sent counter to total {:?}, got \
             {deduplicated:?}",
            row.case, row.expected_deduplicated
        );
    }
}

/// One row of the delete table: a case name, the queue it drives, how many `DeleteMessage`
/// calls present the one handle the receive minted, how many entries of one
/// `DeleteMessageBatch` present it, and the total the deleted counter must then report.
struct DeleteRow {
    case: &'static str,
    name: &'static str,
    deletes: usize,
    batch_entries: usize,
    expected: f64,
}

/// The delete table. One message is sent and received, so every delete after the first
/// deletes nothing and still succeeds — which is what the counter counts.
fn delete_rows() -> Vec<DeleteRow> {
    vec![
        DeleteRow {
            case: "one delete is counted once",
            name: "delete-once",
            deletes: 1,
            batch_entries: 0,
            expected: 1.0,
        },
        DeleteRow {
            case: "the same handle deleted twice is counted twice",
            name: "delete-twice",
            deletes: 2,
            batch_entries: 0,
            expected: 2.0,
        },
        DeleteRow {
            case: "the same handle deleted three times is counted three times",
            name: "delete-thrice",
            deletes: 3,
            batch_entries: 0,
            expected: 3.0,
        },
        DeleteRow {
            case: "two entries of one batch naming the same handle are counted twice",
            name: "delete-batch",
            deletes: 0,
            batch_entries: 2,
            expected: 2.0,
        },
        DeleteRow {
            case: "a batch entry repeating a delete that already succeeded is counted too",
            name: "delete-then-batch",
            deletes: 1,
            batch_entries: 1,
            expected: 2.0,
        },
    ]
}

#[tokio::test]
async fn every_successful_delete_is_counted_including_a_repeat_of_the_same_handle() {
    for row in delete_rows() {
        let (router, engine) = emulator_with_cloudwatch();
        let url = create_ok(&router, row.name, &json!({})).await;
        send_one(&router, &url, "payload", None, None).await;
        let handed = ok(
            &router,
            "ReceiveMessage",
            json!({"QueueUrl": url, "MaxNumberOfMessages": 1}),
        )
        .await;
        let delivered = messages(&handed);
        let receipt = delivered
            .first()
            .and_then(|message| message["ReceiptHandle"].as_str())
            .unwrap_or_else(|| panic!("case {}: no ReceiptHandle in {handed}", row.case))
            .to_string();

        for _ in 0..row.deletes {
            // Each call succeeds, whether it is the delete that removed the message or a
            // repeat of it: "the request succeeds, but the message might not be deleted".
            ok(
                &router,
                "DeleteMessage",
                json!({"QueueUrl": url, "ReceiptHandle": receipt}),
            )
            .await;
        }
        if row.batch_entries > 0 {
            let entries: Vec<Value> = (0..row.batch_entries)
                .map(|index| json!({"Id": format!("e{index}"), "ReceiptHandle": receipt}))
                .collect();
            let answered = ok(
                &router,
                "DeleteMessageBatch",
                json!({"QueueUrl": url, "Entries": entries}),
            )
            .await;
            let succeeded = answered
                .get("Successful")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            assert_eq!(
                succeeded, row.batch_entries,
                "case {}: expected every entry of the batch to succeed, got {answered}",
                row.case
            );
        }
        sample_again(&router, &engine).await;

        let deleted = total(
            &router,
            NUMBER_OF_MESSAGES_DELETED,
            queue_dimensions(row.name),
            COUNT_UNIT,
            row.case,
        )
        .await;
        assert_eq!(
            deleted,
            Some(row.expected),
            "case {}: expected the deleted counter to total {}, got {deleted:?}",
            row.case,
            row.expected
        );
    }
}

/// One row of the fairness table: a case name, the queue it creates, the message groups its
/// sends carry IN ORDER, how many messages are then taken from the queue, and the pair of
/// gauges that must follow — `None` for a queue that publishes no such series.
struct QuietRow {
    case: &'static str,
    name: &'static str,
    fifo: bool,
    /// One entry per message, in the order it is sent, naming the `MessageGroupId` that send
    /// carries — or the empty group id for a send that carries none.
    sent: Vec<&'static str>,
    /// One `ReceiveMessage` per entry, each asking for that many messages.
    receives: Vec<i64>,
    /// `(noisy groups, messages visible in the quiet groups)`, or `None` where the queue
    /// publishes no such series at all.
    expected: Option<(f64, f64)>,
}

/// The fairness table. Each row leaves a different share of what the queue's consumers are
/// working on in one group, which is what decides whether that group is taking more than its
/// share of them — and therefore how much of the backlog is waiting behind it.
fn quiet_rows() -> Vec<QuietRow> {
    vec![
        QuietRow {
            case: "nothing is being worked on, so no group is noisy and the whole backlog is \
                   waiting in quiet groups",
            name: "quiet-idle",
            fifo: false,
            sent: vec!["tenant-a", "tenant-b", "tenant-c"],
            receives: Vec::new(),
            expected: Some((0.0, 3.0)),
        },
        QuietRow {
            case: "the group holding the one message being worked on is taking more than its \
                   share, so it is noisy and what it still holds is not waiting behind anything",
            name: "quiet-one-busy",
            fifo: false,
            // Both of one tenant's messages are sent first, so the delivery below takes one of
            // THAT tenant's.
            sent: vec!["tenant-a", "tenant-a", "tenant-b", "tenant-b"],
            receives: vec![1],
            expected: Some((1.0, 2.0)),
        },
        QuietRow {
            case: "two groups holding one in-flight message each take an even share, so \
                   neither is noisy",
            name: "quiet-even-share",
            fifo: false,
            // Interleaved, so one delivery of two messages takes one of each tenant's.
            sent: vec!["tenant-a", "tenant-b", "tenant-a", "tenant-b"],
            receives: vec![2],
            expected: Some((0.0, 2.0)),
        },
        QuietRow {
            case: "a queue whose every message is being worked on has nothing left waiting",
            name: "quiet-all-busy",
            fifo: false,
            sent: vec!["tenant-a", "tenant-b"],
            receives: vec![10],
            expected: Some((0.0, 0.0)),
        },
        QuietRow {
            case: "a queue whose sends carry no group has no groups to split",
            name: "quiet-no-group",
            fifo: false,
            sent: vec!["", ""],
            receives: Vec::new(),
            expected: None,
        },
        QuietRow {
            case: "a FIFO queue hands a group's messages over one at a time, so it reports no \
                   such split",
            name: "quiet-fifo.fifo",
            fifo: true,
            sent: vec!["tenant-a", "tenant-b"],
            receives: Vec::new(),
            expected: None,
        },
    ]
}

#[tokio::test]
async fn a_fair_queue_reports_its_noisy_groups_and_what_waits_in_the_quiet_ones() {
    for row in quiet_rows() {
        let (router, engine) = emulator_with_cloudwatch();
        let attributes = if row.fifo {
            fifo_attributes(&[])
        } else {
            json!({})
        };
        let url = create_ok(&router, row.name, &attributes).await;
        for (index, group) in row.sent.iter().enumerate() {
            let token = format!("{group}-{index}");
            send_one(
                &router,
                &url,
                &format!("body-{group}-{index}"),
                (!group.is_empty()).then_some(*group),
                row.fifo.then_some(token.as_str()),
            )
            .await;
        }
        for wanted in &row.receives {
            let handed = ok(
                &router,
                "ReceiveMessage",
                json!({"QueueUrl": url, "MaxNumberOfMessages": wanted}),
            )
            .await;
            assert!(
                !messages(&handed).is_empty(),
                "case {}: expected a delivery of up to {wanted} to hand something over, got \
                 {handed}",
                row.case
            );
        }
        sample_again(&router, &engine).await;

        // Both gauges of the split, read as the smallest reading the window carries: the one
        // the calls above left the queue standing at.
        for (metric, expected) in [
            (
                APPROXIMATE_NUMBER_OF_NOISY_GROUPS,
                row.expected.map(|(noisy, _)| noisy),
            ),
            (
                APPROXIMATE_NUMBER_OF_MESSAGES_VISIBLE_IN_QUIET_GROUPS,
                row.expected.map(|(_, waiting)| waiting),
            ),
        ] {
            let reported = trough(
                &router,
                metric,
                queue_dimensions(row.name),
                COUNT_UNIT,
                row.case,
            )
            .await;
            assert_eq!(
                reported, expected,
                "case {}: expected {metric} to report {expected:?}, got {reported:?}",
                row.case
            );
        }
    }
}

/// One `SendMessage` to the queue at `url`, carrying the group and the deduplication token the
/// case names.
async fn send_one(
    router: &MultiServiceRouter,
    url: &str,
    body: &str,
    group: Option<&str>,
    token: Option<&str>,
) {
    let mut request = json!({"QueueUrl": url, "MessageBody": body});
    if let Some(group) = group {
        request["MessageGroupId"] = json!(group);
    }
    if let Some(token) = token {
        request["MessageDeduplicationId"] = json!(token);
    }
    ok(router, "SendMessage", request).await;
}

/// The dimensions that select the series of the queue called `queue` itself.
fn queue_dimensions(queue: &str) -> Value {
    json!([{"Name": QUEUE_NAME_DIMENSION, "Value": queue}])
}

/// The largest value `metric` reported for `dimensions` across the window, or `None` when the
/// series holds no datapoint at all. Every datapoint it does hold has to carry `unit`.
async fn peak(
    router: &MultiServiceRouter,
    metric: &str,
    dimensions: Value,
    unit: &str,
    case: &str,
) -> Option<f64> {
    let points = datapoints(router, metric, dimensions, unit, case).await;
    points
        .iter()
        .filter_map(|point| point.get("Maximum").and_then(Value::as_f64))
        .reduce(f64::max)
}

/// The smallest value `metric` reported for `dimensions` across the window, or `None` when the
/// series holds no datapoint at all: what tells a reading that FELL BACK to nothing from one
/// that never moved. Every datapoint it does hold has to carry `unit`.
async fn trough(
    router: &MultiServiceRouter,
    metric: &str,
    dimensions: Value,
    unit: &str,
    case: &str,
) -> Option<f64> {
    let points = datapoints(router, metric, dimensions, unit, case).await;
    points
        .iter()
        .filter_map(|point| point.get("Minimum").and_then(Value::as_f64))
        .reduce(f64::min)
}

/// What `metric` totals for `dimensions` across the window, or `None` when the series holds no
/// datapoint: the traffic the window carried.
async fn total(
    router: &MultiServiceRouter,
    metric: &str,
    dimensions: Value,
    unit: &str,
    case: &str,
) -> Option<f64> {
    let points = datapoints(router, metric, dimensions, unit, case).await;
    if points.is_empty() {
        return None;
    }
    Some(
        points
            .iter()
            .filter_map(|point| point.get("Sum").and_then(Value::as_f64))
            .sum(),
    )
}

/// Every datapoint `metric` holds for `dimensions`, each asserted to carry `unit`.
async fn datapoints(
    router: &MultiServiceRouter,
    metric: &str,
    dimensions: Value,
    unit: &str,
    case: &str,
) -> Vec<Value> {
    let points = read_series(router, metric, dimensions).await;
    for point in &points {
        assert_eq!(
            point.get("Unit").and_then(Value::as_str),
            Some(unit),
            "case {case}: expected every {metric} datapoint in {unit}, got {point}"
        );
    }
    points
}


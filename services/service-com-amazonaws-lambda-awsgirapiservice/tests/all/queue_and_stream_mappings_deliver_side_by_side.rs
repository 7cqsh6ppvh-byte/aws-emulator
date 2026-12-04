// SPDX-License-Identifier: CC0-1.0

//! What TWO event source mappings of DIFFERENT source kinds do on ONE endpoint at the same
//! time: a mapping on an Amazon DynamoDB table's stream and a mapping on an Amazon SQS queue,
//! each with a function of its own, both reporting `Enabled` while the other one polls.
//!
//! RULE: an event source mapping is the consumer of ITS OWN event source — "Lambda reads items
//! from the event source and invokes the function" (`CreateEventSourceMapping`), and `Enabled`
//! is "when true, the event source mapping is active" — so each `Enabled` mapping of an
//! endpoint reads the source its own `EventSourceArn` names, hands what it reads to its own
//! function (subject to its own `FilterCriteria`, "an object that defines the filter criteria
//! that determine whether Lambda should process an event") and takes nothing out of any other
//! mapping's source: neither kind of source waits on the other kind being read, and a source
//! holding nothing leaves its mapping polling with nothing delivered while the other mapping
//! delivers everything its own source holds.
//!
//! The suites beside this one each drive ONE kind of source — the stream suites
//! ([`crate::dynamodb_stream_event_source_delivery`],
//! [`crate::dynamodb_stream_event_source_filter_criteria`] and the long-polling consumer over
//! them) and the queue suites ([`crate::event_source_mapping_sqs_delivery`] and
//! [`crate::event_source_mapping_independent_pollers`], which pins two QUEUE mappings not
//! waiting on each other). What is reached only here is the two KINDS of poller running
//! side by side on one store: both deliver their own records, and neither consumes the other's
//! source.
//!
//! Every verdict is read off what a HANDLER forwarded, so a record that reached no invocation
//! cannot appear: the stream consumer forwards the change's name and the changed item's key,
//! the queue consumer forwards each message's body, and each forwards to a sink queue of its
//! own. The stream row whose withheld record is written BEFORE a delivered one settles its
//! absence by ORDER — a shard is read in order, so once the later record's message is on the
//! sink the withheld one has been read past — and every row drains both sinks again afterwards,
//! where a duplicate or a leaked record would be waiting.
//!
//! The rows differ along what the rule generalises over: whether both sources are already
//! holding their records when the two mappings are created or get them once both report
//! `Enabled`, whether the stream mapping carries `FilterCriteria` at all, how many records and
//! messages each source holds, and whether one of the two sources holds nothing.
//!
//! Every wait is on a CONDITION with a generous deadline, so a loaded host delays a row instead
//! of deciding it.

use std::time::Instant;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::dynamodb_stream_event_source_delivery::{
    given_table, write_item, Write, BUDGET, LOOK_AGAIN, NEW_AND_OLD_IMAGES, RESULT_OK,
};
use crate::dynamodb_stream_event_source_filter_criteria::{
    emulator, given_function, given_mapping, marker, INSERT, MODIFY, SEND_MESSAGE, STATE_ENABLED,
};
use crate::dynamodb_stream_filtered_mapping_long_polling_consumer::{
    awaited_markers, polled_markers,
};
use crate::event_source_mapping_role_access::{allow, given_role, DYNAMODB_READS, QUEUE_READS};
use crate::event_source_mappings::{
    create_queue, create_running_function_as, get_mapping, given_enabled_mapping, queue_held,
    reports_no_attempt, send_message, taken_bodies, FORWARDING_HANDLER, RESULTS_QUEUE_URL,
};

/// The two items the rows write to the table, named for the order they are written in.
const FIRST_ITEM: &str = "row-0";
/// See [`FIRST_ITEM`].
const SECOND_ITEM: &str = "row-1";

/// How many messages one batch of the queue mapping holds, which is the shape a client wires a
/// per-message consumer in.
const BATCH_SIZE: i64 = 1;

/// How long the queue consumer is given for one run, as its function's own `Timeout`: a queue
/// maps onto a function only while the queue's `VisibilityTimeout` outlasts that `Timeout`, and
/// the default visibility of the queues below is 30 seconds.
const QUEUE_CONSUMER_TIMEOUT: i64 = 10;

/// One row: what each source holds, when it gets it, and what each consumer must be handed.
struct Row {
    case: &'static str,
    /// A short name for the resources this row makes, since a role name is bounded at 64
    /// characters and the case above is prose.
    id: &'static str,
    /// Whether both sources are already holding their records when the two mappings are
    /// created — the backlog shape — or get them once both report `Enabled`.
    backlog_first: bool,
    /// The stream mapping's `FilterCriteria.Filters[].Pattern` values; empty for a mapping
    /// carrying no criteria at all.
    patterns: &'static [&'static str],
    /// The key and the change of each write made to the table, in order.
    writes: &'static [(&'static str, Write)],
    /// The stream records the stream consumer must be handed, as `(eventName, key)`; the LAST
    /// of them is produced by a write made after every withheld one.
    delivered: &'static [(&'static str, &'static str)],
    /// The stream records no invocation may be handed, as `(eventName, key)`.
    withheld: &'static [(&'static str, &'static str)],
    /// The bodies sent to the source queue, every one of which the queue consumer must be
    /// handed.
    messages: &'static [&'static str],
    /// What the STREAM mapping must report as its `LastProcessingResult`; `None` for a row
    /// whose stream holds no record, so no attempt of it was ever decided.
    stream_result: Option<&'static str>,
}

/// The rows, spanning what the rule generalises over (see this file's own docs).
fn rows() -> Vec<Row> {
    vec![
        // The shape a client wires change-data-capture and a queue consumer in: both sources
        // already hold their records when the mappings are made, and the stream mapping is
        // filtered to inserts, so one record of the backlog is withheld while the insert
        // written behind it is still delivered.
        Row {
            case: "a backlog on both sources, with the stream mapping filtered to inserts",
            id: "backlog-filtered",
            backlog_first: true,
            patterns: &[r#"{"eventName":["INSERT"]}"#],
            writes: &[
                (FIRST_ITEM, Write::Insert),
                (FIRST_ITEM, Write::Update),
                (SECOND_ITEM, Write::Insert),
            ],
            delivered: &[(INSERT, FIRST_ITEM), (INSERT, SECOND_ITEM)],
            withheld: &[(MODIFY, FIRST_ITEM)],
            messages: &["intake-one", "intake-two"],
            stream_result: Some(RESULT_OK),
        },
        // The records arrive once both mappings are already polling, and the stream mapping
        // carries no criteria, so every change it reads is handed over.
        Row {
            case: "records arriving while both mappings poll, with no criteria at all",
            id: "live-unfiltered",
            backlog_first: false,
            patterns: &[],
            writes: &[(FIRST_ITEM, Write::Insert), (FIRST_ITEM, Write::Update)],
            delivered: &[(INSERT, FIRST_ITEM), (MODIFY, FIRST_ITEM)],
            withheld: &[],
            messages: &["live-intake"],
            stream_result: Some(RESULT_OK),
        },
        // Only the QUEUE holds anything: the stream mapping polls a stream with no record in
        // it, which is no part of what the queue's message waits for.
        Row {
            case: "the queue holding the only records while the stream holds none",
            id: "queue-alone",
            backlog_first: true,
            patterns: &[],
            writes: &[],
            delivered: &[],
            withheld: &[],
            messages: &["queue-only-intake"],
            stream_result: None,
        },
    ]
}

/// RULE: each `Enabled` mapping reads its OWN event source and invokes its own function, so a
/// stream mapping and a queue mapping on one endpoint each deliver every record of their own
/// source and take nothing out of the other's.
#[tokio::test]
async fn a_stream_mapping_and_a_queue_mapping_each_deliver_their_own_source() {
    for row in rows() {
        let case = row.case;
        let id = row.id;
        let router = emulator();
        let table = format!("pair-source-{id}");
        let (source_url, source_arn) =
            create_queue(&router, case, &format!("pair-intake-{id}"), &json!({})).await;
        let (stream_sink_url, stream_sink_arn) =
            create_queue(&router, case, &format!("pair-stream-sink-{id}"), &json!({})).await;
        let (queue_sink_url, queue_sink_arn) =
            create_queue(&router, case, &format!("pair-queue-sink-{id}"), &json!({})).await;
        let stream_arn = given_table(&router, case, &table, Some(NEW_AND_OLD_IMAGES)).await;
        // The least-privilege role a client writes for this wiring, held by both consumers:
        // the reads consuming a table's stream takes, on that stream; the calls consuming a
        // queue takes, on that queue; and the one write each handler makes, on its own sink.
        let role_arn = given_role(
            &router,
            case,
            &format!("pair-role-{id}"),
            Some(json!([
                allow("dynamodb", &DYNAMODB_READS, &stream_arn),
                allow("sqs", &QUEUE_READS, &source_arn),
                allow("sqs", &SEND_MESSAGE, &stream_sink_arn),
                allow("sqs", &SEND_MESSAGE, &queue_sink_arn),
            ])),
        )
        .await;
        let stream_consumer = format!("pair-stream-fn-{id}");
        let queue_consumer = format!("pair-queue-fn-{id}");
        given_function(&router, case, &stream_consumer, &role_arn, &stream_sink_url).await;
        create_running_function_as(
            &router,
            case,
            &queue_consumer,
            &role_arn,
            FORWARDING_HANDLER,
            QUEUE_CONSUMER_TIMEOUT,
            &json!({ RESULTS_QUEUE_URL: queue_sink_url }),
        )
        .await;

        if row.backlog_first {
            fill_the_sources(&router, &row, &table, &source_url).await;
        }
        let stream_uuid =
            given_mapping(&router, case, &stream_consumer, &stream_arn, row.patterns).await;
        let queue_uuid = given_enabled_mapping(
            &router,
            case,
            &json!({
                "FunctionName": queue_consumer,
                "EventSourceArn": source_arn,
                "BatchSize": BATCH_SIZE,
                "Enabled": true,
            }),
        )
        .await;
        if !row.backlog_first {
            fill_the_sources(&router, &row, &table, &source_url).await;
        }

        // What the STREAM mapping delivered: exactly the records its criteria admit, read off
        // the sink its own handler forwards to.
        let expected_markers: Vec<String> = row
            .delivered
            .iter()
            .map(|(event_name, key)| marker(event_name, key))
            .collect();
        let mut seen_markers = awaited_markers(&router, case, &stream_sink_url, &expected_markers)
            .await;
        for (event_name, key) in row.withheld {
            let withheld = marker(event_name, key);
            assert!(
                !seen_markers.contains(&withheld),
                "case {case:?}: the criteria {:?} match no {withheld} record, so no invocation \
                 may be handed it, but the stream consumer forwarded {seen_markers:?}",
                row.patterns
            );
        }
        seen_markers.sort();
        let mut wanted_markers = expected_markers.clone();
        wanted_markers.sort();
        assert_eq!(
            seen_markers, wanted_markers,
            "case {case:?}: expected the stream consumer to be handed exactly \
             {wanted_markers:?}, it forwarded {seen_markers:?}"
        );

        // And what the QUEUE mapping delivered: every message sent to its own source, once
        // each, read off its own sink.
        let mut seen_bodies = awaited_bodies(&router, case, &queue_sink_url, row.messages).await;
        seen_bodies.sort();
        let mut wanted_bodies: Vec<String> =
            row.messages.iter().map(|body| (*body).to_string()).collect();
        wanted_bodies.sort();
        assert_eq!(
            seen_bodies, wanted_bodies,
            "case {case:?}: expected the queue consumer to be handed exactly {wanted_bodies:?}, \
             it forwarded {seen_bodies:?}"
        );
        // The batch each delivery processed is deleted from the source queue, so the queue the
        // queue mapping consumed is empty — and nothing else took those messages out of it.
        awaited_drain(&router, case, &source_url).await;

        // Neither sink holds anything more: a second delivery of a record either consumer was
        // handed, or a leak of one the criteria withheld, would be waiting on one of them.
        let leaked_markers = polled_markers(&router, case, &stream_sink_url).await;
        assert!(
            leaked_markers.is_empty(),
            "case {case:?}: every record of the stream has been read past, so nothing more may \
             reach the stream consumer, but it went on forwarding {leaked_markers:?}"
        );
        let leaked_bodies = taken_bodies(&router, case, &queue_sink_url).await;
        assert!(
            leaked_bodies.is_empty(),
            "case {case:?}: every message of the queue has been deleted, so nothing more may \
             reach the queue consumer, but it went on forwarding {leaked_bodies:?}"
        );

        // Both mappings are still the ones a client reads back: each polls its own source and
        // reports what its own last attempt came to.
        let stream_reading = get_mapping(&router, &stream_uuid).await;
        assert_eq!(
            stream_reading.string("State").as_deref(),
            Some(STATE_ENABLED),
            "case {case:?}: expected the stream mapping to report {STATE_ENABLED}, got {}",
            stream_reading.text()
        );
        match row.stream_result {
            Some(result) => assert_eq!(
                stream_reading.string("LastProcessingResult").as_deref(),
                Some(result),
                "case {case:?}: expected the stream mapping to report {result} for the batches \
                 it moved, got {}",
                stream_reading.text()
            ),
            None => assert!(
                reports_no_attempt(&stream_reading),
                "case {case:?}: the stream holds no record, so no attempt of the stream mapping \
                 was decided, got {}",
                stream_reading.text()
            ),
        }
        let queue_reading = get_mapping(&router, &queue_uuid).await;
        assert_eq!(
            queue_reading.string("State").as_deref(),
            Some(STATE_ENABLED),
            "case {case:?}: expected the queue mapping to report {STATE_ENABLED}, got {}",
            queue_reading.text()
        );
        assert_eq!(
            queue_reading.string("LastProcessingResult").as_deref(),
            Some(RESULT_OK),
            "case {case:?}: expected the queue mapping to report {RESULT_OK} for the batches it \
             moved, got {}",
            queue_reading.text()
        );
    }
}

/// Put the row's records in BOTH sources: the writes it makes to the table, in order, and the
/// messages it sends to the source queue.
async fn fill_the_sources(
    router: &MultiServiceRouter,
    row: &Row,
    table: &str,
    source_url: &str,
) {
    for (key, write) in row.writes {
        write_item(router, row.case, table, key, *write).await;
    }
    for body in row.messages {
        send_message(router, row.case, source_url, body, None).await;
    }
}

/// Wait until every body of `expected` has arrived on the sink `url` addresses, answering every
/// body seen.
///
/// The deadline is GENEROUS and bounds nothing a row is about: a delivery is given room, so a
/// loaded host cannot turn a slow one into a verdict.
async fn awaited_bodies(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    expected: &[&str],
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(taken_bodies(router, case, url).await);
        if expected
            .iter()
            .all(|body| seen.iter().any(|forwarded| forwarded == body))
        {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the queue consumer to be handed {expected:?}, it forwarded \
             {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until the queue `url` addresses holds no message at all — waiting, in flight or delayed
/// — which is what a mapping that processed every batch it took leaves behind.
async fn awaited_drain(router: &MultiServiceRouter, case: &str, url: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = queue_held(router, case, url).await;
        if held == 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: every message the mapping processed is deleted from its source, but \
             the queue still holds {held}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

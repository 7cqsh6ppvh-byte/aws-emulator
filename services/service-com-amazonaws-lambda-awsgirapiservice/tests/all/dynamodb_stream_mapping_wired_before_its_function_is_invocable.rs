// SPDX-License-Identifier: CC0-1.0

//! What a mapping on a DynamoDB table's STREAM delivers when it was wired BEFORE its function
//! could be invoked — the order a client wires one in when it does not wait for the function to
//! settle.
//!
//! RULE: "Lambda reads items from the event source and invokes the function"
//! (`CreateEventSourceMapping`), and a function is invocable only once its own `State` reports
//! `Active` — "Pending. The function is being created" (`State`) — so a mapping whose function
//! has not got there yet reads nothing YET and keeps looking: it still settles into the `State`
//! its `Enabled` setting asks for, and once the function is invocable it reads its source from
//! its `StartingPosition`, so the backlog written before either resource settled is handed over
//! and the mapping's `FilterCriteria` decide which of it reaches the handler. Nothing the
//! client does or does not wait for changes which records are delivered.
//!
//! [`crate::dynamodb_stream_event_source_filter_criteria`] spans WHICH records such criteria
//! admit and [`crate::dynamodb_stream_filtered_mapping_long_polling_consumer`] spans what a
//! waiting consumer of the handler's forwards receives; both wire the mapping only once the
//! function reports `Active`. What is added here is the other ORDER: the mapping is created in
//! the same breath as the function, while that function is still settling, which is what a
//! client that polls only the MAPPING to `Enabled` does — and a poller that gave up on the one
//! pass it made before the function was invocable would deliver nothing at all for such a
//! wiring while still reporting `Enabled`.
//!
//! Every verdict is read off what the HANDLER forwarded, through the queue it forwards to, so a
//! record that reached no invocation cannot appear. Each row's last delivered record is written
//! AFTER the record it expects withheld, and a shard is read in order — so once that record's
//! message is on the queue the withheld one has been read past, and its absence is a verdict
//! rather than a race.
//!
//! The rows differ along what the rule generalises over: how far the function's own settling had
//! got when the mapping was created (created in the same breath as the function, and waited out
//! to `Active` first), and what the criteria admit of the backlog (one change of it, every
//! record of it).

use serde_json::json;

use crate::dynamodb_stream_event_source_delivery::{
    given_table, write_item, Write, NEW_AND_OLD_IMAGES, RESULT_OK,
};
use crate::dynamodb_stream_event_source_filter_criteria::{
    create_function, emulator, given_function, given_mapping, marker, INSERT, MODIFY,
    SEND_MESSAGE, STATE_ENABLED,
};
use crate::dynamodb_stream_filtered_mapping_long_polling_consumer::{
    awaited_markers, polled_markers,
};
use crate::event_source_mapping_role_access::{allow, given_role, DYNAMODB_READS};
use crate::event_source_mappings::{create_queue, get_mapping};

/// The items every row writes to, named for the order they are written in: the first is written
/// and then changed, and the second is written behind that change.
const FIRST_ITEM: &str = "row-1";
/// See [`FIRST_ITEM`].
const SECOND_ITEM: &str = "row-2";

/// One row: when the mapping is created relative to its function's own settling, the patterns it
/// filters with, and which of the backlog's records the handler must and must not be handed.
struct Row {
    case: &'static str,
    /// A short name for the resources this row makes, since a role name is bounded at 64
    /// characters and the case above is prose.
    id: &'static str,
    /// Whether the function is waited out to `Active` BEFORE the mapping is created.
    function_active_first: bool,
    /// The `FilterCriteria.Filters[].Pattern` values, in order; none for a mapping carrying no
    /// criteria.
    patterns: Vec<String>,
    /// The records the handler must be handed exactly once each, as `(eventName, key)`.
    delivered: &'static [(&'static str, &'static str)],
    /// The records no invocation may be handed, as `(eventName, key)`.
    withheld: &'static [(&'static str, &'static str)],
}

/// The writes every row makes to its table, all of them BEFORE the mapping exists: one item
/// written and then changed, and a second item written behind that change.
const WRITES: &[(&str, Write)] = &[
    (FIRST_ITEM, Write::Insert),
    (FIRST_ITEM, Write::Overwrite),
    (SECOND_ITEM, Write::Insert),
];

/// The rows, spanning what the rule generalises over (see this file's own docs).
fn rows() -> Vec<Row> {
    vec![
        // The recorded wiring's own order: the mapping is created straight after the function,
        // so the first pass the poller makes finds a function it cannot invoke.
        Row {
            case: "wired-while-the-function-is-still-settling",
            id: "settling",
            function_active_first: false,
            patterns: vec![format!(r#"{{"eventName":["{INSERT}"]}}"#)],
            delivered: &[(INSERT, FIRST_ITEM), (INSERT, SECOND_ITEM)],
            withheld: &[(MODIFY, FIRST_ITEM)],
        },
        // The same order with no criteria at all: a mapping that determines nothing admits the
        // whole backlog, so the change in the middle of it is delivered too.
        Row {
            case: "wired-while-the-function-is-still-settling-with-no-criteria",
            id: "settling-all",
            function_active_first: false,
            patterns: Vec::new(),
            delivered: &[
                (INSERT, FIRST_ITEM),
                (MODIFY, FIRST_ITEM),
                (INSERT, SECOND_ITEM),
            ],
            withheld: &[],
        },
        // The control: the same wiring with the function waited out to `Active` first, which is
        // what makes the rows above a statement about the ORDER and not about the criteria.
        Row {
            case: "wired-once-the-function-reports-active",
            id: "active",
            function_active_first: true,
            patterns: vec![format!(r#"{{"eventName":["{INSERT}"]}}"#)],
            delivered: &[(INSERT, FIRST_ITEM), (INSERT, SECOND_ITEM)],
            withheld: &[(MODIFY, FIRST_ITEM)],
        },
    ]
}

/// RULE: a mapping wired on a DynamoDB table's stream before its function is invocable settles
/// into `Enabled` all the same and, once the function is invocable, hands that function exactly
/// the records of the backlog its `FilterCriteria` admit.
#[tokio::test]
async fn a_mapping_wired_before_its_function_is_invocable_still_delivers_its_backlog() {
    for row in rows() {
        let case = row.case;
        let id = row.id;
        let router = emulator();
        let table = format!("early-source-{id}");
        let function = format!("early-consumer-{id}");
        let (queue_url, queue_arn) =
            create_queue(&router, case, &format!("early-sink-{id}"), &json!({})).await;
        let stream_arn = given_table(&router, case, &table, Some(NEW_AND_OLD_IMAGES)).await;
        // The least-privilege role this wiring needs: the reads consuming a table's stream
        // takes, on that stream, and the one write the handler makes.
        let role_arn = given_role(
            &router,
            case,
            &format!("early-role-{id}"),
            Some(json!([
                allow("dynamodb", &DYNAMODB_READS, &stream_arn),
                allow("sqs", &SEND_MESSAGE, &queue_arn),
            ])),
        )
        .await;
        if row.function_active_first {
            given_function(&router, case, &function, &role_arn, &queue_url).await;
        } else {
            create_function(&router, case, &function, &role_arn, &queue_url).await;
        }

        // Every write is made before the mapping exists, so what a mapping reading from the
        // oldest retained record reads is the whole backlog.
        for (key, write) in WRITES {
            write_item(&router, case, &table, key, *write).await;
        }
        let patterns: Vec<&str> = row.patterns.iter().map(String::as_str).collect();
        // The mapping settles into `Enabled` whatever its function's own state is: that is the
        // only thing a client following this order waits for.
        let uuid = given_mapping(&router, case, &function, &stream_arn, &patterns).await;

        let mut expected: Vec<String> = row
            .delivered
            .iter()
            .map(|(event_name, key)| marker(event_name, key))
            .collect();
        let mut seen = awaited_markers(&router, case, &queue_url, &expected).await;
        // What the queue holds AFTER those arrived, over one more whole wait: every record of
        // the stream has been read past by then, so a leak of a withheld record or a second
        // delivery of an admitted one is waiting here and is part of the verdict rather than a
        // race with it.
        seen.extend(polled_markers(&router, case, &queue_url).await);
        for (event_name, key) in row.withheld {
            let withheld = marker(event_name, key);
            assert!(
                !seen.contains(&withheld),
                "case {case:?}: the criteria {patterns:?} match no {withheld} record, so no \
                 invocation may be handed it, but the handler forwarded {seen:?}"
            );
        }
        // Exactly one message per admitted record: anything else would be a record the criteria
        // rejected or a second delivery of one they admitted.
        seen.sort();
        expected.sort();
        assert_eq!(
            seen, expected,
            "case {case:?}: expected exactly the records {expected:?} to be forwarded, got \
             {seen:?}"
        );

        // The mapping that made those deliveries reports what a client reads back: it polls its
        // source, and the batches it moved are what its last attempt came to.
        let read = get_mapping(&router, &uuid).await;
        assert_eq!(
            read.string("State").as_deref(),
            Some(STATE_ENABLED),
            "case {case:?}: expected the mapping to report {STATE_ENABLED}, got {}",
            read.text()
        );
        assert_eq!(
            read.string("LastProcessingResult").as_deref(),
            Some(RESULT_OK),
            "case {case:?}: expected the mapping to report {RESULT_OK} for the batches it moved, \
             got {}",
            read.text()
        );
    }
}

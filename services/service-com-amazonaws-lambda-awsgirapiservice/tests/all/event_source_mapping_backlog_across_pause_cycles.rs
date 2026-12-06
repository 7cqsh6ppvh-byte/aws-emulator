// SPDX-License-Identifier: CC0-1.0

//! `Enabled` as a REPEATABLE gate on an Amazon SQS event source mapping, and what the mapping
//! does with the BACKLOG that accumulated on its queue while the gate was shut.
//!
//! The RULE pinned here, one level above any single pause: **`Enabled` is "when true, the event
//! source mapping is active. When false, Lambda pauses polling and invocation"
//! (`UpdateEventSourceMapping$Enabled`, which `CreateEventSourceMapping` carries too), and it
//! is a setting rather than a one-shot — so for EVERY pause of one mapping, a poll made while
//! it reports `Disabled` takes nothing out of its source queue (every message sent meanwhile
//! stays WAITING there, in flight nowhere, with nothing invoked for it), and the polls made
//! after it reports `Enabled` again hand the WHOLE accumulated backlog to its function, each
//! message exactly once — however many batches of at most `BatchSize` ("the maximum number of
//! records in each batch that Lambda pulls from your stream or queue") that backlog takes —
//! leaving the source queue drained.**
//!
//! Why it matters to a client: pausing a consumer is a control used during a deploy, an
//! incident or poison-message triage, and it is used more than once over a mapping's life. A
//! gate that shut once and then leaked, or one that re-opened without picking up what it had
//! withheld, would lose or duplicate exactly the messages the pause was meant to protect.
//!
//! The rows differ along what the rule generalises over: how many messages are waiting when the
//! gate opens again RELATIVE to one batch (a backlog of two under batches of one, and one of
//! five under batches of three, which no single batch can hold and whose last batch is partial),
//! and how many times the same mapping is taken through the cycle (twice, and once).
//!
//! The polls are this suite's OWN ([`crate::event_source_mappings::DrivenPolling`]): the pass
//! is made when the suite says so and answers once the batch it took has been handed to the
//! function, so the absence leg is the statement "a pass made while it is paused took nothing"
//! rather than a window of waiting, and nothing here depends on how fast the host runs. The
//! positive control comes FIRST in every row, because an absence measured against a pipeline
//! that delivers nothing proves nothing.

use serde_json::json;

use crate::event_source_mapping_pause_and_resume_delivery::set_enabled;
use crate::event_source_mappings::{
    create_queue, create_running_function, driven_router_with_queues, given_enabled_mapping,
    queue_message_counts, send_message, taken_bodies, FORWARDING_HANDLER, RESULTS_QUEUE_URL,
};

/// The source queue's `VisibilityTimeout` in seconds, and the `Timeout` of the function it maps
/// onto: a queue maps onto a function only while it outlasts that function's timeout.
const VISIBILITY_TIMEOUT: &str = "30";
/// See [`VISIBILITY_TIMEOUT`].
const FUNCTION_TIMEOUT: i64 = 10;

/// How many passes the absence leg makes while the mapping is paused: more than the one that
/// would have taken the backlog had the gate leaked at all.
const PAUSED_PASSES: usize = 3;

/// How many passes beyond one per withheld message the resumption leg may make before the
/// backlog has to have been handed over: a bound in PASSES, not in time, so a row fails only
/// when a pass that should have taken a batch took none.
const SPARE_PASSES: usize = 2;

/// One row: what the mapping batches by, how many messages are withheld in each cycle, and how
/// many pause/resume cycles the same mapping is taken through.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// What this row's resources are named after, and what its failures name.
    label: &'static str,
    /// "The maximum number of records in each batch that Lambda pulls from your stream or
    /// queue" (`CreateEventSourceMapping$BatchSize`).
    batch_size: i64,
    /// How many messages are sent to the source queue while the mapping is paused.
    withheld: usize,
    /// How many times the gate is shut and opened again on that one mapping.
    cycles: usize,
}

/// The rows: a backlog that one batch per message drains, and one that no single batch can hold.
const ROWS: [Row; 2] = [
    Row {
        label: "two-withheld-under-batches-of-one",
        batch_size: 1,
        withheld: 2,
        cycles: 2,
    },
    Row {
        label: "five-withheld-under-batches-of-three",
        batch_size: 3,
        withheld: 5,
        cycles: 1,
    },
];

/// Every body `wanted` names, sorted, as the comparison both sides of an exactly-once
/// assertion are made in.
fn sorted(wanted: &[String]) -> Vec<String> {
    let mut ordered = wanted.to_vec();
    ordered.sort();
    ordered
}

/// RULE: a paused mapping withholds its queue however often it is paused, and each resume hands
/// over exactly the backlog that accumulated meanwhile, in as many batches of at most
/// `BatchSize` as it takes, draining the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_resume_of_a_paused_mapping_hands_over_exactly_its_backlog() {
    for row in ROWS {
        let case = format!(
            "a mapping of BatchSize {} with {} message(s) withheld per cycle, over {} cycle(s)",
            row.batch_size, row.withheld, row.cycles
        );
        let case = case.as_str();
        let label = row.label;
        let (router, mut driven) = driven_router_with_queues();

        let (source_url, source_arn) = create_queue(
            &router,
            case,
            &format!("esm-backlog-{label}-source"),
            &json!({ "VisibilityTimeout": VISIBILITY_TIMEOUT }),
        )
        .await;
        let (results_url, _results_arn) = create_queue(
            &router,
            case,
            &format!("esm-backlog-{label}-results"),
            &json!({}),
        )
        .await;
        let function = format!("esm-backlog-{label}-consumer");
        create_running_function(
            &router,
            case,
            &function,
            FORWARDING_HANDLER,
            FUNCTION_TIMEOUT,
            &json!({ RESULTS_QUEUE_URL: results_url }),
        )
        .await;
        let uuid = given_enabled_mapping(
            &router,
            case,
            &json!({
                "FunctionName": function,
                "EventSourceArn": source_arn,
                "BatchSize": row.batch_size,
            }),
        )
        .await;

        // The positive control, first: while the gate is open, a message sent to the source
        // reaches the handler, which forwards it, and the record it processed leaves the queue.
        let warm_up = format!("delivered-while-enabled-{label}");
        send_message(&router, case, &source_url, &warm_up, None).await;
        driven.poll_once().await;
        let delivered = taken_bodies(&router, case, &results_url).await;
        assert_eq!(
            delivered,
            vec![warm_up.clone()],
            "case {case:?}: the polling mapping must hand the handler exactly the message its \
             queue was sent, it forwarded {delivered:?}"
        );
        let drained = queue_message_counts(&router, case, &source_url).await;
        assert_eq!(
            drained,
            (0, 0, 0),
            "case {case:?}: a record the handler processed is deleted from its queue, so the \
             source must drain, got {drained:?} as (visible, in flight, delayed)"
        );

        for cycle in 0..row.cycles {
            // The gate shut: the messages sent now are nobody's to take.
            set_enabled(&router, case, &uuid, false).await;
            let withheld: Vec<String> = (0..row.withheld)
                .map(|index| format!("withheld-{label}-cycle-{cycle}-{index}"))
                .collect();
            for body in &withheld {
                send_message(&router, case, &source_url, body, None).await;
            }
            for _ in 0..PAUSED_PASSES {
                driven.poll_once().await;
            }
            let quiet = taken_bodies(&router, case, &results_url).await;
            assert!(
                quiet.is_empty(),
                "case {case:?}: cycle {cycle}: a paused mapping invokes nothing, so the handler \
                 can forward nothing, but it forwarded {quiet:?}"
            );
            let waiting = queue_message_counts(&router, case, &source_url).await;
            let expected = (u32::try_from(withheld.len()).unwrap_or(u32::MAX), 0, 0);
            assert_eq!(
                waiting, expected,
                "case {case:?}: cycle {cycle}: a paused mapping takes nothing out of its queue, \
                 so every message sent meanwhile must be waiting on it, got {waiting:?} as \
                 (visible, in flight, delayed)"
            );

            // The gate open again: the same mapping hands over exactly that backlog, in as many
            // batches as it takes, and the queue drains behind it.
            set_enabled(&router, case, &uuid, true).await;
            let mut seen: Vec<String> = Vec::new();
            for _ in 0..(row.withheld + SPARE_PASSES) {
                if seen.len() >= withheld.len() {
                    break;
                }
                driven.poll_once().await;
                seen.extend(taken_bodies(&router, case, &results_url).await);
            }
            assert_eq!(
                sorted(&seen),
                sorted(&withheld),
                "case {case:?}: cycle {cycle}: the mapping enabled again must hand the handler \
                 every withheld message exactly once and nothing else, it forwarded {seen:?}"
            );
            let emptied = queue_message_counts(&router, case, &source_url).await;
            assert_eq!(
                emptied,
                (0, 0, 0),
                "case {case:?}: cycle {cycle}: the resumed mapping's processed records are \
                 deleted, so the source must drain, got {emptied:?} as (visible, in flight, \
                 delayed)"
            );
        }
    }
}

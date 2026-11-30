// SPDX-License-Identifier: CC0-1.0

//! What an Enabled Amazon SQS event source mapping carrying `FilterCriteria` DELIVERS, read
//! through the mapping's OWN poller — the background task the create arms, with nothing in
//! this suite driving a pass.
//!
//! RULE: `Enabled` is "when true, the event source mapping is active. When false, Lambda
//! pauses polling and invocation", and `FilterCriteria` is "an object that defines the filter
//! criteria that determine whether Lambda should process an event" — so a mapping that reports
//! `Enabled` reads its queue with no client action at all, invokes its function with the
//! messages at least one of its patterns matches, and hands over none of the messages no
//! pattern matches. Either way the message leaves the queue: the admitted one because the
//! invocation it was handed to succeeded, the rejected one because nothing else would ever
//! take it.
//!
//! The rows differ along what the rule generalises over — where the pattern's clause points (a
//! member of a JSON body, a member nested deeper inside it, the body itself when it is a plain
//! string) and what the clause tests (an exact value, a numeric bound) — and every row sends
//! BOTH a message its criteria admit and one they reject, so a row that delivered nothing and a
//! row that delivered everything fail it alike.
//!
//! Nothing here waits out a span of its own choosing. Each wait is for a CONDITION with a
//! generous deadline, and the two conditions are what make the negative assertion race-free: a
//! rejected message is dropped with no invocation and an admitted one is deleted only once its
//! invocation has SUCCEEDED, so a source queue that holds nothing is a mapping that has
//! finished with both of its messages — and what the sink holds then is final.
//!
//! The suite RUNS handlers, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, create_mapping, create_queue, create_running_function, forwarded_records,
    queue_held, router_with_queues, send_message, STATE_ENABLED,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;

/// How long this suite gives the mappings' own pollers to finish with the messages their
/// queues hold, and the sink to hand the forwarded records over. Patience rather than a
/// weakened expectation: every assertion below is unchanged by it, and a loaded host delays
/// this suite instead of failing it.
const BUDGET: Duration = Duration::from_secs(60);

/// How long between two looks while waiting for one of those conditions.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The `VisibilityTimeout` every source queue hides a delivered batch for, and the `Timeout` of
/// the function it maps onto: a queue only maps onto a function it outlasts, so the two are the
/// same span.
const ATTEMPT_SECONDS: i64 = 10;

/// The one function every mapping of this suite invokes.
const FUNCTION: &str = "esm-background-filter-fn";

/// The handler that function runs: it forwards each record it is handed, verbatim, to the queue
/// its environment names, so a body read back off that queue is a body that really reached a
/// running handler and a body missing from it is one no invocation was made for.
const FORWARDING_HANDLER: &str = r#"
import json
import os

import boto3

SINK_URL = os.environ["SINK_URL"]


def lambda_handler(event, context):
    client = boto3.client("sqs")
    forwarded = []
    for record in event["Records"]:
        client.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(record))
        forwarded.append(record["messageId"])
    return {"forwarded": forwarded}
"#;

/// One row: the pattern its mapping's `FilterCriteria` carries, the body its criteria admit and
/// the body they reject. Every body is its row's own, so a forwarded record belongs to exactly
/// one row.
struct Row {
    case: &'static str,
    pattern: &'static str,
    admitted: &'static str,
    rejected: &'static str,
}

/// The catalog. Every clause is written in the event-pattern language `FilterCriteria$Filters`
/// takes.
const ROWS: &[Row] = &[
    Row {
        case: "a member of a json body",
        pattern: r#"{"body":{"kind":["wanted"]}}"#,
        admitted: r#"{"kind":"wanted","row":"member"}"#,
        rejected: r#"{"kind":"other","row":"member"}"#,
    },
    Row {
        case: "a member nested inside a json body",
        pattern: r#"{"body":{"order":{"type":["express"]}}}"#,
        admitted: r#"{"order":{"type":"express"},"row":"nested"}"#,
        rejected: r#"{"order":{"type":"ground"},"row":"nested"}"#,
    },
    Row {
        // "If your filter criteria expects body to be in a valid JSON format": a body that
        // spells no document is the string it is, and a pattern names that string.
        case: "a body that is a plain string",
        pattern: r#"{"body":["ping-plain"]}"#,
        admitted: "ping-plain",
        rejected: "pong-plain",
    },
    Row {
        case: "a numeric comparison on a json body member",
        pattern: r#"{"body":{"amount":[{"numeric":[">",100]}]}}"#,
        admitted: r#"{"amount":150,"row":"numeric"}"#,
        rejected: r#"{"amount":50,"row":"numeric"}"#,
    },
];

/// Wait until every queue of `urls` holds nothing, and answer what each held when the wait
/// ended.
async fn until_the_sources_are_empty(router: &MultiServiceRouter, urls: &[String]) -> Vec<u32> {
    let give_up = Instant::now() + BUDGET;
    loop {
        let mut held: Vec<u32> = Vec::with_capacity(urls.len());
        for url in urls {
            held.push(queue_held(router, "the source queues", url).await);
        }
        if held.iter().all(|count| *count == 0) || Instant::now() >= give_up {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a mapping reporting `Enabled` reads its own queue and invokes its function with
/// exactly the messages its `FilterCriteria` admit — a message no pattern matches is handed to
/// no invocation — and both messages leave the queue.
#[tokio::test]
async fn an_enabled_mappings_own_poller_delivers_only_the_messages_its_criteria_admit() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = router_with_queues();
    let (sink_url, _) = create_queue(&router, "the sink", "esm-background-sink", &json!({})).await;
    create_running_function(
        &router,
        "the forwarding function",
        FUNCTION,
        FORWARDING_HANDLER,
        ATTEMPT_SECONDS,
        &json!({ "SINK_URL": sink_url }),
    )
    .await;

    // One queue and one mapping per row, each polling for the same function: a record names the
    // queue it came from, so one sink serves every row.
    let mut sources: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (url, arn) = create_queue(
            &router,
            case,
            &format!("esm-background-source-{index}"),
            &json!({ "VisibilityTimeout": ATTEMPT_SECONDS.to_string() }),
        )
        .await;
        let created = create_mapping(
            &router,
            &json!({
                "FunctionName": FUNCTION,
                "EventSourceArn": arn,
                "BatchSize": 10,
                "Enabled": true,
                "FilterCriteria": { "Filters": [ { "Pattern": row.pattern } ] },
            }),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: CreateEventSourceMapping answered {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        // The mapping's own poller is what reads from here on: this suite drives no pass.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
        send_message(&router, case, &url, row.admitted, None).await;
        send_message(&router, case, &url, row.rejected, None).await;
        sources.push(url);
    }

    // Every source queue comes to hold nothing with no client action at all: the mapping's own
    // poller consumed what its criteria admitted and dropped what they rejected.
    let held = until_the_sources_are_empty(&router, &sources).await;
    assert!(
        held.iter().all(|count| *count == 0),
        "every source queue must be left holding nothing — an Enabled mapping's own poller \
         consumes what its criteria admit and drops what they reject — got {held:?} message(s) \
         held"
    );

    // And the handler was invoked with exactly the admitted messages: the records the sink holds
    // are the ones a running handler forwarded.
    let admitted: BTreeSet<String> = ROWS.iter().map(|row| row.admitted.to_string()).collect();
    let records = forwarded_records(&router, &sink_url, admitted.len(), BUDGET).await;
    let delivered: BTreeSet<String> = records.keys().cloned().collect();
    assert_eq!(
        delivered, admitted,
        "the function must be invoked with exactly the messages the criteria admit, got \
         {delivered:?}"
    );
    for row in ROWS {
        let case = row.case;
        let record: &Value = records
            .get(row.admitted)
            .unwrap_or_else(|| panic!("case {case:?}: no record for {:?}", row.admitted));
        assert_eq!(
            record["eventSource"].as_str(),
            Some("aws:sqs"),
            "case {case:?}: expected the record to name its own source, got {record}"
        );
    }

    // And nothing else was ever forwarded: the sink holds exactly those records, so no
    // invocation was made for a rejected message. The sources are empty, so this is final.
    let forwarded = queue_held(&router, "the sink", &sink_url).await;
    let expected = u32::try_from(admitted.len()).unwrap_or(u32::MAX);
    assert_eq!(
        forwarded, expected,
        "the sink must hold one record per admitted message and no more — a rejected message \
         must reach no invocation — got {forwarded} record(s) for {expected} admitted message(s)"
    );
}

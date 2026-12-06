// SPDX-License-Identifier: CC0-1.0

//! What an event source mapping created with nothing but the members a client STATES does with
//! its source, end to end over the wire with DynamoDB, DynamoDB Streams, Amazon SQS and IAM
//! mounted beside Lambda on ONE engine.
//!
//! The rule pinned here: **a mapping created stating only its event source, its function, a
//! shard source's `StartingPosition` and its `FilterCriteria` — so the SOURCE's own defaults
//! decide how much one batch reads (`BatchSize`), how long it is gathered
//! (`MaximumBatchingWindowInSeconds`, "for Kinesis, DynamoDB, and Amazon SQS event sources,
//! the default batching window is 0 seconds") and whether it polls at all (`Enabled`, "Default:
//! True") — consumes that source and hands its function exactly the records its criteria admit,
//! with an execution role granted ONLY through the policy AWS publishes for that source's
//! execution role plus the one grant the handler's own call takes.**
//!
//! Why it is worth its own suite: every sibling over what a mapping delivers states `BatchSize`
//! and a batching window on the create and writes its role's read grants out as an inline
//! document, so a mapping left to its source's defaults, or one granted the way a client grants
//! it in practice — `CreateRole` plus `AttachRolePolicy` of what AWS publishes — is a shape none
//! of them reaches. A default that came out wrong, or a published document this account could
//! not resolve, would leave a mapping reporting `Enabled` while nothing flowed, which is the one
//! failure mode a client cannot tell from a working trigger.
//!
//! Every row's verdict is read off what the HANDLER forwarded: a record that reached it appears
//! as one message on the sink queue, so a record withheld from it cannot appear. The record a
//! row expects delivered LAST is produced after every record it expects withheld, and a source
//! is consumed in order — a stream shard is read on from a position, and a queue message the
//! criteria reject leaves the queue at the poll that rejected it — so once the last admitted
//! marker is on the sink the withheld ones have been read past, and their absence is a verdict
//! rather than a race.
//!
//! The rows differ along what the rule generalises over: the KIND of source the defaults belong
//! to (a table's stream, read from a position, and an Amazon SQS queue, whose messages are
//! handed over), which member of the record a pattern names (the change's own name, the message
//! body's own JSON), and whether the mapping carries criteria at all — one that carries none
//! determines nothing and so admits every record.
//!
//! The suite RUNS a handler, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dynamodb_stream_event_source_delivery::{
    given_table, write_item, Write, KEY, NEW_AND_OLD_IMAGES, TRIM_HORIZON,
};
use crate::dynamodb_stream_event_source_filter_criteria::{emulator, INSERT, MODIFY, STATE_ENABLED};
use crate::event_source_mapping_role_access::{allow, given_role_with, QUEUE_EXECUTION_POLICY};
use crate::event_source_mappings::{
    await_mapping_state, call_sqs, create_mapping, create_queue, create_running_function_as,
    send_message,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;

/// The policy AWS publishes for the execution role of a function triggered by a table's
/// stream, attached by ARN so the document in force is the one IAM resolves for it. Source:
/// AWS's own managed `AWSLambdaDynamoDBExecutionRole`, as
/// [`crate::event_source_mapping_role_access::QUEUE_EXECUTION_POLICY`] is for a queue.
const STREAM_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaDynamoDBExecutionRole";

/// The `eventSource` a record of an Amazon SQS queue reports, which is what this suite names a
/// delivered queue message by.
const QUEUE_EVENT_SOURCE: &str = "aws:sqs";

/// The one Amazon SQS action the handler's own call takes, which is all its execution role
/// carries beside the published policy for its source.
const SEND_MESSAGE: [&str; 1] = ["SendMessage"];

/// The function each kind of source's consumer is created under.
const STREAM_FUNCTION: &str = "source-default-stream-fn";
/// See [`STREAM_FUNCTION`].
const QUEUE_FUNCTION: &str = "source-default-queue-fn";

/// How long one row's work is waited for. Generous against the spans the table, the function and
/// the mapping each settle over and the poller's own interval, so a row fails only when the
/// mapping did not do the work at all rather than because the host was busy.
const BUDGET: Duration = Duration::from_secs(90);

/// How long between two looks while waiting. See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How long each row's handler may run, in seconds.
const ATTEMPT_SECONDS: i64 = 30;

/// The handler every row runs: it forwards ONE message per record it was handed to the sink
/// queue its environment names, naming that record by what it came from — a stream record by
/// the change it reports and the changed item's key, a queue message by its event source and
/// its body — both taken out of the record itself, so a marker can only appear for a record
/// that reached the handler.
fn forwarding_handler() -> String {
    format!(
        r##"
import json
import os

import boto3

SINK_URL = os.environ["SINK_URL"]
KEY = "{KEY}"


def lambda_handler(event, context):
    client = boto3.client("sqs")
    forwarded = []
    for record in event["Records"]:
        if "dynamodb" in record:
            marker = record["eventName"] + "#" + record["dynamodb"]["Keys"][KEY]["S"]
        else:
            marker = record["eventSource"] + "#" + record["body"]
        client.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps({{"marker": marker}}))
        forwarded.append(marker)
    return {{"forwarded": forwarded}}
"##
    )
}

/// How this suite names one delivered record: what it came from, and what it was about.
fn marker(came_from: &str, about: &str) -> String {
    format!("{came_from}#{about}")
}

/// What one row's mapping polls, and what produces the records it is judged on.
enum Source {
    /// A table's STREAM, read from the oldest retained record: the writes made to that table,
    /// in order, every one of them BEFORE the mapping exists — so the criteria decide records
    /// already sitting in the shard.
    Stream(&'static [(&'static str, Write)]),
    /// An Amazon SQS QUEUE: the message bodies sent to it, in order, once the mapping reports
    /// that it polls.
    Queue(&'static [&'static str]),
}

/// One row: the source its mapping polls, the criteria it carries, and which of the records
/// they produce the handler must and must not be handed.
struct Row {
    case: &'static str,
    source: Source,
    /// The `FilterCriteria.Filters[].Pattern` values, in order; empty for a mapping carrying no
    /// criteria at all, which is the member left out of the create entirely.
    patterns: &'static [&'static str],
    /// The records the handler must be handed, as `(what it came from, what it was about)`; the
    /// LAST of them is produced after every withheld one.
    delivered: &'static [(&'static str, &'static str)],
    /// The records no invocation may be handed, in the same spelling.
    withheld: &'static [(&'static str, &'static str)],
}

/// The rows, one per shape of source and criteria the rule covers.
fn rows() -> Vec<Row> {
    vec![
        // The shape a client wires change-data-capture with: a stream read from its start,
        // filtered to one change kind, over a backlog written before the mapping existed. The
        // insert of the second item is written after the change made to the first, so its
        // arrival is what shows the shard was read PAST the record the criteria rejected.
        Row {
            case: "a table's stream filtered to one event name, left to the stream's defaults",
            source: Source::Stream(&[
                ("row-0", Write::Insert),
                ("row-0", Write::Update),
                ("row-1", Write::Insert),
            ]),
            patterns: &[r#"{"eventName": ["INSERT"]}"#],
            delivered: &[(INSERT, "row-0"), (INSERT, "row-1")],
            withheld: &[(MODIFY, "row-0")],
        },
        // A queue mapping carrying NO criteria: it determines nothing, so every message it
        // polls is handed over.
        Row {
            case: "a queue with no criteria, left to the queue's defaults",
            source: Source::Queue(&["first", "second"]),
            patterns: &[],
            delivered: &[
                (QUEUE_EVENT_SOURCE, "first"),
                (QUEUE_EVENT_SOURCE, "second"),
            ],
            withheld: &[],
        },
        // A queue mapping filtered on the message body's own JSON: the rejected message is sent
        // FIRST, so the admitted one arriving shows it was read past.
        Row {
            case: "a queue filtered on the message body, left to the queue's defaults",
            source: Source::Queue(&[r#"{"kind":"other"}"#, r#"{"kind":"wanted"}"#]),
            patterns: &[r#"{"body":{"kind":["wanted"]}}"#],
            delivered: &[(QUEUE_EVENT_SOURCE, r#"{"kind":"wanted"}"#)],
            withheld: &[(QUEUE_EVENT_SOURCE, r#"{"kind":"other"}"#)],
        },
    ]
}

/// One row's source, once it exists: how this suite addresses it to produce the row's records.
enum Wired {
    /// The table whose stream the mapping polls.
    Stream { table: String },
    /// The queue the mapping polls, by the url Amazon SQS reports for it.
    Queue { url: String },
}

/// Create the row's source and answer it beside the `CreateEventSourceMapping` request that
/// wires it: the request states the source, the function, a shard source's position and the
/// criteria, and NOTHING about how much to read, how long to gather it or whether to poll.
async fn wiring(
    router: &MultiServiceRouter,
    case: &str,
    index: usize,
    row: &Row,
) -> (Value, Wired) {
    let (mut request, wired) = match &row.source {
        Source::Stream(_) => {
            let table = format!("source-default-table-{index}");
            let stream_arn = given_table(router, case, &table, Some(NEW_AND_OLD_IMAGES)).await;
            assert!(
                !stream_arn.is_empty(),
                "case {case:?}: a table created with a stream must report a LatestStreamArn"
            );
            (
                json!({
                    "FunctionName": STREAM_FUNCTION,
                    "EventSourceArn": stream_arn,
                    "StartingPosition": TRIM_HORIZON,
                }),
                Wired::Stream { table },
            )
        }
        Source::Queue(_) => {
            let (url, arn) = create_queue(
                router,
                case,
                &format!("source-default-source-{index}"),
                &json!({}),
            )
            .await;
            (
                json!({
                    "FunctionName": QUEUE_FUNCTION,
                    "EventSourceArn": arn,
                }),
                Wired::Queue { url },
            )
        }
    };
    if !row.patterns.is_empty() {
        request["FilterCriteria"] = criteria(row.patterns);
    }
    (request, wired)
}

/// The `FilterCriteria` member carrying `patterns`, in the order the row lists them.
fn criteria(patterns: &[&str]) -> Value {
    json!({
        "Filters": patterns
            .iter()
            .map(|pattern| json!({ "Pattern": pattern }))
            .collect::<Vec<Value>>(),
    })
}

/// Everything waiting on the sink queue right now, as the markers the handler forwarded, each
/// message deleted so a later look finds only later ones.
async fn taken_markers(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, received) = call_sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ReceiveMessage on the sink to answer 200, got {status} \
         {received}"
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut markers = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a forwarded message with no Body: {message}"))
            .to_string();
        let (status, deleted) = call_sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteMessage on the sink to answer 200, got {status} \
             {deleted}"
        );
        let forwarded: Value = serde_json::from_str(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a forwarded record as JSON, got {body:?} ({error})")
        });
        let seen = forwarded["marker"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: a forwarded record carrying no marker: {forwarded}")
        });
        markers.push(seen.to_string());
    }
    markers
}

/// Look at the sink until every marker of `expected` has arrived, answering every marker seen
/// in the order they arrived.
async fn markers_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    expected: &[String],
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(taken_markers(router, case, url).await);
        if expected.iter().all(|marker| seen.contains(marker)) {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the handler to be handed {expected:?}, it forwarded {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Create the mapping `request` asks for and wait until it reports that it polls: a mapping
/// still settling reads nothing, so a row that looked before it settled would be reading the
/// lifecycle rather than the rule.
async fn polling_mapping(router: &MultiServiceRouter, case: &str, request: &Value) {
    let created = create_mapping(router, request).await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
        created.status,
        created.text()
    );
    let uuid = created
        .string("UUID")
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
    await_mapping_state(router, case, &uuid, STATE_ENABLED).await;
}

/// RULE: a mapping created stating only its source, its function, a shard source's
/// `StartingPosition` and its criteria — every polling setting left to the source's own default
/// — and whose execution role is granted only through AWS's published execution-role policy for
/// that source plus the one grant its handler's own call takes, consumes that source and hands
/// its function exactly the records its criteria admit.
#[tokio::test]
async fn a_mapping_left_to_its_sources_defaults_delivers_what_its_criteria_admit() {
    let _stream = one_invocation_stream_at_a_time().await;
    let router = emulator();
    let setup = "the wiring every row is driven through";
    let (sink_url, sink_arn) = create_queue(&router, setup, "source-default-sink", &json!({})).await;
    // The one grant the HANDLER's own call takes, which no event source's execution-role policy
    // carries: the send it makes to the sink, on the sink alone.
    let handler_grant = json!([allow("sqs", &SEND_MESSAGE, &sink_arn)]);

    // One function per KIND of source, because the published policy a consumer's role carries
    // is the one published for ITS source and a function's execution role is fixed at the
    // create.
    let roles = [
        (STREAM_FUNCTION, "source-default-stream-role", STREAM_EXECUTION_POLICY),
        (QUEUE_FUNCTION, "source-default-queue-role", QUEUE_EXECUTION_POLICY),
    ];
    let handler = forwarding_handler();
    let environment = json!({ "SINK_URL": sink_url });
    for (function, role_name, published) in roles {
        let role_arn = given_role_with(
            &router,
            setup,
            role_name,
            Some(handler_grant.clone()),
            &[published],
        )
        .await;
        create_running_function_as(
            &router,
            setup,
            function,
            &role_arn,
            &handler,
            ATTEMPT_SECONDS,
            &environment,
        )
        .await;
    }

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let (request, wired) = wiring(&router, case, index, row).await;

        // A stream's backlog is written BEFORE the mapping exists; a queue's messages are sent
        // once it polls. Either way the last record a row expects delivered is produced after
        // every record it expects withheld.
        if let (Wired::Stream { table }, Source::Stream(writes)) = (&wired, &row.source) {
            for (key, write) in writes.iter().copied() {
                write_item(&router, case, table, key, write).await;
            }
        }
        polling_mapping(&router, case, &request).await;
        if let (Wired::Queue { url }, Source::Queue(bodies)) = (&wired, &row.source) {
            for body in bodies.iter().copied() {
                send_message(&router, case, url, body, None).await;
            }
        }

        let expected: Vec<String> = row
            .delivered
            .iter()
            .map(|(came_from, about)| marker(came_from, about))
            .collect();
        let seen = markers_until(&router, case, &sink_url, &expected).await;
        for (came_from, about) in row.withheld.iter().copied() {
            let withheld = marker(came_from, about);
            assert!(
                !seen.contains(&withheld),
                "case {case:?}: the criteria {:?} match no such record, so no invocation may be \
                 handed it, but the handler forwarded {seen:?}",
                row.patterns
            );
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! What a Kinesis-sourced event source mapping hands its function when ONE batch of the
//! backlog would not fit in an invocation, and what an `{"exists": …}` clause of its
//! `FilterCriteria` finds at the path it names — both end to end over the wire, with Kinesis
//! and IAM mounted beside Lambda on one engine, and with no client action after the record is
//! written.
//!
//! Two rules are asserted, each over a table of its own.
//!
//! 1. THE INVOCATION'S PAYLOAD. "Lambda reads items from the event source and invokes the
//!    function": a batch travels as the payload of ONE synchronous invocation, whose payload
//!    quota is 6 MB, so a batch is bounded by the bytes of the event it is handed over as — a
//!    Kinesis record's data counted as the base64 text the event carries it in — as well as by
//!    the mapping's `BatchSize`. A backlog larger than that quota is therefore delivered by
//!    SEVERAL invocations, each inside it, and never left undelivered.
//! 2. THE LEAF A PRESENCE CLAUSE FINDS. `{"exists": true}` asks whether the event carries a
//!    value at the clause's path, and "exists matching only works on leaf nodes. It does not
//!    work on intermediate nodes": a field holding a leaf — a string, a number, `0` and
//!    `false` included — is one it finds, and a field that is absent or holds an intermediate
//!    OBJECT is not, so a record of the second kind reaches the function never.
//!
//! The handler reports what each invocation was HANDED onto a second Kinesis stream, one
//! record per invocation, and this suite reads those reports off that stream's shard: so the
//! count of invocations and the records of each of them are the emulator's own answer, and a
//! mapping that reports healthy and delivers nothing leaves the sink empty and the row fails.
//!
//! The Lambda, Kinesis and stream helpers are the ones `kinesis_event_source_delivery.rs`
//! publishes, the sink reader is `kinesis_event_source_handler_writes_kinesis.rs`'s, and the
//! role fixture is `event_source_mapping_role_access.rs`'s, so every suite over this surface
//! drives the same wire. The reporting function, the record writes, the mapping and the report
//! wait this suite adds to that harness are published with it for the same reason
//! (`tests/all/kinesis_event_source_encoded_payload_and_leaf_depth.rs`).

use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::STARTING_POSITION_TRIM_HORIZON;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{allow, given_role, logs_only, KINESIS_READS};
use crate::kinesis_event_source_delivery::{
    get_mapping, given_stream, kinesis, lambda, LOOK_AGAIN, MAPPINGS_URI,
};
use crate::kinesis_event_source_handler_writes_kinesis::{emulator, SinkReader};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The runtime every function below is created with, and the module and attribute its package
/// exposes its handler as.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// How long one invocation of this handler is given, as the function's own `Timeout`: well
/// past what a run needs, because what is under test is how the batches are assembled and not
/// how fast an interpreter gets through a handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long a wait for work nothing asked for — a mapping settling, a batch read, the
/// handler's own report landing — is given before the row is a failure. Generous next to the
/// poller's interval and to one interpreted run over a multi-megabyte batch, so a row fails
/// only when the work did not happen at all.
const BUDGET: Duration = Duration::from_secs(300);

/// The one `State` a mapping that is reading rests in.
const STATE_ENABLED: &str = "Enabled";

/// The payload quota of the synchronous invocation one batch travels as: "For synchronous
/// invocations, the maximum payload size is 6 MB" (the model's own `Invoke` documentation),
/// which is the ceiling every report read below must be inside.
///
/// `pub(crate)` with the harness beside it, because every suite over what one invocation of a
/// shard mapping is handed measures against this one figure
/// (`tests/all/kinesis_event_source_encoded_payload_and_leaf_depth.rs`).
pub(crate) const MAX_INVOKE_PAYLOAD_BYTES: usize = 6 * 1024 * 1024;

/// How large one record of the payload table is, in bytes of data.
///
/// Under the 1 MB a single Kinesis record may carry, and large enough that a handful of them
/// outgrow the invocation quota once the data travels base64-encoded — which is what makes
/// ONE invocation impossible for the backlog below.
const LARGE_RECORD_BYTES: usize = 900_000;

/// How many such records the backlog holds: more than fit in one invocation's payload, so the
/// delivery has to be split.
const LARGE_RECORDS: usize = 6;

/// The error class a shard refuses a write it has no room for yet with
/// (`ProvisionedThroughputExceededException`), which the write below waits out.
const THROUGHPUT_EXCEEDED: &str = "ProvisionedThroughputExceededException";

/// The handler every function below runs: for each invocation it puts ONE record onto the sink
/// stream naming the records that invocation was handed, and nothing per record — so a report
/// is small however large the batch was.
const HANDLER_SOURCE: &str = r#"
import json
import os

import boto3

SINK = os.environ["SINK_STREAM"]
CLIENT = boto3.client("kinesis")


def lambda_handler(event, context):
    records = event["Records"]
    labels = []
    payload_bytes = 0
    for record in records:
        payload_bytes += len(record["kinesis"]["data"])
        labels.append(record["kinesis"]["partitionKey"])
    report = {"labels": labels, "data_bytes": payload_bytes}
    CLIENT.put_record(
        StreamName=SINK,
        Data=json.dumps(report).encode("utf-8"),
        PartitionKey="report",
    )
    return {"handed": len(labels)}
"#;

/// A function whose package RUNS [`HANDLER_SOURCE`], running as `role_arn` and told through its
/// environment which stream to report on, waited out to `Active`.
pub(crate) async fn given_reporting_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    sink: &str,
) {
    let (status, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Environment": { "Variables": { "SINK_STREAM": sink } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateFunction answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, read) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetFunctionConfiguration answered {status} {read}"
        );
        if read["State"] == json!("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the function never became Active: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Put ONE record carrying `data` under `partition_key`.
///
/// A shard admits writes at a published rate ("Each shard can support writes up to 1,000
/// records per second, up to a maximum data write total of 1 MB per second"), so a write of a
/// record the shard has no room for yet is put again until the shard's own rate has refilled
/// — the condition this waits on — rather than failing the row for a throughput refusal that
/// says nothing about the rule under test.
pub(crate) async fn put_record(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    data: &[u8],
    partition_key: &str,
) {
    let body = json!({
        "StreamName": stream,
        "Data": base64::engine::general_purpose::STANDARD.encode(data),
        "PartitionKey": partition_key,
    });
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, written) = kinesis(router, "PutRecord", &body).await;
        if status == 200 {
            return;
        }
        let throttled = written["__type"]
            .as_str()
            .is_some_and(|named| named.contains(THROUGHPUT_EXCEEDED));
        assert!(
            throttled,
            "case {case:?}: PutRecord answered {status} {written}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the shard never had room for the record: {written}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Create an `Enabled` mapping from `stream_arn` to `function`, reading from the oldest record
/// the stream holds in batches of `batch_size`, waited out to the one `State` a reading mapping
/// rests in.
pub(crate) async fn given_enabled_mapping(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    stream_arn: &str,
    batch_size: i64,
    filter_patterns: &[&str],
) -> String {
    let mut body = json!({
        "FunctionName": function,
        "EventSourceArn": stream_arn,
        "StartingPosition": STARTING_POSITION_TRIM_HORIZON,
        "BatchSize": batch_size,
        "Enabled": true,
    });
    if !filter_patterns.is_empty() {
        body["FilterCriteria"] = json!({
            "Filters": filter_patterns
                .iter()
                .map(|pattern| json!({ "Pattern": pattern }))
                .collect::<Vec<Value>>(),
        });
    }
    let (status, created) = lambda(router, "POST", MAPPINGS_URI, &body).await;
    assert_eq!(
        status, 202,
        "case {case:?}: CreateEventSourceMapping answered {status} {created}"
    );
    let uuid = created["UUID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {created}"))
        .to_string();
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = get_mapping(router, case, &uuid).await;
        if read["State"] == json!(STATE_ENABLED) {
            return uuid;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping never reported {STATE_ENABLED}: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The labels one report names, in the order that invocation was handed them.
pub(crate) fn labels_of(case: &str, report: &Value) -> Vec<String> {
    report["labels"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a report names no labels: {report}"))
        .iter()
        .map(|label| {
            label
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a label is not text: {report}"))
                .to_string()
        })
        .collect()
}

/// Wait until the reports the sink holds name `expected` labels in all, answering every report
/// that arrived; the deadline is this suite's own [`BUDGET`].
pub(crate) async fn wait_for_labels(
    router: &MultiServiceRouter,
    case: &str,
    reader: &mut SinkReader,
    expected: usize,
) -> Vec<Value> {
    let mut held: Vec<Value> = Vec::new();
    let deadline = Instant::now() + BUDGET;
    loop {
        held.extend(reader.drain(router, case).await);
        let named: usize = held
            .iter()
            .map(|report| labels_of(case, report).len())
            .sum();
        if named >= expected {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the mapping to hand its function {expected} record(s), got \
             {named} across {} invocation(s): {held:?}",
            held.len()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a batch is bounded by the bytes of the invocation payload it travels as, so a backlog
/// larger than that quota reaches the function across SEVERAL invocations — every record of it,
/// each invocation inside the quota — rather than not at all.
///
/// The records differ in the data they carry, and every one of them is far larger than the
/// envelope that wraps it, so what decides the split is the payload and not the count: the
/// mapping's `BatchSize` is far above the backlog.
#[tokio::test]
async fn a_backlog_larger_than_one_invocations_payload_is_split_across_invocations() {
    let case = "a backlog of large records";
    let router = emulator();
    let source_arn = given_stream(&router, case, "payload-source", 1).await;
    let sink_arn = given_stream(&router, case, "payload-sink", 1).await;
    let role = given_role(
        &router,
        case,
        "payload-role",
        Some(json!([
            logs_only(),
            allow("kinesis", &KINESIS_READS, &source_arn),
            allow("kinesis", &["PutRecord"], &sink_arn),
        ])),
    )
    .await;
    given_reporting_function(&router, case, "payload-reporter", &role, "payload-sink").await;
    let mut reader = SinkReader::of(&router, case, "payload-sink").await;

    // The whole backlog is on the shard BEFORE the mapping reads it, so what one pass holds is
    // the backlog itself and what splits it can only be the payload. One shard, written in
    // order: the labels name the records so a report says which of them that invocation was
    // handed.
    let labels: Vec<String> = (0..LARGE_RECORDS).map(|index| format!("pk-{index}")).collect();
    for (index, label) in labels.iter().enumerate() {
        let data: Vec<u8> = vec![b'a' + u8::try_from(index % 26).unwrap_or(0); LARGE_RECORD_BYTES];
        put_record(&router, case, "payload-source", &data, label).await;
    }

    // `BatchSize` far above the backlog, so the count can never be what splits it, and
    // `TRIM_HORIZON` so the mapping reads the records already waiting.
    let uuid = given_enabled_mapping(
        &router,
        case,
        "payload-reporter",
        &source_arn,
        100,
        &[],
    )
    .await;

    let reports = wait_for_labels(&router, case, &mut reader, labels.len()).await;
    let handed: Vec<Vec<String>> = reports
        .iter()
        .map(|report| labels_of(case, report))
        .collect();
    assert!(
        handed.len() >= 2,
        "case {case:?}: a backlog of {LARGE_RECORDS} records of {LARGE_RECORD_BYTES} bytes \
         cannot travel in one invocation's payload, so it must be handed over by at least 2 \
         invocations, got {handed:?}"
    );
    let mut delivered: Vec<String> = handed.iter().flatten().cloned().collect();
    delivered.sort();
    let mut expected = labels.clone();
    expected.sort();
    assert_eq!(
        delivered, expected,
        "case {case:?}: every record of the backlog must reach the function exactly once, got \
         {handed:?}"
    );
    // And every invocation was inside the quota: the data a report counts is the BASE64 text
    // the envelope carries, which is what travels.
    for report in &reports {
        let counted = report["data_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("case {case:?}: a report counts no payload: {report}"));
        let counted = usize::try_from(counted).unwrap_or(usize::MAX);
        assert!(
            counted <= MAX_INVOKE_PAYLOAD_BYTES,
            "case {case:?}: an invocation's records must fit inside the {MAX_INVOKE_PAYLOAD_BYTES}\
             -byte payload quota, got {counted}"
        );
        assert!(
            counted > LARGE_RECORD_BYTES,
            "case {case:?}: the data of one record travels base64-encoded, so an invocation's \
             records count more than their raw bytes, got {counted}"
        );
    }
    // The mapping that did all of this is the one the client created, still reading.
    let read = get_mapping(&router, case, &uuid).await;
    assert_eq!(
        read["State"],
        json!(STATE_ENABLED),
        "case {case:?}: expected the mapping to still be reading, got {read}"
    );
}

/// One row of the presence table: the payload put, and whether the clause admits it.
struct Judged {
    /// The label the record is put under, which is what a report names it by.
    label: &'static str,
    /// The record's payload, which the mapping's clause is matched against.
    data: &'static str,
    /// Whether `{"owner": [{"exists": true}]}` finds a leaf at `owner`, so the function is
    /// invoked with the record.
    admitted: bool,
}

/// RULE: `{"exists": true}` finds a LEAF at the path it names — any scalar the record carries
/// there, and a list carrying one — and finds none where the path is absent or holds an
/// intermediate object, so only the records of the first kind reach the function.
///
/// The rows differ along what the rule generalises over: a text leaf, leaves that are falsy
/// (`0` and `false`), a path that is absent, a path holding an intermediate object, a path
/// holding an empty list and one holding a list of objects (neither carries a leaf), and a
/// path holding a list of leaves.
#[tokio::test]
async fn a_presence_clause_admits_only_the_records_carrying_a_leaf_at_its_path() {
    let case = "a mapping filtering on the presence of a leaf";
    // The clause names a field INSIDE the record's payload, which a Kinesis record carries
    // base64-encoded.
    let pattern = r#"{"data": {"owner": [{"exists": true}]}}"#;
    // The LAST row is one the clause admits, so its arrival proves every row before it was read
    // and decided.
    let rows: &[Judged] = &[
        Judged {
            label: "hit-string",
            data: r#"{"owner":"team-a"}"#,
            admitted: true,
        },
        Judged {
            label: "miss-absent",
            data: r#"{"team":"team-a"}"#,
            admitted: false,
        },
        Judged {
            label: "miss-intermediate",
            data: r#"{"owner":{"name":"team-a"}}"#,
            admitted: false,
        },
        Judged {
            label: "hit-zero",
            data: r#"{"owner":0}"#,
            admitted: true,
        },
        Judged {
            label: "hit-false",
            data: r#"{"owner":false}"#,
            admitted: true,
        },
        Judged {
            label: "miss-empty-list",
            data: r#"{"owner":[]}"#,
            admitted: false,
        },
        Judged {
            label: "miss-list-of-objects",
            data: r#"{"owner":[{"name":"team-a"}]}"#,
            admitted: false,
        },
        Judged {
            label: "hit-list-of-leaves",
            data: r#"{"owner":["team-a"]}"#,
            admitted: true,
        },
        Judged {
            label: "hit-last",
            data: r#"{"owner":"team-b"}"#,
            admitted: true,
        },
    ];

    let router = emulator();
    let source_arn = given_stream(&router, case, "presence-source", 1).await;
    let sink_arn = given_stream(&router, case, "presence-sink", 1).await;
    let role = given_role(
        &router,
        case,
        "presence-role",
        Some(json!([
            logs_only(),
            allow("kinesis", &KINESIS_READS, &source_arn),
            allow("kinesis", &["PutRecord"], &sink_arn),
        ])),
    )
    .await;
    given_reporting_function(&router, case, "presence-reporter", &role, "presence-sink").await;
    let mut reader = SinkReader::of(&router, case, "presence-sink").await;
    given_enabled_mapping(
        &router,
        case,
        "presence-reporter",
        &source_arn,
        10,
        &[pattern],
    )
    .await;

    // One shard, written in row order, so the shard holds the rows in the order the table
    // states them.
    for row in rows {
        put_record(
            &router,
            row.label,
            "presence-source",
            row.data.as_bytes(),
            row.label,
        )
        .await;
    }

    let admitted: Vec<&Judged> = rows.iter().filter(|row| row.admitted).collect();
    let reports = wait_for_labels(&router, case, &mut reader, admitted.len()).await;
    let handed: Vec<String> = reports
        .iter()
        .flat_map(|report| labels_of(case, report))
        .collect();
    for row in rows {
        let held = handed.iter().filter(|label| *label == row.label).count();
        let expected = usize::from(row.admitted);
        assert_eq!(
            held, expected,
            "case {:?}: expected the clause to hand the function {expected} record(s) carrying \
             {}, got {held} of {handed:?}",
            row.label, row.data
        );
    }
    // And nothing else: a record the clause rejected is not delivered late either, so a further
    // look finds no report beyond the ones its leaves earned.
    let later = reader.drain(&router, case).await;
    let late: Vec<String> = later
        .iter()
        .flat_map(|report| labels_of(case, report))
        .collect();
    assert!(
        late.is_empty(),
        "case {case:?}: expected the clause to leave the rejected records undelivered, got \
         {late:?}"
    );
}

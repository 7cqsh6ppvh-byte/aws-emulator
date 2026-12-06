// SPDX-License-Identifier: CC0-1.0

//! What one import task REPORTS ABOUT ITSELF to CloudWatch Logs.
//!
//! The rules these tests pin: an import task publishes into the log group the import names
//! (`ImportTableDescription$CloudWatchLogGroupArn`), in a log stream of its own named by the
//! import's id,
//!
//! 1. the LINE it writes when it begins, as soon as the import is accepted: the whole record
//!    is the sentence this service states for an import beginning, followed by the ARN of the
//!    import it is about — a bare line, not a structure, so a consumer matching the
//!    service's own text finds it;
//! 2. one record per ROW the task read and could not apply, naming the source object and the
//!    row's ordinal inside it and the sentence this service states for the defect — the only
//!    record of which rows an import dropped, since the figures the import reports count them
//!    without naming any; and
//! 3. NOTHING ELSE, held past the instant the task ends: the status it settled into, the
//!    instant it ended and every figure it counted are what `DescribeImport` and `ListImports`
//!    answer, so no record of the group reports them. A task that applied every row it read
//!    leaves exactly the one line it began with.
//!
//! A row the task APPLIED is reported in none of them, which is what tells an operator that
//! two source records with the same primary key were one item rather than a dropped row.
//!
//! The rows span what the rules generalise over: the source format (DynamoDB JSON and CSV),
//! the class of defect a row is dropped for (a record that carries no item, a row the key
//! schema cannot key, a cell outside the type the table declares for it), a source every row
//! of which applies, a source whose records collapse onto one key, and a source that could
//! not be read at all — so the start line is pinned for an import that ends either way, and
//! the absence of any further record for a task that dropped rows and for one that dropped
//! none.
//!
//! Every DynamoDB, Amazon S3 and CloudWatch Logs call is driven over the wire (`POST /` with
//! that service's own `X-Amz-Target`) through one `MultiServiceRouter` holding the three
//! services on ONE engine, so the records are asserted where CloudWatch Logs holds them.

use serde_json::{json, Value};
use service_com_amazonaws_dynamodb_dynamodb_20120810::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    create_bucket, dispatch_as, emulator_with_s3_and_logs, ok, put_object, ACTIVE_DEADLINE,
    POLL_INTERVAL, REGION,
};

/// The bucket every source of this suite is read from.
const BUCKET: &str = "import-task-logging";

/// A bucket the object store holds none of, which is a source nothing can be read from.
const MISSING_BUCKET: &str = "import-task-logging-absent";

/// The whole message of the record an import task writes when it BEGINS: the fixed sentence
/// an import's start is stated in, and the one variable part, the `ImportArn` the accepted
/// `ImportTable` answered with.
///
/// Spelled out here rather than read off the service, so what the suite pins is the text
/// itself: the Smithy model shapes no log record of this operation (`ImportTableInput` and
/// `ImportTableDescription` carry no such member), so the record's form is the service's
/// observed behaviour.
fn start_line(arn: &str) -> String {
    format!("Starting to import data for {arn}")
}

/// Send one CLOUDWATCH LOGS operation in [`REGION`], signed for that service (`logs`) and
/// named under its own `X-Amz-Target` prefix.
async fn ok_logs(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) = dispatch_as(
        router,
        REGION,
        "logs",
        &format!("Logs_20140328.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case CloudWatch Logs {operation}: expected HTTP 200, got {status} with {parsed}"
    );
    parsed
}

/// The names of the streams the imports' log group holds under `prefix`.
async fn log_streams(router: &MultiServiceRouter, prefix: &str) -> Vec<String> {
    let answered = ok_logs(
        router,
        "DescribeLogStreams",
        json!({
            "logGroupName": state::IMPORT_LOG_GROUP_NAME,
            "logStreamNamePrefix": prefix,
        }),
    )
    .await;
    answered["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// The messages the stream `stream` of the imports' log group holds, in the order it holds
/// them, read THROUGH THE GROUP (`FilterLogEvents`) the way a client following an import's
/// log-group ARN reads them.
async fn messages_in_group(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let answered = ok_logs(
        router,
        "FilterLogEvents",
        json!({
            "logGroupName": state::IMPORT_LOG_GROUP_NAME,
            "logStreamNames": [stream],
        }),
    )
    .await;
    event_messages(&answered)
}

/// The same messages read STREAM BY STREAM (`GetLogEvents`), the other way a client reads
/// one import's records out of the group every import shares.
async fn messages_in_stream(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let answered = ok_logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": state::IMPORT_LOG_GROUP_NAME,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    event_messages(&answered)
}

/// The `message` of every event one log read answered with.
fn event_messages(answered: &Value) -> Vec<String> {
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// The messages the import's own stream holds once it holds at least `least` of them.
///
/// Polled for the CONDITION the import's publication is: a task publishes its start line and
/// one record per row it dropped, so a stream reporting fewer has not been published yet.
/// Bounded by [`ACTIVE_DEADLINE`], and a publication that never lands panics naming what the
/// group did hold rather than hanging.
async fn published(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    least: usize,
) -> Vec<String> {
    let started = std::time::Instant::now();
    let mut last = Vec::new();
    while started.elapsed() < ACTIVE_DEADLINE {
        let held = messages_in_group(router, stream).await;
        if held.len() >= least {
            return held;
        }
        last = held;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: the import's own records never reached {} in stream {stream}, last \
         {last:?}",
        state::IMPORT_LOG_GROUP_NAME
    )
}

/// One record parsed as the JSON object a DROPPED ROW's record is.
fn parsed(case: &str, message: &str) -> Value {
    serde_json::from_str(message).unwrap_or_else(|_| {
        panic!("case {case:?}: a dropped row's record is one JSON object, got {message}")
    })
}

/// What a row's source carries.
enum Source {
    /// One object of DynamoDB JSON lines, each line the literal text given — so a line that
    /// is no item at all can be one of them.
    Lines(&'static [&'static str]),
    /// One CSV object: the header row and the data rows, as the source carries them.
    Csv(&'static str),
}

impl Source {
    /// The bytes the object store holds for this source.
    fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Lines(lines) => lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>()
                .into_bytes(),
            Self::Csv(text) => text.as_bytes().to_vec(),
        }
    }

    /// The `InputFormat` the request names for it.
    fn input_format(&self) -> &'static str {
        match self {
            Self::Lines(_) => state::INPUT_FORMAT_DYNAMODB_JSON,
            Self::Csv(_) => state::INPUT_FORMAT_CSV,
        }
    }
}

/// The key schema the imported table is declared with.
enum Schema {
    /// One string partition key, `Part`.
    Partition,
    /// A string partition key `Part` and a string sort key `Sort`, so a row that gives no
    /// value for `Sort` is a row the schema cannot key.
    PartitionAndSort,
    /// One NUMBER partition key, `Count`, so a CSV cell under that column has to carry a
    /// number.
    Number,
}

impl Schema {
    /// The `TableCreationParameters` members declaring it.
    fn declared(&self) -> (Value, Value) {
        match self {
            Self::Partition => (
                json!([{"AttributeName": "Part", "KeyType": "HASH"}]),
                json!([{"AttributeName": "Part", "AttributeType": "S"}]),
            ),
            Self::PartitionAndSort => (
                json!([
                    {"AttributeName": "Part", "KeyType": "HASH"},
                    {"AttributeName": "Sort", "KeyType": "RANGE"},
                ]),
                json!([
                    {"AttributeName": "Part", "AttributeType": "S"},
                    {"AttributeName": "Sort", "AttributeType": "S"},
                ]),
            ),
            Self::Number => (
                json!([{"AttributeName": "Count", "KeyType": "HASH"}]),
                json!([{"AttributeName": "Count", "AttributeType": "N"}]),
            ),
        }
    }
}

/// One row of the publication table: the source an import reads and what its task then has
/// to have reported about itself.
struct Published {
    case: &'static str,
    table: &'static str,
    bucket: &'static str,
    source: Source,
    schema: Schema,
    /// The `ImportStatus` the task settles into.
    status: &'static str,
    /// The `FailureCode` it settles with, where it fails.
    failure_code: Option<&'static str>,
    /// The rows it must report having dropped: each the row's ordinal inside the source
    /// object and the sentence it was dropped with. Empty for a task that dropped none.
    dropped: Vec<(i64, String)>,
    /// "The total number of items processed from the source file".
    processed: i64,
    /// "The number of items successfully imported into the new table".
    imported: i64,
}

/// The key the source object of one row is written under.
fn source_key(table: &str) -> String {
    format!("{table}/source")
}

/// One import request reading `bucket` under this row's own prefix.
fn import_request(row: &Published) -> Value {
    let (key_schema, attribute_definitions) = row.schema.declared();
    json!({
        "S3BucketSource": {"S3Bucket": row.bucket, "S3KeyPrefix": source_key(row.table)},
        "InputFormat": row.source.input_format(),
        "TableCreationParameters": {
            "TableName": row.table,
            "KeySchema": key_schema,
            "AttributeDefinitions": attribute_definitions,
            "BillingMode": "PAY_PER_REQUEST",
        },
    })
}

/// The row whose source carries one row the key schema cannot key, under the table name
/// given — the shared row of the suites that need a task which dropped something.
fn one_dropped_row(case: &'static str, table: &'static str) -> Published {
    Published {
        case,
        table,
        bucket: BUCKET,
        source: Source::Lines(&[
            r#"{"Item": {"Part": {"S": "one"}, "Sort": {"S": "a"}}}"#,
            r#"{"Item": {"Part": {"S": "two"}}}"#,
        ]),
        schema: Schema::PartitionAndSort,
        status: state::IMPORT_STATUS_FAILED,
        failure_code: Some(state::IMPORT_FAILURE_ITEM_VALIDATION),
        dropped: vec![(2, state::missing_item_key_message("Sort"))],
        processed: 2,
        imported: 1,
    }
}

/// The rows of the table, built where a row's expected sentence is one this service states
/// through a published helper.
fn rows() -> Vec<Published> {
    vec![
        Published {
            case: "every row applies",
            table: "Logged.applied",
            bucket: BUCKET,
            source: Source::Lines(&[
                r#"{"Item": {"Part": {"S": "one"}}}"#,
                r#"{"Item": {"Part": {"S": "two"}}}"#,
            ]),
            schema: Schema::Partition,
            status: state::IMPORT_STATUS_COMPLETED,
            failure_code: None,
            dropped: Vec::new(),
            processed: 2,
            imported: 2,
        },
        Published {
            case: "two records on one key are one item and no dropped row",
            table: "Logged.duplicated",
            bucket: BUCKET,
            source: Source::Lines(&[
                r#"{"Item": {"Part": {"S": "same"}, "Note": {"S": "first"}}}"#,
                r#"{"Item": {"Part": {"S": "same"}, "Note": {"S": "second"}}}"#,
            ]),
            schema: Schema::Partition,
            status: state::IMPORT_STATUS_COMPLETED,
            failure_code: None,
            dropped: Vec::new(),
            processed: 2,
            imported: 2,
        },
        one_dropped_row("a row the key schema cannot key", "Logged.unkeyed"),
        Published {
            case: "a record that carries no item",
            table: "Logged.unreadable",
            bucket: BUCKET,
            source: Source::Lines(&[
                "this line is not an item",
                r#"{"Item": {"Part": {"S": "two"}}}"#,
            ]),
            schema: Schema::Partition,
            status: state::IMPORT_STATUS_FAILED,
            failure_code: Some(state::IMPORT_FAILURE_ITEM_VALIDATION),
            dropped: vec![(
                1,
                format!(
                    "The record is not an item in the {} format.",
                    state::INPUT_FORMAT_DYNAMODB_JSON
                ),
            )],
            processed: 2,
            imported: 1,
        },
        Published {
            case: "a CSV cell outside the type the table declares",
            table: "Logged.mistyped",
            bucket: BUCKET,
            source: Source::Csv("Count,Note\n7,ok\nnot-a-number,bad\n"),
            schema: Schema::Number,
            status: state::IMPORT_STATUS_FAILED,
            failure_code: Some(state::IMPORT_FAILURE_ITEM_VALIDATION),
            dropped: vec![(
                2,
                "The Count field does not carry a value of the N type the table declares \
                 for it."
                    .to_string(),
            )],
            processed: 2,
            imported: 1,
        },
        Published {
            case: "a source nothing holds",
            table: "Logged.sourceless",
            bucket: MISSING_BUCKET,
            source: Source::Lines(&[r#"{"Item": {"Part": {"S": "one"}}}"#]),
            schema: Schema::Partition,
            status: state::IMPORT_STATUS_FAILED,
            failure_code: Some(state::IMPORT_FAILURE_NO_SUCH_BUCKET),
            dropped: Vec::new(),
            processed: 0,
            imported: 0,
        },
    ]
}

/// Accept the import of `row`, having written its source where the row says it is, and answer
/// `(ImportArn, the import's id)`.
async fn started_import(router: &MultiServiceRouter, row: &Published) -> (String, String) {
    if row.bucket == BUCKET {
        put_object(
            router,
            row.bucket,
            &format!("{}.data", source_key(row.table)),
            row.source.bytes(),
        )
        .await;
    }
    let started = ok(router, "ImportTable", import_request(row)).await["ImportTableDescription"]
        .clone();
    let arn = started["ImportArn"].as_str().unwrap_or_default().to_string();
    let import_id = arn.rsplit('/').next().unwrap_or_default().to_string();
    assert!(
        !import_id.is_empty(),
        "case {:?}: the accepted import reports an ARN carrying its id, got {started}",
        row.case
    );
    (arn, import_id)
}

/// Poll `DescribeImport` until the import leaves `IN_PROGRESS`, answering the description it
/// reported then — the CONDITION the clock owes a started import, bounded by
/// [`ACTIVE_DEADLINE`].
async fn described_when_settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let started = std::time::Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < ACTIVE_DEADLINE {
        let described = ok(router, "DescribeImport", json!({"ImportArn": arn})).await
            ["ImportTableDescription"]
            .clone();
        if described["ImportStatus"] != json!(state::IMPORT_STATUS_IN_PROGRESS) {
            return described;
        }
        last = described;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the import {arn} never left IN_PROGRESS, last {last}")
}

#[tokio::test]
async fn every_import_task_publishes_the_start_line_and_one_record_per_dropped_row() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;

    for row in rows() {
        let (arn, import_id) = started_import(&router, &row).await;

        // The stream the task reports itself in is the import's own, named by its id.
        let streams = log_streams(&router, &import_id).await;
        assert_eq!(
            streams,
            vec![import_id.clone()],
            "case {:?}: the task's records live in ONE stream of the imports' log group, \
             named by the import's id, got {streams:?}",
            row.case
        );

        // The start line, and one record per dropped row — in that order, and nothing else.
        let expected = row.dropped.len() + 1;
        let records = published(&router, row.case, &import_id, expected).await;
        assert_eq!(
            records.len(),
            expected,
            "case {:?}: the task publishes its start line and {} dropped row(s) and nothing \
             else, got {records:?}",
            row.case,
            row.dropped.len()
        );
        let line = start_line(&arn);
        assert_eq!(
            records.first(),
            Some(&line),
            "case {:?}: the first record is exactly the start line {line:?}, got {records:?}",
            row.case
        );

        for (at, (index, reason)) in row.dropped.iter().enumerate() {
            let dropped = parsed(row.case, &records[at + 1]);
            assert_eq!(
                (
                    dropped["importArn"].clone(),
                    dropped["itemS3Pointer"]["s3Bucket"].clone(),
                    dropped["itemS3Pointer"]["s3Key"].clone(),
                    dropped["itemS3Pointer"]["recordIndex"].clone(),
                    dropped["errorMessage"].clone(),
                ),
                (
                    json!(arn),
                    json!(row.bucket),
                    json!(format!("{}.data", source_key(row.table))),
                    json!(index),
                    json!(reason),
                ),
                "case {:?}: the dropped row is reported where it came from and why, got \
                 {dropped}",
                row.case
            );
            assert!(
                dropped.get("importStatus").is_none(),
                "case {:?}: a dropped row's record reports the row, not the task's status, \
                 got {dropped}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_task_that_has_ended_leaves_no_further_record_in_the_group() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;

    // Both ways a task can end: one that applied every row it read, and one that dropped a
    // row — neither reports its outcome in the group.
    let cases = [
        Published {
            case: "a task that applied every row it read",
            table: "Ended.clean",
            bucket: BUCKET,
            source: Source::Lines(&[
                r#"{"Item": {"Part": {"S": "same"}, "Note": {"S": "first"}}}"#,
                r#"{"Item": {"Part": {"S": "same"}, "Note": {"S": "second"}}}"#,
                r#"{"Item": {"Part": {"S": "solo"}}}"#,
            ]),
            schema: Schema::Partition,
            status: state::IMPORT_STATUS_COMPLETED,
            failure_code: None,
            dropped: Vec::new(),
            processed: 3,
            imported: 3,
        },
        one_dropped_row("a task that dropped a row", "Ended.dropped"),
    ];

    for row in cases {
        let (arn, import_id) = started_import(&router, &row).await;
        let expected = published(&router, row.case, &import_id, row.dropped.len() + 1).await;
        let line = start_line(&arn);
        assert_eq!(
            expected.first(),
            Some(&line),
            "case {:?}: the running task's first record is the start line {line:?}, got \
             {expected:?}",
            row.case
        );

        // The outcome is what the import's READER answers, at the instant the clock owes it.
        let described = described_when_settled(&router, row.case, &arn).await;
        assert_eq!(
            (
                described["ImportStatus"].clone(),
                described["ErrorCount"].clone(),
                described["ProcessedItemCount"].clone(),
                described["ImportedItemCount"].clone(),
                described["FailureCode"].clone(),
            ),
            (
                json!(row.status),
                json!(row.dropped.len()),
                json!(row.processed),
                json!(row.imported),
                row.failure_code.map_or(Value::Null, |code| json!(code)),
            ),
            "case {:?}: DescribeImport reports the outcome of the task, got {described}",
            row.case
        );

        // And the group holds what it held while the task ran, for a window past the end of
        // the task: no record of the status it settled into, the instant it ended or the
        // figures it counted. Read both through the group and stream by stream.
        let holding = std::time::Instant::now();
        while holding.elapsed() < state::STATUS_TRANSITION {
            let in_group = messages_in_group(&router, &import_id).await;
            assert_eq!(
                in_group,
                expected,
                "case {:?}: the ended task's log group holds its start line and its dropped \
                 row(s) and nothing more, got {in_group:?}",
                row.case
            );
            let in_stream = messages_in_stream(&router, &import_id).await;
            assert_eq!(
                in_stream,
                expected,
                "case {:?}: the ended task's own stream holds the same records the group \
                 reports, got {in_stream:?}",
                row.case
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

#[tokio::test]
async fn the_published_records_answer_every_read_of_the_group() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;
    let row = one_dropped_row(
        "a source carrying one row the key schema cannot key",
        "Logged.readable",
    );
    let (arn, import_id) = started_import(&router, &row).await;
    let started = ok(&router, "DescribeImport", json!({"ImportArn": arn.clone()})).await
        ["ImportTableDescription"]
        .clone();
    let start_ms = (started["StartTime"].as_f64().unwrap_or_default() * 1000.0) as i64;
    let records = published(&router, row.case, &import_id, row.dropped.len() + 1).await;

    // Every way a client reads one import's records out of the group it shares with every
    // other import: by stream name, by the stream-name prefix the import's id is, from the
    // instant the import began, and over the whole group.
    let reads = [
        (
            "by stream name",
            json!({
                "logGroupName": state::IMPORT_LOG_GROUP_NAME,
                "logStreamNames": [import_id.clone()],
            }),
        ),
        (
            "by the import id as the stream-name prefix",
            json!({
                "logGroupName": state::IMPORT_LOG_GROUP_NAME,
                "logStreamNamePrefix": import_id.clone(),
            }),
        ),
        (
            "from the instant the import began",
            json!({
                "logGroupName": state::IMPORT_LOG_GROUP_NAME,
                "logStreamNamePrefix": import_id.clone(),
                "startTime": start_ms,
            }),
        ),
        (
            "over the whole group",
            json!({"logGroupName": state::IMPORT_LOG_GROUP_NAME}),
        ),
    ];
    for (case, request) in reads {
        let answered = ok_logs(&router, "FilterLogEvents", request.clone()).await;
        let read: Vec<String> = answered["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|event| event["logStreamName"] == json!(import_id))
            .filter_map(|event| event["message"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            read, records,
            "case {case:?}: FilterLogEvents {request} reports the task's records, got \
             {answered}"
        );
    }
    let per_stream = messages_in_stream(&router, &import_id).await;
    assert_eq!(
        per_stream, records,
        "case the per-stream reader: GetLogEvents reports the task's records, got \
         {per_stream:?}"
    );

    // And the stream itself reports the instants of what it holds, which is how a client
    // that lists the group's streams sees that the import reported anything at all. Not its
    // `storedBytes`: "As of June 17, 2019, this parameter is no longer supported for log
    // streams, and is always reported as zero" (`LogStream$storedBytes`).
    let described = ok_logs(
        &router,
        "DescribeLogStreams",
        json!({
            "logGroupName": state::IMPORT_LOG_GROUP_NAME,
            "logStreamNamePrefix": import_id.clone(),
        }),
    )
    .await;
    let stream = described["logStreams"][0].clone();
    assert!(
        stream["firstEventTimestamp"].as_i64().is_some_and(|at| at > 0)
            && stream["lastEventTimestamp"].as_i64().is_some_and(|at| at > 0),
        "case the stream's own figures: the import's stream reports the records it holds, \
         got {described}"
    );
}

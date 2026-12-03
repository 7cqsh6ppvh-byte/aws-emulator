// SPDX-License-Identifier: CC0-1.0

//! What one import task REPORTS ABOUT ITSELF to CloudWatch Logs.
//!
//! The rule these tests pin: an import task publishes its own record into the log group the
//! import names (`ImportTableDescription$CloudWatchLogGroupArn`), in a log stream of its own
//! named by the import's id, carrying
//!
//! 1. the record of the task BEGINNING, as soon as the import is accepted;
//! 2. one record per ROW the task read and could not apply, naming the source object and the
//!    row's ordinal inside it and the sentence this service states for the defect — the only
//!    record of which rows an import dropped, since the figures the import reports count them
//!    without naming any; and
//! 3. the record of how the task ENDED: the status it settled into, every figure it counted
//!    and the reason it failed where it failed.
//!
//! A row the task APPLIED is reported in none of them, which is what tells an operator that
//! two source records with the same primary key were one item rather than a dropped row.
//!
//! The rows span what the rule generalises over: the source format (DynamoDB JSON and CSV),
//! the class of defect a row is dropped for (a record that carries no item, a row the key
//! schema cannot key, a cell outside the type the table declares for it), a source every row
//! of which applies, a source whose records collapse onto one key, and a source that could
//! not be read at all.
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

/// The records the stream `stream` of the imports' log group holds, in the order it holds
/// them, each parsed as the JSON object one log event carries.
///
/// Polled for the CONDITION the import's publication is: a task publishes at least the two
/// records of it beginning and ending, so a stream reporting fewer than `least` records has
/// not been published yet. Bounded by [`ACTIVE_DEADLINE`], and a publication that never
/// lands panics naming what the group did hold rather than hanging.
async fn published(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    least: usize,
) -> Vec<Value> {
    let started = std::time::Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < ACTIVE_DEADLINE {
        let answered = ok_logs(
            router,
            "FilterLogEvents",
            json!({
                "logGroupName": state::IMPORT_LOG_GROUP_NAME,
                "logStreamNames": [stream],
            }),
        )
        .await;
        let events = answered["events"].as_array().cloned().unwrap_or_default();
        if events.len() >= least {
            return events
                .iter()
                .map(|event| {
                    let message = event["message"].as_str().unwrap_or_default();
                    serde_json::from_str(message).unwrap_or_else(|_| {
                        panic!("case {case:?}: every published record is one JSON object, got {message}")
                    })
                })
                .collect();
        }
        last = answered;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: the import's own records never reached {} in stream {stream}, last \
         {last}",
        state::IMPORT_LOG_GROUP_NAME
    )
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
        Published {
            case: "a row the key schema cannot key",
            table: "Logged.unkeyed",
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
        },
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

#[tokio::test]
async fn every_import_task_publishes_its_own_record_to_the_imports_log_group() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;

    for row in rows() {
        if row.bucket == BUCKET {
            put_object(
                &router,
                row.bucket,
                &format!("{}.data", source_key(row.table)),
                row.source.bytes(),
            )
            .await;
        }
        let started = ok(&router, "ImportTable", import_request(&row)).await
            ["ImportTableDescription"]
            .clone();
        let arn = started["ImportArn"].as_str().unwrap_or_default().to_string();
        let import_id = arn.rsplit('/').next().unwrap_or_default().to_string();
        assert!(
            !import_id.is_empty(),
            "case {:?}: the accepted import reports an ARN carrying its id, got {started}",
            row.case
        );

        // The stream the task reports itself in is the import's own, named by its id.
        let streams = log_streams(&router, &import_id).await;
        assert_eq!(
            streams,
            vec![import_id.clone()],
            "case {:?}: the task's records live in ONE stream of the imports' log group, \
             named by the import's id, got {streams:?}",
            row.case
        );

        // Beginning, one record per dropped row, and ending.
        let expected = row.dropped.len() + 2;
        let records = published(&router, row.case, &import_id, expected).await;
        assert_eq!(
            records.len(),
            expected,
            "case {:?}: the task reports beginning, {} dropped row(s) and ending, got \
             {records:?}",
            row.case,
            row.dropped.len()
        );
        for record in &records {
            assert_eq!(
                record["importArn"],
                json!(arn),
                "case {:?}: every record names the import it is about, got {record}",
                row.case
            );
        }

        let began = &records[0];
        assert_eq!(
            (
                began["importStatus"].clone(),
                began["inputFormat"].clone(),
                began["s3Bucket"].clone(),
                began["s3KeyPrefix"].clone(),
            ),
            (
                json!(state::IMPORT_STATUS_IN_PROGRESS),
                json!(row.source.input_format()),
                json!(row.bucket),
                json!(source_key(row.table)),
            ),
            "case {:?}: the first record reports the task beginning on the source the \
             request named, got {began}",
            row.case
        );

        for (at, (index, reason)) in row.dropped.iter().enumerate() {
            let dropped = &records[at + 1];
            assert_eq!(
                (
                    dropped["itemS3Pointer"]["s3Bucket"].clone(),
                    dropped["itemS3Pointer"]["s3Key"].clone(),
                    dropped["itemS3Pointer"]["recordIndex"].clone(),
                    dropped["errorMessage"].clone(),
                ),
                (
                    json!(row.bucket),
                    json!(format!("{}.data", source_key(row.table))),
                    json!(index),
                    json!(reason),
                ),
                "case {:?}: the dropped row is reported where it came from and why, got \
                 {dropped}",
                row.case
            );
        }

        let ended = records.last().expect("the task reports how it ended");
        assert_eq!(
            (
                ended["importStatus"].clone(),
                ended["errorCount"].clone(),
                ended["processedItemCount"].clone(),
                ended["importedItemCount"].clone(),
                ended["failureCode"].clone(),
            ),
            (
                json!(row.status),
                json!(row.dropped.len()),
                json!(row.processed),
                json!(row.imported),
                row.failure_code.map_or(Value::Null, |code| json!(code)),
            ),
            "case {:?}: the last record reports the status the task settled into and every \
             figure it counted, got {ended}",
            row.case
        );
    }
}

#[tokio::test]
async fn the_published_records_answer_every_read_of_the_group() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;
    let row = Published {
        case: "a source carrying one row the key schema cannot key",
        table: "Logged.readable",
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
    };
    put_object(
        &router,
        row.bucket,
        &format!("{}.data", source_key(row.table)),
        row.source.bytes(),
    )
    .await;
    let started = ok(&router, "ImportTable", import_request(&row)).await
        ["ImportTableDescription"]
        .clone();
    let arn = started["ImportArn"].as_str().unwrap_or_default().to_string();
    let import_id = arn.rsplit('/').next().unwrap_or_default().to_string();
    let start_ms = (started["StartTime"].as_f64().unwrap_or_default() * 1000.0) as i64;
    let records = published(&router, row.case, &import_id, row.dropped.len() + 2).await;

    // Every way a client reads one import's records out of the group it shares with every
    // other import: by stream name, by the stream-name prefix the import's id is, from the
    // instant the import began, and through the per-stream reader.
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
        let read: Vec<Value> = answered["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|event| event["logStreamName"] == json!(import_id))
            .collect();
        assert_eq!(
            read.len(),
            records.len(),
            "case {case:?}: FilterLogEvents {request} reports the task's records, got \
             {answered}"
        );
    }
    let answered = ok_logs(
        &router,
        "GetLogEvents",
        json!({
            "logGroupName": state::IMPORT_LOG_GROUP_NAME,
            "logStreamName": import_id.clone(),
            "startFromHead": true,
        }),
    )
    .await;
    assert_eq!(
        answered["events"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        records.len(),
        "case the per-stream reader: GetLogEvents reports the task's records, got {answered}"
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

#[tokio::test]
async fn the_published_outcome_is_the_one_the_import_reader_reports() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;
    let row = Published {
        case: "a source carrying one row the key schema cannot key",
        table: "Logged.agreed",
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
    };
    put_object(
        &router,
        row.bucket,
        &format!("{}.data", source_key(row.table)),
        row.source.bytes(),
    )
    .await;
    let arn = ok(&router, "ImportTable", import_request(&row)).await["ImportTableDescription"]
        ["ImportArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let import_id = arn.rsplit('/').next().unwrap_or_default().to_string();
    let records = published(&router, row.case, &import_id, row.dropped.len() + 2).await;
    let ended = records.last().expect("the task reports how it ended").clone();

    // The CONDITION the clock owes a started import: its own span, after which the reader
    // reports the status the task settled into. Polled rather than slept out.
    let started = std::time::Instant::now();
    let mut described = Value::Null;
    while started.elapsed() < ACTIVE_DEADLINE {
        described = ok(&router, "DescribeImport", json!({"ImportArn": arn.clone()})).await
            ["ImportTableDescription"]
            .clone();
        if described["ImportStatus"] != json!(state::IMPORT_STATUS_IN_PROGRESS) {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    assert_eq!(
        (
            described["ImportStatus"].clone(),
            described["ErrorCount"].clone(),
            described["ProcessedItemCount"].clone(),
            described["ImportedItemCount"].clone(),
            described["FailureCode"].clone(),
        ),
        (
            ended["importStatus"].clone(),
            ended["errorCount"].clone(),
            ended["processedItemCount"].clone(),
            ended["importedItemCount"].clone(),
            ended["failureCode"].clone(),
        ),
        "case {:?}: the record the task published and the record DescribeImport reports \
         answer the same outcome, got {described} against {ended}",
        row.case
    );
}

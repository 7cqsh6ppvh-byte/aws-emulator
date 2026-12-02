// SPDX-License-Identifier: CC0-1.0

//! What becomes of a batch an event source mapping is still attempting when its records pass
//! the mapping's own record age, end to end over the wire with Amazon Kinesis and Amazon SQS
//! mounted beside Lambda on ONE engine — so the records are put where a client puts them, the
//! handler really runs, and what the mapping recorded is read off the queue where a client
//! reads it.
//!
//! The RULE asserted over the table below: `MaximumRecordAgeInSeconds` is "Discard records
//! older than the specified age. The default value is infinite (-1)"
//! (`smithy_query(query="operation", operation="CreateEventSourceMapping")`), and
//! `MaximumRetryAttempts` is "Discard records after the specified number of retries. The
//! default value is infinite (-1). When set to infinite (-1), failed records are retried until
//! the record expires" — so the age is the OTHER end of the same give-up: once the records of a
//! batch the mapping keeps failing on are older than it, the mapping stops attempting that
//! batch, writes exactly one record describing it to the destination its
//! `DestinationConfig$OnFailure` names, and reads the shard on from past it, so the records
//! behind the one it gave up on are still delivered. The record describes the BATCH — the
//! function, WHICH of the two give-ups ended it, how many attempts it had and what the last of
//! them answered, beside the stream, the shard, the sequence-number window it covers and how
//! many records it held — and never the record payloads.
//!
//! Every row's verdict is a consequence of the handler having been invoked with the batch: the
//! function's package RUNS and forwards each record it was handed to a queue of its own before
//! it refuses the batch, so an attempt this suite counts is one the handler recorded itself.
//!
//! The rows differ along what the rule generalises over: how many retries the mapping allows
//! (the infinite default, a finite count the age runs out first), how many records the batch
//! holds (one, several) and where in it the record the handler refuses sits.
//!
//! The record age a row states is the one tight limit it is about. Every other wait is
//! generous and looks again until what it waits for is there, so nothing here depends on how
//! fast the host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_failure_destination::{given_queue, sqs};
use crate::kinesis_event_source_delivery::{given_stream, kinesis, lambda, LOOK_AGAIN};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound, and where `CreateEventSourceMapping` is.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";
/// See [`FUNCTIONS_URI`].
const MAPPINGS_URI: &str = "/2015-03-31/event-source-mappings";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. No IAM is
/// mounted here, so nothing is known about it and nothing is withheld for it.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The runtime every function below is created with, and the handler its package exposes.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// How long one invocation is given, as the function's own `Timeout`: well past what an
/// interpreted run needs, because what is under test is the discard and not how fast an
/// interpreter gets through a handler.
const FUNCTION_TIMEOUT: i64 = 30;

/// The `StartingPosition` that reads the records sitting in the stream: "Required for Amazon
/// Kinesis and Amazon DynamoDB Stream event sources".
const TRIM_HORIZON: &str = "TRIM_HORIZON";

/// The `BatchSize` every mapping below reads with, above every row's record count, so what a
/// row puts on the stream is read as ONE batch.
const BATCH_SIZE: i64 = 10;

/// The `MaximumBatchingWindowInSeconds` every mapping below states: the stream default, which
/// asks for no wait before a batch is handed over.
const BATCHING_WINDOW: i64 = 0;

/// The `MaximumRecordAgeInSeconds` every mapping below states — a finite age inside the range
/// the member admits (`@range(min: -1, max: 604800)`), and the ONE tight limit these rows are
/// about: long enough that the batch is read and attempted well before it passes, short enough
/// that a row does not wait minutes for the give-up it asserts.
const MAXIMUM_RECORD_AGE: i64 = 5;

/// The marker a record carries to be one the handler refuses. Nothing in the emulator reads
/// it: it is read by the handler, out of the record's own data.
const POISON: &str = "poison";

/// The record every row writes once the batch before it has been discarded: its delivery is
/// what shows the shard read ON from past the records the mapping gave up on.
const BEHIND: &str = "behind-ok";

/// The values the record of a discarded batch carries on the WIRE, written out here rather
/// than imported from the emulator so a change to either side of them fails a row.
///
/// Source: AWS's published on-failure record for a stream event source — the schema version
/// the record carries, the condition it reports for a batch whose records passed the age the
/// mapping allows them, and the member a Kinesis batch is described under.
const RECORD_SCHEMA_VERSION: &str = "1.0";
/// See [`RECORD_SCHEMA_VERSION`].
const CONDITION_RECORD_AGE_EXCEEDED: &str = "RecordAgeExceeded";
/// See [`RECORD_SCHEMA_VERSION`]: the condition a batch whose RETRIES ran out reports instead,
/// which no row here may answer — what ended these batches is the age.
const CONDITION_RETRY_ATTEMPTS_EXHAUSTED: &str = "RetryAttemptsExhausted";
/// See [`RECORD_SCHEMA_VERSION`].
const KINESIS_BATCH_INFO: &str = "KinesisBatchInfo";

/// The environment variable the handler reads the queue it forwards each record it was handed
/// to from.
const RESULTS_QUEUE_URL: &str = "RESULTS_QUEUE_URL";

/// How long a row waits for work the CLOCK owes — the stream and the function settling, the
/// mapping settling, the batch being attempted and given up on, and its record reaching the
/// destination.
///
/// A ceiling on PATIENCE, never a span anything counts on: every wait looks again until what it
/// waits for is there or this deadline passes.
const BUDGET: Duration = Duration::from_secs(120);

/// One row: how many retries the mapping allows beside the record age, and which records the
/// batch it gives up on holds.
struct Row {
    case: &'static str,
    /// A name no other row uses, for every resource the row creates.
    name: &'static str,
    /// The `MaximumRetryAttempts` the mapping states, or `None` for the infinite default the
    /// member documents, which retries "until the record expires".
    retries: Option<i64>,
    /// The data of each record put on the stream once the mapping is reading, in order: one of
    /// them carries [`POISON`], which is what the handler refuses the batch for.
    batch: &'static [&'static str],
}

/// The rows: each retry allowance the age has to end, and each place the refused record can sit
/// in the batch.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a batch of one refused record, the infinite retry default",
            name: "solo",
            retries: None,
            batch: &["solo-poison"],
        },
        Row {
            case: "a batch of three records the age ends before its retry count does",
            name: "mid",
            retries: Some(100),
            batch: &["head-ok", "mid-poison", "tail-ok"],
        },
    ]
}

/// Lambda, Kinesis and Amazon SQS on ONE engine, as `core/router/src/lib.rs` mounts them: the
/// mapping's event source is a stream of this emulator, the destination it records a discarded
/// batch at is a queue of this emulator, and the handler's own SDK call is dispatched back into
/// this same router.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// The handler every row runs: it forwards the data of every record of the batch it was handed
/// to the queue its environment names, and only then raises for a batch holding the marker — so
/// an attempt is recorded whether or not it ends in an error, and a record the mapping delivered
/// is one the handler really saw.
fn handler_source() -> String {
    format!(
        r#"
import base64
import os

import boto3

CLIENT = boto3.client("sqs")
URL = os.environ["{RESULTS_QUEUE_URL}"]
MARKER = "{POISON}"


def lambda_handler(event, context):
    refused = []
    for record in event["Records"]:
        if record["eventSource"] != "aws:kinesis":
            raise ValueError("eventSource is " + repr(record["eventSource"]))
        text = base64.b64decode(record["kinesis"]["data"]).decode()
        CLIENT.send_message(QueueUrl=URL, MessageBody=text)
        if MARKER in text:
            refused.append(text)
    if refused:
        raise RuntimeError("the handler cannot process " + ",".join(refused))
    return {{"processed": len(event["Records"])}}
"#
    )
}

/// A function whose package RUNS [`handler_source`], told through its environment which queue
/// to forward to, waited out to `Active`.
async fn given_function(router: &MultiServiceRouter, case: &str, name: &str, results_url: &str) {
    let (status, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Environment": { "Variables": { RESULTS_QUEUE_URL: results_url } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&handler_source())),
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

/// The mapping of `function` onto `stream_arn`, with the row's retry allowance, the record age
/// beside it and the queue `destination` names as where a batch it gives up on is recorded;
/// answers its UUID and the `FunctionArn` it reports.
async fn given_mapping(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    stream_arn: &str,
    retries: Option<i64>,
    destination: &str,
) -> (String, String) {
    let mut body = json!({
        "FunctionName": function,
        "EventSourceArn": stream_arn,
        "StartingPosition": TRIM_HORIZON,
        "BatchSize": BATCH_SIZE,
        "MaximumBatchingWindowInSeconds": BATCHING_WINDOW,
        "BisectBatchOnFunctionError": false,
        "MaximumRecordAgeInSeconds": MAXIMUM_RECORD_AGE,
        "DestinationConfig": { "OnFailure": { "Destination": destination } },
        "Enabled": true,
    });
    if let Some(retries) = retries {
        body["MaximumRetryAttempts"] = json!(retries);
    }
    let (status, created) = lambda(router, "POST", MAPPINGS_URI, &body).await;
    assert_eq!(
        status, 202,
        "case {case:?}: CreateEventSourceMapping answered {status} {created}"
    );
    assert_eq!(
        created["MaximumRecordAgeInSeconds"],
        json!(MAXIMUM_RECORD_AGE),
        "case {case:?}: the mapping must hold the record age it was created with, got {created}"
    );
    let uuid = created["UUID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {created}"))
        .to_string();
    let function_arn = created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no FunctionArn in {created}"))
        .to_string();
    (uuid, function_arn)
}

/// Wait until the mapping reports the state its `Enabled` setting asked for, which is the state
/// it polls its stream in: the move is owed by the CLOCK, so this looks again rather than
/// waiting out a span of its own.
async fn await_enabled(router: &MultiServiceRouter, case: &str, uuid: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, read) = lambda(
            router,
            "GET",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetEventSourceMapping answered {status} {read}"
        );
        if read["State"] == json!("Enabled") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping never reported Enabled: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Put one record per entry of `data` on the stream `stream` names, as ONE `PutRecords` call.
async fn put_records(router: &MultiServiceRouter, case: &str, stream: &str, data: &[&str]) {
    let records: Vec<Value> = data
        .iter()
        .map(|text| {
            json!({
                "Data": base64::engine::general_purpose::STANDARD.encode(text.as_bytes()),
                "PartitionKey": *text,
            })
        })
        .collect();
    let (status, written) = kinesis(
        router,
        "PutRecords",
        &json!({ "StreamName": stream, "Records": records }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRecords answered {status} {written}"
    );
    assert_eq!(
        written["FailedRecordCount"],
        json!(0),
        "case {case:?}: every record must be placed, got {written}"
    );
}

/// Every message visible on the queue `url` addresses right now, removed from it so a later
/// look sees only what arrived after this one.
async fn drained(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let (status, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {received}"
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    for message in &messages {
        let handle = message["ReceiptHandle"].as_str().unwrap_or_default();
        let (status, deleted) = sqs(
            router,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage answered {status} {deleted}"
        );
    }
    messages
}

/// The bodies of every message on the queue `url` addresses, taken off it, as text.
async fn taken_bodies(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    drained(router, case, url)
        .await
        .iter()
        .map(|message| {
            message["Body"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a message with no Body: {message}"))
                .to_string()
        })
        .collect()
}

/// Wait until a message has arrived on the queue `url` addresses, answering everything that was
/// on it — more than one when more than one arrived, which is what makes "exactly one"
/// assertable.
async fn awaited_messages(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let messages = drained(router, case, url).await;
        if !messages.is_empty() {
            return messages;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the record of the batch the record age discarded on {url} \
             within {BUDGET:?}, got nothing"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until `wanted` has been forwarded by the handler, answering every body it forwarded
/// while this waited.
async fn awaited_forwarded(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: &str,
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(taken_bodies(router, case, url).await);
        if seen.iter().any(|body| body == wanted) {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the handler to be handed {wanted:?} within {BUDGET:?}, it \
             was handed {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: once the records of a batch a mapping keeps failing on are older than the age its
/// `MaximumRecordAgeInSeconds` allows, the mapping gives that batch up — exactly one record
/// describing it is written to the destination its `DestinationConfig$OnFailure` names, and the
/// shard reads on from past it, so the record written behind it is delivered.
#[tokio::test]
async fn a_batch_whose_records_pass_the_record_age_is_recorded_and_read_past() {
    for row in rows() {
        let case = row.case;
        let router = emulator();
        let stream = format!("aged-source-{}", row.name);
        let stream_arn = given_stream(&router, case, &stream, 1).await;
        let (letters_url, letters_arn) =
            given_queue(&router, case, &format!("aged-letters-{}", row.name)).await;
        let (results_url, _results_arn) =
            given_queue(&router, case, &format!("aged-results-{}", row.name)).await;
        let function = format!("aged-fn-{}", row.name);
        given_function(&router, case, &function, &results_url).await;
        let (uuid, function_arn) = given_mapping(
            &router,
            case,
            &function,
            &stream_arn,
            row.retries,
            &letters_arn,
        )
        .await;

        // The records go in once the mapping is READING, so the batch is read and attempted
        // while its records are young and passes the age while the mapping is retrying it.
        await_enabled(&router, case, &uuid).await;
        put_records(&router, case, &stream, row.batch).await;

        let messages = awaited_messages(&router, case, &letters_url).await;
        assert_eq!(
            messages.len(),
            1,
            "case {case:?}: exactly one record must be written per batch given up on, got \
             {messages:?}"
        );
        let body = messages[0]["Body"].as_str().unwrap_or_default().to_string();
        let record: Value = serde_json::from_str(&body)
            .unwrap_or_else(|_| panic!("case {case:?}: the record must be JSON: {body}"));

        assert_eq!(
            record["version"],
            json!(RECORD_SCHEMA_VERSION),
            "case {case:?}: the record must carry its schema version, got {record}"
        );
        assert!(
            record["timestamp"]
                .as_str()
                .is_some_and(|at| at.contains('T') && at.len() >= "2026-01-01T00:00:00.000".len()),
            "case {case:?}: the record must be stamped with the instant it was made, got {record}"
        );
        assert_eq!(
            record["requestContext"]["functionArn"],
            json!(function_arn),
            "case {case:?}: the record must name the function the batch was handed to, got \
             {record}"
        );
        assert_eq!(
            record["requestContext"]["condition"],
            json!(CONDITION_RECORD_AGE_EXCEEDED),
            "case {case:?}: the record must say the records' AGE is what ended the batch rather \
             than {CONDITION_RETRY_ATTEMPTS_EXHAUSTED}, got {record}"
        );
        let attempts = record["requestContext"]["approximateInvokeCount"]
            .as_i64()
            .unwrap_or_default();
        assert!(
            attempts >= 1,
            "case {case:?}: the record must count the attempts the batch really had, got {record}"
        );
        assert!(
            record["requestContext"]["requestId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: the record must name the invocation it reports, got {record}"
        );
        // What ended this batch is the CLOCK rather than an answer of the function, so the
        // record describes the batch and the attempts it had, and reports no response of one.
        assert_eq!(
            record.get("responseContext"),
            None,
            "case {case:?}: a batch given up on for its records' age must report no response \
             context, got {record}"
        );

        let info = &record[KINESIS_BATCH_INFO];
        assert_eq!(
            info["streamArn"],
            json!(stream_arn),
            "case {case:?}: the batch must name the stream it was read from, got {record}"
        );
        assert!(
            info["shardId"]
                .as_str()
                .is_some_and(|shard| shard.starts_with("shardId-")),
            "case {case:?}: the batch must name the shard it was read from, got {record}"
        );
        assert_eq!(
            info["batchSize"],
            json!(row.batch.len()),
            "case {case:?}: the batch must report how many records it held, got {record}"
        );
        let start = info["startSequenceNumber"].as_str().unwrap_or_default();
        let end = info["endSequenceNumber"].as_str().unwrap_or_default();
        assert!(
            !start.is_empty() && !end.is_empty(),
            "case {case:?}: the batch must report the window it covers, got {record}"
        );
        if row.batch.len() == 1 {
            assert_eq!(
                start, end,
                "case {case:?}: a batch of one record starts and ends at that record, got {record}"
            );
        } else {
            assert_ne!(
                start, end,
                "case {case:?}: a batch of several records spans a window, got {record}"
            );
        }
        for data in row.batch {
            assert!(
                !body.contains(data),
                "case {case:?}: the record must describe the batch and carry no record \
                 payload, but it holds {data:?}: {body}"
            );
        }

        // The batch was GIVEN UP ON, not left in place: the record written behind it is
        // delivered, which is the shard reading on from past the records that were discarded.
        put_records(&router, case, &stream, &[BEHIND]).await;
        let forwarded = awaited_forwarded(&router, case, &results_url, BEHIND).await;
        assert!(
            forwarded.iter().any(|handed| handed.contains(POISON)),
            "case {case:?}: the mapping must have handed the refused batch over before giving \
             up on it, the handler was handed {forwarded:?}"
        );

        // And nothing more was written to the destination: the record is written per batch
        // given up on, not per pass.
        let again = drained(&router, case, &letters_url).await;
        assert!(
            again.is_empty(),
            "case {case:?}: the destination must hold one record per batch given up on, but a \
             second arrived: {again:?}"
        );
    }
}

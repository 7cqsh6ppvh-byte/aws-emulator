// SPDX-License-Identifier: CC0-1.0

//! A schedule whose target names a KINESIS DATA STREAM is INVOKED: end to end over the real
//! `MultiServiceRouter`, with Amazon Kinesis Data Streams and IAM mounted beside EventBridge
//! Scheduler on ONE engine — so the record is asserted where a consumer observes it, in what
//! `ListShards`/`GetShardIterator`/`GetRecords` report for that stream's shards.
//!
//! RULE: `Target$KinesisParameters` is "the templated target type for the Amazon Kinesis
//! `PutRecord` API operation", so a schedule whose `Target.Arn` names a data stream invokes it
//! by WRITING one record onto that stream per occurrence — acting as `Target.RoleArn` —
//! carrying as the record's data what the occurrence hands its target (`Target.Input`, or this
//! service's own default event for a schedule stating none) and as the record's partition key
//! exactly the `KinesisParameters.PartitionKey` it states. A call that role's permissions
//! withhold writes no record at all.
//!
//! The rows span the class rather than one recorded case: they differ along the payload the
//! schedule hands over (a well-formed JSON object, text that is no JSON at all, a schedule
//! stating no `Input` at all) and along the partition key (a short one, one at the member's
//! modelled `@length` maximum, one carrying characters outside the ASCII range — "partition
//! keys are Unicode strings"). The recurrence kind is spanned too: a one-time `at(...)`
//! schedule and a `rate(...)` series, whose first occurrence is the instant it was written.
//! Two further tests drive the halves that are not a delivery: a grant scoped to ANOTHER
//! stream — whose refused invocation is reported to the schedule's dead-letter queue as the
//! `PutRecord` the attempt carried — and the `@length 1..256` bound the key is held to on both
//! writes.
//!
//! Nothing here waits for a fixed span: a test watches for the CONDITION it expects until a
//! generous deadline, and the one that expects NO record watches a second schedule whose
//! occurrence is LATER — once that one's record is there, the clock has run past the instant
//! the schedule under test named.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{body_document, messages_once};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, seconds_from_now, REGION,
};
use crate::wire_harness::{call_in, clause, envelope, error_code, error_message};

/// How long a test watches for the record it expects. Every schedule below names an instant
/// seconds ahead, so this is room for that plus the clock's tick, the stream's own create and
/// the call, and not a latency expectation of its own.
const PATIENCE: Duration = Duration::from_secs(110);

/// How far ahead a one-time schedule's occurrence is placed.
const OCCURRENCE_IN: u64 = 4;

/// How far ahead the SENTINEL schedule of a test that expects no record is placed: later than
/// the schedule under test, so its own record proves the clock has already performed — or
/// declined — the occurrence under test.
const SENTINEL_IN: u64 = 9;

/// How long one look at a stream waits before looking again.
///
/// A second, rather than the tighter interval the queue suites poll a queue at: Amazon
/// Kinesis bounds the reads this suite watches a stream with PER SHARD — `GetShardIterator`
/// and `GetRecords` each admit five calls a second on one shard — so a look at every shard of
/// a stream stays well inside those bounds at this cadence. It is a polling cadence, not a
/// latency expectation: every wait below ends on the condition it watches for.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// The `x-amz-target` prefix Amazon Kinesis Data Streams names its awsJson1_1 operations
/// under, which is its own service shape's name.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The status a stream serves shards in: `CreateStream` opens one `CREATING`, and a put is
/// made once that create has fallen due.
const STREAM_ACTIVE: &str = "ACTIVE";

/// How many shards each stream below is created with. More than one, so a record is found by
/// reading the stream rather than by reading the only shard it could be on.
const SHARD_COUNT: i64 = 2;

/// The action a schedule's stream target is invoked by, and the one its execution role
/// therefore has to allow.
const PUT_RECORD_ACTION: &str = "kinesis:PutRecord";

/// The action the delivery of a dead-letter message is authorized by — the same
/// `sqs:SendMessage` a queue target's invocation is, which is the grant AWS documents for a
/// schedule's dead-letter queue.
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The longest `KinesisParameters$PartitionKey` the model admits (`@length 1..256`), and the
/// shortest value past it (`smithy_query(query="shape",
/// shape="com.amazonaws.scheduler#KinesisParameters")`).
const MAX_PARTITION_KEY: usize = 256;

/// The dotted member path a clause names that member at: the request-validation walk spells a
/// path as the lowerCamel member names from the root of the request.
const PARTITION_KEY_PATH: &str = "target.kinesisParameters.partitionKey";

/// The emulator: EventBridge Scheduler, Amazon Kinesis Data Streams and IAM on ONE engine —
/// the shape `core/router/src/lib.rs` mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// One awsJson1_1 call against Amazon Kinesis Data Streams, in the Region every resource
/// below lives in.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kinesis.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{KINESIS_TARGET_PREFIX}.{operation}"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/kinesis/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, asserted to have been served.
async fn kinesis_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = kinesis(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Kinesis {operation} answered {status} {answered}"
    );
    answered
}

/// A data stream called `name`, polled until its create has fallen due; answers the ARN a
/// schedule's `Target.Arn` names it by, as that service itself reports it.
///
/// The wait is for the CONDITION: the summary is re-read until the status is `ACTIVE`, or
/// until a budget far beyond any span this emulator owes the transition has passed.
async fn given_stream(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    kinesis_ok(
        router,
        case,
        "CreateStream",
        &json!({ "StreamName": name, "ShardCount": SHARD_COUNT }),
    )
    .await;
    let began = Instant::now();
    loop {
        let described = kinesis_ok(
            router,
            case,
            "DescribeStreamSummary",
            &json!({ "StreamName": name }),
        )
        .await;
        let summary = &described["StreamDescriptionSummary"];
        if summary["StreamStatus"] == json!(STREAM_ACTIVE) {
            return summary["StreamARN"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {described}"))
                .to_string();
        }
        assert!(
            began.elapsed() < PATIENCE,
            "case {case:?}: expected {name} to reach {STREAM_ACTIVE}, got {described}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The shard ids the stream `name` holds, as `ListShards` reports them.
async fn shards(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<String> {
    let listed = kinesis_ok(router, case, "ListShards", &json!({ "StreamName": name })).await;
    listed["Shards"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|shard| shard["ShardId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// One record as this suite reads it: the partition key it landed under and its data, decoded
/// from the base64 a JSON protocol states a blob in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    partition_key: String,
    data: String,
}

/// Every record the stream `name` holds, read through that service's own
/// `ListShards`/`GetShardIterator`/`GetRecords` — so what this answers is what KINESIS holds
/// rather than what the schedule said.
async fn records(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<Written> {
    let mut held = Vec::new();
    for shard_id in shards(router, case, name).await {
        let iterator = kinesis_ok(
            router,
            case,
            "GetShardIterator",
            &json!({
                "StreamName": name,
                "ShardId": shard_id,
                "ShardIteratorType": "TRIM_HORIZON",
            }),
        )
        .await;
        let read = kinesis_ok(
            router,
            case,
            "GetRecords",
            &json!({ "ShardIterator": iterator["ShardIterator"] }),
        )
        .await;
        for record in read["Records"].as_array().cloned().unwrap_or_default() {
            let encoded = record["Data"].as_str().unwrap_or_default();
            let decoded = aws_smithy_types::base64::decode(encoded).unwrap_or_else(|error| {
                panic!("case {case:?}: Record.Data {encoded:?} is not base64: {error}")
            });
            held.push(Written {
                partition_key: record["PartitionKey"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                data: String::from_utf8_lossy(&decoded).to_string(),
            });
        }
    }
    held
}

/// The records the stream `name` holds once it holds at least `wanted` of them, or whatever it
/// holds when [`PATIENCE`] runs out — so a test waits for the CONDITION rather than for a span.
async fn records_once(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: usize,
) -> Vec<Written> {
    let began = Instant::now();
    loop {
        let held = records(router, case, name).await;
        if held.len() >= wanted || began.elapsed() >= PATIENCE {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Write one schedule called `name`, answering what the service reported.
async fn write_schedule(
    router: &MultiServiceRouter,
    method: &str,
    name: &str,
    body: Value,
) -> (u16, Value) {
    call_in(
        router,
        method,
        &format!("/schedules/{name}"),
        REGION,
        Some(body),
    )
    .await
}

/// The same write, asserted to have been served.
async fn given_schedule(router: &MultiServiceRouter, case: &str, name: &str, body: Value) {
    let (status, created) = write_schedule(router, "POST", name, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
}

/// The body of a one-time schedule `in_seconds` ahead, pointed at `stream` under `role`,
/// keyed by `partition_key` and handing over `input` where it states one.
fn one_time(
    stream: &str,
    role: &str,
    partition_key: &str,
    input: Option<&str>,
    in_seconds: u64,
) -> Value {
    let mut target = json!({
        "Arn": stream,
        "RoleArn": role,
        "KinesisParameters": { "PartitionKey": partition_key },
    });
    if let Some(input) = input {
        target["Input"] = json!(input);
    }
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(in_seconds))),
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": target,
    })
}

/// What the record's DATA must be for one row.
#[derive(Debug, Clone, Copy)]
enum Carried {
    /// Exactly the text the schedule's `Target.Input` states.
    Input,
    /// The schedule states no `Input`, so what reaches the stream is this service's own
    /// default event for the occurrence, asserted by the envelope members it carries.
    DefaultEvent,
}

/// One row of the delivery table: the payload the schedule hands over, the key its record is
/// expected under, and what the record's data must be.
struct Row {
    case: &'static str,
    /// `Target.Input`, for a row that states one.
    input: Option<&'static str>,
    /// `Target.KinesisParameters.PartitionKey`, built when the row runs so a row can state a
    /// key of the modelled maximum length.
    partition_key: fn() -> String,
    carried: Carried,
}

const ROWS: &[Row] = &[
    Row {
        // The documented shape of a schedule's payload: "well-formed JSON".
        case: "a well-formed JSON input under a short key",
        input: Some(r#"{"k":"v"}"#),
        partition_key: || "pk".to_string(),
        carried: Carried::Input,
    },
    Row {
        // "For all other target types, a JSON is not required" (`Target$Input`), and a
        // record's data "can be any type of data", so text that is no document reaches the
        // stream as the bytes it is.
        case: "an input that is no JSON at all",
        input: Some("a plain line of text"),
        partition_key: || "orders".to_string(),
        carried: Carried::Input,
    },
    Row {
        // The longest key the member admits (`@length 1..256`): the record lands under it as
        // written, neither truncated nor hashed here.
        case: "a key at the modelled maximum length",
        input: Some(r#"{"n":1}"#),
        partition_key: || "k".repeat(MAX_PARTITION_KEY),
        carried: Carried::Input,
    },
    Row {
        // "Partition keys are Unicode strings" (`PutRecord`), so a key outside the ASCII
        // range is a key like any other.
        case: "a key outside the ASCII range",
        input: Some(r#"{"k":"v"}"#),
        partition_key: || "clé-ü-🔑".to_string(),
        carried: Carried::Input,
    },
    Row {
        // A schedule stating no `Input` at all: what reaches the stream is this service's own
        // default event for the occurrence.
        case: "no Input at all, so the default event reaches the stream",
        input: None,
        partition_key: || "default".to_string(),
        carried: Carried::DefaultEvent,
    },
];

/// Assert the one record of `stream` for one row: it landed under the key the target states,
/// carrying what the occurrence handed over.
fn assert_record(case: &str, row: &Row, key: &str, written: &[Written], schedule_arn: &str) {
    assert_eq!(
        written.len(),
        1,
        "case {case:?}: expected the one occurrence to write one record, got {written:?}"
    );
    let record = &written[0];
    assert_eq!(
        record.partition_key, key,
        "case {case:?}: expected the record under the partition key {key:?}, got {record:?}"
    );
    match row.carried {
        Carried::Input => {
            let expected = row.input.unwrap_or_default();
            assert_eq!(
                record.data, expected,
                "case {case:?}: expected the record's data to be the schedule's Input \
                 {expected:?}, got {record:?}"
            );
        }
        Carried::DefaultEvent => {
            let event: Value = serde_json::from_str(&record.data).unwrap_or_else(|error| {
                panic!("case {case:?}: the default event {record:?} is no document: {error}")
            });
            assert_eq!(
                (event["source"].as_str(), event["detail-type"].as_str()),
                (Some("aws.scheduler"), Some("Scheduled Event")),
                "case {case:?}: expected this service's own scheduled event, got {event}"
            );
            assert_eq!(
                event["resources"],
                json!([schedule_arn]),
                "case {case:?}: expected the event to name the schedule {schedule_arn}, \
                 got {event}"
            );
        }
    }
}

/// Every row: the occurrence writes ONE record onto the stream its ARN names, under the
/// partition key the target states, carrying what the occurrence handed its target.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_target_writes_one_record_under_the_partition_key_it_states() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let stream_name = format!("ingest{index}");
        let stream = given_stream(&emulator, case, &stream_name).await;
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("writer{index}"),
            &[(PUT_RECORD_ACTION, &stream)],
        )
        .await;
        let key = (row.partition_key)();
        let schedule = format!("write{index}");
        given_schedule(
            &emulator,
            case,
            &schedule,
            one_time(&stream, &role, &key, row.input, OCCURRENCE_IN),
        )
        .await;

        // Before the occurrence is waited for: the stream holds nothing, and the schedule
        // holds the block it was written with — the key the record lands under is the one the
        // schedule HOLDS.
        let (status, read) = call_in(
            &emulator,
            "GET",
            &format!("/schedules/{schedule}?groupName=default"),
            REGION,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            read["Target"]["KinesisParameters"],
            json!({ "PartitionKey": key }),
            "case {case:?}: expected the KinesisParameters read back unchanged, got {read}"
        );
        let schedule_arn = read["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no Arn in {read}"))
            .to_string();

        let written = records_once(&emulator, case, &stream_name, 1).await;
        assert_record(case, row, &key, &written, &schedule_arn);
    }
}

/// A RECURRING stream target writes a record at its occurrences too: a `rate(1 minute)`
/// series opens at the instant it is written, so its first occurrence is that instant and the
/// stream holds its record without waiting a period out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_series_pointed_at_a_stream_writes_a_record_at_its_first_occurrence() {
    let case = "a rate series writing a record at its first occurrence";
    let emulator = emulator();
    let stream = given_stream(&emulator, case, "recurring").await;
    let role = given_execution_role_granting(
        &emulator,
        case,
        "recurringwriter",
        &[(PUT_RECORD_ACTION, &stream)],
    )
    .await;
    given_schedule(
        &emulator,
        case,
        "recurring",
        json!({
            "ScheduleExpression": "rate(1 minute)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": stream,
                "RoleArn": role,
                "Input": r#"{"series":"minute"}"#,
                "KinesisParameters": { "PartitionKey": "series" },
            },
        }),
    )
    .await;

    let written = records_once(&emulator, case, "recurring", 1).await;
    assert_eq!(
        written.first(),
        Some(&Written {
            partition_key: "series".to_string(),
            data: r#"{"series":"minute"}"#.to_string(),
        }),
        "case {case:?}: expected the first occurrence of the series to write its record, \
         got {written:?}"
    );
}

/// A put the schedule's own permissions withhold writes NOTHING: a grant on ANOTHER stream
/// authorizes no record on this one, the refused invocation is reported to the schedule's
/// dead-letter queue as the `PutRecord` the attempt carried, and the sentinel proves the clock
/// performed the occurrence all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_put_the_execution_role_withholds_writes_no_record() {
    let case = "a grant scoped to another stream";
    let emulator = emulator();
    let withheld = given_stream(&emulator, case, "withheld").await;
    let elsewhere = given_stream(&emulator, case, "elsewhere").await;
    let sentinel = given_stream(&emulator, case, "sentinel").await;
    let (reports_url, reports_arn) = given_queue(&emulator, case, "reports").await;
    // Granted the action, but only on the OTHER stream — and allowed to report the failure
    // to the dead-letter queue, which is reached by the same `sqs:SendMessage` a queue target
    // is.
    let withheld_role = given_execution_role_granting(
        &emulator,
        case,
        "withheldwriter",
        &[
            (PUT_RECORD_ACTION, elsewhere.as_str()),
            (SEND_MESSAGE_ACTION, reports_arn.as_str()),
        ],
    )
    .await;
    let sentinel_role = given_execution_role_granting(
        &emulator,
        case,
        "sentinelwriter",
        &[(PUT_RECORD_ACTION, &sentinel)],
    )
    .await;
    let mut body = one_time(&withheld, &withheld_role, "pk", Some("{}"), OCCURRENCE_IN);
    body["Target"]["DeadLetterConfig"] = json!({ "Arn": reports_arn });
    given_schedule(&emulator, case, "withheld", body).await;
    given_schedule(
        &emulator,
        case,
        "sentinel",
        one_time(&sentinel, &sentinel_role, "pk", Some("{}"), SENTINEL_IN),
    )
    .await;

    let written = records_once(&emulator, case, "sentinel", 1).await;
    assert_eq!(
        written.len(),
        1,
        "case {case:?}: the granted schedule was never invoked, so nothing is known about \
         the withheld one: got {written:?}"
    );
    let refused = records(&emulator, case, "withheld").await;
    assert!(
        refused.is_empty(),
        "case {case:?}: expected a put the role withholds to write no record, got {refused:?}"
    );
    // ...and no record reached the stream the grant DID name either: the schedule names the
    // stream it points at, not whatever its role happens to allow.
    let allowed = records(&emulator, case, "elsewhere").await;
    assert!(
        allowed.is_empty(),
        "case {case:?}: expected no record on the stream the grant names, got {allowed:?}"
    );
    // The failure the role withheld is reported where a client reads one: the dead-letter
    // queue holds the `PutRecord` the attempt carried, which is the document a client
    // resubmits to replay the invocation.
    let reports = messages_once(&emulator, &reports_url, 1, PATIENCE).await;
    assert_eq!(
        reports.len(),
        1,
        "case {case:?}: expected the withheld invocation to be dead-lettered once, \
         got {reports:?}"
    );
    assert_eq!(
        body_document(&reports[0]),
        json!({
            "StreamARN": withheld,
            "Data": aws_smithy_types::base64::encode("{}".as_bytes()),
            "PartitionKey": "pk",
        }),
        "case {case:?}: expected the report to be the PutRecord the attempt made, \
         got {:?}",
        reports[0]
    );
}

/// The partition key is held to its modelled bound on BOTH writes: a key of the maximum
/// length is accepted and delivered, and the shortest key past it is refused — on a create
/// and on an update of a stored schedule alike, which leaves the stored key as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partition_key_past_the_modelled_maximum_is_refused_on_both_writes() {
    let case = "the partition key at its modelled maximum and one character past it";
    let emulator = emulator();
    let stream = given_stream(&emulator, case, "bounded").await;
    let role = given_execution_role_granting(
        &emulator,
        case,
        "boundedwriter",
        &[(PUT_RECORD_ACTION, &stream)],
    )
    .await;
    let longest = "k".repeat(MAX_PARTITION_KEY);
    let over = "k".repeat(MAX_PARTITION_KEY + 1);
    let expected = envelope(&[clause(
        &over,
        PARTITION_KEY_PATH,
        &format!("Member must have length less than or equal to {MAX_PARTITION_KEY}"),
    )]);

    // A create stating the key one character past the bound is refused, and writes no
    // schedule.
    let (status, refused) = write_schedule(
        &emulator,
        "POST",
        "overlong",
        one_time(&stream, &role, &over, Some("{}"), OCCURRENCE_IN),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str(), error_message(&refused)),
        (400, "ValidationException", expected.clone()),
        "case {case:?}: expected CreateSchedule to refuse the over-long key, got {status} \
         {refused}"
    );

    // The same key at the bound itself is accepted...
    given_schedule(
        &emulator,
        case,
        "bounded",
        one_time(&stream, &role, &longest, Some(r#"{"at":"max"}"#), OCCURRENCE_IN),
    )
    .await;
    // ...and an UPDATE moving it past the bound is refused the same way.
    let (status, refused) = write_schedule(
        &emulator,
        "PUT",
        "bounded",
        one_time(&stream, &role, &over, Some(r#"{"at":"max"}"#), OCCURRENCE_IN),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str(), error_message(&refused)),
        (400, "ValidationException", expected),
        "case {case:?}: expected UpdateSchedule to refuse the over-long key, got {status} \
         {refused}"
    );

    // The refused update left the stored schedule — and so the live series — on the key it
    // was written with, and the occurrence writes its record under that key.
    let (status, read) = call_in(
        &emulator,
        "GET",
        "/schedules/bounded?groupName=default",
        REGION,
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule answered {status} {read}"
    );
    assert_eq!(
        read["Target"]["KinesisParameters"],
        json!({ "PartitionKey": longest }),
        "case {case:?}: expected the refused update to leave the stored key alone, got {read}"
    );
    let written = records_once(&emulator, case, "bounded", 1).await;
    assert_eq!(
        written,
        vec![Written {
            partition_key: longest,
            data: r#"{"at":"max"}"#.to_string(),
        }],
        "case {case:?}: expected the record under the key at the bound, got {written:?}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! Where a Kinesis CHANNEL with a general purpose Amazon S3 destination puts a source record
//! it CANNOT deliver.
//!
//! RULE: a channel reads its source stream in the format that source states — "the format of
//! records on the source stream" (`RecordConfiguration$RecordFormatType`) — so a record whose
//! bytes that format cannot read is a record that cannot be delivered, and such a record goes
//! to the destination's dead-letter queue, "the dead-letter queue configuration for records
//! that cannot be delivered" (`S3DestinationConfiguration$DeadLetterQueueS3Configuration`):
//! into that configuration's own bucket, under "the Amazon S3 key prefix for error records"
//! (`DeadLetterQueueS3Configuration$ErrorOutputPrefix`), as one entry carrying the record's own
//! bytes beside what could not be done with them — which is what a client recovers the record
//! from — while every record the format DOES read is delivered to the destination as before. A
//! configuration that names no dead-letter queue at all "defaults to the destination bucket
//! with an error prefix", so a channel never drops a record either way.
//!
//! Only a cross-service suite can pin this: the flow spans three services over ONE engine
//! exactly as `core/router/src/lib.rs` mounts them — Kinesis for the stream and the channel,
//! IAM for the service execution role the channel delivers under, and Amazon S3 for the
//! objects both paths write and a reader reads back.
//!
//! The rows differ along what the rule generalises over: the record format the source is read
//! in (`JSON`, `STRING`, `BYTE_ARRAY`), whether the dead-letter queue is configured, defaulted,
//! or points at a bucket and prefix of its own, how the readable and unreadable records are
//! interleaved, and the row whose records are ALL readable, which dead-letters nothing.
//!
//! Nothing here waits a span of its own: every wait looks again until what it waits for is
//! there or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{elements, form_encode};

/// The Region every call below is signed for, and the one every ARN here names.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix of the Kinesis service.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The role every channel here delivers under.
const ROLE: &str = "kinesis-channel-dead-letter";

/// The trust policy that role carries: the channel assumes it, so this service's principal
/// may.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"#,
    r#""kinesis.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// Its permissions: the object write a delivery makes, on either path.
const ROLE_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"#,
    r#"["s3:PutObject"],"Resource":"*"}]}"#
);

/// The error prefix the rows that configure one by that name use, and the one a destination
/// that configures no dead-letter queue at all delivers under: that queue "defaults to the
/// destination bucket with an error prefix"
/// (`S3DestinationConfiguration$DeadLetterQueueS3Configuration`), and `CreateChannel` reports
/// which prefix it resolved, so the row that names none reads the prefix the create answered
/// rather than assuming one.
const ERROR_PREFIX: &str = "errors/";

/// The error prefix the row with a dead-letter bucket of its own configures, which is not the
/// one above: the prefix a flush writes under is the CONFIGURED one, whatever it says.
const OTHER_ERROR_PREFIX: &str = "rejected/records/";

/// How long a row keeps LOOKING for a condition the emulator reaches on its own clock — a
/// stream that is `ACTIVE`, a channel that has settled, a delivery that has been made. Far
/// longer than any span the emulator chose, so a loaded host only makes a row look again; no
/// row measures a duration.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a row waits between two looks.
const BETWEEN_LOOKS: Duration = Duration::from_millis(50);

/// Where the dead-letter queue of one row lives, as its `CreateChannel` configures it.
enum DeadLetter {
    /// The create names no `DeadLetterQueueS3Configuration` at all, so the channel resolves
    /// the documented default: the destination bucket, with an error prefix.
    Defaulted,
    /// The create names the destination bucket and the prefix given.
    SameBucket(&'static str),
    /// The create names a bucket of its own — the destination bucket's name with this suffix
    /// — and the prefix given.
    OtherBucket(&'static str, &'static str),
}

/// The code the entry of a record that is not a JSON document states: what the `JSON` and
/// `GSR_JSON` formats, which name JSON documents, refused it as.
const INVALID_JSON: &str = "Record.InvalidJson";

/// The code the entry of a record that is not text states, which is what the `STRING` format
/// refuses it as.
const INVALID_STRING: &str = "Record.InvalidString";

/// The key template the row that names one delivers under: it names NO `!{sequence-number}`,
/// so the two objects one wake-up writes for two dead-lettered records render the same
/// template text — which is what makes it the row that proves neither of them replaces the
/// other.
const TEMPLATE_WITHOUT_THE_RECORD: &str = "deliveries/!{yyyy}/!{MM}/!{dd}/!{channel-name}";

/// One row: a source stream, a channel on it, and the records its producer writes, each
/// flagged with the path the rule sends it down.
struct Row {
    case: &'static str,
    /// Names this row's stream, channel and destination bucket, so rows cannot collide.
    name: &'static str,
    /// "The format of records on the source stream" (`RecordConfiguration$RecordFormatType`).
    record_format: &'static str,
    /// The code the entry of a record THAT format cannot read states
    /// ([`INVALID_JSON`], [`INVALID_STRING`]).
    fault: &'static str,
    /// The destination's `OutputKeyTemplate`, or `None` for a destination that names none and
    /// takes the default template.
    template: Option<&'static str>,
    /// Where this row's dead-letter queue is.
    dead_letter: DeadLetter,
    /// The records the row's `PutRecords` carries, in order, each beside whether the record
    /// format can READ it — `true` for a record the destination takes, `false` for one the
    /// dead-letter queue takes.
    records: Vec<(Vec<u8>, bool)>,
}

/// A JSON document, which a `JSON` source reads: the format "JSON - Supported for both general
/// purpose Amazon S3 and streaming table destinations"
/// (`RecordConfiguration$RecordFormatType`).
fn json_record(name: &str, index: usize) -> Vec<u8> {
    json!({ "record": format!("{name}-{index}") })
        .to_string()
        .into_bytes()
}

/// Text that is not a JSON document, so a `JSON` source cannot read it — and which a `STRING`
/// or `BYTE_ARRAY` source reads perfectly well.
fn text_record(name: &str, index: usize) -> Vec<u8> {
    format!("{name}-{index}-not-json").into_bytes()
}

/// Bytes that are not a valid encoding of text, so neither a `JSON` nor a `STRING` source can
/// read them; a `BYTE_ARRAY` source states no shape at all, so it reads them.
fn binary_record(index: usize) -> Vec<u8> {
    vec![0xff, 0xfe, 0x00, u8::try_from(index).unwrap_or(0), 0x80]
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "json records, a configured error prefix in the destination bucket",
            name: "jsonmixed",
            record_format: "JSON",
            fault: INVALID_JSON,
            template: Some(TEMPLATE_WITHOUT_THE_RECORD),
            dead_letter: DeadLetter::SameBucket(ERROR_PREFIX),
            // Readable and unreadable records INTERLEAVED, so neither path can be served by
            // taking the window as one block.
            records: vec![
                (json_record("jsonmixed", 0), true),
                (text_record("jsonmixed", 1), false),
                (json_record("jsonmixed", 2), true),
                (text_record("jsonmixed", 3), false),
                (text_record("jsonmixed", 4), false),
            ],
        },
        Row {
            case: "json records, no dead-letter configuration at all",
            name: "jsondefault",
            record_format: "JSON",
            fault: INVALID_JSON,
            template: None,
            dead_letter: DeadLetter::Defaulted,
            records: vec![
                (text_record("jsondefault", 0), false),
                (json_record("jsondefault", 1), true),
            ],
        },
        Row {
            case: "json records, a dead-letter bucket and prefix of its own",
            name: "jsonelsewhere",
            record_format: "JSON",
            fault: INVALID_JSON,
            template: None,
            dead_letter: DeadLetter::OtherBucket("-dlq", OTHER_ERROR_PREFIX),
            records: vec![
                (json_record("jsonelsewhere", 0), true),
                (binary_record(1), false),
                (text_record("jsonelsewhere", 2), false),
            ],
        },
        Row {
            case: "string records whose bytes are not text",
            name: "stringbytes",
            record_format: "STRING",
            fault: INVALID_STRING,
            template: None,
            dead_letter: DeadLetter::SameBucket(ERROR_PREFIX),
            records: vec![
                (text_record("stringbytes", 0), true),
                (binary_record(1), false),
            ],
        },
        Row {
            case: "byte array records, where nothing is undeliverable",
            name: "bytearray",
            record_format: "BYTE_ARRAY",
            // No record of this row is dead-lettered, so no entry states a fault at all.
            fault: INVALID_JSON,
            template: None,
            dead_letter: DeadLetter::SameBucket(ERROR_PREFIX),
            records: vec![
                (binary_record(0), true),
                (text_record("bytearray", 1), true),
            ],
        },
    ]
}

impl Row {
    /// The bucket this row's destination delivers into.
    fn bucket(&self) -> String {
        self.name.to_string()
    }

    /// The bucket this row's dead-letter queue delivers into.
    fn dead_letter_bucket(&self) -> String {
        match self.dead_letter {
            DeadLetter::OtherBucket(suffix, _) => format!("{}{suffix}", self.name),
            _ => self.bucket(),
        }
    }

    /// Every bucket this row needs created.
    fn buckets(&self) -> Vec<String> {
        let mut buckets = vec![self.bucket()];
        let dead_letter = self.dead_letter_bucket();
        if dead_letter != self.bucket() {
            buckets.push(dead_letter);
        }
        buckets
    }

    /// The `DeadLetterQueueS3Configuration` this row's create carries, if any.
    fn dead_letter_configuration(&self, account: &str) -> Option<Value> {
        let (bucket, prefix) = match self.dead_letter {
            DeadLetter::Defaulted => return None,
            DeadLetter::SameBucket(prefix) => (self.bucket(), prefix),
            DeadLetter::OtherBucket(_, prefix) => (self.dead_letter_bucket(), prefix),
        };
        Some(json!({
            "BucketARN": format!("arn:aws:s3:::{bucket}"),
            "ExpectedBucketOwner": account,
            "ErrorOutputPrefix": prefix,
        }))
    }

    /// The records this row expects at its destination, and the ones it expects at its
    /// dead-letter queue.
    fn expected(&self) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut delivered = Vec::new();
        let mut dead_lettered = Vec::new();
        for (data, readable) in &self.records {
            if *readable {
                delivered.push(data.clone());
            } else {
                dead_lettered.push(data.clone());
            }
        }
        (delivered, dead_lettered)
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`. The signature
/// is never checked: this router runs with authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One request to the service `signing_name` serves; answers its status and body bytes.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, response.body().to_vec())
}

/// One Kinesis operation, answering its status and parsed body.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let (status, answered) = send(
        router,
        "kinesis",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            (
                "x-amz-target",
                &format!("{KINESIS_TARGET_PREFIX}.{operation}"),
            ),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    let parsed = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Kinesis operation that must succeed.
async fn kinesis_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = kinesis(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} {parsed}"
    );
    parsed
}

/// One `awsQuery` IAM action that must succeed.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, parameters: &[(&str, &str)]) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in parameters {
        body.push('&');
        body.push_str(key);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = send(
        router,
        "iam",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: IAM {action} must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
}

/// Every key the bucket `bucket` holds, read through `ListObjectsV2`.
async fn keys_in(router: &MultiServiceRouter, case: &str, bucket: &str) -> Vec<String> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{bucket}?list-type=2"),
        &[],
        Vec::new(),
    )
    .await;
    let text = String::from_utf8_lossy(&body).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: listing {bucket} must succeed, got {status} {text}"
    );
    let mut keys = elements(&text, "Key");
    keys.sort();
    keys
}

/// The bytes the bucket holds at `key`, read through `GetObject`.
async fn object(router: &MultiServiceRouter, case: &str, bucket: &str, key: &str) -> Vec<u8> {
    let (status, body) = send(router, "s3", "GET", &format!("/{bucket}/{key}"), &[], Vec::new()).await;
    assert_eq!(
        status,
        200,
        "case {case:?}: reading {key:?} must succeed, got {status} {}",
        String::from_utf8_lossy(&body)
    );
    body
}

/// Every record the objects of `bucket` OUTSIDE `prefix` hold, beside the keys they were
/// written under: those are the destination's own objects, each holding the records' own bytes
/// one per line (and no record here carries a newline, so the lines are the records).
///
/// The prefix is what tells the two paths apart, because the dead-letter queue of a row that
/// configures none is the destination bucket itself — never what an object holds.
async fn delivered_outside(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> (Vec<String>, Vec<Vec<u8>>) {
    let keys: Vec<String> = keys_in(router, case, bucket)
        .await
        .into_iter()
        .filter(|key| !key.starts_with(prefix))
        .collect();
    let mut records = Vec::new();
    for key in &keys {
        let body = object(router, case, bucket, key).await;
        records.extend(
            body.split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(<[u8]>::to_vec),
        );
    }
    (keys, records)
}

/// Every dead-letter ENTRY the objects of `bucket` under `prefix` hold, beside their keys: an
/// object on that path holds one entry, a JSON document describing the record that could not be
/// delivered.
async fn entries_under(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> (Vec<String>, Vec<Value>) {
    let keys: Vec<String> = keys_in(router, case, bucket)
        .await
        .into_iter()
        .filter(|key| key.starts_with(prefix))
        .collect();
    let mut entries = Vec::new();
    for key in &keys {
        let body = object(router, case, bucket, key).await;
        entries.push(serde_json::from_slice(&body).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the dead-letter object {key:?} must hold one JSON entry, got \
                 {error} for {:?}",
                String::from_utf8_lossy(&body)
            )
        }));
    }
    (keys, entries)
}

/// The record the dead-letter entry was written for: the entry carries the record's own bytes,
/// which is what a client recovers the record from.
fn record_of_entry(case: &str, entry: &Value) -> Vec<u8> {
    let raw = entry["rawData"].as_str().unwrap_or_else(|| {
        panic!("case {case:?}: a dead-letter entry must carry rawData, got {entry}")
    });
    ::aws_smithy_types::base64::decode(raw).unwrap_or_else(|error| {
        panic!("case {case:?}: rawData must be the record's own bytes, got {error} for {entry}")
    })
}

/// Look until `bucket` holds `expected` records outside `prefix`, and fail once
/// [`POLL_DEADLINE`] has passed. Answers the keys and the records found.
async fn poll_until_delivered(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
    expected: usize,
) -> (Vec<String>, Vec<Vec<u8>>) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (keys, records) = delivered_outside(router, case, bucket, prefix).await;
        if records.len() >= expected {
            return (keys, records);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {expected} records delivered to {bucket} outside \
             {prefix:?}, got {} under the keys {keys:?}",
            records.len()
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// Look until `bucket` holds `expected` dead-letter entries under `prefix`, and fail once
/// [`POLL_DEADLINE`] has passed. Answers the keys and the entries found.
async fn poll_until_dead_lettered(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
    expected: usize,
) -> (Vec<String>, Vec<Value>) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (keys, entries) = entries_under(router, case, bucket, prefix).await;
        if entries.len() >= expected {
            return (keys, entries);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {expected} dead-letter entries in {bucket} under \
             {prefix:?}, got {} under the keys {keys:?}",
            entries.len()
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// Look at `operation` until the resource it reads reports `ACTIVE`.
async fn poll_until_active(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
    pointer: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, answered) = kinesis(router, operation, body).await;
        if status == 200 && answered.pointer(pointer).and_then(Value::as_str) == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {operation} to report ACTIVE at {pointer}, got {status} \
             {answered}"
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// A `PutRecords` batch carrying `payloads`, each under its own partition key: a blob member
/// travels base64-encoded in an awsJson body.
fn batch(stream_arn: &str, payloads: &[(Vec<u8>, bool)]) -> Value {
    let records: Vec<Value> = payloads
        .iter()
        .enumerate()
        .map(|(index, (data, _))| {
            json!({
                "Data": ::aws_smithy_types::base64::encode(data.as_slice()),
                "PartitionKey": format!("key-{index}"),
            })
        })
        .collect();
    json!({ "StreamARN": stream_arn, "Records": records })
}

/// What `records` holds, rendered for an assertion message: text where the bytes are text,
/// and the bytes themselves where they are not.
fn shown(records: &[Vec<u8>]) -> Vec<String> {
    records
        .iter()
        .map(|record| match std::str::from_utf8(record) {
            Ok(text) => text.to_string(),
            Err(_) => format!("{record:?}"),
        })
        .collect()
}

/// The emulator the suite drives: the three services the flow spans, on ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

#[tokio::test]
async fn a_record_the_source_format_cannot_read_reaches_the_dead_letter_prefix() {
    let router = emulator();
    let account = engine::emulator_account_id();
    let role_arn = format!("arn:aws:iam::{account}:role/{ROLE}");
    let rows = rows();

    // The role every channel delivers under.
    iam(
        &router,
        "setup",
        "CreateRole",
        &[("RoleName", ROLE), ("AssumeRolePolicyDocument", TRUST_POLICY)],
    )
    .await;
    iam(
        &router,
        "setup",
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", "delivery"),
            ("PolicyDocument", ROLE_POLICY),
        ],
    )
    .await;

    // Each row's buckets and source stream, created together so one wait covers the spans the
    // creates armed.
    for row in &rows {
        for bucket in row.buckets() {
            let (status, body) = send(
                &router,
                "s3",
                "PUT",
                &format!("/{bucket}"),
                &[],
                format!(
                    "<CreateBucketConfiguration><LocationConstraint>{REGION}\
                     </LocationConstraint></CreateBucketConfiguration>"
                )
                .into_bytes(),
            )
            .await;
            assert_eq!(
                status,
                200,
                "case {:?}: the bucket {bucket} must be created, got {status} {}",
                row.case,
                String::from_utf8_lossy(&body)
            );
        }
        kinesis_ok(
            &router,
            row.case,
            "CreateStream",
            &json!({
                "StreamName": row.name,
                // A channel is "only supported for data streams with the on-demand capacity
                // mode" (`CreateChannel`).
                "StreamModeDetails": { "StreamMode": "ON_DEMAND" },
            }),
        )
        .await;
    }

    // Then each row's channel, once its source stream is ready to serve. The create reports
    // the dead-letter queue it resolved, which is where the row that configures none reads the
    // prefix it will have to look under.
    let mut channels: Vec<(String, String, String)> = Vec::new();
    for row in &rows {
        let stream_arn = format!("arn:aws:kinesis:{REGION}:{account}:stream/{}", row.name);
        poll_until_active(
            &router,
            row.case,
            "DescribeStreamSummary",
            &json!({ "StreamARN": stream_arn }),
            "/StreamDescriptionSummary/StreamStatus",
        )
        .await;
        let mut destination = json!({
            "StorageConfiguration": {
                "BucketARN": format!("arn:aws:s3:::{}", row.bucket()),
                "ExpectedBucketOwner": account,
                // "NONE - No compression" (`S3StorageConfiguration$CompressionType`), so a
                // reader of either object reads the producer's own bytes.
                "CompressionType": "NONE",
            },
        });
        if let Some(template) = row.template {
            destination["StorageConfiguration"]["OutputKeyTemplate"] = json!(template);
        }
        if let Some(configuration) = row.dead_letter_configuration(account) {
            destination["DeadLetterQueueS3Configuration"] = configuration;
        }
        let created = kinesis_ok(
            &router,
            row.case,
            "CreateChannel",
            &json!({
                "ChannelName": row.name,
                "ServiceExecutionRoleARN": role_arn,
                "StreamConfigurationList": [{
                    "StreamARN": stream_arn,
                    "RecordConfiguration": { "RecordFormatType": row.record_format },
                }],
                "S3DestinationConfiguration": destination,
            }),
        )
        .await;
        let reported = created
            .pointer(
                "/ChannelDescription/S3DestinationConfiguration\
                 /DeadLetterQueueS3Configuration/ErrorOutputPrefix",
            )
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the create must report the dead-letter prefix it resolved, got \
                     {created}",
                    row.case
                )
            })
            .to_string();
        let channel_arn = created["ChannelDescription"]["ChannelARN"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: CreateChannel must answer a ChannelARN, got {created}",
                    row.case
                )
            })
            .to_string();
        channels.push((channel_arn, reported, stream_arn));
    }

    // Each row's records, written once its channel is ACTIVE: "After provisioning is complete,
    // Amazon Kinesis Data Streams sets the state to ACTIVE" (`CreateChannel`).
    for (index, row) in rows.iter().enumerate() {
        let (channel_arn, _, stream_arn) = &channels[index];
        poll_until_active(
            &router,
            row.case,
            "DescribeChannel",
            &json!({ "ChannelARN": channel_arn }),
            "/ChannelDescription/ChannelStatus",
        )
        .await;
        let answered = kinesis_ok(
            &router,
            row.case,
            "PutRecords",
            &batch(stream_arn, &row.records),
        )
        .await;
        assert_eq!(
            answered["FailedRecordCount"].as_i64(),
            Some(0),
            "case {:?}: the whole batch must be taken, got {answered}",
            row.case
        );
    }

    // And what the two paths hold: every readable record at the destination, every unreadable
    // one under the dead-letter prefix, each exactly once and nothing anywhere else.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (_, prefix, stream_arn) = &channels[index];
        let (expected_delivered, expected_dead_lettered) = row.expected();
        let bucket = row.bucket();
        let dead_letter_bucket = row.dead_letter_bucket();
        // The destination's own objects are the ones that are NOT under the error prefix, which
        // for a row whose dead-letter queue is the destination bucket itself is what tells the
        // two apart — and for a row whose queue is a bucket of its own holds of every object
        // the destination bucket has.
        let (keys, delivered) =
            poll_until_delivered(&router, case, &bucket, prefix, expected_delivered.len()).await;
        let (dead_letter_keys, entries) = poll_until_dead_lettered(
            &router,
            case,
            &dead_letter_bucket,
            prefix,
            expected_dead_lettered.len(),
        )
        .await;
        let dead_lettered: Vec<Vec<u8>> = entries
            .iter()
            .map(|entry| record_of_entry(case, entry))
            .collect();

        assert_eq!(
            delivered.len(),
            expected_delivered.len(),
            "case {case:?}: expected exactly {} records delivered to {bucket}, got {:?} under \
             the keys {keys:?}",
            expected_delivered.len(),
            shown(&delivered)
        );
        assert_eq!(
            dead_lettered.len(),
            expected_dead_lettered.len(),
            "case {case:?}: expected exactly {} records at the dead-letter prefix {prefix:?} of \
             {dead_letter_bucket}, got {:?} under the keys {dead_letter_keys:?}",
            expected_dead_lettered.len(),
            shown(&dead_lettered)
        );
        for record in &expected_delivered {
            let found = delivered.iter().filter(|held| *held == record).count();
            assert_eq!(
                found, 1,
                "case {case:?}: expected the readable record {:?} delivered to {bucket} exactly \
                 once, got {found} times among {:?}",
                shown(std::slice::from_ref(record)),
                shown(&delivered)
            );
        }
        for record in &expected_dead_lettered {
            let found = dead_lettered.iter().filter(|held| *held == record).count();
            assert_eq!(
                found, 1,
                "case {case:?}: expected the unreadable record {:?} under {prefix:?} of \
                 {dead_letter_bucket} exactly once, got {found} times among {:?}",
                shown(std::slice::from_ref(record)),
                shown(&dead_lettered)
            );
            assert!(
                !delivered.contains(record),
                "case {case:?}: a record the format cannot read is not delivered to the \
                 destination, got {:?} there",
                shown(std::slice::from_ref(record))
            );
        }
        for key in &dead_letter_keys {
            assert!(
                key.starts_with(prefix),
                "case {case:?}: every dead-letter object is keyed under {prefix:?}, got {key:?}"
            );
        }
        // What each entry states about the record it holds: the fault the record's own format
        // could not get past, the source it was read from, the record's sequence number, and
        // the one attempt reading it in that format got.
        for entry in &entries {
            assert_eq!(
                entry["errorCode"].as_str(),
                Some(row.fault),
                "case {case:?}: expected the fault {:?} the {} format refuses, got {entry}",
                row.fault,
                row.record_format
            );
            assert_eq!(
                entry["streamArn"].as_str(),
                Some(stream_arn.as_str()),
                "case {case:?}: the entry names the source stream it was read from, got {entry}"
            );
            assert_eq!(
                entry["attemptsMade"].as_i64(),
                Some(1),
                "case {case:?}: reading the record fails the same way every time, so the entry \
                 states the one attempt it got, got {entry}"
            );
            for member in ["errorMessage", "sequenceNumber"] {
                assert!(
                    entry
                        .get(member)
                        .and_then(Value::as_str)
                        .is_some_and(|stated| !stated.is_empty()),
                    "case {case:?}: the entry must state {member}, got {entry}"
                );
            }
            for member in ["arrivalTimestamp", "attemptEndingTimestamp"] {
                assert!(
                    entry.get(member).and_then(Value::as_i64).is_some_and(|at| at > 0),
                    "case {case:?}: the entry must state the instant {member}, got {entry}"
                );
            }
        }
    }
}

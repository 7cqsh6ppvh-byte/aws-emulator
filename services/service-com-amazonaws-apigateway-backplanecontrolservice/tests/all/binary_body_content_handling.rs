// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose integration states `CONVERT_TO_TEXT` hands its REQUEST MAPPING
//! TEMPLATE, end to end over the wire and read back off the backend that received it.
//!
//! RULE: a conversion `Integration$contentHandling` states is performed where the payload is in
//! the form it converts FROM, and a mapping template reads and renders TEXT. So
//! `CONVERT_TO_TEXT` — "converts a request payload from a binary blob to a base64-encoded
//! string" — is performed over the METHOD REQUEST's own payload, before the template reads it:
//! `$input.body`, "the raw request payload as a string", renders the base64 text of a payload
//! in the binary form, which is a payload whose media type the api declares binary
//! (`RestApi$binaryMediaTypes`: "the list of binary media types supported by the RestApi. By
//! default, the RestApi supports only UTF-8-encoded text payloads") or whose bytes are not the
//! UTF-8 text the text form is. A payload already in the text form is passed through, so
//! nothing is encoded twice.
//!
//! That is what carries an upload of arbitrary bytes into the document an AWS service action's
//! input is: the template writes `$input.body` into the action's blob member, and the bytes the
//! owning service then holds are the bytes the client posted.
//!
//! The rows vary what the rule generalises over: WHICH declared media type carries the payload,
//! what its bytes are (lead bytes that are no UTF-8 sequence, every byte value, text), its
//! LENGTH (empty, one byte, a few hundred), whether the api declares its media type binary at
//! all, and whether the payload is already text — the case the conversion must leave alone.
//! The record is read back through the stream service's OWN reader, so what each row asserts is
//! what that service holds rather than what this api said.

use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};

use crate::dynamodb_service_integration::given_role;
use crate::execute_api_data_plane::{
    deploy, integration_response, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{
    gateway_with_kinesis_and_iam, resource_under, string_member, Gateway,
};

/// The Region every request of this suite is addressed in.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The stream every row writes its record to.
const STREAM: &str = "binary-uploads";

/// The role the integrations are made under, granted the write on that stream.
const ROLE: &str = "apigateway-kinesis-binary";

/// The media type that api's `awsJson1_1` protocol carries
/// (`smithy_query(query="service_info")` on the stream model).
const KINESIS_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// The service shape an `awsJson1_1` `X-Amz-Target` names an operation of the stream api under.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The two media types this api declares BINARY, which is what says a payload under either is
/// already in the binary form.
const BINARY_MEDIA_TYPES: [&str; 2] = ["application/octet-stream", "image/png"];

/// A media type the api declares NOTHING about, so a payload under it is text unless its bytes
/// are not UTF-8 at all.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// How long to wait between polls of a clock-owed transition, and the generous budget one is
/// given before the suite calls it a failure. Nothing here asserts on how long a transition
/// took: the condition is polled for until it holds.
const POLL: Duration = Duration::from_millis(50);

/// See [`POLL`].
const BUDGET: Duration = Duration::from_secs(120);

/// One call of the stream api over its own `awsJson1_1` wire, on the same router.
async fn kinesis(gateway: &Gateway, operation: &str, body: Value) -> (u16, Value) {
    let host = format!("kinesis.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", KINESIS_MEDIA_TYPE)
        .header("x-amz-target", format!("{KINESIS_TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/kinesis\
                 /aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body().to_vec();
    (status, serde_json::from_slice(&payload).unwrap_or(Value::Null))
}

/// One call of the stream api that has to answer 200, answering its body.
async fn kinesis_ok(gateway: &Gateway, operation: &str, body: Value) -> Value {
    let (status, answered) = kinesis(gateway, operation, body).await;
    assert_eq!(
        status, 200,
        "setup {operation}: expected HTTP 200, got {status} with {answered:?}"
    );
    answered
}

/// The ARN of the stream `name` in this account and Region, as that api's `StreamARN` pattern
/// states one (`^arn:aws.*:kinesis:.*:\d{12}:stream/\S+$`).
fn stream_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{account}:stream/{name}",
        account = engine::emulator_account_id()
    )
}

/// One stream, created through the stream api's OWN `CreateStream` and waited for until that
/// service first reports it `ACTIVE` — a stream that is not is one no write lands on.
async fn given_stream(gateway: &Gateway, name: &str) {
    kinesis_ok(
        gateway,
        "CreateStream",
        json!({
            "StreamName": name,
            "ShardCount": 1,
            "StreamModeDetails": {"StreamMode": "PROVISIONED"},
        }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described =
            kinesis_ok(gateway, "DescribeStreamSummary", json!({"StreamName": name})).await;
        if described["StreamDescriptionSummary"]["StreamStatus"] == json!("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the stream {name:?} never reported ACTIVE, last saw {described:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Every record the stream holds on its one shard, read through the stream api's OWN
/// `ListShards`/`GetShardIterator`/`GetRecords` — so what this answers is what that service
/// holds rather than what the stage said.
async fn records_on(gateway: &Gateway, name: &str) -> Vec<Value> {
    let shards = kinesis_ok(gateway, "ListShards", json!({"StreamName": name})).await;
    let shard = string_member(&shards["Shards"][0], "ShardId", "ListShards");
    let iterator = kinesis_ok(
        gateway,
        "GetShardIterator",
        json!({
            "StreamName": name,
            "ShardId": shard,
            "ShardIteratorType": "TRIM_HORIZON",
        }),
    )
    .await;
    let read = kinesis_ok(
        gateway,
        "GetRecords",
        json!({
            "ShardIterator": string_member(&iterator, "ShardIterator", "GetShardIterator"),
        }),
    )
    .await;
    read["Records"].as_array().cloned().unwrap_or_default()
}

/// One row: a method whose integration states `CONVERT_TO_TEXT` and whose request template
/// writes `$input.body` into the action's blob member.
struct Row {
    case: &'static str,
    /// The path part the method is reached at, which is also the `PartitionKey` its template
    /// writes — one per row, so each row's record is told apart on the shard.
    path_part: &'static str,
    /// The media type the client declares, which is also the key of the one request template.
    content_type: &'static str,
    /// The bytes the client posts.
    sent: Vec<u8>,
    /// The bytes the stream has to hold afterwards: the payload the template wrote into `Data`,
    /// which is what `$input.body` rendered decoded back.
    landed: Vec<u8>,
}

/// The payload the recorded upload carries, and the shape of every binary upload: lead bytes
/// that are no UTF-8 sequence at all, followed by text, followed by every byte value there is.
fn arbitrary_bytes() -> Vec<u8> {
    let mut payload = vec![0x00, 0xff, 0xfe, 0x80, 0x7f];
    payload.extend_from_slice(b"upload-1");
    payload.extend(0..=u8::MAX);
    payload
}

fn rows() -> Vec<Row> {
    let text = "a r\u{e9}sum\u{e9}".as_bytes().to_vec();
    vec![
        Row {
            case: "bytes that are no UTF-8 text, under a media type the api declares binary",
            path_part: "blob",
            content_type: BINARY_MEDIA_TYPES[0],
            sent: arbitrary_bytes(),
            landed: arbitrary_bytes(),
        },
        Row {
            case: "a few bytes under the OTHER media type the api declares binary",
            path_part: "png",
            content_type: BINARY_MEDIA_TYPES[1],
            sent: vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
            landed: vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
        },
        Row {
            case: "text bytes under a media type the api declares binary, which the declaration \
                   decides the form of",
            path_part: "declared",
            content_type: BINARY_MEDIA_TYPES[0],
            sent: text.clone(),
            landed: text,
        },
        Row {
            case: "one byte that is no UTF-8 sequence, under a media type the api declares \
                   nothing about",
            path_part: "unlisted",
            content_type: TEXT_MEDIA_TYPE,
            sent: vec![0xc3],
            landed: vec![0xc3],
        },
        Row {
            // The payload is ALREADY the form the conversion names, so it is passed through:
            // what the template writes into the blob member is the base64 text the client sent,
            // and the bytes that stands for are what the stream holds.
            case: "a payload that is already text, which the conversion leaves alone",
            path_part: "already-text",
            content_type: TEXT_MEDIA_TYPE,
            sent: b"SGVsbG8gdGhlcmU=".to_vec(),
            landed: b"Hello there".to_vec(),
        },
        Row {
            case: "an empty payload, which converts to an empty one",
            path_part: "empty",
            content_type: BINARY_MEDIA_TYPES[0],
            sent: Vec::new(),
            landed: Vec::new(),
        },
    ]
}

/// The request template a row's integration renders as `PutRecord`'s input document: the
/// stream, the row's own partition key, and `$input.body` as the blob member — the form every
/// published API-Gateway-to-stream recipe writes, which is why what `$input.body` renders
/// decides what the stream holds.
fn request_template(row: &Row) -> String {
    format!(
        r#"{{"StreamName":"{STREAM}","PartitionKey":"{key}","Data":"$input.body"}}"#,
        key = row.path_part
    )
}

/// Stand one row's method up: the method, its `AWS` integration stating `CONVERT_TO_TEXT`, and
/// the integration response that maps what the stream api answered.
async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row, role: &str) {
    let resource = resource_under(gateway, api, root, row.path_part).await;
    put_method(
        gateway,
        api,
        &resource,
        "POST",
        json!({"authorizationType": "NONE"}),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "type": "AWS",
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:kinesis:action/PutRecord"),
            "credentials": role,
            "contentHandling": "CONVERT_TO_TEXT",
            "passthroughBehavior": "NEVER",
            "requestTemplates": { row.content_type: request_template(row) },
        }),
    )
    .await;
    method_response(gateway, api, &resource, "POST", "200", json!({})).await;
    integration_response(
        gateway,
        api,
        &resource,
        "POST",
        "200",
        json!({
            "statusCode": "200",
            "responseTemplates": {
                "application/json":
                    r#"{"shard":"$input.path('$.ShardId')","seq":"$input.path('$.SequenceNumber')"}"#,
            },
        }),
    )
    .await;
}

/// Issue one invoke of the deployed stage, carrying `sent` VERBATIM under the row's media type.
async fn invoke(gateway: &Gateway, api: &str, row: &Row) -> (u16, String) {
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/{STAGE}/{}", row.path_part))
        .header("host", &host)
        .header("content-type", row.content_type)
        .body(Bytes::from(row.sent.clone()))
        .expect("the invoke request is well formed");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).into_owned();
    (status, body)
}

/// RULE: see the module docs — a stated `CONVERT_TO_TEXT` is performed over the payload the
/// REQUEST TEMPLATE reads, so `$input.body` renders the base64 text of a binary payload and the
/// backend receives the bytes the client posted.
#[tokio::test]
async fn convert_to_text_hands_the_request_template_the_payloads_base64() {
    let gateway = gateway_with_kinesis_and_iam();
    given_stream(&gateway, STREAM).await;
    let role = given_role(
        &gateway,
        ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "kinesis:PutRecord",
                "Resource": stream_arn(STREAM),
            }],
        }),
    )
    .await;

    // The api declares its binary media types at creation, which is what says which payloads
    // are in the binary form.
    let created = gateway
        .call(
            "POST",
            "/restapis",
            Some(json!({
                "name": "binary-body-content-handling",
                "binaryMediaTypes": BINARY_MEDIA_TYPES,
                "endpointConfiguration": {"types": ["REGIONAL"]},
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "setup CreateRestApi: expected 201, got {} with {:?}",
        created.status, created.body
    );
    let api = string_member(&created.body, "id", "CreateRestApi");
    let root = string_member(&created.body, "rootResourceId", "CreateRestApi");

    let rows = rows();
    for row in &rows {
        given_method(&gateway, &api, &root, row, &role).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in &rows {
        let case = row.case;
        let (status, body) = invoke(&gateway, &api, row).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a {} byte payload, got {status} with {body:?}",
            row.sent.len()
        );
        let answered: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let shard = answered["shard"].as_str().unwrap_or_default();
        let sequence = answered["seq"].as_str().unwrap_or_default();
        assert!(
            !shard.is_empty() && !sequence.is_empty(),
            "case {case:?}: expected the shard and sequence number the stream api answered, \
             got {body:?}"
        );
        // `PutRecordOutput$SequenceNumber` is `^(0|([1-9]\d{0,128}))$`
        // (`smithy_query(query="operation", operation="PutRecord")`).
        assert!(
            sequence.chars().all(|digit| digit.is_ascii_digit())
                && (sequence == "0" || !sequence.starts_with('0')),
            "case {case:?}: expected a sequence number of the modelled form, got {sequence:?}"
        );
    }

    // What the STREAM holds: one record per row, carrying the bytes the row's payload stands
    // for, read back through that service's own reader. A blob travels base64 in a JSON
    // protocol, so the record's `Data` is compared against the base64 of the bytes expected.
    let held = records_on(&gateway, STREAM).await;
    assert_eq!(
        held.len(),
        rows.len(),
        "expected one record per row, got {held:?}"
    );
    for row in &rows {
        let case = row.case;
        let record = held
            .iter()
            .find(|record| record["PartitionKey"] == json!(row.path_part))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: no record under the partition key {:?} in {held:?}",
                    row.path_part
                )
            });
        let expected = base64::engine::general_purpose::STANDARD.encode(&row.landed);
        assert_eq!(
            record["Data"].as_str().unwrap_or_default(),
            expected,
            "case {case:?}: expected the record to carry the {} bytes the client posted, got \
             {record:?}",
            row.landed.len()
        );
    }
}

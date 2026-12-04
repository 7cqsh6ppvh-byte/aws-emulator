// SPDX-License-Identifier: CC0-1.0

//! What a RUNNING EventBridge Pipe whose SOURCE is an Amazon SQS queue and whose TARGET is an
//! Amazon Kinesis data stream MOVES, end to end over the wire.
//!
//! Three crates have to agree for the rule to hold — EventBridge Pipes runs the pipe, Amazon
//! SQS holds the source it polls with no client action, Kinesis Data Streams holds the target
//! the records arrive on — so the suite lives here rather than in any one of them. Every call
//! goes through `MultiServiceRouter::dispatch`, the one path a socket-served request takes:
//! the messages are sent with `SendMessage` and the delivered records are read off the stream
//! with `GetShardIterator`/`GetRecords`, with nothing in between asked to do anything.
//!
//! RULE: a RUNNING pipe whose `Target` names a Kinesis data stream PUTS each event its target
//! stage was handed on that stream as one record whose `Data` is the payload the stage was
//! handed (the source record envelope, or what the target's `InputTemplate` rendered from it)
//! under the `PartitionKey` its `PipeTargetKinesisStreamParameters` configure — the value as
//! configured, or, where that value is a JSON path into the event, the value THAT record
//! resolves it to — and the source record then leaves the queue.
//!
//! Nothing here puts anything on the stream: the only data-plane call a row makes is the
//! `SendMessage` that puts one message on the source queue. Every record read back off the
//! stream got there because the pipe put it, so a pipe that reports `RUNNING` and delivers
//! nothing leaves the stream empty and the row fails.
//!
//! The rows differ along what the rule generalises over: whether the partition key is a
//! literal value or a path, what the path names (a member of the message's own body, a member
//! of the envelope the poller built), whether the target renders an `InputTemplate` instead of
//! handing the record on, and how many messages one batch covers.
//!
//! The member names are the pipes model's own
//! (`smithy_query(query="shape", shape="PipeTargetParameters,PipeTargetKinesisStreamParameters")`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    shard_id, SHARD_ITERATOR_TYPE_TRIM_HORIZON,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is what each handler reads its Region
/// from.
const REGION: &str = "us-west-2";

/// The role every pipe below names. Nothing in this suite turns on its policies: the engine
/// carries no IAM store, which says nothing about what the role may do.
const ROLE: &str = "arn:aws:iam::000000000000:role/pipes-sqs-to-kinesis";

/// The `CurrentState` a pipe that is moving records rests in.
const RUNNING: &str = "RUNNING";

/// How long work the pipe owes — settling into `RUNNING`, polling the message, putting the
/// record and draining the source — is given before a row fails. Far above the data plane's
/// own poll interval and the span a pipe takes to settle, so a row fails only when the work
/// did not happen at all and a loaded host does not make a slow pass look like a missing one.
const BUDGET: Duration = Duration::from_secs(60);

/// How often a stream, a queue or a pipe is looked at again while waiting for a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The most `GetRecords` pages one read of a row's stream walks. Each row puts a handful of
/// records on a single shard, so this is the bound of the READ rather than of the stream.
const MAX_RECORD_PAGES: usize = 10;

/// The queue attributes that together say how many messages the source still HOLDS: the ones
/// waiting on it plus the ones a consumer has taken and not deleted.
const HELD_ATTRIBUTES: [&str; 2] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
];

/// Pipes, Amazon SQS and Kinesis Data Streams on ONE engine, exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_pipes_pipes::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, \
         Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One `awsJson` RPC call against the service whose signing name is `signing_name`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error class a Kinesis data-plane call answers when the shard it addressed is past a
/// rate it is metered at — `GetShardIterator` "has a limit of five transactions per second
/// per account per open shard" — and the identical request is served again once that rate
/// has refilled.
const RATE_EXCEEDED: &str = "ProvisionedThroughputExceededException";

/// One Kinesis Data Streams call that must answer 200.
///
/// A shard meters how often it hands out an iterator, so a read that looks at a stream again
/// and again can pass that rate; the refusal says only "look again", exactly as it does for
/// an AWS client with retries, so this LOOKS AGAIN until the shard admits the call or the
/// budget lapses rather than taking a metered refusal for a failed delivery.
async fn kinesis(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, answered) = rpc(router, "kinesis", "Kinesis_20131202", operation, body).await;
        let metered = status == 400
            && answered
                .get("__type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.contains(RATE_EXCEEDED));
        if !metered || Instant::now() >= deadline {
            assert_eq!(
                status, 200,
                "case {case:?}: Kinesis {operation} answered {status} {answered}"
            );
            return answered;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = rpc(router, "sqs", "AmazonSQS", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} answered {status} {answered}"
    );
    answered
}

/// One EventBridge Pipes call over its `restJson1` wire, on the URI the operation's `@http`
/// binding declares (`POST /v1/pipes/{Name}`, `GET /v1/pipes/{Name}`).
async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|body| Bytes::from(body.to_string()))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("pipes.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("pipes"))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// A queue called `name`; answers its url and the ARN a pipe names it by.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// A single-shard stream called `name`, waited out until it reports ACTIVE; answers its ARN.
async fn given_stream(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    kinesis(
        router,
        case,
        "CreateStream",
        &json!({ "StreamName": name, "ShardCount": 1 }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = kinesis(
            router,
            case,
            "DescribeStreamSummary",
            &json!({ "StreamName": name }),
        )
        .await;
        let summary = &described["StreamDescriptionSummary"];
        let arn = summary["StreamARN"].as_str().unwrap_or_default().to_string();
        if summary["StreamStatus"].as_str() == Some("ACTIVE") && !arn.is_empty() {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream to reach ACTIVE with an ARN, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until the pipe `name` reports it RUNS, which is the state it moves records in.
async fn wait_until_running(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = pipes(router, "GET", &format!("/v1/pipes/{name}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe answered {status} {described}"
        );
        if described["CurrentState"].as_str() == Some(RUNNING) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pipe to reach {RUNNING}, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One record the target stream holds: the key it was put under and the payload it carries.
#[derive(Debug, Clone)]
struct Delivered {
    key: String,
    data: String,
}

/// Every record the one-shard stream `name` holds, oldest first, read from its oldest record.
///
/// A read of a stream consumes nothing, so each pass reads from `TRIM_HORIZON` again rather
/// than holding an iterator: what this answers is everything the pipe has put so far.
async fn records_on(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<Delivered> {
    let answered = kinesis(
        router,
        case,
        "GetShardIterator",
        &json!({
            "StreamName": name,
            "ShardId": shard_id(0),
            "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
        }),
    )
    .await;
    let mut iterator = answered["ShardIterator"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetShardIterator reports an iterator"))
        .to_string();
    let mut held: Vec<Delivered> = Vec::new();
    for _ in 0..MAX_RECORD_PAGES {
        let answered = kinesis(
            router,
            case,
            "GetRecords",
            &json!({ "ShardIterator": iterator, "Limit": 100 }),
        )
        .await;
        let page = answered["Records"].as_array().cloned().unwrap_or_default();
        for record in &page {
            let encoded = record["Data"].as_str().unwrap_or_default();
            let decoded = aws_smithy_types::base64::decode(encoded).unwrap_or_else(|error| {
                panic!("case {case:?}: a record's Data is not base64 ({error}): {record}")
            });
            held.push(Delivered {
                key: record["PartitionKey"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a record carries a PartitionKey"))
                    .to_string(),
                data: String::from_utf8_lossy(&decoded).into_owned(),
            });
        }
        match answered["NextShardIterator"].as_str() {
            Some(next) if !page.is_empty() => iterator = next.to_string(),
            _ => break,
        }
    }
    held
}

/// The records the stream `name` holds once there are at least `want` of them, or everything
/// it holds when the budget lapses — a LOOK AGAIN until the condition holds, never a fixed
/// pause.
async fn waited_for_records(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    want: usize,
) -> Vec<Delivered> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = records_on(router, case, name).await;
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// How many messages the queue at `url` still holds: the visible ones plus the ones a consumer
/// has taken and not deleted.
async fn held_by(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let answered = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": HELD_ATTRIBUTES }),
    )
    .await;
    HELD_ATTRIBUTES
        .iter()
        .map(|attribute| {
            answered["Attributes"][*attribute]
                .as_str()
                .and_then(|count| count.parse::<i64>().ok())
                .unwrap_or_default()
        })
        .sum()
}

/// Wait until the queue at `url` holds nothing, and answer what the last read said.
async fn waited_until_drained(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = held_by(router, case, url).await;
        if held == 0 || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The key a delivered record must be put under.
enum Key {
    /// Exactly this text, whichever message the record came from.
    Literal(&'static str),
    /// The message id Amazon SQS minted for the message the record came from, which the
    /// envelope reports — what a `$.messageId` key resolves to for that record.
    MessageId,
}

/// One message a row sends and the record the stream must hold for it.
struct Record {
    /// The `MessageBody` the row sends to the source queue.
    body: &'static str,
    /// A text that occurs in the payload the target must receive for THIS message and in no
    /// other of the row, which is what tells the row's deliveries apart.
    marker: &'static str,
    key: Key,
    /// The payload the record must carry, for a row whose target renders an `InputTemplate`.
    /// `None` is the record envelope itself, asserted member by member.
    rendered: Option<&'static str>,
}

/// One row of the table: the target parameters the pipe puts under, the batch its source is
/// polled in, and the messages it moves.
struct Row {
    case: &'static str,
    /// `TargetParameters` as the pipe carries them.
    parameters: Value,
    /// `BatchSize`: how many messages one poll takes.
    batch_size: usize,
    records: &'static [Record],
}

/// RULE: a RUNNING pipe whose `Target` names a Kinesis data stream puts each event its target
/// stage was handed on that stream as one record whose `Data` is that payload, under the
/// `PartitionKey` the pipe configured — the value as configured, or the value the record
/// itself resolves it to where that value is a JSON path into the event — and the source
/// message then leaves the queue.
///
/// The rows differ along what the rule generalises over: whether the key is a literal value or
/// a path, what the path names (a member of the message's body, a member of the envelope),
/// whether the target renders an `InputTemplate`, and how many messages one batch covers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_sqs_sourced_pipe_puts_each_message_on_its_kinesis_target_under_its_partition_key() {
    let rows: &[Row] = &[
        Row {
            case: "a-literal-partition-key",
            parameters: json!({ "KinesisStreamParameters": { "PartitionKey": "orders" } }),
            batch_size: 10,
            records: &[
                Record {
                    body: r#"{"tenant": "tenant-amber", "run": "literal"}"#,
                    marker: "tenant-amber",
                    key: Key::Literal("orders"),
                    rendered: None,
                },
                Record {
                    body: r#"{"tenant": "tenant-birch", "run": "literal"}"#,
                    marker: "tenant-birch",
                    key: Key::Literal("orders"),
                    rendered: None,
                },
            ],
        },
        Row {
            // The shape the recorded client drives: one key per message, read from that
            // message's own body, with the whole batch covered by one poll.
            case: "a-partition-key-read-from-each-messages-body",
            parameters: json!({
                "KinesisStreamParameters": { "PartitionKey": "$.body.tenant" },
            }),
            batch_size: 10,
            records: &[
                Record {
                    body: r#"{"tenant": "tenant-amber", "run": "per-message"}"#,
                    marker: "tenant-amber",
                    key: Key::Literal("tenant-amber"),
                    rendered: None,
                },
                Record {
                    body: r#"{"tenant": "tenant-birch", "run": "per-message"}"#,
                    marker: "tenant-birch",
                    key: Key::Literal("tenant-birch"),
                    rendered: None,
                },
                Record {
                    body: r#"{"tenant": "tenant-cedar", "run": "per-message"}"#,
                    marker: "tenant-cedar",
                    key: Key::Literal("tenant-cedar"),
                    rendered: None,
                },
            ],
        },
        Row {
            // A path into the envelope the poller built rather than into the body, under a
            // batch size that takes one message per poll.
            case: "a-partition-key-read-from-the-envelope",
            parameters: json!({
                "KinesisStreamParameters": { "PartitionKey": "$.messageId" },
            }),
            batch_size: 1,
            records: &[
                Record {
                    body: r#"{"tenant": "tenant-amber", "run": "envelope"}"#,
                    marker: "tenant-amber",
                    key: Key::MessageId,
                    rendered: None,
                },
                Record {
                    body: r#"{"tenant": "tenant-birch", "run": "envelope"}"#,
                    marker: "tenant-birch",
                    key: Key::MessageId,
                    rendered: None,
                },
            ],
        },
        Row {
            // What the stage is HANDED is the template's render, so that is the record's data
            // — while the key is still resolved against the record itself.
            case: "a-payload-rendered-by-the-targets-input-template",
            parameters: json!({
                "InputTemplate": r#"{"tenant": "<$.body.tenant>"}"#,
                "KinesisStreamParameters": { "PartitionKey": "$.body.tenant" },
            }),
            batch_size: 10,
            records: &[
                Record {
                    body: r#"{"tenant": "tenant-amber", "run": "rendered"}"#,
                    marker: "tenant-amber",
                    key: Key::Literal("tenant-amber"),
                    rendered: Some(r#"{"tenant": "tenant-amber"}"#),
                },
                Record {
                    body: r#"{"tenant": "tenant-cedar", "run": "rendered"}"#,
                    marker: "tenant-cedar",
                    key: Key::Literal("tenant-cedar"),
                    rendered: Some(r#"{"tenant": "tenant-cedar"}"#),
                },
            ],
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator();
        let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src")).await;
        let stream_name = format!("{case}-target");
        let stream_arn = given_stream(&router, case, &stream_name).await;

        let (status, created) = pipes(
            &router,
            "POST",
            &format!("/v1/pipes/{case}"),
            Some(json!({
                "Source": source_arn,
                "Target": stream_arn,
                "RoleArn": ROLE,
                "DesiredState": RUNNING,
                "SourceParameters": {
                    "SqsQueueParameters": { "BatchSize": row.batch_size },
                },
                "TargetParameters": row.parameters.clone(),
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreatePipe must succeed, got {status} {created}"
        );
        wait_until_running(&router, case, case).await;

        // The one data-plane call of the row: everything else the stream holds, the pipe put.
        let mut sent_ids: Vec<String> = Vec::new();
        for record in row.records {
            let answered = sqs(
                &router,
                case,
                "SendMessage",
                &json!({ "QueueUrl": source_url, "MessageBody": record.body }),
            )
            .await;
            sent_ids.push(
                answered["MessageId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no MessageId in {answered}"))
                    .to_string(),
            );
        }

        let delivered = waited_for_records(&router, case, &stream_name, row.records.len()).await;
        assert_eq!(
            delivered.len(),
            row.records.len(),
            "case {case:?}: expected one record per message, got {delivered:?}"
        );

        for (record, sent_id) in row.records.iter().zip(&sent_ids) {
            let put = delivered
                .iter()
                .find(|put| put.data.contains(record.marker))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: no record carrying {:?} reached the stream, got \
                         {delivered:?}",
                        record.marker
                    )
                });
            let expected_key = match record.key {
                Key::Literal(key) => key.to_string(),
                Key::MessageId => sent_id.clone(),
            };
            assert_eq!(
                put.key, expected_key,
                "case {case:?}: expected the record carrying {:?} under the partition key \
                 {expected_key:?}, got {put:?}",
                record.marker
            );
            match record.rendered {
                Some(rendered) => {
                    assert_eq!(
                        canonical(&put.data),
                        canonical(rendered),
                        "case {case:?}: expected the template's render as the record's data, \
                         got {put:?}"
                    );
                }
                None => {
                    let envelope: Value = serde_json::from_str(&put.data).unwrap_or_else(|error| {
                        panic!("case {case:?}: a record's data is not JSON ({error}): {put:?}")
                    });
                    assert_eq!(
                        envelope["body"].as_str(),
                        Some(record.body),
                        "case {case:?}: expected the message's body as sent, got {envelope}"
                    );
                    assert_eq!(
                        envelope["messageId"].as_str(),
                        Some(sent_id.as_str()),
                        "case {case:?}: expected the message's own id in the envelope, got \
                         {envelope}"
                    );
                    assert_eq!(
                        envelope["eventSourceARN"].as_str(),
                        Some(source_arn.as_str()),
                        "case {case:?}: expected the source the message came off, got \
                         {envelope}"
                    );
                }
            }
        }

        let left = waited_until_drained(&router, case, &source_url).await;
        assert_eq!(
            left, 0,
            "case {case:?}: expected every delivered message to leave the source, it holds \
             {left}"
        );
    }
}

/// One payload in a form two of them can be compared by: the JSON it spells with every
/// object's members in name order, or the text it is when it spells no JSON. A render is
/// asserted on the VALUE it carries and not on the byte order a serializer chose for it.
fn canonical(payload: &str) -> String {
    match serde_json::from_str::<Value>(payload) {
        Ok(value) => ordered(&value).to_string(),
        Err(_) => payload.to_string(),
    }
}

/// `value` with the members of every object it holds in name order.
fn ordered(value: &Value) -> Value {
    match value {
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort();
            let mut rebuilt = serde_json::Map::new();
            for name in names {
                rebuilt.insert(
                    name.clone(),
                    ordered(members.get(name).unwrap_or(&Value::Null)),
                );
            }
            Value::Object(rebuilt)
        }
        Value::Array(items) => Value::Array(items.iter().map(ordered).collect()),
        other => other.clone(),
    }
}

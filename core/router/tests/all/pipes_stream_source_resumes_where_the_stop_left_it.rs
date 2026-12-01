// SPDX-License-Identifier: CC0-1.0

//! What an EventBridge Pipes pipe over a SHARDED source reads after its run state has been
//! toggled off and on again through `UpdatePipe`'s own `DesiredState`.
//!
//! RULE: **where a pipe has read its source up to belongs to the PIPE, not to whatever task
//! happens to be polling it: the configured `StartingPosition` — "the position in a stream from
//! which to start reading" (`PipeSourceKinesisStreamParameters$StartingPosition`,
//! `PipeSourceDynamoDBStreamParameters$StartingPosition`) — says where the pipe begins reading
//! when it first takes that position up, and from then on the pipe reads ON from the position it
//! left off at. So a pipe stopped and resumed through `UpdatePipe(DesiredState)` delivers
//! everything that accumulated at its source while it rested `STOPPED`, each record ONCE: nothing
//! written during the stop is skipped, and nothing already delivered before it is handed over
//! again.**
//!
//! That is the same guarantee a queue-sourced pipe gives for free — a record it did not consume is
//! still on the queue — stated for the sources whose position is a CURSOR the pipe carries rather
//! than a backlog the source holds. It is the half of the `DesiredState` toggle that the suites
//! beside this one (`core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs`,
//! `core/router/tests/all/pipes_desired_state_toggle_under_long_polling_consumers.rs`,
//! `core/router/tests/all/pipes_stopped_pipe_holds_its_state_under_repeated_reads.rs`) cannot
//! observe, because all of them read an Amazon SQS source.
//!
//! Four crates have to agree for it to hold — EventBridge Pipes runs the pipe, Kinesis Data
//! Streams and DynamoDB Streams hold the sharded sources it reads with no client action, Amazon
//! SQS holds the target the deliveries arrive on — so the suite lives here rather than in any one
//! of them, and every call goes through `MultiServiceRouter::dispatch`, the one path a
//! socket-served request takes.
//!
//! The rows differ along what the rule generalises over: the KIND of source the position is
//! carried for (a Kinesis data stream, a DynamoDB stream), the `StartingPosition` the pipe is
//! configured with (`LATEST`, `TRIM_HORIZON`, `AT_TIMESTAMP`), the `BatchSize` the resumed poll
//! runs under, and how many records accumulate while the pipe rests `STOPPED`. Every wait below is
//! on a CONDITION with a generous deadline; nothing asserts on elapsed time.

use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, which is what each handler reads its Region from.
const REGION: &str = "us-east-1";

/// The role every pipe below names. Nothing here turns on its policies: this engine carries no IAM
/// store, which says nothing about what the role may do.
const ROLE: &str = "arn:aws:iam::000000000000:role/pipes-stream-toggle";

/// The `PipeState` a pipe that is reading its source rests in, and the two `RequestedPipeState`
/// values `UpdatePipe` asks for (`RUNNING`, `STOPPED` — the whole of that enum).
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// How long work the pipe does on its own is given before a case fails. Far above the data plane's
/// own poll interval and the span a pipe takes to settle, so a case fails only when the pipe did
/// not do the work at all. Nothing is asserted about how much of it is used.
const BUDGET: Duration = Duration::from_secs(60);

/// How long the target is watched for a delivery that must NOT be made. A delivery that was going
/// to be made would have: it is many times the poller's own interval.
const QUIET: Duration = Duration::from_secs(3);

/// How often a queue, a stream or a pipe is looked at again while waiting for a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The attribute every record below carries the marker of its own step in, which is what a
/// delivery is attributed by.
const MARKER: &str = "marker";

/// Pipes and the services a sharded-source pipe reaches, on ONE engine, exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_pipes_pipes::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_dynamodbstreams_dynamodbstreams_20120810::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which is
/// what routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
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

/// One Kinesis Data Streams call.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "kinesis", "Kinesis_20131202", operation, body).await
}

/// One DynamoDB call.
async fn dynamodb(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "dynamodb", "DynamoDB_20120810", operation, body).await
}

/// One Amazon SQS call.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "sqs", "AmazonSQS", operation, body).await
}

/// One EventBridge Pipes call over its `restJson1` wire, on the URI the operation's `@http`
/// binding declares.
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

/// A single-shard Kinesis stream called `name`, waited out until it reports ACTIVE; answers its
/// ARN. One shard, so every record below is read through one position.
async fn given_stream(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = kinesis(
        router,
        "CreateStream",
        &json!({ "StreamName": name, "ShardCount": 1 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStream answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = kinesis(
            router,
            "DescribeStreamSummary",
            &json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStreamSummary answered {status} {described}"
        );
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

/// A table called `name` with its stream turned on, waited out until it is ACTIVE; answers the
/// stream's ARN.
async fn given_streamed_table(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = dynamodb(
        router,
        "CreateTable",
        &json!({
            "TableName": name,
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "BillingMode": "PAY_PER_REQUEST",
            "StreamSpecification": {"StreamEnabled": true, "StreamViewType": "NEW_AND_OLD_IMAGES"},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateTable answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) =
            dynamodb(router, "DescribeTable", &json!({ "TableName": name })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeTable answered {status} {described}"
        );
        let active = described["Table"]["TableStatus"].as_str() == Some("ACTIVE");
        let stream = described["Table"]["LatestStreamArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if active && !stream.is_empty() {
            return stream;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the table to reach ACTIVE with a stream, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A queue called `name`; answers its url and the ARN a pipe names it by.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let (status, created) = sqs(router, "CreateQueue", &json!({ "QueueName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue answered {status} {created}"
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let (status, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {attributes}"
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// Which KIND of sharded source a row reads, which is what carries the position the rule is
/// about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An Amazon Kinesis data stream, read through `KinesisStreamParameters`.
    KinesisStream,
    /// A DynamoDB stream, read through `DynamoDBStreamParameters`.
    DynamoDbStream,
}

impl Kind {
    /// The `SourceParameters` member this kind is configured by, and the `InputTemplate` that
    /// selects a record's own marker out of the envelope this kind delivers — so one delivery is
    /// one marker, whichever source produced it.
    fn source_member(self) -> &'static str {
        match self {
            Self::KinesisStream => "KinesisStreamParameters",
            Self::DynamoDbStream => "DynamoDBStreamParameters",
        }
    }

    /// See [`Self::source_member`]. A Kinesis record's payload travels as the producer's own bytes
    /// (`data`), a DynamoDB record's as the image of the item that changed.
    fn marker_template(self) -> String {
        match self {
            Self::KinesisStream => format!("<$.data.{MARKER}>"),
            Self::DynamoDbStream => format!("<$.dynamodb.NewImage.{MARKER}.S>"),
        }
    }
}

/// Append one record carrying `marker` to the source of `kind`, as a client of that service
/// writes it: a Kinesis `PutRecords` entry, or the `PutItem` of one item.
async fn append(
    router: &MultiServiceRouter,
    case: &str,
    kind: Kind,
    source: &str,
    table: &str,
    marker: &str,
) {
    match kind {
        Kind::KinesisStream => {
            let payload = json!({ MARKER: marker }).to_string();
            let (status, answered) = kinesis(
                router,
                "PutRecords",
                &json!({
                    "StreamARN": source,
                    "Records": [{
                        // A record's `Data` is bytes, which travel base64-encoded.
                        "Data": aws_smithy_types::base64::encode(payload.as_bytes()),
                        "PartitionKey": "toggle",
                    }],
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: PutRecords({marker:?}) answered {status} {answered}"
            );
            assert_eq!(
                answered["FailedRecordCount"].as_i64(),
                Some(0),
                "case {case:?}: PutRecords({marker:?}) must store the record, got {answered}"
            );
        }
        Kind::DynamoDbStream => {
            let (status, answered) = dynamodb(
                router,
                "PutItem",
                &json!({
                    "TableName": table,
                    "Item": { "pk": { "S": marker }, MARKER: { "S": marker } },
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: PutItem({marker:?}) answered {status} {answered}"
            );
        }
    }
}

/// Receive up to ten messages from the queue at `url` and DELETE each one, so a later look sees
/// only what arrived since.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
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
    let mut taken: Vec<String> = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        taken.push(message["Body"].as_str().unwrap_or_default().to_string());
        if let Some(handle) = message["ReceiptHandle"].as_str() {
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
    }
    taken
}

/// Every payload delivered to `url` until there are `want` of them or the budget lapses.
async fn delivered(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    want: usize,
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut collected: Vec<String> = Vec::new();
    loop {
        collected.extend(drain(router, case, url).await);
        if collected.len() >= want || Instant::now() >= deadline {
            return collected;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every payload that arrives at `url` during the whole of [`QUIET`] — what makes the absence of a
/// delivery an answer rather than a race.
async fn nothing_more(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let deadline = Instant::now() + QUIET;
    let mut collected: Vec<String> = Vec::new();
    while Instant::now() < deadline {
        collected.extend(drain(router, case, url).await);
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    collected
}

/// The pipe `name` once it reports the `CurrentState` `want`, or a failure naming what it reported
/// last.
async fn settled(router: &MultiServiceRouter, case: &str, name: &str, want: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = pipes(router, "GET", &format!("/v1/pipes/{name}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe answered {status} {described}"
        );
        if described["CurrentState"].as_str() == Some(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pipe to come to rest in {want}, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Ask for the pipe's run state through `UpdatePipe`'s own `DesiredState` and wait until the pipe
/// rests in it, which is what a client toggling a pipe through that member does.
async fn toggled_to(router: &MultiServiceRouter, case: &str, name: &str, state: &str) {
    let (status, answered) = pipes(
        router,
        "PUT",
        &format!("/v1/pipes/{name}"),
        Some(json!({ "RoleArn": ROLE, "DesiredState": state })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdatePipe(DesiredState={state}) answered {status} {answered}"
    );
    assert_eq!(
        answered["DesiredState"].as_str(),
        Some(state),
        "case {case:?}: UpdatePipe must answer with the DesiredState it was asked for, got \
         {answered}"
    );
    settled(router, case, name, state).await;
}

/// One row of the resume table.
struct Row {
    case: &'static str,
    /// The kind of sharded source the pipe reads, which carries the position.
    kind: Kind,
    /// The `StartingPosition` the pipe is configured with.
    starting_position: &'static str,
    /// `StartingPositionTimestamp`, in Unix time seconds, for an `AT_TIMESTAMP` row.
    starting_position_timestamp: Option<i64>,
    /// `BatchSize`: how many records one poll of the resumed pipe takes.
    batch_size: usize,
    /// How many records accumulate at the source while the pipe rests `STOPPED`.
    withheld: usize,
}

/// RULE: where a pipe has read its source up to belongs to the PIPE and not to the task polling
/// it, so a pipe stopped and resumed through `UpdatePipe(DesiredState)` delivers everything that
/// accumulated at its source while it rested `STOPPED` — each record once, with nothing written
/// during the stop skipped and nothing delivered before it handed over again — whatever
/// `StartingPosition` it was configured with.
///
/// The rows differ along what the rule generalises over: the kind of source the position is
/// carried for, the configured starting position, the batch size the resumed poll runs under, and
/// how many records the stop withholds.
#[tokio::test]
async fn a_stream_sourced_pipe_resumes_from_where_the_stop_left_it() {
    let rows = vec![
        Row {
            // The position a `LATEST` pipe reads from is the one it took up when it first
            // started reading: a resume must not re-take it, which would skip everything put
            // while the pipe was stopped.
            case: "kinesis-latest-one-withheld",
            kind: Kind::KinesisStream,
            starting_position: "LATEST",
            starting_position_timestamp: None,
            batch_size: 1,
            withheld: 1,
        },
        Row {
            // The other direction: a `TRIM_HORIZON` pipe must not re-read from the oldest
            // retained record either, which would hand the record it already delivered over
            // again.
            case: "kinesis-trim-horizon-three-withheld",
            kind: Kind::KinesisStream,
            starting_position: "TRIM_HORIZON",
            starting_position_timestamp: None,
            batch_size: 10,
            withheld: 3,
        },
        Row {
            // A position named as an instant, set well before anything was put, so re-taking it
            // would re-deliver the record of the running span.
            case: "kinesis-at-timestamp-two-withheld",
            kind: Kind::KinesisStream,
            starting_position: "AT_TIMESTAMP",
            starting_position_timestamp: Some(1_600_000_000),
            batch_size: 2,
            withheld: 2,
        },
        Row {
            // The same rule for the other sharded source kind, whose position is read through
            // its own parameters member.
            case: "dynamodb-latest-one-withheld",
            kind: Kind::DynamoDbStream,
            starting_position: "LATEST",
            starting_position_timestamp: None,
            batch_size: 1,
            withheld: 1,
        },
        Row {
            case: "dynamodb-trim-horizon-two-withheld",
            kind: Kind::DynamoDbStream,
            starting_position: "TRIM_HORIZON",
            starting_position_timestamp: None,
            batch_size: 5,
            withheld: 2,
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator();
        let (source, table) = match row.kind {
            Kind::KinesisStream => (given_stream(&router, case, case).await, String::new()),
            Kind::DynamoDbStream => (
                given_streamed_table(&router, case, case).await,
                case.to_string(),
            ),
        };
        let (url, target) = given_queue(&router, case, case).await;

        let mut source_parameters = json!({
            "StartingPosition": row.starting_position,
            "BatchSize": row.batch_size,
        });
        if let Some(at) = row.starting_position_timestamp {
            source_parameters["StartingPositionTimestamp"] = json!(at);
        }
        let (status, created) = pipes(
            &router,
            "POST",
            &format!("/v1/pipes/{case}"),
            Some(json!({
                "Source": source,
                "Target": target,
                "RoleArn": ROLE,
                "DesiredState": RUNNING,
                "SourceParameters": { row.kind.source_member(): source_parameters },
                "TargetParameters": { "InputTemplate": row.kind.marker_template() },
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreatePipe must succeed, got {status} {created}"
        );
        settled(&router, case, case, RUNNING).await;

        // The control: while it runs, the pipe moves a record, which is how the position it then
        // stops at came to be past that record.
        append(&router, case, row.kind, &source, &table, "control").await;
        let moved = delivered(&router, case, &url, 1).await;
        assert_eq!(
            moved,
            vec!["control".to_string()],
            "case {case:?}: a running pipe must deliver the record its source holds, got {moved:?}"
        );

        toggled_to(&router, case, case, STOPPED).await;

        // Everything appended while it rests STOPPED: none of it may reach the target.
        let withheld: Vec<String> = (1..=row.withheld)
            .map(|index| format!("withheld-{index}"))
            .collect();
        for marker in &withheld {
            append(&router, case, row.kind, &source, &table, marker).await;
        }
        let while_stopped = nothing_more(&router, case, &url).await;
        assert!(
            while_stopped.is_empty(),
            "case {case:?}: a pipe stopped through UpdatePipe must deliver nothing, got \
             {while_stopped:?}"
        );

        toggled_to(&router, case, case, RUNNING).await;

        // The whole backlog, and nothing else: the resumed pipe reads on from the position the
        // stop left it at, so the record of the running span is not handed over again.
        let mut resumed = delivered(&router, case, &url, withheld.len()).await;
        resumed.extend(nothing_more(&router, case, &url).await);
        resumed.sort();
        assert_eq!(
            resumed, withheld,
            "case {case:?}: expected the resumed pipe to deliver exactly {withheld:?}, got \
             {resumed:?}"
        );
    }
}

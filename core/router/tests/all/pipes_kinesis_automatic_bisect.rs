// SPDX-License-Identifier: CC0-1.0

//! What a Kinesis-sourced EventBridge Pipe configured with
//! `OnPartialBatchItemFailure: AUTOMATIC_BISECT` does with a batch its Lambda target raises
//! on, end to end on the ASSEMBLED emulator.
//!
//! Five crates have to agree for the rule to hold — CloudFormation provisions the handler and
//! the roles, IAM holds those roles, Kinesis Data Streams holds the records the pipe reads
//! with no client action, Lambda runs the handler the target stage invokes, and Amazon SQS
//! holds both the queue the handler reports each invocation on and the destination the record
//! of a discarded batch arrives at — so the suite lives here rather than in any one of them.
//! Every call goes through `MultiServiceRouter::dispatch`, the one path a socket-served
//! request takes.
//!
//! RULE: for a stream source that asks for `AUTOMATIC_BISECT` — "halves each batch and retry
//! each half until all the records are processed or there is one failed message left in the
//! batch" (`PipeSourceKinesisStreamParameters$OnPartialBatchItemFailure`) — a batch the target
//! reported a failure about is not given up on whole: it is halved, each half is delivered on
//! its own, and each half that still fails is halved again, until every record has reached the
//! target in some half or a failing record stands ALONE. So every record the target CAN
//! process is delivered exactly once in some sub-batch, and the only batch written to the
//! destination the same source parameters configure is the one-record batch holding the record
//! it cannot: its pointer reports a `batchSize` of 1 whose first and last sequence numbers are
//! that record's own. A source that asks for no such handling gives up on the whole batch, and
//! its pointer bounds every record of it.
//!
//! The rows differ along what the rule generalises over: how many records the batch holds,
//! WHERE in it the records the target raises on sit (its head, its middle, its end), how many
//! of them there are (one, two), the retries the pipe allows beyond the first attempt, and
//! whether the source asks for the halving at all.
//!
//! The configuration's member names are the pipes model's own
//! (`smithy_query(query="shape", shape="PipeSourceKinesisStreamParameters,DeadLetterConfig")`);
//! the dead letter's own members are recorded behaviour, which the model states nothing about.
//!
//! Every wait below is on a CONDITION with a generous deadline, and nothing asserts on elapsed
//! time.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, members_of, opt_element, outputs_of};

/// The Region every call below is signed for, which is what each handler reads its Region
/// from.
const REGION: &str = "us-east-1";

/// The `StackStatus` the one deployment of each test here must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `CurrentState` a pipe that is reading its source rests in.
const RUNNING: &str = "RUNNING";

/// The `StreamStatus` a stream that can be read rests in.
const ACTIVE: &str = "ACTIVE";

/// What the record of a discarded batch reports it was discarded FOR, and the member a
/// discarded Kinesis batch is pointed at under.
const RETRIES_EXHAUSTED: &str = "RetryAttemptsExhausted";
/// See [`RETRIES_EXHAUSTED`].
const KINESIS_BATCH_INFO: &str = "KinesisBatchInfo";

/// What a record's payload carries to make the handler raise on the batch holding it.
const FAILURE_MARKER: &str = "FAIL";

/// The environment variable the handler reports each invocation on. It is the handler's own:
/// nothing in the emulator reads it.
const TRACE_QUEUE_VARIABLE: &str = "TRACE_QUEUE";

/// How long work nothing asked for — the stack's resources coming up, the stream becoming
/// readable, the pipe settling, the halves being delivered, the record of a discarded batch
/// landing — is given before a row fails. Far above the poll interval, the settle span, the
/// backoff between attempts and the interpreted runs of the handler, so a row fails only when
/// the work did not happen at all.
const BUDGET: Duration = Duration::from_secs(120);

/// How long a row watches on once what it waited for has happened, so a delivery or a second
/// dead letter that was going to come would have. Many times the poll interval and the backoff
/// between two attempts at one batch.
const QUIET: Duration = Duration::from_secs(3);

/// How often anything is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The stack the emulator's own boot path gives the thread that assembles the router
/// (`core/router/src/main.rs`): this chain — CloudFormation into Kinesis and Lambda, the
/// pipe's poll into Kinesis, its target stage into Lambda, the handler's own SDK call back
/// into Amazon SQS — nests more future than a default test thread's stack holds.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The handler every row's pipe targets: it reports the batch it was handed — the partition
/// key and sequence number of each record, and whether it is about to raise — as ONE message
/// on the queue its environment names, and then RAISES when any record of that batch carries
/// [`FAILURE_MARKER`].
///
/// So one message on that queue is one invocation, what it carries is the records that
/// invocation was handed, and a batch holding a marked record fails however the pipe split it.
fn handler_source() -> String {
    format!(
        r#"import base64
import json
import os

import boto3

TRACE_QUEUE = os.environ["{TRACE_QUEUE_VARIABLE}"]
MARKER = "{FAILURE_MARKER}"


def handler(event, context):
    keys = []
    numbers = []
    threw = False
    for record in event:
        keys.append(record["partitionKey"])
        numbers.append(record["sequenceNumber"])
        if MARKER in base64.b64decode(record["data"]).decode():
            threw = True
    client = boto3.client("sqs")
    client.send_message(
        QueueUrl=TRACE_QUEUE,
        MessageBody=json.dumps({{"keys": keys, "threw": threw, "sequenceNumbers": numbers}}),
    )
    if threw:
        raise RuntimeError("this handler cannot process " + ",".join(keys))
    return {{"processed": keys}}
"#
    )
}

/// Run `body` to completion on a thread sized like the emulator's own boot path, on the
/// current-thread runtime the pipe's own tasks then run on.
fn driven<Body>(name: &'static str, body: Body)
where
    Body: FnOnce() -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = ()>>> + Send + 'static,
{
    ::std::thread::Builder::new()
        .name(name.to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let runtime = ::tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(body());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// The emulator as it is ASSEMBLED, on one engine: the pipe's own calls are dispatched back
/// into this same router, so the queues this suite reads are the queues the pipe and its
/// handler wrote.
fn build_router() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request. The signature is never checked: authentication is off here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One CloudFormation call over its awsQuery wire, as its status and the XML it answered.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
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
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Amazon SQS call.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "sqs", "AmazonSQS", operation, body).await
}

/// One Kinesis Data Streams call.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "kinesis", "Kinesis_20131202", operation, body).await
}

/// One EventBridge Pipes call over its `restJson1` wire, on the URI the operation's `@http`
/// binding declares (`POST /v1/pipes/{Name}`, `GET /v1/pipes/{Name}`).
async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    name: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| value.to_string().into_bytes())
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("/v1/pipes/{name}"))
        .header("host", format!("pipes.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("pipes"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Every resource the stack reports a FAILED status for, with the reason it gave — quoted when
/// a deployment did not complete, which is where a resource that could not be created says
/// why.
async fn reported_failures(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    if status != 200 {
        return vec![format!("DescribeStackEvents answered {status}: {body}")];
    }
    members_of(&body)
        .into_iter()
        .filter_map(|member| {
            let resource_status = elements(member, "ResourceStatus").into_iter().next()?;
            if !resource_status.contains("FAILED") {
                return None;
            }
            let logical = elements(member, "LogicalResourceId").into_iter().next()?;
            let reason = elements(member, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some(format!("{logical} {resource_status}: {reason}"))
        })
        .collect()
}

/// The one template each test here deploys: the queue the handler reports on, the handler
/// itself, and the two roles — the function's own and the one the pipes act as.
fn template(prefix: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "TraceQueue": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": format!("{prefix}-trace") },
            },
            "HandlerRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "report-each-invocation",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": ["sqs:SendMessage", "logs:*"],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Handler": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": format!("{prefix}-handler"),
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": ["HandlerRole", "Arn"] },
                    "Timeout": 30,
                    "Environment": {
                        "Variables": { TRACE_QUEUE_VARIABLE: { "Ref": "TraceQueue" } },
                    },
                    "Code": { "ZipFile": handler_source() },
                },
            },
            // Every call a Kinesis source's stage makes on the stream, the call the function
            // target's stage makes, and the write a dead letter is. The streams and the
            // destinations are created per row, after this stack, so the stream and queue
            // actions are granted on the account's resources rather than on one ARN.
            "PipeRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "pipes.amazonaws.com" },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "move-the-records",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {
                                    "Effect": "Allow",
                                    "Action": [
                                        "kinesis:ListShards",
                                        "kinesis:GetShardIterator",
                                        "kinesis:GetRecords",
                                    ],
                                    "Resource": "*",
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": "sqs:SendMessage",
                                    "Resource": "*",
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": "lambda:InvokeFunction",
                                    "Resource": { "Fn::GetAtt": ["Handler", "Arn"] },
                                },
                            ],
                        },
                    }],
                },
            },
        },
        "Outputs": {
            "TraceUrl": { "Value": { "Ref": "TraceQueue" } },
            "FunctionArn": { "Value": { "Fn::GetAtt": ["Handler", "Arn"] } },
            "PipeRoleArn": { "Value": { "Fn::GetAtt": ["PipeRole", "Arn"] } },
        },
    })
    .to_string()
}

/// Create `stack` from `template`, wait until it is no longer in progress, and answer the
/// outputs it published.
async fn deployed(
    router: &MultiServiceRouter,
    stack: &str,
    template: &str,
) -> BTreeMap<String, String> {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let deadline = Instant::now() + BUDGET;
    let mut described = String::new();
    let mut reported = String::new();
    while Instant::now() < deadline {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({stack:?}) must answer 200, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if !reported.ends_with("_IN_PROGRESS") {
            break;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {reported:?}; the resource failures \
         it reported: {:?}",
        reported_failures(router, stack).await
    );
    outputs_of(&described)
}

/// The value `name` the stack published.
fn published(outputs: &BTreeMap<String, String>, name: &str) -> String {
    outputs.get(name).cloned().unwrap_or_else(|| {
        panic!("setup: the stack must publish {name:?}, it published {outputs:?}")
    })
}

/// A single-shard stream called `name`, waited out until it reports [`ACTIVE`]; answers its
/// ARN.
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
        let (status, described) =
            kinesis(router, "DescribeStreamSummary", &json!({ "StreamName": name })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStreamSummary answered {status} {described}"
        );
        let summary = &described["StreamDescriptionSummary"];
        let arn = summary["StreamARN"].as_str().unwrap_or_default().to_string();
        if summary["StreamStatus"].as_str() == Some(ACTIVE) && !arn.is_empty() {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream to reach {ACTIVE} with an ARN, got {described}"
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

/// Put one record under the partition key `key` carrying `payload` on `stream`; answers the
/// sequence number the stream named it by, which is what a dead letter's pointer has to bound.
async fn put_record(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    key: &str,
    payload: &str,
) -> String {
    let (status, answered) = kinesis(
        router,
        "PutRecord",
        &json!({
            "StreamARN": stream,
            // A record's `Data` is bytes, which travel base64-encoded on the wire.
            "Data": aws_smithy_types::base64::encode(payload.as_bytes()),
            "PartitionKey": key,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRecord answered {status} {answered}"
    );
    answered["SequenceNumber"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no SequenceNumber in {answered}"))
        .to_string()
}

/// Receive everything waiting on the queue at `url` and delete each message, so a later call
/// hands over what is behind it; answers the bodies as the documents they spell.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let (status, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage({url:?}) answered {status} {received}"
    );
    let mut taken: Vec<Value> = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        let body = message["Body"].as_str().unwrap_or_default().to_string();
        taken.push(serde_json::from_str(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: every body read here is a JSON document ({error}): {body:?}")
        }));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            let (status, deleted) = sqs(
                router,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: DeleteMessage({url:?}) answered {status} {deleted}"
            );
        }
    }
    taken
}

/// Create the pipe `name` reading `stream` into `function` under `role`, with the source
/// parameters `source` spells, and wait until it reports it RUNS; answers the ARN the pipe's
/// own record reports.
async fn running_pipe(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    stream: &str,
    function: &str,
    role: &str,
    source: Value,
) -> String {
    let (status, created) = pipes(
        router,
        "POST",
        name,
        Some(&json!({
            "Source": stream,
            "Target": function,
            "RoleArn": role,
            "DesiredState": RUNNING,
            "SourceParameters": { "KinesisStreamParameters": source },
            "TargetParameters": {
                "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePipe({name:?}) answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = pipes(router, "GET", name, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe({name:?}) answered {status} {described}"
        );
        if described["CurrentState"].as_str() == Some(RUNNING) {
            let arn = described["Arn"].as_str().unwrap_or_default().to_string();
            assert!(
                !arn.is_empty(),
                "case {case:?}: a running pipe must report its own ARN, got {described}"
            );
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the pipe to reach {RUNNING}, got {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// What one row's records are, what the pipe reads them under, and what the rule says the
/// destination then holds.
struct Row {
    case: &'static str,
    /// The names this row's own resources and records take, which is what attributes an
    /// invocation to the row that caused it.
    id: &'static str,
    /// One entry per record the row puts, in put order: whether the handler RAISES on the
    /// batch holding it.
    records: &'static [bool],
    /// `MaximumRetryAttempts`: the attempts the pipe allows BEYOND the first.
    retries: i64,
    /// Whether the source asks for `AUTOMATIC_BISECT`.
    bisects: bool,
}

/// What a row's records come to: the partition key and the payload of each.
fn records_of(row: &Row) -> Vec<(String, String)> {
    row.records
        .iter()
        .enumerate()
        .map(|(index, fails)| {
            let key = format!("{}-rec-{index}", row.id);
            let payload = if *fails {
                format!("{key}-{FAILURE_MARKER}")
            } else {
                format!("{key}-ok")
            };
            (key, payload)
        })
        .collect()
}

/// The partition keys one reported invocation was handed.
fn invoked_with(report: &Value) -> Vec<String> {
    report["keys"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|key| key.as_str().unwrap_or_default().to_string())
        .collect()
}

/// Whether the reported invocation raised.
fn raised(report: &Value) -> bool {
    report["threw"].as_bool().unwrap_or_default()
}

/// Drive one row to the point where its destination holds `wanted` records and everything that
/// was going to follow has, answering every invocation the handler reported for this row and
/// every record its destination holds.
async fn watched(
    router: &MultiServiceRouter,
    case: &str,
    trace_url: &str,
    dead_letter_url: &str,
    id: &str,
    wanted: usize,
) -> (Vec<Value>, Vec<Value>) {
    let mut reports: Vec<Value> = Vec::new();
    let mut letters: Vec<Value> = Vec::new();
    // The invocations are attributed to the row that caused them by the keys its records
    // carry, so one row never reads another's reports.
    let mine = |report: &Value| invoked_with(report).iter().any(|key| key.starts_with(id));
    let deadline = Instant::now() + BUDGET;
    loop {
        reports.extend(
            drain(router, case, trace_url)
                .await
                .into_iter()
                .filter(&mine),
        );
        letters.extend(drain(router, case, dead_letter_url).await);
        if letters.len() >= wanted {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} record(s) on the destination, it holds \
             {letters:?} after the invocations {reports:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    // Everything that was going to follow the last record of the batch — another delivery,
    // another dead letter — would have happened inside this span.
    let quiet = Instant::now() + QUIET;
    while Instant::now() < quiet {
        reports.extend(
            drain(router, case, trace_url)
                .await
                .into_iter()
                .filter(&mine),
        );
        letters.extend(drain(router, case, dead_letter_url).await);
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    (reports, letters)
}

/// The `SourceParameters.KinesisStreamParameters` one row reads its stream under.
fn source_parameters(row: &Row, dead_letter_arn: &str) -> Value {
    let mut parameters = json!({
        "StartingPosition": "TRIM_HORIZON",
        // The whole run the row put is one batch, collected over a window so a read that
        // answered part of it is topped up rather than cut short.
        "BatchSize": row.records.len(),
        "MaximumBatchingWindowInSeconds": 1,
        "MaximumRetryAttempts": row.retries,
        "DeadLetterConfig": { "Arn": dead_letter_arn },
    });
    if row.bisects {
        parameters["OnPartialBatchItemFailure"] = json!("AUTOMATIC_BISECT");
    }
    parameters
}

/// Assert the rule over one row: run it and check what the halving came to.
async fn assert_row(
    router: &MultiServiceRouter,
    outputs: &BTreeMap<String, String>,
    index: usize,
    row: &Row,
) {
    let case = row.case;
    let trace_url = published(outputs, "TraceUrl");
    let function_arn = published(outputs, "FunctionArn");
    let role_arn = published(outputs, "PipeRoleArn");
    let stream = given_stream(router, case, &format!("{}-source", row.id)).await;
    let (dead_letter_url, dead_letter_arn) =
        given_queue(router, case, &format!("{}-dead-letters", row.id)).await;

    // The records are put BEFORE the pipe exists, so the first read from the oldest record of
    // the stream takes the whole run as one batch.
    let records = records_of(row);
    let mut sequence_numbers: Vec<String> = Vec::new();
    for (key, payload) in &records {
        sequence_numbers.push(put_record(router, case, &stream, key, payload).await);
    }
    let failing: Vec<usize> = row
        .records
        .iter()
        .enumerate()
        .filter_map(|(place, fails)| fails.then_some(place))
        .collect();
    let good_keys: BTreeSet<String> = records
        .iter()
        .enumerate()
        .filter(|(place, _)| !row.records[*place])
        .map(|(_, (key, _))| key.clone())
        .collect();
    let every_key: Vec<String> = records.iter().map(|(key, _)| key.clone()).collect();

    let pipe = format!("{}-pipe-{index}", row.id);
    let pipe_arn = running_pipe(
        router,
        case,
        &pipe,
        &stream,
        &function_arn,
        &role_arn,
        source_parameters(row, &dead_letter_arn),
    )
    .await;

    // A pipe that halves gives up on each failing record on its own; one that does not gives
    // up on the whole batch once, however many of its records fail.
    let wanted = if row.bisects { failing.len() } else { 1 };
    let (reports, letters) = watched(
        router,
        case,
        &trace_url,
        &dead_letter_url,
        row.id,
        wanted,
    )
    .await;

    assert_eq!(
        letters.len(),
        wanted,
        "case {case:?}: expected {wanted} record(s) on the destination, got {letters:?} after \
         the invocations {reports:?}"
    );

    // The batch is attempted AS IT STANDS before anything is halved, so the whole run reached
    // the target at least once.
    assert!(
        reports
            .iter()
            .any(|report| invoked_with(report) == every_key),
        "case {case:?}: expected the whole batch {every_key:?} to be delivered as it stands, \
         got the invocations {reports:?}"
    );

    // What the target processed: a record delivered in a batch the handler did not raise on.
    let mut delivered: Vec<String> = Vec::new();
    for report in &reports {
        if raised(report) {
            continue;
        }
        delivered.extend(invoked_with(report));
    }
    let delivered_once: BTreeSet<String> = delivered.iter().cloned().collect();

    if row.bisects {
        // Every record the target CAN process is delivered, exactly once, in some sub-batch
        // that holds no record it cannot.
        assert_eq!(
            delivered_once, good_keys,
            "case {case:?}: expected every record the target can process to be delivered, got \
             {delivered:?} from the invocations {reports:?}"
        );
        assert_eq!(
            delivered.len(),
            good_keys.len(),
            "case {case:?}: expected each of {good_keys:?} delivered exactly once, got \
             {delivered:?}"
        );
        // And each record it cannot stood ALONE in a batch of its own, which is where the
        // halving stops.
        for place in &failing {
            let (key, _) = &records[*place];
            assert!(
                reports.iter().any(|report| {
                    invoked_with(report) == vec![key.clone()] && raised(report)
                }),
                "case {case:?}: expected the failing record {key:?} to be delivered alone, got \
                 the invocations {reports:?}"
            );
        }
        // The destination holds exactly those one-record batches, each pointed at by its own
        // record's sequence number.
        let pointed_at: BTreeSet<String> = letters
            .iter()
            .map(|letter| {
                let pointer = &letter[KINESIS_BATCH_INFO];
                assert_eq!(
                    pointer["batchSize"],
                    json!(1),
                    "case {case:?}: expected a one-record batch to be given up on, got {letter}"
                );
                assert_eq!(
                    pointer["startSequenceNumber"], pointer["endSequenceNumber"],
                    "case {case:?}: expected a pointer at one record, got {letter}"
                );
                pointer["startSequenceNumber"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let failing_numbers: BTreeSet<String> = failing
            .iter()
            .map(|place| sequence_numbers[*place].clone())
            .collect();
        assert_eq!(
            pointed_at, failing_numbers,
            "case {case:?}: expected the records the target could not process to be the ones \
             given up on, got {letters:?}"
        );
    } else {
        // No halving was asked for: nothing of the batch is processed and the one record of it
        // bounds the whole run.
        assert!(
            delivered.is_empty(),
            "case {case:?}: a batch given up on whole is delivered nowhere, got {delivered:?}"
        );
        let pointer = &letters[0][KINESIS_BATCH_INFO];
        assert_eq!(
            pointer["batchSize"],
            json!(row.records.len()),
            "case {case:?}: expected the whole batch to be given up on, got {:?}",
            letters[0]
        );
        assert_eq!(
            pointer["startSequenceNumber"],
            json!(sequence_numbers.first()),
            "case {case:?}: expected the first record of the batch, got {:?}",
            letters[0]
        );
        assert_eq!(
            pointer["endSequenceNumber"],
            json!(sequence_numbers.last()),
            "case {case:?}: expected the last record of the batch, got {:?}",
            letters[0]
        );
    }

    // Whatever was given up on, every record of it is pointed at as a record of THIS pipe's
    // own source, under the condition the retries being spent is reported as.
    for letter in &letters {
        assert_eq!(
            letter[KINESIS_BATCH_INFO]["streamArn"],
            json!(stream),
            "case {case:?}: expected the stream the batch was read off, got {letter}"
        );
        assert!(
            letter[KINESIS_BATCH_INFO]["shardId"]
                .as_str()
                .is_some_and(|shard| shard.starts_with("shardId-")),
            "case {case:?}: expected the shard the batch was read from, got {letter}"
        );
        assert_eq!(
            letter["context"],
            json!({ "partnerResourceArn": pipe_arn, "condition": RETRIES_EXHAUSTED }),
            "case {case:?}: expected the pipe that gave up and why, got {letter}"
        );
        for (_, payload) in &records {
            assert!(
                !letter.to_string().contains(payload),
                "case {case:?}: a dead letter points at the batch and carries no record \
                 payload, got {letter}"
            );
        }
    }
}

/// RULE: a Kinesis-sourced pipe asking for `AUTOMATIC_BISECT` halves a batch its target raised
/// on until the record it cannot process stands alone — so every other record of that batch is
/// delivered exactly once in some sub-batch — and gives up on that one-record batch alone,
/// which is what its destination then holds.
///
/// The rows differ along how many records the batch holds, where the failing record sits in it
/// and how many retries the pipe allows beyond the first attempt.
#[test]
fn automatic_bisect_isolates_the_failing_record_of_a_batch() {
    driven("pipes-kinesis-automatic-bisect", || {
        Box::pin(async {
            let rows: [Row; 3] = [
                Row {
                    // The shape the recorded client drives: four records, the third of them
                    // the one the handler raises on.
                    case: "four records, the third of them failing, one retry",
                    id: "bisect-four",
                    records: &[false, false, true, false],
                    retries: 1,
                    bisects: true,
                },
                Row {
                    case: "two records, the first of them failing, no retry",
                    id: "bisect-head",
                    records: &[true, false],
                    retries: 0,
                    bisects: true,
                },
                Row {
                    case: "three records, the last of them failing, two retries",
                    id: "bisect-tail",
                    records: &[false, false, true],
                    retries: 2,
                    bisects: true,
                },
            ];
            let prefix = "pipes-kinesis-bisect";
            let router = build_router();
            let outputs = deployed(&router, &format!("{prefix}-stack"), &template(prefix)).await;
            for (index, row) in rows.iter().enumerate() {
                assert_row(&router, &outputs, index, row).await;
            }
        })
    });
}

/// RULE, over the count of records a batch holds that the target cannot process: the halving
/// runs until EACH of them stands alone, so each is given up on by itself and every record
/// between them is delivered.
#[test]
fn automatic_bisect_isolates_every_failing_record_of_a_batch() {
    driven("pipes-kinesis-automatic-bisect-many", || {
        Box::pin(async {
            let row = Row {
                case: "five records, the second and the fourth of them failing",
                id: "bisect-two-bad",
                records: &[false, true, false, true, false],
                retries: 0,
                bisects: true,
            };
            let prefix = "pipes-kinesis-bisect-many";
            let router = build_router();
            let outputs = deployed(&router, &format!("{prefix}-stack"), &template(prefix)).await;
            assert_row(&router, &outputs, 0, &row).await;
        })
    });
}

/// RULE, from the other side of the member: a source that asks for NO handling of a partial
/// batch failure gives up on the whole batch — nothing of it is delivered and its one record
/// bounds every record of it — which is what says the halving is the configured member's doing
/// and not something every failing batch gets.
#[test]
fn a_batch_without_automatic_bisect_is_given_up_on_whole() {
    driven("pipes-kinesis-without-bisect", || {
        Box::pin(async {
            let row = Row {
                case: "four records, the third of them failing, no bisect configured",
                id: "whole-batch",
                records: &[false, false, true, false],
                retries: 1,
                bisects: false,
            };
            let prefix = "pipes-kinesis-no-bisect";
            let router = build_router();
            let outputs = deployed(&router, &format!("{prefix}-stack"), &template(prefix)).await;
            assert_row(&router, &outputs, 0, &row).await;
        })
    });
}

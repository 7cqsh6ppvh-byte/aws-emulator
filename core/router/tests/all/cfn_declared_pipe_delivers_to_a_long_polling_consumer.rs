// SPDX-License-Identifier: CC0-1.0

//! The CloudFormation-declared `AWS::Pipes::Pipe` whose Amazon SQS source feeds a LAMBDA
//! target, read by a consumer that is ALREADY WAITING on the destination when the delivery
//! lands, beside the under-permissioned pipe that is created over the same deployment's
//! resources afterwards.
//!
//! RULE: **a pipe whose `CurrentState` is `RUNNING` receives from its Amazon SQS source in
//! batches of `SourceParameters.SqsQueueParameters.BatchSize`, invokes its target with that
//! batch and deletes the records it consumed — the same whether the pipe was created by
//! `CreatePipe` or provisioned by CloudFormation from an `AWS::Pipes::Pipe` declaration — and
//! the effect of that delivery is observable to WHATEVER reading a consumer of the destination
//! does, including a `ReceiveMessage` long poll that was already in flight before the source
//! record existed; while a pipe whose execution role withholds the source's
//! `sqs:ReceiveMessage` comes up, invokes nothing, and leaves its record AVAILABLE for
//! retrieval on its own source.**
//!
//! This module is also where the deployment itself and the in-process harness that drives it
//! live ([`template`], [`driven`], [`build_router`]), so the sibling legs of the same scenario —
//! the permission differential in [`crate::cfn_pipes_missing_role_differential`] and the started
//! emulator's own run in [`crate::pipes_deployed_sqs_source_lambda_target_diag`] — drive the SAME
//! declaration rather than a second spelling of it.
//!
//! Why here: five crates have to agree — CloudFormation provisions the declaration, EventBridge
//! Pipes runs the pipe, IAM holds the roles every stage is authorized against, Lambda runs the
//! function the target stage invokes, and Amazon SQS holds both the source the record is taken
//! from and the queue the handler's own SDK call writes to.
//!
//! What is new here, against the suites that already pin this chain
//! ([`crate::cfn_declared_pipe_delivery_whatever_the_template_states`] spans the template's own
//! language and the forms of the handler;
//! [`crate::pipes_sqs_source_lambda_target_delivery`] spans how the pipe came to exist and what
//! its role admits; [`crate::pipes_deployed_sqs_source_lambda_target`] drives one deployment on
//! the emulator a client STARTS): every one of them SENDS the source record first and only then
//! begins reading the destination, so none of them pins the reading a client that watches a
//! queue actually does — a long poll standing open across the whole of the deployment's own
//! delivery. The rows below differ along exactly that, beside the count of records the pipe
//! moves, and the suite then drives the differential the whole scenario exists for: the
//! correctly-permissioned pipe's delivery as the gate the under-permissioned pipe's silence is
//! graded against, with that pipe's role granting the one source call that is NOT the
//! record-taking one (`sqs:GetQueueAttributes` alone).
//!
//! Every wait is on a CONDITION with a generous deadline, and nothing asserts on elapsed time.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, members_of, opt_element, outputs_of};

/// The Region every call below is signed for, which is what each handler reads its Region from.
pub(crate) const REGION: &str = "us-east-1";

/// The `StackStatus` the deployment must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `PipeState` a pipe asked to run comes to rest in, which is when it polls.
pub(crate) const RUNNING: &str = "RUNNING";

/// The startup states a pipe whose role withholds the source's receive may come to rest in: up
/// and refused at every poll, or never brought up at all. `DescribePipe` reports one of them.
pub(crate) const TERMINAL_STARTUP_STATES: [&str; 3] = [RUNNING, "START_FAILED", "CREATE_FAILED"];

/// How long work nothing asked for — the stack's resources coming up, a pipe settling, a batch
/// polled, the handler's own send landing — is given before a row fails. Generous slack whose
/// only job is that the wait TERMINATES.
pub(crate) const BUDGET: Duration = Duration::from_secs(90);

/// How long a leg that expects NOTHING watches for. A pipe that was going to act would have: it
/// is many times the poller's own interval and several times its retry backoff.
pub(crate) const QUIET: Duration = Duration::from_secs(3);

/// How often anything is looked at again while waiting.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The attributes that apart say whether a queue can still hand a record over: the records
/// waiting for retrieval, and the ones a consumer has taken and not deleted
/// (`GetQueueAttributes$AttributeNames`).
pub(crate) const AVAILABLE: &str = "ApproximateNumberOfMessages";
pub(crate) const IN_FLIGHT: &str = "ApproximateNumberOfMessagesNotVisible";

/// The stack the emulator's own boot path gives the thread that assembles the router: this chain
/// — CloudFormation into pipes, the pipe's poll into Amazon SQS, its target stage into Lambda,
/// the handler's own SDK call back into Amazon SQS — nests more future than a default test
/// thread's stack holds.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The forwarder both declared functions run: for each record of the batch it was handed it
/// forwards that record's own `body` to the queue its environment names, through the AWS SDK the
/// runtime supplies. So one message on a result queue is one record a pipe delivered, and what
/// it carries is the record the pipe took.
///
/// The SDK client is built when the module is imported rather than per invocation, which is the
/// form a client that deploys this shape writes.
pub(crate) const FORWARDER: &str = r#"import json
import os

import boto3

sqs = boto3.client("sqs")


def handler(event, context):
    for record in event:
        sqs.send_message(
            QueueUrl=os.environ["RESULT_QUEUE_URL"],
            MessageBody=record["body"],
        )
    return {"forwarded": len(event)}
"#;

/// Run `body` to completion on a thread sized like the emulator's own boot path, on the
/// current-thread runtime the pipe's own tasks then run on.
pub(crate) fn driven<Body>(name: &'static str, body: Body)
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

/// The emulator as it is ASSEMBLED, on one engine: the pipe's own calls are dispatched back into
/// this same router, so the queue this suite reads is the queue the handler wrote.
pub(crate) fn build_router() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which is
/// what routes the request. The signature is never checked: authentication is off here.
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

/// One Amazon SQS call over its `awsJson1.0` wire.
pub(crate) async fn sqs(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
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

/// One EventBridge Pipes call over its own `restJson1` wire, on the URI the operation's `@http`
/// binding declares (`POST /v1/pipes/{Name}`, `GET /v1/pipes/{Name}`).
pub(crate) async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    name: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string().into_bytes()).unwrap_or_default();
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

/// Every resource the stack reports a FAILED status for, with the reason it gave — quoted when a
/// deployment did not complete, which is where a resource that could not be created says why.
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

/// Create `stack` from `template`, wait until it is no longer in progress, and answer the outputs
/// it published. Both IAM capabilities are stated, which is what a deployment declaring roles
/// takes.
pub(crate) async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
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
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let deadline = Instant::now() + BUDGET;
    let mut described = String::new();
    let mut reported = String::new();
    while Instant::now() < deadline {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks({stack:?}) must answer 200, got {status} with {body}"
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
        "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {reported:?}; the resource \
         failures it reported: {:?}",
        reported_failures(router, stack).await
    );
    outputs_of(&described)
}

/// The value `name` the stack published.
pub(crate) fn published(outputs: &BTreeMap<String, String>, case: &str, name: &str) -> String {
    outputs.get(name).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the stack must publish {name:?}, it published {outputs:?}")
    })
}

/// A role declaration trusting EventBridge Pipes, carrying `statements` as its one inline policy:
/// a role a pipe acts as has to admit that service principal, or the pipe cannot be created.
fn pipe_role(statements: Value) -> Value {
    json!({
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
                "PolicyDocument": { "Version": "2012-10-17", "Statement": statements },
            }],
        },
    })
}

/// The deployment every row drives: a source and a result queue per leg, one function execution
/// role granting `sqs:SendMessage` on both result queues beside the log calls, a forwarder per
/// leg, the two pipe execution roles, and the WELL-PERMISSIONED leg's pipe. No resource is named,
/// so every physical id — the pipe's own name included — is the deployment's to compute.
pub(crate) fn template(prefix: &str) -> String {
    let arn_of = |logical: &str| json!({ "Fn::GetAtt": [logical, "Arn"] });
    let queue = || json!({ "Type": "AWS::SQS::Queue" });
    let forwarder = |result: &str| {
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Role": { "Fn::GetAtt": ["LambdaExecRole", "Arn"] },
                "Timeout": 30,
                "Environment": { "Variables": { "RESULT_QUEUE_URL": { "Ref": result } } },
                "Code": { "ZipFile": FORWARDER },
            },
        })
    };
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": format!("the {prefix} pipes deployment"),
        "Resources": {
            "SourceQueueGood": queue(),
            "SourceQueueBad": queue(),
            "ResultQueueGood": queue(),
            "ResultQueueBad": queue(),
            "LambdaExecRole": {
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
                        "PolicyName": "forward-the-records",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {
                                    "Effect": "Allow",
                                    "Action": "sqs:SendMessage",
                                    "Resource": [
                                        arn_of("ResultQueueGood"),
                                        arn_of("ResultQueueBad"),
                                    ],
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": [
                                        "logs:CreateLogGroup",
                                        "logs:CreateLogStream",
                                        "logs:PutLogEvents",
                                    ],
                                    "Resource": "*",
                                },
                            ],
                        },
                    }],
                },
            },
            "ForwarderFunctionGood": forwarder("ResultQueueGood"),
            "ForwarderFunctionBad": forwarder("ResultQueueBad"),
            // Every call an Amazon SQS source's stage makes on the source, and the call a
            // function target's stage makes on the target.
            "PipeRoleGood": pipe_role(json!([
                {
                    "Effect": "Allow",
                    "Action": ["sqs:ReceiveMessage", "sqs:DeleteMessage", "sqs:GetQueueAttributes"],
                    "Resource": arn_of("SourceQueueGood"),
                },
                {
                    "Effect": "Allow",
                    "Action": "lambda:InvokeFunction",
                    "Resource": arn_of("ForwarderFunctionGood"),
                },
            ])),
            // The one source call that does NOT take the records, and nothing else on the
            // source: the pipe can be brought up and is refused at every poll.
            "PipeRoleBad": pipe_role(json!([
                {
                    "Effect": "Allow",
                    "Action": "sqs:GetQueueAttributes",
                    "Resource": arn_of("SourceQueueBad"),
                },
                {
                    "Effect": "Allow",
                    "Action": "lambda:InvokeFunction",
                    "Resource": arn_of("ForwarderFunctionBad"),
                },
            ])),
            "PipeGood": {
                "Type": "AWS::Pipes::Pipe",
                "Properties": {
                    "RoleArn": arn_of("PipeRoleGood"),
                    "Source": arn_of("SourceQueueGood"),
                    "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
                    "Target": arn_of("ForwarderFunctionGood"),
                    "TargetParameters": {
                        "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
                    },
                },
            },
        },
        "Outputs": {
            "SourceQueueGoodUrl": { "Value": { "Ref": "SourceQueueGood" } },
            "SourceQueueBadUrl": { "Value": { "Ref": "SourceQueueBad" } },
            "SourceQueueBadArn": { "Value": arn_of("SourceQueueBad") },
            "ResultQueueGoodUrl": { "Value": { "Ref": "ResultQueueGood" } },
            "ResultQueueBadUrl": { "Value": { "Ref": "ResultQueueBad" } },
            "PipeRoleBadArn": { "Value": arn_of("PipeRoleBad") },
            "ForwarderFunctionBadArn": { "Value": arn_of("ForwarderFunctionBad") },
            "PipeGoodName": { "Value": { "Ref": "PipeGood" } },
        },
    })
    .to_string()
}

/// Put one record carrying `marker` on the queue at `url`.
pub(crate) async fn send(router: &MultiServiceRouter, case: &str, url: &str, marker: &str) {
    let (status, sent) = sqs(
        router,
        "SendMessage",
        &json!({
            "QueueUrl": url,
            "MessageBody": json!({ "marker": marker }).to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage({url:?}) answered {status} {sent}"
    );
}

/// One `ReceiveMessage` of the queue at `url`, waiting `wait` seconds for a record to arrive when
/// `wait` is given, answering the `marker` of every body it was handed — and DELETING each one,
/// which is what a client draining a queue does.
pub(crate) async fn drained(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait: Option<i32>,
) -> Vec<String> {
    let mut request = json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 });
    if let Some(wait) = wait {
        request["WaitTimeSeconds"] = json!(wait);
    }
    let (status, answered) = sqs(router, "ReceiveMessage", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage({url:?}) answered {status} {answered}"
    );
    let mut markers = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        if let Some(marker) = message["Body"]
            .as_str()
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .and_then(|body| body["marker"].as_str().map(str::to_string))
        {
            markers.push(marker);
        }
        let (status, deleted) = sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage({url:?}) answered {status} {deleted}"
        );
    }
    markers
}

/// Drain the queue at `url` until it has handed over every marker of `wanted`, reading it the way
/// `wait` says, and answer every marker it handed over.
pub(crate) async fn collected(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait: Option<i32>,
    wanted: &[String],
) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<String> = Vec::new();
    while Instant::now() < deadline {
        seen.extend(drained(router, case, url, wait).await);
        if wanted.iter().all(|marker| seen.contains(marker)) {
            break;
        }
        if wait.is_none() {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
    seen
}

/// What the queue at `url` reports for `attribute`, or -1 for an answer carrying none.
pub(crate) async fn counted(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    attribute: &str,
) -> i64 {
    let (status, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": [attribute] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes({url:?}) answered {status} {answered}"
    );
    answered["Attributes"][attribute]
        .as_str()
        .unwrap_or_default()
        .parse()
        .unwrap_or(-1)
}

/// The `CurrentState` and `StateReason` the pipe `name` reports now.
async fn pipe_state(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let (status, described) = pipes(router, "GET", name, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePipe({name:?}) answered {status} {described}"
    );
    (
        described["CurrentState"].as_str().unwrap_or_default().to_string(),
        described["StateReason"].as_str().unwrap_or_default().to_string(),
    )
}

/// Wait until the pipe `name` rests in one of `wanted` and answer what it then reports.
pub(crate) async fn settled_pipe(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &[&str],
) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = pipe_state(router, case, name).await;
        if wanted.contains(&reported.0.as_str()) || Instant::now() >= deadline {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: the declared pipe's delivery reaches the consumer of its target's result queue whatever
/// READING that consumer does — a long poll already in flight before the record was sent, a
/// shorter one, or a plain short poll — and however many records the pipe has to move.
///
/// The rows differ along what the rule generalises over: the `WaitTimeSeconds` the consumer reads
/// with (a five-second long poll, a one-second one, none at all), WHEN that read begins relative
/// to the record being sent (before it exists, or after), and how many records the pipe moves
/// under its declared `BatchSize` of 1 (one, and three, which is three invocations). One
/// deployment serves every row, because what differs is the reading and not the wiring.
#[test]
fn a_declared_pipes_delivery_reaches_a_consumer_however_it_reads_its_queue() {
    driven("cfn-declared-pipe-long-polling-consumer", || {
        Box::pin(async move {
            let router = build_router();
            let prefix = "declared-pipe-long-poll";
            let case = "the declared pipe read by a long-polling consumer";
            let outputs = deployed(&router, case, &format!("{prefix}-stack"), &template(prefix))
                .await;
            let source = published(&outputs, case, "SourceQueueGoodUrl");
            let result = published(&outputs, case, "ResultQueueGoodUrl");
            let pipe = published(&outputs, case, "PipeGoodName");

            // The declaration's pipe is the one EventBridge Pipes reports, under the name the
            // stack published for it, resting in the state a pipe polls in.
            let (state, reason) = settled_pipe(&router, case, &pipe, &[RUNNING]).await;
            assert_eq!(
                state, RUNNING,
                "case {case:?}: expected the declared pipe {pipe:?} {RUNNING}, it reports \
                 {state:?} ({reason:?})"
            );

            // One row: the case, the `WaitTimeSeconds` the consumer reads with, whether its read
            // is already in flight when the record is sent, and how many records are sent.
            type Row = (&'static str, Option<i32>, bool, usize);
            let rows: [Row; 5] = [
                ("a five-second long poll already in flight", Some(5), true, 1),
                ("a one-second long poll already in flight", Some(1), true, 1),
                ("a five-second long poll begun after the send", Some(5), false, 1),
                ("a short poll begun after the send", None, false, 1),
                ("three records read by a long poll in flight", Some(5), true, 3),
            ];
            for (row, wait, in_flight, records) in rows {
                let markers: Vec<String> = (0..records)
                    .map(|index| format!("{prefix}-{}-{index}", row.replace(' ', "-")))
                    .collect();
                let case = format!("{case}: {row}");
                let seen = if in_flight {
                    // The consumer's own read is made CONCURRENTLY with the send, so it is
                    // waiting on the queue while the pipe takes the record, invokes the target
                    // and the handler's own call lands: "If a message is available, the call
                    // returns sooner than WaitTimeSeconds"
                    // (`ReceiveMessageRequest$WaitTimeSeconds`).
                    let reading = collected(&router, &case, &result, wait, &markers);
                    let sending = async {
                        for marker in &markers {
                            send(&router, &case, &source, marker).await;
                        }
                    };
                    let (seen, ()) = tokio::join!(reading, sending);
                    seen
                } else {
                    for marker in &markers {
                        send(&router, &case, &source, marker).await;
                    }
                    collected(&router, &case, &result, wait, &markers).await
                };
                for marker in &markers {
                    assert!(
                        seen.contains(marker),
                        "case {case:?}: expected the pipe to invoke its target with the record, \
                         whose handler forwards {marker:?}; the result queue handed over {seen:?}"
                    );
                }

                // And the records it delivered are gone from its source: a consumed record is
                // neither waiting nor in flight.
                let deadline = Instant::now() + BUDGET;
                let mut held = -1;
                while Instant::now() < deadline {
                    held = counted(&router, &case, &source, AVAILABLE).await
                        + counted(&router, &case, &source, IN_FLIGHT).await;
                    if held == 0 {
                        break;
                    }
                    tokio::time::sleep(LOOK_AGAIN).await;
                }
                assert_eq!(
                    held, 0,
                    "case {case:?}: expected every delivered record deleted from the source, the \
                     queue still holds {held}"
                );
            }
        })
    });
}



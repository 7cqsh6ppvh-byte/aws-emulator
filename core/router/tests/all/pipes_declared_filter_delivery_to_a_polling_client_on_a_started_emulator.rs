// SPDX-License-Identifier: CC0-1.0

//! The same CloudFormation-declared `AWS::Pipes::Pipe` chain driven against the emulator a
//! client STARTS: the built binary, on its own port, with request authentication on, reached
//! over TLS with SigV4-signed calls — and its result queue collected the way a client collects
//! it, with a `WaitTimeSeconds` long poll that DELETES every message it reads.
//!
//! RULE: a pipe a stack declares polls the Amazon SQS source its declaration named, admits
//! exactly the records its declared `SourceParameters.FilterCriteria` match, invokes the
//! declared Lambda target with them and consumes every record it polled — on the emulator as it
//! is STARTED, not only on a router a test assembles in its own process.
//!
//! [`crate::cfn_declared_pipe_filter_delivery_to_a_polling_client`] spans what the rule
//! generalises over — the language the declaration is written in, how it spells the pattern, the
//! wait the collection polls with, the batch size and the share of the records admitted — on a
//! router built inside the test process. The emulator a client runs is a different configuration
//! of the same code: the credentials are verified, each call arrives over its own TLS connection,
//! and the pipe's own polling, its target invocation and the handler's own SDK call are all made
//! on the binary's own runtime inside one process. ONE deployment is driven here, because
//! starting the binary costs what starting the emulator costs.
//!
//! What this suite adds beside
//! [`crate::pipes_declared_pipe_delivers_on_a_started_emulator`] is the shape a deploying client
//! actually writes: no resource states a NAME, so every physical id is the deployment's own; the
//! function's `Handler` names its module's `handler` attribute; the declaration states no
//! `DesiredState`; and the result queue is read by a long poll that takes each message off it,
//! with nothing describing the pipe between the send and the delivery.
//!
//! Nothing here invokes the function: the only data-plane calls are the two `SendMessage`s that
//! put the records on the source queue and the `ReceiveMessage`/`DeleteMessage` rounds of the
//! collection. Every body read back off the result queue was sent by the handler's own `boto3`
//! call out of the batch the pipe handed it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{opt_element, outputs_of};

/// The terminal `StackStatus` a deployment that succeeded settles to.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The capabilities a template whose IAM resources this deployment creates is made with
/// (`CreateStackInput$Capabilities`).
const CAPABILITIES: [&str; 2] = ["CAPABILITY_IAM", "CAPABILITY_NAMED_IAM"];

/// The `PipeState` a pipe whose `DesiredState` the declaration leaves out comes to rest in.
const RUNNING: &str = "RUNNING";

/// How long the deployment, the pipe's own settling and the delivery are given before this suite
/// fails. Every step is owed by the CLOCK, so each wait is on the CONDITION — looked for again
/// until it holds — and this bound is generous slack whose only job is that the wait TERMINATES.
/// Nothing below asserts on elapsed time.
const SETTLE: Duration = Duration::from_secs(120);

/// How often the stack or the pipe is looked at again while waiting.
const LOOK: Duration = Duration::from_millis(200);

/// How long one collection round long-polls for, and how many further rounds watch for the
/// delivery the filter must have DROPPED after the admitted one has arrived. A pipe that was
/// going to deliver it would have: each round is many times the poller's own interval.
const WAIT_SECONDS: i64 = 5;
const QUIET_ROUNDS: usize = 3;

/// The record the declared pattern ADMITS and the one it drops, as the bodies they are sent as —
/// written with the spacing an SDK's own JSON serialiser gives them.
const ADMITTED_BODY: &str = r#"{"type": "keep", "marker": "started-polled-keep"}"#;
const DROPPED_BODY: &str = r#"{"type": "drop", "marker": "started-polled-drop"}"#;

/// The pattern the declared `FilterCriteria` carries: a clause on a field of the record's JSON
/// body, which is the form a pipe filtering SQS messages by their payload is written in.
const PATTERN: &str = r#"{"body":{"type":["keep"]}}"#;

/// The handler the stack declares inline, named by the function's `Handler` as its module's
/// `handler` attribute: it forwards the body of every record of the batch it was handed to the
/// result queue the declaration named it through its environment, and refuses a payload that is
/// not the JSON array a pipe hands a function target.
const FORWARDING_HANDLER: &str = r#"import os

import boto3

RESULT_QUEUE_URL = os.environ["RESULT_QUEUE_URL"]
CLIENT = boto3.client("sqs")


def handler(event, context):
    if not isinstance(event, list):
        raise ValueError("a batch is handed over as a list, got " + type(event).__name__)
    for record in event:
        CLIENT.send_message(QueueUrl=RESULT_QUEUE_URL, MessageBody=record["body"])
    return {"forwarded": len(event)}
"#;

/// The one template this suite deploys: the source and result queues, a role for the forwarder
/// and a role for the pipe, the forwarder itself, and the pipe wiring the source to it under the
/// declared filter. No resource states a name, and the pipe states no `DesiredState`.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "SourceQueue": { "Type": "AWS::SQS::Queue" },
            "ResultQueue": { "Type": "AWS::SQS::Queue" },
            "LambdaExecRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust("lambda.amazonaws.com"),
                    "Policies": [{
                        "PolicyName": "forward-each-record",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {
                                    "Effect": "Allow",
                                    "Action": ["sqs:SendMessage"],
                                    "Resource": { "Fn::GetAtt": ["ResultQueue", "Arn"] },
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
            "ForwarderFunction": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": 30,
                    "Role": { "Fn::GetAtt": ["LambdaExecRole", "Arn"] },
                    "Environment": {
                        "Variables": { "RESULT_QUEUE_URL": { "Ref": "ResultQueue" } },
                    },
                    "Code": { "ZipFile": FORWARDING_HANDLER },
                },
            },
            "PipeRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust("pipes.amazonaws.com"),
                    "Policies": [{
                        "PolicyName": "move-records",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {
                                    "Effect": "Allow",
                                    "Action": [
                                        "sqs:ReceiveMessage",
                                        "sqs:DeleteMessage",
                                        "sqs:GetQueueAttributes",
                                    ],
                                    "Resource": { "Fn::GetAtt": ["SourceQueue", "Arn"] },
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": ["lambda:InvokeFunction"],
                                    "Resource": { "Fn::GetAtt": ["ForwarderFunction", "Arn"] },
                                },
                            ],
                        },
                    }],
                },
            },
            "Pipe": {
                "Type": "AWS::Pipes::Pipe",
                "Properties": {
                    "Source": { "Fn::GetAtt": ["SourceQueue", "Arn"] },
                    "SourceParameters": {
                        "SqsQueueParameters": { "BatchSize": 1 },
                        "FilterCriteria": { "Filters": [{ "Pattern": PATTERN }] },
                    },
                    "Target": { "Fn::GetAtt": ["ForwarderFunction", "Arn"] },
                    "TargetParameters": {
                        "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
                    },
                    "RoleArn": { "Fn::GetAtt": ["PipeRole", "Arn"] },
                },
            },
        },
        "Outputs": {
            "SourceQueueUrl": { "Value": { "Ref": "SourceQueue" } },
            "ResultQueueUrl": { "Value": { "Ref": "ResultQueue" } },
            "PipeName": { "Value": { "Ref": "Pipe" } },
        },
    })
    .to_string()
}

/// The trust document a role one `service` principal acts as carries.
fn trust(service: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": service },
            "Action": "sts:AssumeRole",
        }],
    })
}

/// One Amazon SQS call (`awsJson1_0`) against the started emulator, as its status and parsed
/// body.
fn sqs(emulator: &Started, operation: &str, body: &Value) -> (u16, Value) {
    let (status, text) = emulator.rpc(
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// `DescribePipe` over EventBridge Pipes' own `restJson1` wire, on the URI that operation's
/// `@http` binding declares (`GET /v1/pipes/{Name}`).
fn describe_pipe(emulator: &Started, name: &str) -> (u16, Value) {
    let (status, text) = emulator.call(
        "pipes",
        "GET",
        &format!("/v1/pipes/{name}"),
        &[("content-type", "application/json")],
        Vec::new(),
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Send `body` to the queue at `url`.
fn send(emulator: &Started, url: &str, body: &str) {
    let (status, answered) = sqs(
        emulator,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    );
    assert_eq!(
        status, 200,
        "SendMessage({url:?}) must answer 200, got {status} with {answered}"
    );
}

/// ONE collection round the way a client writes one: a long poll of up to ten messages, with
/// every message it hands back DELETED by its receipt handle before the round returns.
fn collect_round(emulator: &Started, url: &str) -> Vec<String> {
    let (status, answered) = sqs(
        emulator,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_SECONDS,
        }),
    );
    assert_eq!(
        status, 200,
        "ReceiveMessage({url:?}) must answer 200, got {status} with {answered}"
    );
    let mut bodies = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
        let receipt = message["ReceiptHandle"].as_str().unwrap_or_default();
        let (status, deleted) = sqs(
            emulator,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
        );
        assert_eq!(
            status, 200,
            "DeleteMessage({url:?}) must answer 200, got {status} with {deleted}"
        );
    }
    bodies
}

/// How many records the queue at `url` still HOLDS: the ones waiting on it plus the ones a
/// consumer has taken and not deleted.
fn held(emulator: &Started, url: &str) -> i64 {
    let attributes = [
        "ApproximateNumberOfMessages",
        "ApproximateNumberOfMessagesNotVisible",
    ];
    let (status, answered) = sqs(
        emulator,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": attributes }),
    );
    assert_eq!(
        status, 200,
        "GetQueueAttributes({url:?}) must answer 200, got {status} with {answered}"
    );
    attributes
        .iter()
        .map(|attribute| {
            answered["Attributes"][attribute]
                .as_str()
                .unwrap_or_default()
                .parse()
                .unwrap_or(-1)
        })
        .sum()
}

/// RULE: the stack deploys, EventBridge Pipes reports the declared pipe `RUNNING`, the record the
/// declared filter admits reaches the function target — seen by a long-polling consumer that
/// deletes what it reads — the one it drops never does, and the source is drained of both, on the
/// emulator a client starts.
#[test]
fn a_declared_pipes_filter_delivers_to_a_polling_client_on_a_started_emulator() {
    let emulator = Started::start();
    let stack = "started-polled-pipe-stack";

    let (status, created) = emulator.cloudformation(
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &template()),
            ("Capabilities.member.1", CAPABILITIES[0]),
            ("Capabilities.member.2", CAPABILITIES[1]),
        ],
    );
    assert_eq!(
        status, 200,
        "CreateStack must answer 200, got {status} with {created}"
    );

    // The stack as it reads once its operation has reached a TERMINAL status, polled rather than
    // slept for: how many spans the function's and the pipe's own creations take is the
    // deployment's to decide and not this suite's to assume.
    let giving_up_at = Instant::now() + SETTLE;
    let (reported, described) = loop {
        let (status, body) = emulator.cloudformation("DescribeStacks", &[("StackName", stack)]);
        assert_eq!(
            status, 200,
            "DescribeStacks must answer 200, got {status} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            break (reported, body);
        }
        assert!(
            Instant::now() < giving_up_at,
            "the stack {stack:?} must reach a terminal status, last {reported:?}; the emulator's \
             log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK);
    };
    assert_eq!(
        reported, CREATE_COMPLETE,
        "the stack must deploy the queues, the roles, the function and the pipe, got {reported:?} \
         with {described}; the emulator's log:\n{}",
        emulator.log()
    );

    // The identifiers this suite drives the deployment by are the ones the STACK publishes.
    let outputs = outputs_of(&described);
    let published = |name: &str| {
        outputs
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("the stack must publish {name}, got {described}"))
    };
    let source_url = published("SourceQueueUrl");
    let result_url = published("ResultQueueUrl");
    let pipe_name = published("PipeName");

    // The pipe the stack says it created is the live pipe EventBridge Pipes holds, resting in the
    // state the declaration left to its default.
    let giving_up_at = Instant::now() + SETTLE;
    let (state, reason) = loop {
        let (status, body) = describe_pipe(&emulator, &pipe_name);
        assert_eq!(
            status, 200,
            "DescribePipe({pipe_name:?}) must answer 200, got {status} with {body}"
        );
        let state = body["CurrentState"].as_str().unwrap_or_default().to_string();
        let reason = body["StateReason"].as_str().unwrap_or_default().to_string();
        if state == RUNNING || Instant::now() >= giving_up_at {
            break (state, reason);
        }
        std::thread::sleep(LOOK);
    };
    assert_eq!(
        state, RUNNING,
        "the declared pipe must rest in {RUNNING}, got {state:?} with reason {reason:?}; the \
         emulator's log:\n{}",
        emulator.log()
    );

    // The record the filter drops goes first, so the admitted one is only reached once the pipe
    // has decided about a record it must not deliver.
    send(&emulator, &source_url, DROPPED_BODY);
    send(&emulator, &source_url, ADMITTED_BODY);

    // The admitted record reaches the function target: the body read back here is the one the
    // handler forwarded out of the batch the pipe handed it.
    let giving_up_at = Instant::now() + SETTLE;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while !seen.contains(ADMITTED_BODY) && Instant::now() < giving_up_at {
        seen.extend(collect_round(&emulator, &result_url));
    }
    assert!(
        seen.contains(ADMITTED_BODY),
        "the record {ADMITTED_BODY:?} is admitted by {PATTERN:?}, so the declared pipe must hand \
         it to the function target, which forwarded {seen:?}; the emulator's log:\n{}",
        emulator.log()
    );

    // ...and the one it drops never does, over further rounds in which a delivery that was going
    // to happen would have.
    let mut later: BTreeSet<String> = BTreeSet::new();
    for _ in 0..QUIET_ROUNDS {
        later.extend(collect_round(&emulator, &result_url));
    }
    assert!(
        !seen.contains(DROPPED_BODY) && !later.contains(DROPPED_BODY),
        "the record {DROPPED_BODY:?} is dropped by {PATTERN:?}, so nothing of it may reach the \
         function target, which forwarded {seen:?} then {later:?}"
    );

    // Both records the pipe polled — the admitted one and the dropped one — were consumed from
    // the source.
    let giving_up_at = Instant::now() + SETTLE;
    let mut still_held = held(&emulator, &source_url);
    while still_held != 0 && Instant::now() < giving_up_at {
        std::thread::sleep(LOOK);
        still_held = held(&emulator, &source_url);
    }
    assert_eq!(
        still_held, 0,
        "the source must be drained of every record the pipe polled, it still holds {still_held}; \
         the emulator's log:\n{}",
        emulator.log()
    );
}

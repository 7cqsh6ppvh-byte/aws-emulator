// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation-declared `AWS::Pipes::Pipe` whose deliveries are collected the way a CLIENT
//! collects them: `ReceiveMessage` with a `WaitTimeSeconds` long poll, each message DELETED as
//! it is read, and nothing describing the pipe between the send and the delivery.
//!
//! RULE: a pipe a stack declares polls the Amazon SQS source its declaration named, admits
//! exactly the records its declared `SourceParameters.FilterCriteria` match, invokes the
//! declared Lambda target with them and consumes every record it polled — and none of that
//! depends on the LANGUAGE the declaration is written in, on how it spells the pattern, or on
//! how the consumer downstream of the target reads its queue.
//!
//! `crate::cloudformation_deployed_pipe_filter_lambda_target` spans the clause forms a declared
//! pattern takes for a JSON template read with a no-wait, no-checkout receive;
//! `crate::cfn_declared_pipe_delivery_whatever_the_template_states` spans the template's own
//! language for a declaration with NO `FilterCriteria`. What is new here is the two together: a
//! `FilterCriteria` declared in a YAML body — the pattern a quoted scalar, and the pattern
//! composed by `!Sub` out of a stack parameter, beside the short-form intrinsics and the block
//! scalar such a body is written with — read by a long-polling consumer that takes each message
//! off the queue.
//!
//! Five crates have to agree for the rule to hold — CloudFormation provisions the queues, the
//! roles, the function and the pipe; EventBridge Pipes runs the pipe; Amazon SQS holds the
//! source and the result queue; Lambda runs the target's deployment package; IAM answers for
//! both execution roles — so the suite lives here rather than in any one of them.
//!
//! Nothing in this suite invokes the function: the only data-plane calls a row makes are the
//! `SendMessage`s that put the records on the source queue and the `ReceiveMessage`s and
//! `DeleteMessage`s of the collection. Every body read back off the result queue was sent by
//! the handler's own `boto3` call out of the batch it was handed, so a stack whose pipe reports
//! healthy and delivers nothing leaves that queue empty and the row fails.
//!
//! The member names are the model's own
//! (`smithy_query(query="shape", shape="PipeSourceParameters,FilterCriteria,Filter")`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The Region every row deploys in.
const REGION: &str = "us-east-1";

/// The terminal `StackStatus` a deployment that succeeded settles to.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The capabilities a template declaring IAM resources is deployed with
/// (`CreateStackInput$Capabilities`), both of the two a client naming IAM resources passes.
const CAPABILITIES: [&str; 2] = ["CAPABILITY_IAM", "CAPABILITY_NAMED_IAM"];

/// The `PipeState` a pipe whose `DesiredState` the declaration leaves out comes to rest in.
const RUNNING: &str = "RUNNING";

/// The runtime and handler every row's function declares. The handler names its module's
/// `handler` attribute, which is a spelling the declaration is free to choose.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// How long one invocation of the handler may run, as the function's own `Timeout`: generous,
/// because what is under test is the delivery and not how fast an interpreter gets through a
/// handler.
const FUNCTION_TIMEOUT: u64 = 30;

/// How long a row waits for work nothing asked for — the stack settling, the pipe resting, a
/// batch polled, the target invoked, the handler's own send landing — before it fails.
///
/// Every step of the chain is owed by the CLOCK, so each wait is on the CONDITION, looked for
/// again until it holds; this bound is generous slack whose only job is that the wait
/// TERMINATES. Nothing below asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);

/// How many further collection rounds a row watches for a delivery the filter must have
/// DROPPED, after everything the rule owes has arrived, and how long each of those rounds waits.
/// A pipe that was going to deliver the dropped record would have: each round is many times the
/// poller's own interval.
const QUIET_ROUNDS: usize = 3;
const QUIET_WAIT: i64 = 1;

/// How often a stack or a pipe is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The logical ids every row's template declares, and the outputs it publishes.
const SOURCE: &str = "SourceQueue";
const RESULT: &str = "ResultQueue";
const FUNCTION_ROLE: &str = "LambdaExecRole";
const FORWARDER: &str = "ForwarderFunction";
const PIPE_ROLE: &str = "PipeRole";
const PIPE: &str = "Pipe";
const SOURCE_URL_OUTPUT: &str = "SourceQueueUrl";
const RESULT_URL_OUTPUT: &str = "ResultQueueUrl";
const PIPE_NAME_OUTPUT: &str = "PipeName";

/// The parameter a row whose pattern is COMPOSED declares, and the placeholder its `!Sub` fills.
const FILTER_PARAMETER: &str = "FilterValue";

/// The environment variable the handler reads the result queue's url from. The emulator reads
/// none of it: it is the handler's own, passed to it by the declaration.
const RESULT_QUEUE_VARIABLE: &str = "RESULT_QUEUE_URL";

/// The calls an Amazon SQS source's stage makes on the source, which the pipe's execution role
/// has to admit for the pipe to poll at all. Source: AWS's documented required permissions for
/// an Amazon SQS pipe source.
const SOURCE_READS: [&str; 3] = [
    "sqs:ReceiveMessage",
    "sqs:DeleteMessage",
    "sqs:GetQueueAttributes",
];

/// The call the target stage of a Lambda function target makes.
const INVOKE: &str = "lambda:InvokeFunction";

/// The call the handler's own `boto3` makes, and the log calls a function's execution role
/// ordinarily carries beside it.
const SEND: &str = "sqs:SendMessage";
const LOG_WRITES: [&str; 3] = [
    "logs:CreateLogGroup",
    "logs:CreateLogStream",
    "logs:PutLogEvents",
];

/// The attributes that together say how many records the source still HOLDS: the ones waiting on
/// it plus the ones a consumer has taken and not deleted.
const HELD_ATTRIBUTES: [&str; 2] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
];

/// The handler every row deploys inline: it forwards the body of every record of the batch it
/// was handed to the result queue the declaration named it through its environment, as one
/// message each, through the AWS SDK its runtime supplies — and refuses a payload that is not
/// the JSON array a pipe hands a function target.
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

/// The whole emulator as it is ASSEMBLED, on one engine (`aws_emulator_router::build_router`):
/// the pipe's own calls and the handler's SDK call are dispatched back into this same router, so
/// the queue this suite reads is the queue that run wrote.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One CloudFormation call over its awsQuery wire, as its status and its body verbatim.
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

/// One Amazon SQS call (`awsJson1_0`), as its status and parsed body.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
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
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `DescribePipe` over EventBridge Pipes' own `restJson1` wire, on the URI that operation's
/// `@http` binding declares (`GET /v1/pipes/{Name}`).
async fn describe_pipe(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/v1/pipes/{name}"))
        .header("host", format!("pipes.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("pipes"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The stack as it reads once its operation has reached a TERMINAL status, polled rather than
/// slept for: the function's and the pipe's own creations hold the deployment open, so how many
/// spans it takes is the deployment's to decide and not this suite's to assume.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks answered {status} {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack {stack:?} never reached a terminal status, last {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The pipe as EventBridge Pipes reports it once it has come to rest, answering its
/// `CurrentState` and `StateReason`.
async fn resting_pipe(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = describe_pipe(router, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe {name:?} answered {status} {described}"
        );
        let state = described["CurrentState"].as_str().unwrap_or_default();
        let reason = described["StateReason"].as_str().unwrap_or_default();
        if state == RUNNING || Instant::now() >= deadline {
            return (state.to_string(), reason.to_string());
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Send `body` to the queue at `url`.
async fn send(router: &MultiServiceRouter, case: &str, url: &str, body: &str) {
    let (status, answered) = sqs(
        router,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage answered {status} {answered}"
    );
}

/// ONE collection round the way a client writes one: a long poll of up to ten messages that
/// waits `wait` seconds for them, with every message it hands back DELETED by its receipt handle
/// before the round returns, so the next round reads only what arrived after it.
async fn collect_round(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait: i64,
) -> Vec<String> {
    let (status, answered) = sqs(
        router,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {answered}"
    );
    let mut bodies = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        bodies.push(message["Body"].as_str().unwrap_or_default().to_string());
        let receipt = message["ReceiptHandle"].as_str().unwrap_or_default();
        let (status, deleted) = sqs(
            router,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteMessage answered {status} {deleted}"
        );
    }
    bodies
}

/// Every body collected at `url` until each of `wanted` has been seen, or the budget lapses —
/// each round a long poll that takes what it read off the queue ([`collect_round`]).
async fn collected_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait: i64,
    wanted: &[String],
) -> BTreeSet<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    loop {
        seen.extend(collect_round(router, case, url, wait).await);
        if wanted.iter().all(|body| seen.contains(body)) || Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every body collected over [`QUIET_ROUNDS`] further rounds, for the assertion that nothing
/// more arrives.
async fn collected_while_quiet(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> BTreeSet<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for _ in 0..QUIET_ROUNDS {
        seen.extend(collect_round(router, case, url, QUIET_WAIT).await);
    }
    seen
}

/// How many records the queue at `url` still HOLDS ([`HELD_ATTRIBUTES`]).
async fn held(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let (status, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": HELD_ATTRIBUTES }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {answered}"
    );
    HELD_ATTRIBUTES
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

/// Wait until the queue at `url` holds `want` records, answering what it held last.
async fn wait_for_held(router: &MultiServiceRouter, case: &str, url: &str, want: i64) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let counted = held(router, case, url).await;
        if counted == want || Instant::now() >= deadline {
            return counted;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The LANGUAGE a row's declaration is written in, and how it spells its pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// A JSON body with the pattern text standing in it verbatim.
    Json,
    /// A YAML body with the short-form intrinsics and the block scalar such a body is written
    /// with, the pattern a quoted scalar.
    Yaml,
    /// The same YAML body, with the pattern COMPOSED by `!Sub` out of a stack parameter naming
    /// the one value the pattern turns on.
    YamlSubstituted,
}

/// One row: how the declaration is spelled, how the collection long-polls, the filter the
/// declaration carries, the records sent to the source, and which of them the filter admits.
struct Row {
    case: &'static str,
    /// The prefix the stack of this row carries, so two rows never share a resource.
    prefix: &'static str,
    /// How the declaration is written ([`Spelling`]).
    spelling: Spelling,
    /// `ReceiveMessageRequest$WaitTimeSeconds` every collection round of this row polls with.
    wait: i64,
    /// `SourceParameters.FilterCriteria`'s pattern, the JSON text `Filter$Pattern` carries, or
    /// empty for a declaration that states no `FilterCriteria` at all.
    pattern: &'static str,
    /// The value a composed pattern turns on, which is the one part of it deployment states.
    composed_on: &'static str,
    /// `SourceParameters.SqsQueueParameters.BatchSize`.
    batch_size: i64,
    /// The bodies sent to the source, each paired with whether the filter ADMITS it.
    records: &'static [(&'static str, bool)],
}

impl Row {
    fn stack(&self) -> String {
        format!("{}-stack", self.prefix)
    }

    /// The bodies the target must be handed, in no particular order.
    fn admitted(&self) -> Vec<String> {
        self.records
            .iter()
            .filter(|(_, admitted)| *admitted)
            .map(|(body, _)| (*body).to_string())
            .collect()
    }

    /// The bodies the filter must DROP.
    fn dropped(&self) -> Vec<String> {
        self.records
            .iter()
            .filter(|(_, admitted)| !*admitted)
            .map(|(body, _)| (*body).to_string())
            .collect()
    }

    /// The `(ParameterKey, ParameterValue)` pairs this row's deployment is made with: the one
    /// value a composed pattern turns on, and nothing for a pattern the body states itself.
    fn parameters(&self) -> Vec<(String, String)> {
        match self.spelling {
            Spelling::YamlSubstituted => {
                vec![(FILTER_PARAMETER.to_string(), self.composed_on.to_string())]
            }
            _ => Vec::new(),
        }
    }

    /// The one template this row deploys, in the language its spelling names: the source and
    /// result queues, a role for the forwarder and a role for the pipe, the forwarder itself,
    /// and the pipe wiring the source to it under this row's filter. No resource states a NAME:
    /// every physical id is the one the deployment decides.
    fn template(&self) -> String {
        match self.spelling {
            Spelling::Json => self.json_template(),
            Spelling::Yaml | Spelling::YamlSubstituted => self.yaml_template(),
        }
    }

    /// The JSON spelling.
    fn json_template(&self) -> String {
        let mut source_parameters = json!({
            "SqsQueueParameters": { "BatchSize": self.batch_size },
        });
        if !self.pattern.is_empty() {
            source_parameters["FilterCriteria"] =
                json!({ "Filters": [{ "Pattern": self.pattern }] });
        }
        json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": {
                SOURCE: { "Type": "AWS::SQS::Queue" },
                RESULT: { "Type": "AWS::SQS::Queue" },
                FUNCTION_ROLE: {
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
                                        "Action": [SEND],
                                        "Resource": { "Fn::GetAtt": [RESULT, "Arn"] },
                                    },
                                    {
                                        "Effect": "Allow",
                                        "Action": LOG_WRITES,
                                        "Resource": "*",
                                    },
                                ],
                            },
                        }],
                    },
                },
                FORWARDER: {
                    "Type": "AWS::Lambda::Function",
                    "Properties": {
                        "Runtime": RUNTIME,
                        "Handler": HANDLER,
                        "Timeout": FUNCTION_TIMEOUT,
                        "Role": { "Fn::GetAtt": [FUNCTION_ROLE, "Arn"] },
                        "Environment": {
                            "Variables": { RESULT_QUEUE_VARIABLE: { "Ref": RESULT } },
                        },
                        "Code": { "ZipFile": FORWARDING_HANDLER },
                    },
                },
                PIPE_ROLE: {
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
                                        "Action": SOURCE_READS,
                                        "Resource": { "Fn::GetAtt": [SOURCE, "Arn"] },
                                    },
                                    {
                                        "Effect": "Allow",
                                        "Action": [INVOKE],
                                        "Resource": { "Fn::GetAtt": [FORWARDER, "Arn"] },
                                    },
                                ],
                            },
                        }],
                    },
                },
                PIPE: {
                    "Type": "AWS::Pipes::Pipe",
                    "Properties": {
                        "Source": { "Fn::GetAtt": [SOURCE, "Arn"] },
                        "SourceParameters": source_parameters,
                        "Target": { "Fn::GetAtt": [FORWARDER, "Arn"] },
                        "TargetParameters": {
                            "LambdaFunctionParameters": {
                                "InvocationType": "REQUEST_RESPONSE",
                            },
                        },
                        "RoleArn": { "Fn::GetAtt": [PIPE_ROLE, "Arn"] },
                    },
                },
            },
            "Outputs": {
                SOURCE_URL_OUTPUT: { "Value": { "Ref": SOURCE } },
                RESULT_URL_OUTPUT: { "Value": { "Ref": RESULT } },
                PIPE_NAME_OUTPUT: { "Value": { "Ref": PIPE } },
            },
        })
        .to_string()
    }

    /// The YAML spelling of the same declaration, written the way a client writes one: the
    /// short-form intrinsics (`!Ref`, `!GetAtt`, `!Sub`) and the handler as a `|` block scalar.
    fn yaml_template(&self) -> String {
        let parameters = if self.spelling == Spelling::YamlSubstituted {
            format!("Parameters:\n  {FILTER_PARAMETER}:\n    Type: String\n")
        } else {
            String::new()
        };
        // The pattern as the declaration states it: a quoted scalar, or the `!Sub` that composes
        // it from the parameter the deployment states, with the value it turns on put back in as
        // the placeholder.
        let pattern = match self.spelling {
            Spelling::YamlSubstituted => format!(
                "!Sub '{}'",
                self.pattern
                    .replace(self.composed_on, &format!("${{{FILTER_PARAMETER}}}"))
            ),
            _ => format!("'{}'", self.pattern),
        };
        let filter = if self.pattern.is_empty() {
            String::new()
        } else {
            format!(
                "        FilterCriteria:\n          Filters:\n            - Pattern: {pattern}\n"
            )
        };
        let handler = indented(FORWARDING_HANDLER, 10);
        let batch_size = self.batch_size;
        format!(
            "AWSTemplateFormatVersion: '2010-09-09'\n\
             {parameters}\
             Resources:\n\
             \x20 {SOURCE}:\n\
             \x20   Type: AWS::SQS::Queue\n\
             \x20 {RESULT}:\n\
             \x20   Type: AWS::SQS::Queue\n\
             \x20 {FUNCTION_ROLE}:\n\
             \x20   Type: AWS::IAM::Role\n\
             \x20   Properties:\n\
             \x20     AssumeRolePolicyDocument:\n\
             \x20       Version: '2012-10-17'\n\
             \x20       Statement:\n\
             \x20         - Effect: Allow\n\
             \x20           Principal:\n\
             \x20             Service: lambda.amazonaws.com\n\
             \x20           Action: sts:AssumeRole\n\
             \x20     Policies:\n\
             \x20       - PolicyName: forward-each-record\n\
             \x20         PolicyDocument:\n\
             \x20           Version: '2012-10-17'\n\
             \x20           Statement:\n\
             \x20             - Effect: Allow\n\
             \x20               Action:\n\
             \x20                 - {SEND}\n\
             \x20               Resource: !GetAtt {RESULT}.Arn\n\
             \x20             - Effect: Allow\n\
             \x20               Action:\n\
             \x20                 - {log_group}\n\
             \x20                 - {log_stream}\n\
             \x20                 - {log_put}\n\
             \x20               Resource: '*'\n\
             \x20 {FORWARDER}:\n\
             \x20   Type: AWS::Lambda::Function\n\
             \x20   Properties:\n\
             \x20     Runtime: {RUNTIME}\n\
             \x20     Handler: {HANDLER}\n\
             \x20     Timeout: {FUNCTION_TIMEOUT}\n\
             \x20     Role: !GetAtt {FUNCTION_ROLE}.Arn\n\
             \x20     Environment:\n\
             \x20       Variables:\n\
             \x20         {RESULT_QUEUE_VARIABLE}: !Ref {RESULT}\n\
             \x20     Code:\n\
             \x20       ZipFile: |\n\
             {handler}\
             \x20 {PIPE_ROLE}:\n\
             \x20   Type: AWS::IAM::Role\n\
             \x20   Properties:\n\
             \x20     AssumeRolePolicyDocument:\n\
             \x20       Version: '2012-10-17'\n\
             \x20       Statement:\n\
             \x20         - Effect: Allow\n\
             \x20           Principal:\n\
             \x20             Service: pipes.amazonaws.com\n\
             \x20           Action: sts:AssumeRole\n\
             \x20     Policies:\n\
             \x20       - PolicyName: move-records\n\
             \x20         PolicyDocument:\n\
             \x20           Version: '2012-10-17'\n\
             \x20           Statement:\n\
             \x20             - Effect: Allow\n\
             \x20               Action:\n\
             \x20                 - {receive}\n\
             \x20                 - {delete}\n\
             \x20                 - {attributes}\n\
             \x20               Resource: !GetAtt {SOURCE}.Arn\n\
             \x20             - Effect: Allow\n\
             \x20               Action:\n\
             \x20                 - {INVOKE}\n\
             \x20               Resource: !GetAtt {FORWARDER}.Arn\n\
             \x20 {PIPE}:\n\
             \x20   Type: AWS::Pipes::Pipe\n\
             \x20   Properties:\n\
             \x20     Source: !GetAtt {SOURCE}.Arn\n\
             \x20     SourceParameters:\n\
             \x20       SqsQueueParameters:\n\
             \x20         BatchSize: {batch_size}\n\
             {filter}\
             \x20     Target: !GetAtt {FORWARDER}.Arn\n\
             \x20     TargetParameters:\n\
             \x20       LambdaFunctionParameters:\n\
             \x20         InvocationType: REQUEST_RESPONSE\n\
             \x20     RoleArn: !GetAtt {PIPE_ROLE}.Arn\n\
             Outputs:\n\
             \x20 {SOURCE_URL_OUTPUT}:\n\
             \x20   Value: !Ref {SOURCE}\n\
             \x20 {RESULT_URL_OUTPUT}:\n\
             \x20   Value: !Ref {RESULT}\n\
             \x20 {PIPE_NAME_OUTPUT}:\n\
             \x20   Value: !Ref {PIPE}\n",
            log_group = LOG_WRITES[0],
            log_stream = LOG_WRITES[1],
            log_put = LOG_WRITES[2],
            receive = SOURCE_READS[0],
            delete = SOURCE_READS[1],
            attributes = SOURCE_READS[2],
        )
    }
}

/// `text` with every line indented by `spaces`, which is what a `|` block scalar takes.
fn indented(text: &str, spaces: usize) -> String {
    let padding = " ".repeat(spaces);
    text.lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("{padding}{line}\n")
            }
        })
        .collect()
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

/// The table. Its columns span the LANGUAGE the declaration is written in and how it spells its
/// pattern ([`Spelling`]), the `WaitTimeSeconds` the collection long-polls with (the ordinary
/// five, one second, and none at all), the `BatchSize` the records are polled under, and the
/// share of the records the filter admits (one of two, two of three, every one).
const ROWS: &[Row] = &[
    Row {
        case: "a JSON declaration, a five-second long poll, one of two records admitted",
        prefix: "polled-pipe-json",
        spelling: Spelling::Json,
        wait: 5,
        pattern: r#"{"body":{"type":["keep"]}}"#,
        composed_on: "keep",
        batch_size: 1,
        records: &[
            (
                r#"{"type": "drop", "marker": "polled-pipe-json-drop"}"#,
                false,
            ),
            (
                r#"{"type": "keep", "marker": "polled-pipe-json-keep"}"#,
                true,
            ),
        ],
    },
    Row {
        case: "a YAML declaration with a quoted pattern, a one-second long poll, two of three \
               records admitted",
        prefix: "polled-pipe-yaml",
        spelling: Spelling::Yaml,
        wait: 1,
        pattern: r#"{"body":{"type":[{"prefix":"keep"}]}}"#,
        composed_on: "keep",
        batch_size: 10,
        records: &[
            (
                r#"{"type": "keep-one", "marker": "polled-pipe-yaml-a"}"#,
                true,
            ),
            (
                r#"{"type": "keep-two", "marker": "polled-pipe-yaml-b"}"#,
                true,
            ),
            (
                r#"{"type": "drop", "marker": "polled-pipe-yaml-c"}"#,
                false,
            ),
        ],
    },
    Row {
        case: "a YAML declaration whose pattern !Sub composes from a parameter, no wait at all, \
               one of two records admitted",
        prefix: "polled-pipe-sub",
        spelling: Spelling::YamlSubstituted,
        wait: 0,
        pattern: r#"{"body":{"type":["admitted"]}}"#,
        composed_on: "admitted",
        batch_size: 2,
        records: &[
            (
                r#"{"type": "admitted", "marker": "polled-pipe-sub-a"}"#,
                true,
            ),
            (
                r#"{"type": "refused", "marker": "polled-pipe-sub-b"}"#,
                false,
            ),
        ],
    },
    Row {
        case: "a YAML declaration with no FilterCriteria at all, every record admitted",
        prefix: "polled-pipe-open",
        spelling: Spelling::Yaml,
        wait: 1,
        pattern: "",
        composed_on: "",
        batch_size: 1,
        records: &[
            (
                r#"{"type": "keep", "marker": "polled-pipe-open-a"}"#,
                true,
            ),
            ("a body that spells no document", true),
        ],
    },
];

/// RULE, every row: the stack creates the pipe, EventBridge Pipes reports it `RUNNING`, every
/// record the declared `FilterCriteria` admit reaches the Lambda target — observed by a
/// long-polling consumer that DELETES what it reads off the result queue and describes nothing
/// in between — no record the filter drops ever does, and the source is drained of all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_pipes_delivery_reaches_a_long_polling_consumer() {
    // ONE emulator for every row, so a row that observes a delivery and a row's quiet window are
    // read in the same account.
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let stack = row.stack();
        let template = row.template();
        let mut members: Vec<(String, String)> = vec![
            ("StackName".to_string(), stack.clone()),
            ("TemplateBody".to_string(), template),
            (
                "Capabilities.member.1".to_string(),
                CAPABILITIES[0].to_string(),
            ),
            (
                "Capabilities.member.2".to_string(),
                CAPABILITIES[1].to_string(),
            ),
        ];
        for (index, (key, value)) in row.parameters().iter().enumerate() {
            let position = index + 1;
            members.push((
                format!("Parameters.member.{position}.ParameterKey"),
                key.clone(),
            ));
            members.push((
                format!("Parameters.member.{position}.ParameterValue"),
                value.clone(),
            ));
        }
        let borrowed: Vec<(&str, &str)> = members
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let (status, created) = cloudformation(&router, "CreateStack", &borrowed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack answered {status} {created}"
        );

        let described = settled_stack(&router, case, &stack).await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, CREATE_COMPLETE,
            "case {case:?}: the stack must deploy the queues, the roles, the function and the \
             pipe, got {reported:?} with {described}"
        );

        // The identifiers this row drives the deployment by are the ones the STACK publishes.
        let outputs = outputs_of(&described);
        let published = |name: &str| {
            outputs.get(name).cloned().unwrap_or_else(|| {
                panic!("case {case:?}: the stack must publish {name}, got {described}")
            })
        };
        let source_url = published(SOURCE_URL_OUTPUT);
        let result_url = published(RESULT_URL_OUTPUT);
        let pipe_name = published(PIPE_NAME_OUTPUT);

        // The pipe the stack says it created is the live pipe EventBridge Pipes holds, resting in
        // the state the declaration left to its default.
        let (state, reason) = resting_pipe(&router, case, &pipe_name).await;
        assert_eq!(
            state, RUNNING,
            "case {case:?}: the declared pipe must rest in {RUNNING}, got {state:?} with reason \
             {reason:?}"
        );

        for (body, _) in row.records {
            send(&router, case, &source_url, body).await;
        }

        // Every admitted record reaches the function target: the body read back here is one the
        // handler forwarded out of the batch it was handed.
        let wanted = row.admitted();
        let seen = collected_until(&router, case, &result_url, row.wait, &wanted).await;
        for body in &wanted {
            assert!(
                seen.contains(body),
                "case {case:?}: the record {body:?} is admitted by {:?}, so the pipe must hand it \
                 to the function target, which forwarded {seen:?}",
                row.pattern
            );
        }

        // ...and nothing the filter drops ever does, over a window in which a delivery that was
        // going to happen would have.
        let later = collected_while_quiet(&router, case, &result_url).await;
        for body in row.dropped() {
            assert!(
                !seen.contains(&body) && !later.contains(&body),
                "case {case:?}: the record {body:?} is dropped by {:?}, so nothing of it may \
                 reach the function target, which forwarded {seen:?} then {later:?}",
                row.pattern
            );
        }

        // Every record the pipe polled — admitted or dropped — was consumed from the source.
        let still_held = wait_for_held(&router, case, &source_url, 0).await;
        assert_eq!(
            still_held, 0,
            "case {case:?}: the source must be drained of every record the pipe polled, it still \
             holds {still_held}"
        );
    }
}

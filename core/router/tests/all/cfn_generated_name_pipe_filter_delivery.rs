// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation-deployed `AWS::Pipes::Pipe` delivers when the DECLARATION NAMES
//! NOTHING — the queues, the function and the pipe itself are left for CloudFormation to name.
//!
//! RULE: a pipe a stack declares is a live pipe whatever the declaration leaves CloudFormation
//! to name — the physical id a template does not state is CloudFormation's to compute, and
//! every identifier the chain is wired by (the source and target ARNs the pipe's role is
//! granted on, the queue urls the stack publishes, the pipe's own name) is that same physical
//! id — so once the stack reports the pipe created it polls its Amazon SQS source with no
//! client action, admits exactly the records its declared `SourceParameters.FilterCriteria`
//! match, invokes the declared Lambda target with them, and consumes every record it polled.
//!
//! [`crate::cloudformation_deployed_pipe_filter_lambda_target`] spans the filter clause forms
//! and the batch sizes with a declaration that NAMES every resource it declares.  What is new
//! here is the axis that declaration fixes: which of the resources the template names at all.
//! A template that states no `QueueName`, no `FunctionName` and no pipe `Name` is the ordinary
//! one — a deploying client that wants no name collision between two deployments writes
//! exactly that — and it leaves every identifier the wiring depends on to the naming rules
//! rather than to the template.
//!
//! The rows also span how the record's body is SPELLED (an SDK's own JSON spacing beside the
//! compact form) and whether the declaration states `DesiredState` at all, because a pipe whose
//! declaration omits it is still a pipe its source is polled for.
//!
//! Nothing here invokes the function: the only data-plane calls a row makes are the
//! `SendMessage`s that put the records on the source queue and the `ReceiveMessage`s that read
//! the result queue, so a chain that reports healthy and moves nothing leaves that queue empty
//! and the row fails.
//!
//! The member names are the model's own
//! (`smithy_query(query="shape", shape="PipeSourceParameters,FilterCriteria,Filter,PipeTargetParameters,PipeTargetLambdaFunctionParameters")`).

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

/// The capability a template declaring IAM resources has to be deployed with
/// (`CreateStackInput$Capabilities`).
const IAM_CAPABILITY: &str = "CAPABILITY_IAM";

/// The `PipeState` a pipe whose `DesiredState` is `RUNNING` — stated or defaulted — comes to
/// rest in.
const RUNNING: &str = "RUNNING";

/// The runtime and handler every row's function declares.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.lambda_handler";

/// How long one invocation of the handler may run, as the function's own `Timeout`: generous,
/// because what is under test is the delivery and not how fast an interpreter gets through a
/// handler.
const FUNCTION_TIMEOUT: u64 = 60;

/// How long a row waits for work nothing asked for — the stack settling, the pipe resting, a
/// batch polled, the target invoked, the handler's own send landing — before it fails.
///
/// Every step of the chain is owed by the CLOCK, so each wait is on the CONDITION, looked for
/// again until it holds; this bound is generous slack whose only job is that the wait
/// TERMINATES. Nothing below asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(120);

/// How long a row watches for a delivery the filter must have DROPPED, after everything the
/// rule owes has arrived. A pipe that was going to deliver the dropped record would have: it is
/// many times the poller's own interval.
const QUIET: Duration = Duration::from_secs(3);

/// How often a queue, a stack or a pipe is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The logical ids every row's template declares, and the outputs it publishes.
const SOURCE: &str = "PipeSource";
const RESULT: &str = "PipeResult";
const FUNCTION_ROLE: &str = "ForwarderRole";
const FORWARDER: &str = "Forwarder";
const PIPE_ROLE: &str = "PipeRole";
const PIPE: &str = "ThePipe";
const SOURCE_URL_OUTPUT: &str = "SourceUrl";
const RESULT_URL_OUTPUT: &str = "ResultUrl";
const PIPE_NAME_OUTPUT: &str = "PipeName";

/// The environment variable the handler reads the result queue's url from. The emulator reads
/// none of it: it is the handler's own, passed to it by the declaration.
const RESULT_QUEUE_VARIABLE: &str = "RESULT_QUEUE";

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

/// The call the handler's own SDK makes.
const SEND: &str = "sqs:SendMessage";

/// The attributes that together say how many records the source still HOLDS: the ones waiting
/// on it plus the ones a consumer has taken and not deleted.
const HELD_ATTRIBUTES: [&str; 2] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
];

/// The handler every row deploys inline: it forwards the body of every record of the batch it
/// was handed to the result queue the declaration named it through its environment, as one
/// message each, through the AWS SDK its runtime supplies — and refuses a payload that is not
/// the JSON array a pipe hands a function target.
const FORWARDING_HANDLER: &str = r#"
import os

import boto3

RESULT_QUEUE = os.environ["RESULT_QUEUE"]
CLIENT = boto3.client("sqs")


def lambda_handler(event, context):
    if not isinstance(event, list):
        raise ValueError("a batch is handed over as a list, got " + type(event).__name__)
    for record in event:
        CLIENT.send_message(QueueUrl=RESULT_QUEUE, MessageBody=record["body"])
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

/// Send `body` to the queue at `url`. A url the stack published that names no queue is the
/// refusal this asserts away, because every identifier below it is the same physical id.
async fn send(router: &MultiServiceRouter, case: &str, url: &str, body: &str) {
    let (status, answered) = sqs(
        router,
        "SendMessage",
        &json!({ "QueueUrl": url, "MessageBody": body }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage to the published url {url:?} answered {status} {answered}"
    );
}

/// One `ReceiveMessage` of up to ten messages at `url`, as bodies, left on the queue:
/// `VisibilityTimeout: 0` takes no checkout, so a later look sees them again and nothing this
/// suite reads is hidden from the next assertion.
async fn receive_now(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, answered) = sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "VisibilityTimeout": 0 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {answered}"
    );
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Every body seen at `url` until each of `wanted` has been seen among them, or the budget
/// lapses.
async fn collected_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: &[String],
) -> BTreeSet<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    loop {
        seen.extend(receive_now(router, case, url).await);
        if wanted.iter().all(|body| seen.contains(body)) || Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every body seen at `url` over the whole of [`QUIET`], for the assertion that nothing more
/// arrives.
async fn collected_while_quiet(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> BTreeSet<String> {
    let until = Instant::now() + QUIET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while Instant::now() < until {
        seen.extend(receive_now(router, case, url).await);
        tokio::time::sleep(LOOK_AGAIN).await;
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

/// WHICH of the resources a row's declaration names itself. Every name it does not state is
/// CloudFormation's to compute, and the identifiers the chain is wired by are that computed
/// name — the queue urls the stack publishes, the ARNs the pipe's role is granted on, the
/// pipe's own name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// The declaration states every name: `QueueName`, `FunctionName` and the pipe's `Name`.
    Everything,
    /// It states none of them.
    Nothing,
    /// It states the function's and the pipe's names, leaving the queues' to be computed.
    QueuesComputed,
    /// It states the queues' and the function's names, leaving the pipe's to be computed.
    PipeComputed,
}

impl Naming {
    fn names_queues(self) -> bool {
        matches!(self, Self::Everything | Self::PipeComputed)
    }

    fn names_function(self) -> bool {
        !matches!(self, Self::Nothing)
    }

    fn names_pipe(self) -> bool {
        matches!(self, Self::Everything | Self::QueuesComputed)
    }
}

/// One row: which names the declaration states, whether `DesiredState` is stated at all, and
/// the records sent to the source beside whether the filter admits each.
struct Row {
    case: &'static str,
    /// The prefix every name this row's template states carries, and the stack's own name, so
    /// two rows never share a resource.
    prefix: &'static str,
    naming: Naming,
    /// `SourceParameters.FilterCriteria`'s one pattern, the JSON text `Filter$Pattern` carries.
    pattern: &'static str,
    /// Whether the declaration states `DesiredState` ([`RUNNING`]) or leaves the member out.
    states_desired_state: bool,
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

    /// The one template this row deploys: the source and result queues, a role for the
    /// forwarder and a role for the pipe, the forwarder itself, and the pipe wiring the source
    /// to it under this row's filter — each named only where this row's [`Naming`] says.
    fn template(&self) -> String {
        let mut source = json!({ "Type": "AWS::SQS::Queue" });
        let mut result = json!({ "Type": "AWS::SQS::Queue" });
        if self.naming.names_queues() {
            source["Properties"] = json!({ "QueueName": format!("{}-source", self.prefix) });
            result["Properties"] = json!({ "QueueName": format!("{}-result", self.prefix) });
        }
        let mut function_properties = json!({
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Role": { "Fn::GetAtt": [FUNCTION_ROLE, "Arn"] },
            "Environment": { "Variables": { RESULT_QUEUE_VARIABLE: { "Ref": RESULT } } },
            "Code": { "ZipFile": FORWARDING_HANDLER },
        });
        if self.naming.names_function() {
            function_properties["FunctionName"] = json!(format!("{}-forwarder", self.prefix));
        }
        let mut pipe_properties = json!({
            "Source": { "Fn::GetAtt": [SOURCE, "Arn"] },
            "SourceParameters": {
                "SqsQueueParameters": { "BatchSize": self.batch_size },
                "FilterCriteria": { "Filters": [{ "Pattern": self.pattern }] },
            },
            "Target": { "Fn::GetAtt": [FORWARDER, "Arn"] },
            "TargetParameters": {
                "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
            },
            "RoleArn": { "Fn::GetAtt": [PIPE_ROLE, "Arn"] },
        });
        if self.naming.names_pipe() {
            pipe_properties["Name"] = json!(format!("{}-pipe", self.prefix));
        }
        if self.states_desired_state {
            pipe_properties["DesiredState"] = json!(RUNNING);
        }
        json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": {
                SOURCE: source,
                RESULT: result,
                FUNCTION_ROLE: {
                    "Type": "AWS::IAM::Role",
                    "Properties": {
                        "AssumeRolePolicyDocument": trust("lambda.amazonaws.com"),
                        "Policies": [{
                            "PolicyName": "forward-each-record",
                            "PolicyDocument": {
                                "Version": "2012-10-17",
                                "Statement": [{
                                    "Effect": "Allow",
                                    "Action": [SEND],
                                    "Resource": { "Fn::GetAtt": [RESULT, "Arn"] },
                                }],
                            },
                        }],
                    },
                },
                FORWARDER: {
                    "Type": "AWS::Lambda::Function",
                    "Properties": function_properties,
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
                    "Properties": pipe_properties,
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

/// The table. Its columns span WHICH names the declaration states ([`Naming`]), whether it
/// states `DesiredState`, how the record bodies are spelled — an SDK's own JSON spacing beside
/// the compact form — and the `BatchSize` the records are polled under.
const ROWS: &[Row] = &[
    Row {
        case: "a declaration that names nothing, bodies spelled with an SDK's own spacing",
        prefix: "cfn-pipe-unnamed",
        naming: Naming::Nothing,
        pattern: r#"{"body":{"type":["keep"]}}"#,
        states_desired_state: false,
        batch_size: 1,
        records: &[
            (r#"{"type": "drop", "marker": "unnamed-drop"}"#, false),
            (r#"{"type": "keep", "marker": "unnamed-keep"}"#, true),
        ],
    },
    Row {
        case: "a declaration that names every resource it declares",
        prefix: "cfn-pipe-named",
        naming: Naming::Everything,
        pattern: r#"{"body":{"type":["keep"]}}"#,
        states_desired_state: true,
        batch_size: 1,
        records: &[
            (r#"{"type":"drop","marker":"named-drop"}"#, false),
            (r#"{"type":"keep","marker":"named-keep"}"#, true),
        ],
    },
    Row {
        case: "a declaration that leaves the queues' names to be computed",
        prefix: "cfn-pipe-queues-computed",
        naming: Naming::QueuesComputed,
        pattern: r#"{"body":{"type":["keep"]}}"#,
        states_desired_state: true,
        batch_size: 10,
        records: &[
            (r#"{"type":"drop","marker":"queues-drop"}"#, false),
            (r#"{"type": "keep", "marker": "queues-keep"}"#, true),
        ],
    },
    Row {
        case: "a declaration that leaves the pipe's own name to be computed",
        prefix: "cfn-pipe-name-computed",
        naming: Naming::PipeComputed,
        pattern: r#"{"body":{"type":["keep"]}}"#,
        states_desired_state: false,
        batch_size: 2,
        records: &[
            (r#"{"type":"drop","marker":"pipe-drop"}"#, false),
            (r#"{"type": "keep", "marker": "pipe-keep"}"#, true),
        ],
    },
];

/// RULE, every row: the stack deploys, the pipe it declared rests `RUNNING` under whatever name
/// CloudFormation gave it, every record the declared `FilterCriteria` admits reaches the Lambda
/// target (observed as the body the handler forwarded to the result queue), no record it drops
/// ever does, and the source queue is drained of all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_pipe_delivers_under_the_names_cloudformation_computes() {
    // ONE emulator for every row, so a row that observes a delivery and a row's quiet window
    // are read in the same account.
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let stack = row.stack();
        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", &stack),
                ("TemplateBody", &row.template()),
                ("Capabilities.member.1", IAM_CAPABILITY),
            ],
        )
        .await;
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
        assert!(
            !pipe_name.is_empty(),
            "case {case:?}: the stack must publish the pipe's name, got {described}"
        );

        // The pipe the stack says it created is the live pipe EventBridge Pipes holds, resting
        // in the state the declaration asked for — `RUNNING` whether it stated it or not.
        let (state, reason) = resting_pipe(&router, case, &pipe_name).await;
        assert_eq!(
            state, RUNNING,
            "case {case:?}: the declared pipe {pipe_name:?} must rest in {RUNNING}, got \
             {state:?} with reason {reason:?}"
        );

        for (body, _) in row.records {
            send(&router, case, &source_url, body).await;
        }

        // Every admitted record reaches the function target: the body read back here is one the
        // handler forwarded out of the batch it was handed.
        let wanted = row.admitted();
        let seen = collected_until(&router, case, &result_url, &wanted).await;
        for body in &wanted {
            assert!(
                seen.contains(body),
                "case {case:?}: the record {body:?} is admitted by {:?}, so the pipe {pipe_name:?} \
                 must hand it to the function target, which forwarded {seen:?}",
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

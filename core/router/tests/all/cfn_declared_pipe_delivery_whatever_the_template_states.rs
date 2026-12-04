// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation-declared `AWS::Pipes::Pipe` with an Amazon SQS source and a LAMBDA
//! target delivers, whatever the template LEAVES OPEN.
//!
//! RULE: **a pipe a stack declares is a live pipe and runs exactly as one `CreatePipe` made —
//! once the stack reports it created it polls the source its declaration named with no client
//! action at all, invokes the declared function target with the record batch and consumes what
//! it delivered — and none of that depends on how the declaration was SPELLED (a JSON body, or
//! a YAML one with short-form intrinsics and a block-scalar handler), on which of its resources
//! the template NAMED, on the Region it was deployed in, on the `Timeout` it gave the function,
//! or on another pipe of the same account whose own role withholds the call that takes its
//! records.**
//!
//! Five crates have to agree for that to hold — CloudFormation provisions the declared wiring,
//! EventBridge Pipes runs the pipe, IAM holds the role every stage acts as, Lambda runs the
//! function the target stage invokes, and Amazon SQS holds the source and the queue the
//! handler's own SDK call writes to — so the suite lives here rather than in any one of them.
//!
//! What is new here beside its siblings: [`crate::cloudformation_deployed_pipe_delivery`] and
//! [`crate::pipes_sqs_source_lambda_target_delivery`] span what the execution role admits with
//! ONE spelling of one declaration, and [`crate::cfn_generated_name_pipe_filter_delivery`]
//! spans which names a FILTERED declaration states. The axes this suite adds are the ones a
//! deploying client really varies and no suite fixed: the template's own LANGUAGE (a YAML body
//! whose references are `!Ref`/`!GetAtt` and whose handler is a `|` block scalar), the `Timeout`
//! the declaration gives the function, the Region, the form of the handler a client writes, and
//! whether the account holds a SECOND, under-permissioned pipe that is polling and being
//! refused at the same time — which is the account a permission differential is read in.
//!
//! Nothing between the send and the delivery is a call on EventBridge Pipes: the delivering
//! pipe is read only once the marker has arrived, so a pipe that moves records only while a
//! client is describing it fails here. Every wait is on a CONDITION with a generous deadline,
//! and nothing asserts on elapsed time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The terminal `StackStatus` every row's deployment must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The capabilities a template declaring IAM resources — named ones included — is deployed
/// with (`CreateStackInput$Capabilities`).
const IAM_CAPABILITIES: [&str; 2] = ["CAPABILITY_IAM", "CAPABILITY_NAMED_IAM"];

/// The `PipeState` a pipe whose `DesiredState` is `RUNNING` — stated or defaulted — rests in.
const RUNNING: &str = "RUNNING";

/// The startup states a pipe whose role withholds its source's receive may rest in: up and
/// refused at every poll, or never brought up at all.
const TERMINAL_STARTUP_STATES: [&str; 3] = [RUNNING, "START_FAILED", "CREATE_FAILED"];

/// The runtime and handler every row's functions declare.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// How long a row waits for work nothing asked for — the stack settling, a batch polled, the
/// target invoked, the handler's own send landing. Every step is owed by the CLOCK, so each wait
/// is on the CONDITION; this bound is generous slack whose only job is that the wait TERMINATES.
const BUDGET: Duration = Duration::from_secs(120);

/// How long a queue that must stay empty is watched. A delivery that was going to be made would
/// have been: it is many times the poller's own interval and several times its retry backoff.
const QUIET: Duration = Duration::from_secs(3);

/// How often anything is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long one read of a result queue waits for a message to arrive on it: the long poll a
/// client waiting for a delivery issues ("the duration (in seconds) for which the call waits for
/// a message to arrive in the queue before returning", `ReceiveMessageRequest$WaitTimeSeconds`).
const LONG_POLL_SECONDS: i64 = 5;

/// The attributes that apart say whether a queue can still hand a record over: the records
/// waiting for retrieval, and the ones a consumer has taken and not deleted.
const AVAILABLE: &str = "ApproximateNumberOfMessages";
const IN_FLIGHT: &str = "ApproximateNumberOfMessagesNotVisible";

/// The environment variable each handler reads its result queue's url from. The emulator reads
/// none of it: it is the handler's own, passed to it by the declaration.
const RESULT_QUEUE_VARIABLE: &str = "RESULT_QUEUE_URL";

/// The calls an Amazon SQS source's stage makes on the source, which a pipe's execution role
/// has to admit for the pipe to take its records. Source: AWS's documented required permissions
/// for an Amazon SQS pipe source.
const SOURCE_READS: [&str; 3] = [
    "sqs:ReceiveMessage",
    "sqs:DeleteMessage",
    "sqs:GetQueueAttributes",
];

/// The one call on the source an under-permissioned role is left with: a pipe that may LOOK at
/// its source and not take its records comes up and moves nothing.
const ATTRIBUTE_READ: &str = "sqs:GetQueueAttributes";

/// The call the target stage of a Lambda function target makes.
const INVOKE: &str = "lambda:InvokeFunction";

/// The call the handler's own SDK makes.
const SEND: &str = "sqs:SendMessage";

/// A forwarder written the way a deploying client writes one: a module-level client, a
/// defensive reading of the batch a pipe hands a function target, its own logging.
const DEFENSIVE_FORWARDER: &[&str] = &[
    "import json",
    "import logging",
    "import os",
    "",
    "import boto3",
    "",
    "LOG = logging.getLogger()",
    "LOG.setLevel(logging.INFO)",
    "SQS = boto3.client(\"sqs\")",
    "RESULT_QUEUE_URL = os.environ[\"RESULT_QUEUE_URL\"]",
    "",
    "",
    "def handler(event, context):",
    "    records = event if isinstance(event, list) else event.get(\"Records\", [])",
    "    LOG.info(\"got %s records\", len(records))",
    "    for record in records:",
    "        SQS.send_message(QueueUrl=RESULT_QUEUE_URL, MessageBody=record[\"body\"])",
    "    return {\"forwarded\": len(records)}",
];

/// A forwarder that builds its client per invocation, in the Region the runtime names.
const REGIONAL_FORWARDER: &[&str] = &[
    "import os",
    "",
    "import boto3",
    "",
    "",
    "def handler(event, context):",
    "    client = boto3.client(\"sqs\", region_name=os.environ[\"AWS_REGION\"])",
    "    for record in event:",
    "        client.send_message(",
    "            QueueUrl=os.environ[\"RESULT_QUEUE_URL\"], MessageBody=record[\"body\"]",
    "        )",
    "    return {\"count\": len(event)}",
];

/// The handler source as one document, which is what a JSON `ZipFile` carries.
fn handler_source(lines: &[&str]) -> String {
    let mut source = lines.join("\n");
    source.push('\n');
    source
}

/// How a row's declaration is SPELLED.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    /// A JSON template body.
    Json,
    /// A YAML body with short-form intrinsics (`!Ref`, `!GetAtt`) and the handler as a `|` block
    /// scalar — the spelling a client writes by hand.
    Yaml,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The Region the stack is deployed in, which every call of the row is signed for.
    region: &'static str,
    /// The prefix the row's stack, its names and its markers carry, so two rows share nothing.
    prefix: &'static str,
    body: Body,
    /// Whether the declaration states `RoleName` / `QueueName` / `FunctionName`; a name it does
    /// not state is CloudFormation's to compute.
    names_roles: bool,
    names_queues: bool,
    names_functions: bool,
    /// The function's `Timeout`, or `None` for a declaration that states none.
    timeout: Option<i64>,
    /// The handler both of the row's functions deploy.
    forwarder: &'static [&'static str],
    /// Whether the row creates the UNDER-PERMISSIONED pipe through `CreatePipe` BEFORE the
    /// declared pipe's own delivery is observed: that pipe polls and is refused for the whole of
    /// the positive control, which is the account a permission differential is read in.
    under_permissioned_pipe_first: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a JSON body naming nothing, no Timeout, an under-permissioned pipe polling beside it",
        region: "us-east-1",
        prefix: "cfn-pipe-open-json",
        body: Body::Json,
        names_roles: false,
        names_queues: false,
        names_functions: false,
        timeout: None,
        forwarder: DEFENSIVE_FORWARDER,
        under_permissioned_pipe_first: true,
    },
    Row {
        case: "a YAML body with short-form intrinsics and a block-scalar handler, named roles, another Region",
        region: "us-west-2",
        prefix: "cfn-pipe-open-yaml",
        body: Body::Yaml,
        names_roles: true,
        names_queues: false,
        names_functions: false,
        timeout: Some(30),
        forwarder: DEFENSIVE_FORWARDER,
        under_permissioned_pipe_first: false,
    },
    Row {
        case: "a JSON body naming every resource, the smallest Timeout the model allows, a per-invocation regional client",
        region: "us-east-1",
        prefix: "cfn-pipe-open-named",
        body: Body::Json,
        names_roles: true,
        names_queues: true,
        names_functions: true,
        timeout: Some(1),
        forwarder: REGIONAL_FORWARDER,
        under_permissioned_pipe_first: true,
    },
];

impl Row {
    fn stack(&self) -> String {
        format!("{}-stack", self.prefix)
    }

    /// The statements a pipe execution role carries: every call the source stage makes on
    /// `source`, or only the attribute read for the under-permissioned one, plus the target's
    /// invoke.
    fn pipe_statements(&self, source: &str, function: &str, every_source_call: bool) -> Value {
        let actions: Vec<&str> = if every_source_call {
            SOURCE_READS.to_vec()
        } else {
            vec![ATTRIBUTE_READ]
        };
        json!([
            {
                "Effect": "Allow",
                "Action": actions,
                "Resource": { "Fn::GetAtt": [source, "Arn"] },
            },
            {
                "Effect": "Allow",
                "Action": [INVOKE],
                "Resource": { "Fn::GetAtt": [function, "Arn"] },
            },
        ])
    }

    /// The row's template body, in the row's own spelling.
    fn template(&self) -> String {
        match self.body {
            Body::Json => self.json_template(),
            Body::Yaml => self.yaml_template(),
        }
    }

    /// The JSON spelling: the two legs' queues, one role for both functions, a forwarder and a
    /// pipe execution role per leg, and the WELL-PERMISSIONED leg's pipe.
    fn json_template(&self) -> String {
        let queue = |name: String| {
            let mut declared = json!({ "Type": "AWS::SQS::Queue" });
            if self.names_queues {
                declared["Properties"] = json!({ "QueueName": name });
            }
            declared
        };
        let role = |service: &str, suffix: &str, policy: &str, statements: Value| {
            let mut properties = json!({
                "AssumeRolePolicyDocument": trust(service),
                "Policies": [{
                    "PolicyName": policy,
                    "PolicyDocument": { "Version": "2012-10-17", "Statement": statements },
                }],
            });
            if self.names_roles {
                properties["RoleName"] = json!(format!("{}-{suffix}", self.prefix));
            }
            json!({ "Type": "AWS::IAM::Role", "Properties": properties })
        };
        let forwarder = |name: String, result: &str| {
            let mut properties = json!({
                "Runtime": RUNTIME,
                "Handler": HANDLER,
                "Role": { "Fn::GetAtt": ["LambdaExecRole", "Arn"] },
                "Environment": {
                    "Variables": { RESULT_QUEUE_VARIABLE: { "Ref": result } },
                },
                "Code": { "ZipFile": handler_source(self.forwarder) },
            });
            if self.names_functions {
                properties["FunctionName"] = json!(name);
            }
            if let Some(timeout) = self.timeout {
                properties["Timeout"] = json!(timeout);
            }
            json!({ "Type": "AWS::Lambda::Function", "Properties": properties })
        };
        json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": {
                "SourceQueueGood": queue(format!("{}-source-good", self.prefix)),
                "SourceQueueBad": queue(format!("{}-source-bad", self.prefix)),
                "ResultQueueGood": queue(format!("{}-result-good", self.prefix)),
                "ResultQueueBad": queue(format!("{}-result-bad", self.prefix)),
                "LambdaExecRole": role(
                    "lambda.amazonaws.com",
                    "exec",
                    "forward-each-record",
                    json!([
                        {
                            "Effect": "Allow",
                            "Action": SEND,
                            "Resource": [
                                { "Fn::GetAtt": ["ResultQueueGood", "Arn"] },
                                { "Fn::GetAtt": ["ResultQueueBad", "Arn"] },
                            ],
                        },
                        { "Effect": "Allow", "Action": "logs:*", "Resource": "*" },
                    ]),
                ),
                "ForwarderFunctionGood": forwarder(
                    format!("{}-forwarder-good", self.prefix),
                    "ResultQueueGood",
                ),
                "ForwarderFunctionBad": forwarder(
                    format!("{}-forwarder-bad", self.prefix),
                    "ResultQueueBad",
                ),
                "PipeRoleGood": role(
                    "pipes.amazonaws.com",
                    "pipe-good",
                    "move-the-records",
                    self.pipe_statements("SourceQueueGood", "ForwarderFunctionGood", true),
                ),
                "PipeRoleBad": role(
                    "pipes.amazonaws.com",
                    "pipe-bad",
                    "look-only",
                    self.pipe_statements("SourceQueueBad", "ForwarderFunctionBad", false),
                ),
                "PipeGood": {
                    "Type": "AWS::Pipes::Pipe",
                    "Properties": {
                        "RoleArn": { "Fn::GetAtt": ["PipeRoleGood", "Arn"] },
                        "Source": { "Fn::GetAtt": ["SourceQueueGood", "Arn"] },
                        "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
                        "Target": { "Fn::GetAtt": ["ForwarderFunctionGood", "Arn"] },
                        "TargetParameters": {
                            "LambdaFunctionParameters": {
                                "InvocationType": "REQUEST_RESPONSE",
                            },
                        },
                    },
                },
            },
            "Outputs": outputs(),
        })
        .to_string()
    }

    /// The YAML spelling of the same declaration: `!Ref`/`!GetAtt` where the JSON body writes
    /// the intrinsic out, and the handler as a `|` block scalar.
    fn yaml_template(&self) -> String {
        let mut text = String::from("AWSTemplateFormatVersion: '2010-09-09'\nResources:\n");
        for logical in [
            "SourceQueueGood",
            "SourceQueueBad",
            "ResultQueueGood",
            "ResultQueueBad",
        ] {
            text.push_str(&format!("  {logical}:\n    Type: AWS::SQS::Queue\n"));
            if self.names_queues {
                let name = format!("{}-{}", self.prefix, logical.to_lowercase());
                text.push_str("    Properties:\n");
                text.push_str(&format!("      QueueName: {name}\n"));
            }
        }
        text.push_str("  LambdaExecRole:\n    Type: AWS::IAM::Role\n    Properties:\n");
        if self.names_roles {
            text.push_str(&format!("      RoleName: {}-exec\n", self.prefix));
        }
        for line in [
            "      AssumeRolePolicyDocument:",
            "        Version: '2012-10-17'",
            "        Statement:",
            "          - Effect: Allow",
            "            Principal:",
            "              Service: lambda.amazonaws.com",
            "            Action: sts:AssumeRole",
            "      Policies:",
            "        - PolicyName: forward-each-record",
            "          PolicyDocument:",
            "            Version: '2012-10-17'",
            "            Statement:",
            "              - Effect: Allow",
            "                Action: sqs:SendMessage",
            "                Resource:",
            "                  - !GetAtt ResultQueueGood.Arn",
            "                  - !GetAtt ResultQueueBad.Arn",
            "              - Effect: Allow",
            "                Action: 'logs:*'",
            "                Resource: '*'",
        ] {
            text.push_str(line);
            text.push('\n');
        }
        for (logical, result) in [
            ("ForwarderFunctionGood", "ResultQueueGood"),
            ("ForwarderFunctionBad", "ResultQueueBad"),
        ] {
            text.push_str(&format!("  {logical}:\n"));
            text.push_str("    Type: AWS::Lambda::Function\n    Properties:\n");
            text.push_str(&format!("      Runtime: {RUNTIME}\n"));
            text.push_str(&format!("      Handler: {HANDLER}\n"));
            if self.names_functions {
                let name = format!("{}-{}", self.prefix, logical.to_lowercase());
                text.push_str(&format!("      FunctionName: {name}\n"));
            }
            if let Some(timeout) = self.timeout {
                text.push_str(&format!("      Timeout: {timeout}\n"));
            }
            text.push_str("      Role: !GetAtt LambdaExecRole.Arn\n");
            text.push_str("      Environment:\n        Variables:\n");
            text.push_str(&format!("          {RESULT_QUEUE_VARIABLE}: !Ref {result}\n"));
            text.push_str("      Code:\n        ZipFile: |\n");
            for line in self.forwarder {
                if line.is_empty() {
                    text.push('\n');
                } else {
                    text.push_str(&format!("          {line}\n"));
                }
            }
        }
        for (logical, suffix, source, function, every_source_call) in [
            (
                "PipeRoleGood",
                "pipe-good",
                "SourceQueueGood",
                "ForwarderFunctionGood",
                true,
            ),
            (
                "PipeRoleBad",
                "pipe-bad",
                "SourceQueueBad",
                "ForwarderFunctionBad",
                false,
            ),
        ] {
            text.push_str(&format!("  {logical}:\n"));
            text.push_str("    Type: AWS::IAM::Role\n    Properties:\n");
            if self.names_roles {
                text.push_str(&format!("      RoleName: {}-{suffix}\n", self.prefix));
            }
            for line in [
                "      AssumeRolePolicyDocument:",
                "        Version: '2012-10-17'",
                "        Statement:",
                "          - Effect: Allow",
                "            Principal:",
                "              Service: pipes.amazonaws.com",
                "            Action: sts:AssumeRole",
                "      Policies:",
                "        - PolicyName: move-the-records",
                "          PolicyDocument:",
                "            Version: '2012-10-17'",
                "            Statement:",
                "              - Effect: Allow",
                "                Action:",
            ] {
                text.push_str(line);
                text.push('\n');
            }
            let actions: &[&str] = if every_source_call {
                &SOURCE_READS
            } else {
                &[ATTRIBUTE_READ]
            };
            for action in actions {
                text.push_str(&format!("                  - {action}\n"));
            }
            text.push_str(&format!("                Resource: !GetAtt {source}.Arn\n"));
            text.push_str("              - Effect: Allow\n");
            text.push_str(&format!("                Action: {INVOKE}\n"));
            text.push_str(&format!("                Resource: !GetAtt {function}.Arn\n"));
        }
        for line in [
            "  PipeGood:",
            "    Type: AWS::Pipes::Pipe",
            "    Properties:",
            "      RoleArn: !GetAtt PipeRoleGood.Arn",
            "      Source: !GetAtt SourceQueueGood.Arn",
            "      SourceParameters:",
            "        SqsQueueParameters:",
            "          BatchSize: 1",
            "      Target: !GetAtt ForwarderFunctionGood.Arn",
            "      TargetParameters:",
            "        LambdaFunctionParameters:",
            "          InvocationType: REQUEST_RESPONSE",
            "Outputs:",
            "  SourceQueueGoodUrl:",
            "    Value: !Ref SourceQueueGood",
            "  SourceQueueBadUrl:",
            "    Value: !Ref SourceQueueBad",
            "  SourceQueueBadArn:",
            "    Value: !GetAtt SourceQueueBad.Arn",
            "  ResultQueueGoodUrl:",
            "    Value: !Ref ResultQueueGood",
            "  ResultQueueBadUrl:",
            "    Value: !Ref ResultQueueBad",
            "  PipeNameGood:",
            "    Value: !Ref PipeGood",
            "  PipeRoleBadArn:",
            "    Value: !GetAtt PipeRoleBad.Arn",
            "  ForwarderFunctionBadArn:",
            "    Value: !GetAtt ForwarderFunctionBad.Arn",
        ] {
            text.push_str(line);
            text.push('\n');
        }
        text
    }
}

/// What every row's stack publishes: the identifiers the chain is driven by, each the physical
/// id CloudFormation decided.
fn outputs() -> Value {
    json!({
        "SourceQueueGoodUrl": { "Value": { "Ref": "SourceQueueGood" } },
        "SourceQueueBadUrl": { "Value": { "Ref": "SourceQueueBad" } },
        "SourceQueueBadArn": { "Value": { "Fn::GetAtt": ["SourceQueueBad", "Arn"] } },
        "ResultQueueGoodUrl": { "Value": { "Ref": "ResultQueueGood" } },
        "ResultQueueBadUrl": { "Value": { "Ref": "ResultQueueBad" } },
        "PipeNameGood": { "Value": { "Ref": "PipeGood" } },
        "PipeRoleBadArn": { "Value": { "Fn::GetAtt": ["PipeRoleBad", "Arn"] } },
        "ForwarderFunctionBadArn": {
            "Value": { "Fn::GetAtt": ["ForwarderFunctionBad", "Arn"] },
        },
    })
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

/// The whole emulator as it is ASSEMBLED, on one engine (`aws_emulator_router::build_router`):
/// the pipe's own calls and the handler's SDK call are dispatched back into this same router, so
/// the queue a row reads is the queue that run wrote.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` and `region`, which is what
/// routes the request and what each handler reads its Region from.
fn authorization(region: &str, service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One signed call, as its status and the body verbatim.
async fn call(
    router: &MultiServiceRouter,
    region: &str,
    service: &str,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, String) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{service}.{region}.amazonaws.com"))
        .header("authorization", authorization(region, service));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One Amazon SQS call over its `awsJson1_0` wire, as its status and parsed body.
async fn sqs(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let target = format!("AmazonSQS.{operation}");
    let (status, text) = call(
        router,
        region,
        "sqs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &target),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One CloudFormation call over its awsQuery wire, as its status and body verbatim.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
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
    call(
        router,
        region,
        "cloudformation",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await
}

/// Deploy `template` as `stack` with the capabilities its roles need and answer the stack's
/// outputs once its operation has reached a TERMINAL status. A deployment that did not complete
/// is quoted with its own resource events, which is where a provider that refused says so.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    template: &str,
) -> std::collections::BTreeMap<String, String> {
    let (status, created) = cloudformation(
        router,
        region,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", IAM_CAPABILITIES[0]),
            ("Capabilities.member.2", IAM_CAPABILITIES[1]),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    let mut described = String::new();
    let mut reported = String::new();
    while Instant::now() < deadline {
        let (status, body) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks answered {status} {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if !reported.ends_with("_IN_PROGRESS") {
            break;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    if reported != CREATE_COMPLETE {
        let (_, events) =
            cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
        panic!(
            "case {case:?}: expected the stack {stack:?} to reach {CREATE_COMPLETE}, it reports \
             {reported:?} with {described}; its events: {events}"
        );
    }
    outputs_of(&described)
}

/// The value `name` the stack published, or a failure naming what it did publish.
fn published(
    outputs: &std::collections::BTreeMap<String, String>,
    case: &str,
    name: &str,
) -> String {
    outputs.get(name).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected the stack to publish {name:?}, it published {outputs:?}")
    })
}

/// Put one record carrying `marker` on the queue at `url`.
async fn send(router: &MultiServiceRouter, case: &str, region: &str, url: &str, marker: &str) {
    let (status, sent) = sqs(
        router,
        region,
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

/// One LONG POLL of the queue at `url`: the markers it handed over, each message DELETED, as a
/// client collecting a delivery does.
async fn drained_markers(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
) -> Vec<String> {
    let (status, answered) = sqs(
        router,
        region,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage({url:?}) answered {status} {answered}"
    );
    let mut markers = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        let body = message["Body"].as_str().unwrap_or_default();
        if let Some(marker) = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|parsed| parsed["marker"].as_str().map(ToString::to_string))
        {
            markers.push(marker);
        }
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            let (status, deleted) = sqs(
                router,
                region,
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
    markers
}

/// The markers the queue at `url` hands over until `wanted` is among them, or the budget lapses.
async fn collected_until(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
    wanted: &str,
) -> BTreeSet<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    loop {
        seen.extend(drained_markers(router, case, region, url).await);
        if seen.contains(wanted) || Instant::now() >= deadline {
            return seen;
        }
    }
}

/// Every marker the queue at `url` hands over over the whole of [`QUIET`], for the assertion
/// that nothing arrives.
async fn collected_while_quiet(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
) -> BTreeSet<String> {
    let until = Instant::now() + QUIET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while Instant::now() < until {
        seen.extend(drained_markers(router, case, region, url).await);
    }
    seen
}

/// What the queue at `url` reports for `attribute`, or -1 for an answer carrying none.
async fn counted(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
    attribute: &str,
) -> i64 {
    let (status, answered) = sqs(
        router,
        region,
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

/// How many records the queue at `url` still HOLDS: the ones waiting on it plus the ones a
/// consumer has taken and not deleted.
async fn held(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> i64 {
    counted(router, case, region, url, AVAILABLE).await
        + counted(router, case, region, url, IN_FLIGHT).await
}

/// Wait until the queue at `url` holds `want` records, answering what it held last.
async fn wait_for_held(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
    want: i64,
) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let counted = held(router, case, region, url).await;
        if counted == want || Instant::now() >= deadline {
            return counted;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `CurrentState` and `StateReason` the pipe `name` reports now.
async fn pipe_state(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    name: &str,
) -> (String, String) {
    let (status, body) = call(
        router,
        region,
        "pipes",
        "GET",
        &format!("/v1/pipes/{name}"),
        &[("content-type", "application/json")],
        Vec::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePipe({name:?}) answered {status} {body}"
    );
    let described: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (
        described["CurrentState"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        described["StateReason"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Wait until the pipe `name` rests in one of `wanted`, answering what it then reports.
async fn settled_pipe(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    name: &str,
    wanted: &[&str],
) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = pipe_state(router, case, region, name).await;
        if wanted.contains(&reported.0.as_str()) || Instant::now() >= deadline {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Create the UNDER-PERMISSIONED pipe through `CreatePipe` over the resources the same stack
/// declared, and answer the name it was created under.
async fn under_permissioned_pipe(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    prefix: &str,
    outputs: &std::collections::BTreeMap<String, String>,
) -> String {
    let name = format!("{prefix}-bad-pipe");
    let (status, created) = call(
        router,
        region,
        "pipes",
        "POST",
        &format!("/v1/pipes/{name}"),
        &[("content-type", "application/json")],
        json!({
            "RoleArn": published(outputs, case, "PipeRoleBadArn"),
            "Source": published(outputs, case, "SourceQueueBadArn"),
            "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
            "Target": published(outputs, case, "ForwarderFunctionBadArn"),
            "TargetParameters": {
                "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
            },
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePipe({name:?}) answered {status} {created}"
    );
    name
}

/// RULE, every row: the stack deploys, the pipe it declared rests `RUNNING` under whatever name
/// CloudFormation gave it, the record put on its source reaches the declared Lambda target
/// (observed as the marker the handler forwarded to the result queue) and is consumed from that
/// source — whatever the template left open, and while the under-permissioned pipe beside it
/// polls, is refused, forwards nothing and leaves its own record waiting on its source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_pipe_delivers_whatever_its_template_leaves_open() {
    // ONE emulator for every row, so each row's delivery and each row's quiet window are read in
    // the same account — the account a permission differential is read in.
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let region = row.region;
        let stack = row.stack();
        let outputs = deployed(&router, case, region, &stack, &row.template()).await;
        let source_good = published(&outputs, case, "SourceQueueGoodUrl");
        let source_bad = published(&outputs, case, "SourceQueueBadUrl");
        let result_good = published(&outputs, case, "ResultQueueGoodUrl");
        let result_bad = published(&outputs, case, "ResultQueueBadUrl");
        let pipe_good = published(&outputs, case, "PipeNameGood");
        assert!(
            !pipe_good.is_empty(),
            "case {case:?}: expected the stack to publish the pipe's own name, it published \
             {outputs:?}"
        );

        // The under-permissioned pipe, where the row puts it BEFORE the positive control: it
        // polls and is refused for the whole of it.
        let bad_marker = format!("{}-bad-marker", row.prefix);
        let bad_pipe = if row.under_permissioned_pipe_first {
            let name = under_permissioned_pipe(&router, case, region, row.prefix, &outputs).await;
            let (state, reason) =
                settled_pipe(&router, case, region, &name, &TERMINAL_STARTUP_STATES).await;
            assert!(
                TERMINAL_STARTUP_STATES.contains(&state.as_str()),
                "case {case:?}: expected the under-permissioned pipe to rest in one of \
                 {TERMINAL_STARTUP_STATES:?}, it reports {state:?} ({reason:?})"
            );
            send(&router, case, region, &source_bad, &bad_marker).await;
            Some(name)
        } else {
            None
        };

        // THE DELIVERY. Nothing is read of EventBridge Pipes between this send and the marker
        // arriving: the record is put on the source and the result queue is long-polled, exactly
        // as a client waiting for a delivery does.
        let good_marker = format!("{}-good-marker", row.prefix);
        send(&router, case, region, &source_good, &good_marker).await;
        let seen = collected_until(&router, case, region, &result_good, &good_marker).await;
        let (state, reason) = pipe_state(&router, case, region, &pipe_good).await;
        assert!(
            seen.contains(&good_marker),
            "case {case:?}: expected the declared pipe {pipe_good:?} to hand its source's record \
             to the function target, which forwards {good_marker:?} to the result queue; that \
             queue carried {seen:?} and the pipe reports {state:?} ({reason:?})"
        );
        assert_eq!(
            state, RUNNING,
            "case {case:?}: expected the declared pipe {pipe_good:?} to rest in {RUNNING}, it \
             reports {state:?} ({reason:?})"
        );

        // The record it delivered is gone from its source.
        let still_held = wait_for_held(&router, case, region, &source_good, 0).await;
        assert_eq!(
            still_held, 0,
            "case {case:?}: expected the delivered record consumed from its source, which still \
             holds {still_held}"
        );

        // The pipe whose role may only LOOK at its source moved nothing: its marker is never
        // forwarded, and its record is still available to another consumer with nothing in
        // flight.
        if let Some(name) = bad_pipe {
            let later = collected_while_quiet(&router, case, region, &result_bad).await;
            assert!(
                !later.contains(&bad_marker),
                "case {case:?}: expected the pipe {name:?} — whose role may not receive from its \
                 source — to invoke nothing, its result queue carried {bad_marker:?} among \
                 {later:?}"
            );
            let available = counted(&router, case, region, &source_bad, AVAILABLE).await;
            let in_flight = counted(&router, case, region, &source_bad, IN_FLIGHT).await;
            assert_eq!(
                (available, in_flight),
                (1, 0),
                "case {case:?}: expected the record still available on the under-permissioned \
                 source with nothing in flight, got {AVAILABLE}={available} \
                 {IN_FLIGHT}={in_flight}"
            );
        }
    }
}

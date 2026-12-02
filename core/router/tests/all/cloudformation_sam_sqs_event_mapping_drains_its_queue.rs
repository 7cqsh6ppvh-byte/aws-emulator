// SPDX-License-Identifier: CC0-1.0

//! The event source mapping a SAM `AWS::Serverless::Function`'s `SQS` event expands into really
//! CONSUMES the queue it names: a message sent after the stack is deployed is handed to the
//! function, the handler's own side effect lands in the service it writes, and the queue drains.
//!
//! The rule under test, in one sentence: **a mapping on an Amazon SQS queue that reports
//! `Enabled` reads that queue and invokes the function it names with the batch it read, each
//! record carrying `aws:sqs` and the message's body, and deletes the records the invocation
//! processed — whoever created the mapping, so a mapping CloudFormation created for an
//! `AWS::Lambda::EventSourceMapping` (the resource a SAM queue event expands into, polled as the
//! execution role the transform generated for the function) consumes exactly as one a client's
//! own `CreateEventSourceMapping` left behind.**
//!
//! Five crates have to agree for that to hold — CloudFormation expands the macro and creates the
//! role, the function and the mapping; Lambda stands the mapping's poller up and runs the
//! package; Amazon SQS hands the batch over and drains; IAM answers for the generated role, which
//! is what the poller's reads and the handler's own write are both judged against; and Systems
//! Manager holds what the handler wrote — so the suite lives here rather than in any one crate.
//! Every observation is made where a client makes it: on the stack's `Outputs`, on Lambda's own
//! `ListEventSourceMappings`/`GetEventSourceMapping`, on `GetParameter` and on
//! `GetQueueAttributes`, never on an emulator internal.
//!
//! The rows differ along exactly what the rule generalises over: how many messages are waiting
//! (one, two, three), how many a batch may hold (one, a few, the ten a queue mapping defaults
//! to), what the bodies carry (plain text, JSON, non-ASCII text, a long body), the FORM the
//! event's source is stated in (an `Fn::GetAtt` of a queue the same template declares, a `Ref` to
//! a stack parameter carrying the ARN of a queue that existed before the stack) and whether the
//! function declares a `Timeout` of its own or takes the one SAM defaults it to.
//!
//! `crate::cloudformation_provisions_lambda_event_source_mappings` is the suite for whether the
//! generated mapping EXISTS and what refuses it; this one is the suite for the mapping being a
//! working trigger afterwards.
//!
//! Every expected value is computed here from what the row sent, never read back out of the
//! answer being checked — except the UUID AWS Lambda mints for the mapping, which is that
//! service's to assign: what is checked about it is that the stack published it and that Lambda
//! resolves the same one.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, form_encode, outputs_of};

/// The Region every request of this suite is signed for, and so the Region the stack's resources
/// belong to.
const REGION: &str = "us-east-1";

/// The terminal `StackStatus` a deployment that succeeded settles to.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `eventSource` every record of the batch a queue mapping hands its function carries, as
/// AWS documents an Amazon SQS event.
const SQS_EVENT_SOURCE: &str = "aws:sqs";

/// The runtime and handler every row's function declares.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// How long one invocation may run for, as the `Timeout` the rows that declare one state, and how
/// long the queue hides a delivered message for, as its own `VisibilityTimeout`. Both are
/// generous: a queue hands a message to one consumer for the length of its visibility timeout, so
/// Lambda refuses a mapping onto a function that could outlast that window, and neither bound is
/// what this suite asserts on.
const FUNCTION_TIMEOUT: u64 = 30;
const VISIBILITY_TIMEOUT: u64 = 120;

/// How long a row waits for the deployed pipeline to reach what the rule owes before failing.
///
/// Every step of the chain is driven by the CLOCK (the stack settles, the mapping settles into
/// `Enabled`, the poller's next pass falls due, the run writes its parameter, the consumed record
/// leaves the queue), so each wait below is on that CONDITION — looked for again until it holds —
/// and this bound is generous slack whose only job is that the wait TERMINATES. Nothing below
/// asserts on elapsed time.
const SETTLE_BUDGET: Duration = Duration::from_secs(90);
/// How long either wait hands the runtime back for before it looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The logical ids every row's template declares, and the output keys it publishes them through.
/// The mapping's own logical id is the function's followed by the event's, which is how the
/// transform names a generated resource.
const QUEUE: &str = "Jobs";
const FUNCTION: &str = "Fn";
const EVENT: &str = "Work";
const MAPPING: &str = "FnWork";
const QUEUE_ARN_PARAMETER: &str = "QueueArn";
const QUEUE_URL_OUTPUT: &str = "QueueUrl";
const FUNCTION_NAME_OUTPUT: &str = "FunctionName";
const MAPPING_ID_OUTPUT: &str = "MappingId";

/// The `State` a mapping whose declaration asks it to poll settles into
/// (`EventSourceMappingConfiguration$State`: "Creating, Enabling, Enabled, Disabling, Disabled,
/// Updating, or Deleting").
const MAPPING_STATE_ENABLED: &str = "Enabled";

/// The handler every row deploys inline: for each record it was handed it writes ONE Systems
/// Manager parameter, named for the key the message's body carries and valued with the record's
/// own `eventSource` and the text that body carried — so what the parameter holds says both that
/// the invocation happened and what it was handed.
const CONSUMER_CODE: &str = r#"
import json
import os

import boto3

SSM = boto3.client("ssm")
PREFIX = os.environ["MARKER_PREFIX"]


def handler(event, context):
    for record in event["Records"]:
        payload = json.loads(record["body"])
        SSM.put_parameter(
            Name="%s/%s" % (PREFIX, payload["key"]),
            Value=json.dumps({"source": record["eventSource"], "text": payload["text"]}),
            Type="String",
            Overwrite=True,
        )
    return {"processed": len(event["Records"])}
"#;

/// How a row's `SQS` event states the queue it consumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// `Fn::GetAtt` of an `AWS::SQS::Queue` the same template declares — "Fn::GetAtt returns the
    /// queue's ARN".
    DeclaredQueueArn,
    /// `Ref` of a stack PARAMETER whose value is the ARN of a queue that existed before the
    /// stack.
    ParameterArn,
}

/// One row: where its source comes from, how many messages it sends and what each carries, how
/// large a batch the generated mapping may take, and what the function says about its `Timeout`.
struct Row {
    case: &'static str,
    source: Source,
    /// The text each message's body carries, one entry per message sent.
    texts: &'static [&'static str],
    /// The `BatchSize` the `SQS` event declares, or `None` to leave the mapping on the default a
    /// queue source carries.
    batch_size: Option<u64>,
    /// The `Timeout` the function declares, or `None` to take the one SAM defaults it to.
    timeout: Option<u64>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one plain-text message, a batch of one, the queue declared in the stack",
        source: Source::DeclaredQueueArn,
        texts: &["the first job"],
        batch_size: Some(1),
        timeout: Some(FUNCTION_TIMEOUT),
    },
    Row {
        case: "two messages carrying JSON documents, a batch of two",
        source: Source::DeclaredQueueArn,
        texts: &[
            r#"{"order":1,"items":["a","b"]}"#,
            r#"{"order":2,"items":[]}"#,
        ],
        batch_size: Some(2),
        timeout: Some(FUNCTION_TIMEOUT),
    },
    Row {
        case: "three messages, two of them non-ASCII, on the default batch size and the \
               transform's default timeout",
        source: Source::DeclaredQueueArn,
        texts: &["plain", "naïve café", "日本語のメッセージ"],
        batch_size: None,
        timeout: None,
    },
    Row {
        case: "one long body, a batch of ten, the source stated as a Ref to a stack parameter",
        source: Source::ParameterArn,
        texts: &[LONG_TEXT],
        batch_size: Some(10),
        timeout: Some(FUNCTION_TIMEOUT),
    },
    Row {
        case: "two messages on a batch of one, so the mapping has to make more than one pass, \
               the source stated as a Ref to a stack parameter",
        source: Source::ParameterArn,
        texts: &["first of two", "second of two"],
        batch_size: Some(1),
        timeout: None,
    },
];

/// The body of the long-body row: well inside what a queue accepts and what a standard-tier
/// parameter holds, and long enough that a body truncated anywhere on the way fails the row.
const LONG_TEXT: &str = concat!(
    "0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz",
    "0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz",
    "0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz",
    "0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz",
);

/// The emulator as it is ASSEMBLED, on one engine (`aws_emulator_router::build_router`): the
/// handler's own SDK call is dispatched back into this same router, so the parameter it writes is
/// the parameter this suite reads.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=00"
    )
}

/// One CloudFormation call over its awsQuery wire.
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
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One JSON-RPC call: `POST /` carrying `X-Amz-Target: <prefix>.<operation>`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|_| {
            Value::String(String::from_utf8_lossy(response.body()).to_string())
        })
    };
    (status, parsed)
}

/// One Amazon SQS call over its `awsJson1_0` wire.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        router,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await
}

/// One Systems Manager call over its `awsJson1_1` wire.
async fn ssm(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        &format!("AmazonSSM.{operation}"),
        body,
    )
    .await
}

/// One Lambda `restJson1` read.
async fn lambda(router: &MultiServiceRouter, uri: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A queue of this endpoint under `name`, answered as its url.
async fn create_queue(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, answered) = sqs(
        router,
        "CreateQueue",
        &json!({
            "QueueName": name,
            "Attributes": { "VisibilityTimeout": VISIBILITY_TIMEOUT.to_string() },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateQueue, got {status} with body {answered}"
    );
    answered["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a queue url, got {answered}"))
        .to_string()
}

/// One attribute of the queue `url` addresses, read through `GetQueueAttributes`.
async fn attribute(router: &MultiServiceRouter, case: &str, url: &str, name: &str) -> String {
    let (status, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": [name] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetQueueAttributes for {name}, got {status} with \
         body {answered}"
    );
    answered["Attributes"][name]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The SAM template one row deploys: the function whose `SQS` event the transform expands into
/// the mapping, the queue where the row declares one, and the values the row reads back off the
/// stack.
fn template(row: &Row, prefix: &str) -> String {
    let mut event_properties = match row.source {
        Source::DeclaredQueueArn => json!({ "Queue": { "Fn::GetAtt": [QUEUE, "Arn"] } }),
        Source::ParameterArn => json!({ "Queue": { "Ref": QUEUE_ARN_PARAMETER } }),
    };
    if let Some(batch) = row.batch_size {
        event_properties["BatchSize"] = json!(batch);
    }
    let mut function_properties = json!({
        "Runtime": RUNTIME,
        "Handler": HANDLER,
        "InlineCode": CONSUMER_CODE,
        "Environment": { "Variables": { "MARKER_PREFIX": prefix } },
        // The handler's OWN write. The reads the mapping's poller makes on the queue are what
        // the role the transform generates for an `SQS` event carries by itself.
        "Policies": [{
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": ["ssm:PutParameter"],
                "Resource": "*"
            }]
        }],
        "Events": { EVENT: { "Type": "SQS", "Properties": event_properties } }
    });
    if let Some(timeout) = row.timeout {
        function_properties["Timeout"] = json!(timeout);
    }
    let mut document = json!({
        "Transform": "AWS::Serverless-2016-10-31",
        "Resources": {
            FUNCTION: { "Type": "AWS::Serverless::Function", "Properties": function_properties }
        },
        "Outputs": {
            FUNCTION_NAME_OUTPUT: { "Value": { "Ref": FUNCTION } },
            MAPPING_ID_OUTPUT: { "Value": { "Ref": MAPPING } }
        }
    });
    match row.source {
        Source::DeclaredQueueArn => {
            document["Resources"][QUEUE] = json!({
                "Type": "AWS::SQS::Queue",
                "Properties": { "VisibilityTimeout": VISIBILITY_TIMEOUT }
            });
            // "Ref returns the queue URL" for an `AWS::SQS::Queue`.
            document["Outputs"][QUEUE_URL_OUTPUT] = json!({ "Value": { "Ref": QUEUE } });
        }
        Source::ParameterArn => {
            document["Parameters"] = json!({ QUEUE_ARN_PARAMETER: { "Type": "String" } });
        }
    }
    document.to_string()
}

/// Deploy one row's stack, with the source ARN as a parameter where the row states one, and
/// answer the stack's outputs.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    body: &str,
    source_parameter: Option<&str>,
) -> BTreeMap<String, String> {
    let mut members: Vec<(&str, &str)> = vec![
        ("StackName", stack),
        ("TemplateBody", body),
        // The role the transform synthesizes needs CAPABILITY_IAM, and the macro itself
        // CAPABILITY_AUTO_EXPAND.
        ("Capabilities.member.1", "CAPABILITY_IAM"),
        ("Capabilities.member.2", "CAPABILITY_AUTO_EXPAND"),
    ];
    if let Some(arn) = source_parameter {
        members.push(("Parameters.member.1.ParameterKey", QUEUE_ARN_PARAMETER));
        members.push(("Parameters.member.1.ParameterValue", arn));
    }
    let (status, answered) = cloudformation(router, "CreateStack", &members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {answered}"
    );

    let (reached, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    let failures = if reached == CREATE_COMPLETE {
        Vec::new()
    } else {
        let (_, events) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
        elements(&events, "ResourceStatusReason")
    };
    assert_eq!(
        reached, CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {described} with \
         resource failures {failures:?}"
    );
    outputs_of(&described)
}

/// One output of the stack, which every row needs to address what it deployed.
fn output(outputs: &BTreeMap<String, String>, case: &str, key: &str) -> String {
    outputs.get(key).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected the stack to publish {key}, got {outputs:?}")
    })
}

/// What Systems Manager holds under `name` right now, or `None` when it holds nothing.
async fn parameter(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (status, answered) = ssm(router, "GetParameter", &json!({ "Name": name })).await;
    if status != 200 {
        return None;
    }
    answered["Parameter"]["Value"].as_str().map(str::to_string)
}

/// How many messages the queue reports waiting and in flight, as `GetQueueAttributes` answers.
async fn depth(router: &MultiServiceRouter, case: &str, url: &str) -> (String, String) {
    (
        attribute(router, case, url, "ApproximateNumberOfMessages").await,
        attribute(router, case, url, "ApproximateNumberOfMessagesNotVisible").await,
    )
}

#[tokio::test]
async fn a_sam_queue_events_generated_mapping_consumes_the_queue_it_names() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let router = build_router();
        let stack = format!("sam-sqs-consumer-{index}");
        let prefix = format!("/{stack}/marker");

        // A source the row states as a parameter is a queue that existed BEFORE the stack; one it
        // declares is created by the stack itself.
        let existing = match row.source {
            Source::DeclaredQueueArn => None,
            Source::ParameterArn => {
                Some(create_queue(&router, case, &format!("{stack}-source")).await)
            }
        };
        let mut source_arn: Option<String> = None;
        if let Some(url) = existing.as_deref() {
            source_arn = Some(attribute(&router, case, url, "QueueArn").await);
        }        let outputs = deploy(
            &router,
            case,
            &stack,
            &template(row, &prefix),
            source_arn.as_deref(),
        )
        .await;
        let function = output(&outputs, case, FUNCTION_NAME_OUTPUT);
        let mapping = output(&outputs, case, MAPPING_ID_OUTPUT);
        let queue_url = existing.unwrap_or_else(|| output(&outputs, case, QUEUE_URL_OUTPUT));
        let queue_arn = attribute(&router, case, &queue_url, "QueueArn").await;

        // Lambda itself holds exactly ONE mapping for that source, under the id the stack
        // published, naming the function the stack created and reporting itself as polling.
        let (status, listed) = lambda(
            &router,
            &format!(
                "/2015-03-31/event-source-mappings?EventSourceArn={}",
                form_encode(&queue_arn)
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListEventSourceMappings, got {status} with \
             {listed}"
        );
        let for_source: Vec<String> = listed["EventSourceMappings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|held| held["UUID"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            for_source,
            vec![mapping.clone()],
            "case {case:?}: expected Lambda to hold exactly the stack's mapping {mapping} for \
             {queue_arn}, got {listed}"
        );

        let (status, read) = lambda(
            &router,
            &format!("/2015-03-31/event-source-mappings/{mapping}"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Lambda to resolve the mapping {mapping}, got {status} with \
             {read}"
        );
        assert_eq!(
            (read["State"].as_str(), read["EventSourceArn"].as_str()),
            (Some(MAPPING_STATE_ENABLED), Some(queue_arn.as_str())),
            "case {case:?}: expected the generated mapping to report {MAPPING_STATE_ENABLED} on \
             {queue_arn}, got {read}"
        );
        assert!(
            read["FunctionArn"]
                .as_str()
                .unwrap_or_default()
                .ends_with(&format!(":function:{function}")),
            "case {case:?}: expected the mapping to name the stack's function {function}, got \
             {read}"
        );

        // What the row sends, and the marker each message's record owes.
        let sent: Vec<(String, &str)> = row
            .texts
            .iter()
            .enumerate()
            .map(|(position, text)| (format!("k{position}"), *text))
            .collect();
        for (key, text) in &sent {
            let body = json!({ "key": key, "text": text }).to_string();
            let (status, answered) = sqs(
                &router,
                "SendMessage",
                &json!({ "QueueUrl": queue_url, "MessageBody": body }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from SendMessage for {key:?}, got {status} \
                 with body {answered}"
            );
        }

        // The consumption itself: no call of this suite asks for it, so the wait is on the
        // CONDITION — every marker the batch owes being in place.
        let wanted: Vec<(String, Value)> = sent
            .iter()
            .map(|(key, text)| {
                (
                    format!("{prefix}/{key}"),
                    json!({ "source": SQS_EVENT_SOURCE, "text": text }),
                )
            })
            .collect();
        let deadline = Instant::now() + SETTLE_BUDGET;
        let mut held: Vec<Option<String>>;
        loop {
            let mut found = Vec::new();
            for (name, _) in &wanted {
                found.push(parameter(&router, name).await);
            }
            held = found;
            if held.iter().all(Option::is_some) || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
        for ((name, expected), got) in wanted.iter().zip(held.iter()) {
            let value = got.as_deref().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the invoked handler to write {name:?}, got nothing \
                     (the markers read were {held:?})"
                )
            });
            let parsed: Value = serde_json::from_str(value).unwrap_or(Value::Null);
            assert_eq!(
                &parsed, expected,
                "case {case:?}: expected {name:?} to hold {expected}, got {value:?}"
            );
        }

        // And the records the invocations processed are GONE from the queue.
        let drained = |reported: &(String, String)| reported.0 == "0" && reported.1 == "0";
        let deadline = Instant::now() + SETTLE_BUDGET;
        let mut reported = depth(&router, case, &queue_url).await;
        while !drained(&reported) && Instant::now() < deadline {
            tokio::time::sleep(LOOK_INTERVAL).await;
            reported = depth(&router, case, &queue_url).await;
        }
        assert!(
            drained(&reported),
            "case {case:?}: expected the queue to drain to no waiting and no in-flight message, \
             got {reported:?}"
        );
    }
}

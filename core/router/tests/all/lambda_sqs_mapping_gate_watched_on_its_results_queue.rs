// SPDX-License-Identifier: CC0-1.0

//! `Enabled` as the delivery gate of an Amazon SQS event source mapping, observed the way the
//! client that wires one observes it: a SECOND QUEUE the handler forwards to, drained by a
//! LONG-POLLING consumer, on the emulator a customer STARTS.
//!
//! The RULE pinned here, one level above any single wiring:
//!
//! > A mapping over a queue gates delivery on `Enabled` ("when true, the event source mapping
//! > is active. When false, Lambda pauses polling and invocation" —
//! > `CreateEventSourceMapping$Enabled`, which `UpdateEventSourceMapping` carries too, and
//! > which `EventSourceMappingConfiguration$State` reports as `Enabled`/`Disabled`): while it
//! > reports `Enabled` it receives from that queue and invokes its function with a `Records`
//! > batch of at most `BatchSize` entries, each record's `body` the message's own, and deletes
//! > what the invocation processed; while it reports `Disabled` it takes nothing out of the
//! > queue, so every message sent meanwhile stays WAITING there for a client's own
//! > `ReceiveMessage` with nothing invoked for it; and enabled again it hands exactly those
//! > withheld messages over.
//!
//! The rows differ along what the rule generalises over: the `BatchSize` a batch may hold and
//! how many messages are waiting on the queue when the gate opens again (one that fits in a
//! single batch of one, and several that fit in one batch of five).
//!
//! Four crates have to agree for that to hold, so the suite lives here: Amazon SQS holds both
//! queues and decides who may receive from them, IAM answers for the execution role the poller
//! reads the source as and the handler sends as, CloudFormation archives the inline handler
//! into the deployment package, and Lambda holds the function, the mapping and the poller.
//!
//! What is reached only HERE, beside the sibling suites: the gate is observed on a QUEUE the
//! handler forwards to rather than in Amazon S3
//! (`lambda_sqs_mapping_enabled_gate_on_a_started_emulator`), every look at that queue is the
//! LONG POLL a client watching a queue issues — so a delivery the poller makes has to happen
//! while a consumer's own receive is in flight — and the execution role is written through
//! IAM's own `CreateRole`/`AttachRolePolicy`/`PutRolePolicy`, carrying the policies AWS
//! PUBLISHES for a queue-triggered function beside the one inline grant the handler's own send
//! needs, rather than declared inline by the stack. The owning crate's
//! `queue_mapping_name_form_delivery_gate` pins the same gate on a router assembled in the
//! test process with authentication off; here the credentials are verified, every call arrives
//! over its own TLS connection, and the poller, the handler and the handler's own SDK call all
//! run on the binary's own runtime.
//!
//! Every wait is on a CONDITION with a generous deadline, and the absence leg keeps LOOKING
//! over a window of many poll intervals instead of trusting one look, so a loaded host delays a
//! row instead of weakening it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::sqs_poller::POLL_INTERVAL;

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started};
use crate::query_wire::opt_element;

/// The IAM API version every call below names on its form wire.
const IAM_API_VERSION: &str = "2010-05-08";

/// The prefix every resource of this suite is named under.
const STACK: &str = "started-queue-mapping-results";

/// Where Lambda binds the mapping collection and one mapping of it.
const MAPPINGS_URI: &str = "/2015-03-31/event-source-mappings";

/// The `State` a mapping polls its event source in, and the state it is paused in
/// (`EventSourceMappingConfiguration$State`).
const STATE_ENABLED: &str = "Enabled";
/// See [`STATE_ENABLED`].
const STATE_DISABLED: &str = "Disabled";

/// The attributes a client reads the queue's own view of its messages from.
const VISIBLE_MESSAGES: &str = "ApproximateNumberOfMessages";
/// See [`VISIBLE_MESSAGES`].
const IN_FLIGHT_MESSAGES: &str = "ApproximateNumberOfMessagesNotVisible";

/// The policies AWS publishes for a queue-triggered function's execution role: the log writes
/// every execution role carries, and the three queue calls Lambda makes to consume a queue on
/// the function's behalf. Attached by ARN, so the documents in force are the ones IAM resolves.
const PUBLISHED_POLICIES: [&str; 2] = [
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole",
    "arn:aws:iam::aws:policy/service-role/AWSLambdaSQSQueueExecutionRole",
];

/// The source queue's `VisibilityTimeout` in seconds, and the `Timeout` of the function it maps
/// onto: a queue maps onto a function only while it outlasts that function's timeout.
const VISIBILITY_TIMEOUT: &str = "30";
/// See [`VISIBILITY_TIMEOUT`].
const FUNCTION_TIMEOUT: i64 = 10;

/// The environment variable the handler reads the queue it forwards to from.
const RESULTS_VARIABLE: &str = "RESULTS_QUEUE_URL";

/// How long a leg's condition is waited for. Generous: every wait is on a CONDITION, so a host
/// running this beside the rest of the workspace's suites spends the span instead of failing.
const SETTLE_DEADLINE: Duration = Duration::from_secs(150);

/// How long ONE look at a queue waits for something to arrive on it — the long poll a client
/// watching a queue issues, which answers the moment a message is there and is also the
/// look-again interval of every loop below, so nothing here sleeps on its own.
const LOOK_WAIT_SECONDS: i64 = 2;

/// How many of the poller's own intervals the absence leg keeps looking for a delivery the rule
/// forbids: well past the one pass that would have made it.
const QUIET_PASSES: u32 = 12;

/// The handler every row runs: for the batch it is handed it forwards ONE document naming every
/// record's body and how many there were, so a delivery that happened leaves a document a
/// client reads off the results queue and one that did not leaves nothing. The send is the
/// handler's OWN AWS SDK call, made as the function's execution role.
const FORWARDING_HANDLER: &str = r#"import json
import os

import boto3


def handler(event, context):
    records = event["Records"]
    if not records:
        raise ValueError("a batch was handed over holding no record")
    boto3.client("sqs").send_message(
        QueueUrl=os.environ["RESULTS_QUEUE_URL"],
        MessageBody=json.dumps(
            {"bodies": [record["body"] for record in records], "count": len(records)}
        ),
    )
    return {"batchItemFailures": []}
"#;

/// One row of the table: how the mapping batches, and how many messages are waiting on the
/// queue when the gate opens again.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// What this row's resources are named after, and what its failures name.
    label: &'static str,
    /// The `BatchSize` the mapping is created with.
    batch_size: i64,
    /// How many messages are sent while the mapping is paused.
    withheld: usize,
}

/// Every row the table drives.
const ROWS: [Row; 2] = [
    Row {
        label: "one-record-batches",
        batch_size: 1,
        withheld: 1,
    },
    Row {
        label: "batches-of-five",
        batch_size: 5,
        withheld: 3,
    },
];

/// One Amazon SQS call, which must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.call(
        "sqs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &format!("AmazonSQS.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} must answer 200, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Lambda `restJson1` call, as its status and parsed body.
fn lambda(emulator: &Started, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    let payload = body.map(Value::to_string).unwrap_or_default();
    let (status, text) = emulator.call(
        "lambda",
        method,
        path,
        &[("content-type", "application/json")],
        payload.into_bytes(),
    );
    let parsed = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One IAM call on its form wire, which must answer 200, as its XML body.
fn iam(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = emulator.form_call("iam", IAM_API_VERSION, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must answer 200, got {status} with {body}"
    );
    body
}

/// A queue created with `attributes`: its url and the ARN it reports for itself.
fn given_queue(emulator: &Started, case: &str, name: &str, attributes: Value) -> (String, String) {
    let mut request = json!({ "QueueName": name });
    if let Some(stated) = attributes.as_object().filter(|stated| !stated.is_empty()) {
        request["Attributes"] = Value::Object(stated.clone());
    }
    let created = sqs(emulator, case, "CreateQueue", &request);
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name:?} reports no url: {created}"))
        .to_string();
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name:?} reports no ARN: {read}"))
        .to_string();
    (url, arn)
}

/// The execution role this row's function runs as, written through IAM itself: the published
/// policies attached by ARN and one inline grant for the send the handler makes. Answers its
/// ARN.
fn given_role(emulator: &Started, case: &str, role: &str, results_arn: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "lambda.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        emulator,
        case,
        "CreateRole",
        &[("RoleName", role), ("AssumeRolePolicyDocument", &trust)],
    );
    let arn = opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole reported no Arn: {created}"));
    for policy in PUBLISHED_POLICIES {
        iam(
            emulator,
            case,
            "AttachRolePolicy",
            &[("RoleName", role), ("PolicyArn", policy)],
        );
    }
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["sqs:SendMessage"],
            "Resource": results_arn,
        }],
    })
    .to_string();
    iam(
        emulator,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", "forward-to-the-results-queue"),
            ("PolicyDocument", &grant),
        ],
    );
    arn
}

/// The stack this row deploys: the forwarding function alone, running as the role IAM already
/// holds and reading the queue it forwards to out of its environment.
fn consumer(role_arn: &str, results_url: &str) -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Consumer": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": role_arn,
                    "Timeout": FUNCTION_TIMEOUT,
                    "Environment": { "Variables": { RESULTS_VARIABLE: results_url } },
                    "Code": { "ZipFile": FORWARDING_HANDLER },
                },
            },
        },
        "Outputs": {
            "FunctionName": { "Value": { "Ref": "Consumer" } },
            "FunctionArn": { "Value": { "Fn::GetAtt": ["Consumer", "Arn"] } },
        },
    })
}

/// Every document the handler has forwarded to the queue `url` addresses by the end of ONE long
/// poll, taken off it as they are read so a later look finds only what arrived since.
fn forwarded(emulator: &Started, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LOOK_WAIT_SECONDS,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut documents = Vec::with_capacity(messages.len());
    for message in messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            );
        }
        let body = message["Body"].as_str().unwrap_or_default().to_string();
        documents.push(serde_json::from_str(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: the handler forwarded {body:?}, which is not JSON: {error}")
        }));
    }
    documents
}

/// Keep looking at the results queue until the documents forwarded so far carry every body of
/// `wanted`, and answer those documents.
fn awaited_forwards(
    emulator: &Started,
    case: &str,
    url: &str,
    wanted: &BTreeSet<String>,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        seen.extend(forwarded(emulator, case, url));
        let carried: BTreeSet<String> = bodies_of(&seen);
        if wanted.is_subset(&carried) {
            return seen;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the mapping must hand the handler {wanted:?} and the handler \
             forwards what it was handed; it forwarded {seen:?}; the emulator's log:\n{}",
            emulator.log()
        );
    }
}

/// Every body the documents `seen` report as having been handed over.
fn bodies_of(seen: &[Value]) -> BTreeSet<String> {
    seen.iter()
        .flat_map(|document| document["bodies"].as_array().cloned().unwrap_or_default())
        .filter_map(|body| body.as_str().map(str::to_string))
        .collect()
}

/// What the queue `url` addresses says about its own messages: (visible, in flight).
fn queue_counts(emulator: &Started, case: &str, url: &str) -> (i64, i64) {
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "AttributeNames": [VISIBLE_MESSAGES, IN_FLIGHT_MESSAGES],
        }),
    );
    let counted = |name: &str| -> i64 {
        read["Attributes"][name]
            .as_str()
            .unwrap_or_default()
            .parse()
            .unwrap_or(-1)
    };
    (counted(VISIBLE_MESSAGES), counted(IN_FLIGHT_MESSAGES))
}

/// Wait until the queue `url` addresses reports `wanted` as (visible, in flight), and answer
/// what it reported last.
fn awaited_counts(emulator: &Started, case: &str, url: &str, wanted: (i64, i64)) -> (i64, i64) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let counted = queue_counts(emulator, case, url);
        if counted == wanted || Instant::now() >= giving_up_at {
            return counted;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// `UpdateEventSourceMapping` setting `Enabled`, waited out to the state that setting asks for.
fn set_enabled(emulator: &Started, case: &str, uuid: &str, enabled: bool) {
    let (status, answered) = lambda(
        emulator,
        "PUT",
        &format!("{MAPPINGS_URI}/{uuid}"),
        Some(&json!({ "Enabled": enabled })),
    );
    assert_eq!(
        status, 202,
        "case {case:?}: UpdateEventSourceMapping(Enabled={enabled}) must answer 202, got \
         {status} with {answered}"
    );
    let wanted = if enabled { STATE_ENABLED } else { STATE_DISABLED };
    await_state(emulator, case, uuid, wanted);
}

/// Wait until the mapping `uuid` names reports `state`, which the CLOCK owes.
fn await_state(emulator: &Started, case: &str, uuid: &str, state: &str) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = lambda(emulator, "GET", &format!("{MAPPINGS_URI}/{uuid}"), None);
        if status == 200 && read["State"].as_str() == Some(state) {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the mapping {uuid} never reported {state}, last read {status} {read}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Every body a client's own `ReceiveMessage` is handed off the queue `url` addresses, WITHOUT
/// taking any of them out of it (`VisibilityTimeout` 0, so a look leaves the queue as it found
/// it), gathered until `wanted` of them have been seen or the deadline passes.
fn peeked_bodies(emulator: &Started, case: &str, url: &str, wanted: usize) -> BTreeSet<String> {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    let mut waiting: BTreeSet<String> = BTreeSet::new();
    loop {
        let received = sqs(
            emulator,
            case,
            "ReceiveMessage",
            &json!({
                "QueueUrl": url,
                "MaxNumberOfMessages": 10,
                "WaitTimeSeconds": LOOK_WAIT_SECONDS,
                "VisibilityTimeout": 0,
            }),
        );
        for message in received["Messages"].as_array().cloned().unwrap_or_default() {
            if let Some(body) = message["Body"].as_str() {
                waiting.insert(body.to_string());
            }
        }
        if waiting.len() >= wanted || Instant::now() >= giving_up_at {
            return waiting;
        }
    }
}

/// RULE: on the emulator a client STARTS, a queue mapping delivers while it reports `Enabled`,
/// withholds the queue while it reports `Disabled`, and hands exactly the withheld messages
/// over once it is enabled again — observed on the queue the handler forwards to, by the long
/// poll a client watching that queue issues.
#[test]
fn a_queue_mappings_gate_holds_on_the_queue_its_handler_forwards_to() {
    let emulator = Started::start();
    for row in ROWS {
        let case = format!(
            "a mapping of BatchSize {} with {} message(s) waiting when the gate opens",
            row.batch_size, row.withheld
        );
        let case = case.as_str();
        let label = row.label;

        let (results_url, results_arn) = given_queue(
            &emulator,
            case,
            &format!("{STACK}-{label}-results"),
            json!({}),
        );
        let (source_url, source_arn) = given_queue(
            &emulator,
            case,
            &format!("{STACK}-{label}-source"),
            json!({ "VisibilityTimeout": VISIBILITY_TIMEOUT }),
        );
        let role_arn = given_role(
            &emulator,
            case,
            &format!("{STACK}-{label}-role"),
            &results_arn,
        );
        let outputs = deployed(
            &emulator,
            case,
            &format!("{STACK}-{label}"),
            &consumer(&role_arn, &results_url).to_string(),
        );
        let function_arn = output(&outputs, case, "FunctionArn");

        let (status, created) = lambda(
            &emulator,
            "POST",
            MAPPINGS_URI,
            Some(&json!({
                "FunctionName": &function_arn,
                "EventSourceArn": &source_arn,
                "BatchSize": row.batch_size,
                "Enabled": true,
            })),
        );
        assert_eq!(
            status, 202,
            "case {case:?}: CreateEventSourceMapping must answer 202, got {status} with {created}"
        );
        let uuid = created["UUID"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the created mapping reports no UUID: {created}")
            })
            .to_string();
        await_state(&emulator, case, &uuid, STATE_ENABLED);

        // Polling: the message sent now reaches the handler, which forwards it, and the record
        // the invocation processed is deleted from the source.
        let warm_up = format!("delivered-while-enabled-{label}");
        sqs(
            &emulator,
            case,
            "SendMessage",
            &json!({ "QueueUrl": &source_url, "MessageBody": &warm_up }),
        );
        let wanted: BTreeSet<String> = [warm_up.clone()].into_iter().collect();
        let delivered = awaited_forwards(&emulator, case, &results_url, &wanted);
        assert_eq!(
            bodies_of(&delivered),
            wanted,
            "case {case:?}: the handler must report the batch it was handed and nothing else, it \
             forwarded {delivered:?}"
        );
        let drained = awaited_counts(&emulator, case, &source_url, (0, 0));
        assert_eq!(
            drained,
            (0, 0),
            "case {case:?}: a record the handler processed is deleted from the queue, so the \
             source must drain, got {drained:?} as (visible, in flight)"
        );

        // Paused: the messages sent now stay WAITING on the source queue — no consumer took
        // them — a client's own read is still handed them, and the handler is handed nothing.
        set_enabled(&emulator, case, &uuid, false);
        let withheld: BTreeSet<String> = (0..row.withheld)
            .map(|index| format!("sent-while-paused-{label}-{index}"))
            .collect();
        for body in &withheld {
            sqs(
                &emulator,
                case,
                "SendMessage",
                &json!({ "QueueUrl": &source_url, "MessageBody": body }),
            );
        }
        let quiet_until = Instant::now() + POLL_INTERVAL * QUIET_PASSES;
        while Instant::now() < quiet_until {
            let seen = forwarded(&emulator, case, &results_url);
            assert!(
                seen.is_empty(),
                "case {case:?}: a paused mapping invokes nothing, so the handler can forward \
                 nothing, but it forwarded {seen:?}"
            );
        }
        let expected = (i64::try_from(row.withheld).unwrap_or(i64::MAX), 0);
        let counted = awaited_counts(&emulator, case, &source_url, expected);
        assert_eq!(
            counted, expected,
            "case {case:?}: a paused mapping polls nothing, so every message sent meanwhile must \
             be waiting on the source queue, got {counted:?} as (visible, in flight)"
        );
        let waiting = peeked_bodies(&emulator, case, &source_url, row.withheld);
        assert_eq!(
            waiting, withheld,
            "case {case:?}: the withheld messages must still be handed to a client's own \
             ReceiveMessage, it was handed {waiting:?}"
        );

        // Enabled again: the same mapping hands exactly those messages over, in batches of at
        // most BatchSize, and the queue drains behind them.
        set_enabled(&emulator, case, &uuid, true);
        let resumed = awaited_forwards(&emulator, case, &results_url, &withheld);
        assert_eq!(
            bodies_of(&resumed),
            withheld,
            "case {case:?}: the mapping enabled again must hand the handler the withheld \
             messages and nothing else, it forwarded {resumed:?}"
        );
        for document in &resumed {
            let records = document["bodies"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                document["count"].as_i64(),
                i64::try_from(records.len()).ok(),
                "case {case:?}: a forwarded document must count the records it names, got \
                 {document}"
            );
            assert!(
                i64::try_from(records.len()).unwrap_or(i64::MAX) <= row.batch_size,
                "case {case:?}: a batch holds at most BatchSize {} records, got {document}",
                row.batch_size
            );
        }
        let drained = awaited_counts(&emulator, case, &source_url, (0, 0));
        assert_eq!(
            drained,
            (0, 0),
            "case {case:?}: the resumed mapping's processed records are deleted, so the source \
             must drain, got {drained:?} as (visible, in flight)"
        );
    }
}

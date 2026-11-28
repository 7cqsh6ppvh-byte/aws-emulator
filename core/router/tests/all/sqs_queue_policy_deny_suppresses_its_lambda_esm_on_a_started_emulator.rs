// SPDX-License-Identifier: CC0-1.0

//! What a SOURCE QUEUE's own `Policy` does to the consumer AWS Lambda runs for it, driven
//! against the emulator a client STARTS: the built binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls.
//!
//! The rule pinned here: **a queue is fenced off from its CONSUMERS by its own `Policy`
//! attribute, so an explicit `Deny` of the receive that consuming it takes withholds that read
//! from an `Enabled` event source mapping's poller whenever the queue states it about the
//! queue's READERS — about every principal, or about the whole account consuming it — and a
//! withheld read takes NOTHING out of the queue: the function is never invoked, the item its
//! handler would have written downstream does not exist, the message is still waiting on the
//! queue, the mapping keeps reporting the `State` it was in and no refusal reaches any caller.
//! The SAME statement refuses the caller's own `ReceiveMessage` (HTTP 403, `AccessDenied`),
//! because a resource-based policy decides every principal's call on the resource. A `Deny`
//! aimed at the function's EXECUTION ROLE alone is not such a statement — the poller's reads
//! are not among the calls that role itself signs — so delivery runs on under it. And the
//! document is read afresh on every pass, so a message withheld while the deny stands is
//! delivered once it is gone.**
//!
//! Four crates have to agree for that to hold, so the suite lives here: Amazon SQS holds the
//! queue, its `Policy` and the messages on it, IAM answers for the execution role the poller
//! reads the source as and the handler writes as, CloudFormation archives the inline handler
//! into the deployment package Lambda runs, Amazon DynamoDB holds the item that handler writes,
//! and Lambda holds the function, the mapping and the poller that drives it.
//!
//! What is reached only HERE: the whole differential with NO client action driving it. Every
//! sibling suite over this rule — the Lambda crate's own `event_source_queue_policy_reader_scope`
//! and `event_source_poll_resource_policy`, which table who a statement may name and what it may
//! deny — makes the poll passes ITSELF, in process, with authentication off. On the started
//! emulator the passes are the binary's own background work, so a leg that converges here is one
//! a client gets with no help at all: the suppression, the refusal, the queue depth, the
//! mapping's own report and the release are each observed where a client observes them.
//!
//! The rows differ along what the rule generalises over: WHO the one `Deny` names — every
//! principal in either spelling of the `Principal` element, the whole account consuming the
//! queue by its root-user ARN, and the execution role itself — and so whether that statement is
//! about the queue's readers at all. Each row has a queue and a mapping of its own, so a row's
//! document fences only its own queue.
//!
//! Every wait is on a CONDITION with a generous deadline, and the absence leg LOOKS AGAIN over a
//! quiet window rather than trusting one look, so a delivery the rule forbids has every chance
//! to show up and no assertion depends on how fast the host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started};
use crate::query_wire::opt_element;

/// The stack the execution role and the consumer are deployed by, and the prefix every resource
/// of this suite is named under.
const STACK: &str = "started-emulator-queue-policy-deny";

/// Where Lambda binds the mapping collection and one mapping of it.
const MAPPINGS_URI: &str = "/2015-03-31/event-source-mappings";

/// The `State` a mapping polls its event source in
/// (`EventSourceMappingConfiguration$State`).
const STATE_ENABLED: &str = "Enabled";

/// The attribute counting the messages a queue can hand over right now, and the one counting
/// those in flight with a consumer.
const VISIBLE_MESSAGES: &str = "ApproximateNumberOfMessages";
/// See [`VISIBLE_MESSAGES`].
const IN_FLIGHT_MESSAGES: &str = "ApproximateNumberOfMessagesNotVisible";

/// The key the downstream table is keyed by, and the attribute each written item records the
/// event source of the record it came from on — so an item in the table is a consequence of the
/// record having reached the handler.
const KEY: &str = "pk";
/// See [`KEY`].
const SOURCE_ATTRIBUTE: &str = "source";

/// The environment variable the handler reads its downstream table out of.
const TABLE_VARIABLE: &str = "TABLE_NAME";

/// The one read of a queue this suite's statements deny, as an IAM action: the receive
/// consuming a queue takes, which is the call the mapping's poller makes and the call this
/// suite's own client makes.
const RECEIVE_ACTION: &str = "sqs:ReceiveMessage";

/// The code and status Amazon SQS answers a call the policies in force do not permit with: the
/// AWS-common authorization refusal, which this service's model declares no shape for, so the
/// body names the request framework's class and the legacy code travels beside it.
const ACCESS_DENIED_SHAPE: &str = "AccessDeniedException";
/// See [`ACCESS_DENIED_SHAPE`].
const ACCESS_DENIED_STATUS: u16 = 403;

/// How long each leg's condition is waited for, and how often this suite looks while waiting.
/// Every wait is on a CONDITION; the spans are generous, so a loaded host spends none of them.
const SETTLE_DEADLINE: Duration = Duration::from_secs(150);
/// See [`SETTLE_DEADLINE`].
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long a suppressed row keeps LOOKING for the delivery the deny forbids: well past the
/// span the delivered row took, so a delivery the rule forbids has every chance to appear.
const QUIET_WINDOW: Duration = Duration::from_secs(5);

/// The consumer the stack deploys: for every record of the batch it is handed it writes ONE item
/// downstream, keyed by that record's own body and carrying the source the record came from,
/// with the AWS SDK its managed runtime supplies. The client is built at module scope, which is
/// where a managed runtime's handler builds it.
const WRITING_HANDLER: &str = r#"import os

import boto3

TABLE = os.environ["TABLE_NAME"]
ITEMS = boto3.client("dynamodb")


def handler(event, context):
    records = event["Records"]
    if not records:
        raise ValueError("a batch was handed over holding no record")
    written = []
    for record in records:
        if record["eventSource"] != "aws:sqs":
            raise ValueError("eventSource is " + repr(record["eventSource"]))
        ITEMS.put_item(
            TableName=TABLE,
            Item={
                "pk": {"S": record["body"]},
                "source": {"S": record["eventSourceARN"]},
            },
        )
        written.append(record["body"])
    return {"written": written}
"#;

/// One Amazon SQS call, as its status and parsed body.
fn sqs_call(emulator: &Started, operation: &str, body: &Value) -> (u16, Value) {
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
    let parsed = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    (status, parsed)
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = sqs_call(emulator, operation, body);
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} must answer 200, got {status} with {answered}; \
         the log:\n{}",
        emulator.log()
    );
    answered
}

/// One Amazon DynamoDB call that must answer 200.
fn dynamodb(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.call(
        "dynamodb",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &format!("DynamoDB_20120810.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: DynamoDB {operation} must answer 200, got {status} with {text}; the \
         log:\n{}",
        emulator.log()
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

/// WHO this suite's own calls speak for, read where a client reads it: the token service's own
/// `GetCallerIdentity`, which is the ARN an authorization refusal of such a call blames.
fn caller_arn(emulator: &Started, case: &str) -> String {
    let (status, body) = emulator.form_call("sts", "2011-06-15", "GetCallerIdentity", &[]);
    assert_eq!(
        status, 200,
        "case {case:?}: GetCallerIdentity must answer 200, got {status} with {body}"
    );
    opt_element(&body, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: GetCallerIdentity reports no Arn: {body}"))
}

/// A queue created with the DEFAULT attributes, as a client that states none gets it: its url
/// and the ARN it reports for itself.
fn given_queue(emulator: &Started, case: &str, name: &str) -> (String, String) {
    let created = sqs(emulator, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name:?} reports no url: {created}"))
        .to_string();
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no QueueArn: {read}"))
        .to_string();
    (url, arn)
}

/// How many messages the queue `url` addresses can hand over right now.
fn visible(emulator: &Started, case: &str, url: &str) -> u64 {
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": [VISIBLE_MESSAGES] }),
    );
    read["Attributes"][VISIBLE_MESSAGES]
        .as_str()
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no {VISIBLE_MESSAGES}: {read}"))
}

/// How many messages the queue `url` addresses holds at all: the ones it can hand over now and
/// the ones in flight with a consumer.
fn held_messages(emulator: &Started, case: &str, url: &str) -> u64 {
    let read = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "AttributeNames": [VISIBLE_MESSAGES, IN_FLIGHT_MESSAGES],
        }),
    );
    [VISIBLE_MESSAGES, IN_FLIGHT_MESSAGES]
        .iter()
        .map(|name| {
            read["Attributes"][name]
                .as_str()
                .and_then(|count| count.parse::<u64>().ok())
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the queue reports no {name}: {read}")
                })
        })
        .sum()
}

/// Look until the queue `url` addresses holds nothing at all, which is what a batch the mapping
/// polled and its function PROCESSED leaves behind: the delete the pass makes follows the
/// invocation, so this is the condition that says the pass is over.
fn drained(emulator: &Started, case: &str, url: &str) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let held = held_messages(emulator, case, url);
        if held == 0 {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the message the invocation processed must be deleted from the queue, \
             which still holds {held}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The downstream table, created and waited out to `ACTIVE` — the status a table serves writes
/// in, which the clock owes after the create.
fn given_table(emulator: &Started, case: &str, name: &str) -> String {
    dynamodb(
        emulator,
        case,
        "CreateTable",
        &json!({
            "TableName": name,
            "KeySchema": [{ "AttributeName": KEY, "KeyType": "HASH" }],
            "AttributeDefinitions": [{ "AttributeName": KEY, "AttributeType": "S" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    );
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = dynamodb(emulator, case, "DescribeTable", &json!({ "TableName": name }));
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return described["Table"]["TableArn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no TableArn in {described}"))
                .to_string();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the table {name:?} never became ACTIVE, last read {described}; the \
             log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The item the table holds under `key`, or [`Value::Null`] when it holds none.
fn held_item(emulator: &Started, case: &str, table: &str, key: &str) -> Value {
    let read = dynamodb(
        emulator,
        case,
        "GetItem",
        &json!({ "TableName": table, "Key": { KEY: { "S": key } } }),
    );
    read.get("Item").cloned().unwrap_or(Value::Null)
}

/// Attach `document` to the queue `url` addresses as its `Policy`, or — for `None` — remove the
/// attribute, which "you can remove … by setting it to an empty string".
fn set_queue_policy(emulator: &Started, case: &str, url: &str, document: Option<&Value>) {
    let policy = document.map(Value::to_string).unwrap_or_default();
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    );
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
            "case {case:?}: the mapping {uuid} never reported {state}, last read {status} \
             {read}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Look until the handler's item for `body` is in the table, and answer it.
fn delivered_item(emulator: &Started, case: &str, table: &str, body: &str) -> Value {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let held = held_item(emulator, case, table, body);
        if held != Value::Null {
            return held;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the mapping must hand its function the message it polled and the \
             handler writes one item per record, so the table must come to hold one for \
             {body:?}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The stack this suite deploys: the execution role Lambda reads each source queue as and the
/// handler writes as, and the consumer running as it.
///
/// The grant names the three calls Lambda makes to consume a queue on the function's behalf —
/// the set AWS's own `AWSLambdaSQSQueueExecutionRole` grants, on THESE sources alone — the log
/// writes an execution role carries, and the ONE write the handler itself makes, on the
/// downstream table alone. So every refusal below rests on the QUEUE's own document: nothing
/// the role is short of could explain it.
fn wiring(queue_arns: &[String], table: &str, table_arn: &str) -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ConsumerRole": {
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
                        "PolicyName": "consume-the-sources-and-write-the-table",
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
                                    "Resource": queue_arns,
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": "dynamodb:PutItem",
                                    "Resource": table_arn,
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
            "Consumer": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": ["ConsumerRole", "Arn"] },
                    "Environment": { "Variables": { TABLE_VARIABLE: table } },
                    "Code": { "ZipFile": WRITING_HANDLER },
                },
            },
        },
        "Outputs": {
            "FunctionName": { "Value": { "Ref": "Consumer" } },
            "RoleArn": { "Value": { "Fn::GetAtt": ["ConsumerRole", "Arn"] } },
        },
    })
}

/// Who a row's one `Deny` names, and in which spelling of the `Principal` element.
#[derive(Clone, Copy, Debug)]
enum Named {
    /// Every principal, through the whole-element `"*"`.
    EveryPrincipal,
    /// Every principal, through the `AWS` key's own `"*"`: the other spelling of it.
    EveryAwsPrincipal,
    /// The whole account consuming the queue, by its root-user ARN.
    AccountRoot,
    /// The function's execution role itself.
    ExecutionRole,
}

impl Named {
    /// The `Principal` element this names, for a chain whose execution role is `role_arn`.
    fn element(self, role_arn: &str) -> Value {
        match self {
            Self::EveryPrincipal => json!("*"),
            Self::EveryAwsPrincipal => json!({ "AWS": "*" }),
            Self::AccountRoot => json!({ "AWS": account_root_of(role_arn) }),
            Self::ExecutionRole => json!({ "AWS": role_arn }),
        }
    }
}

/// The root-user ARN of the account `arn` belongs to, which is one of the two spellings a
/// statement names a whole ACCOUNT by: the fifth colon-separated field of an ARN is its account.
fn account_root_of(arn: &str) -> String {
    let account = arn
        .split(':')
        .nth(4)
        .filter(|account| !account.is_empty())
        .unwrap_or_else(|| panic!("the ARN {arn:?} carries no account"));
    format!("arn:aws:iam::{account}:root")
}

/// One row: who its `Deny` names, and whether that statement is about the queue's READERS —
/// which is what decides both the poller's reads and this suite's own receive.
struct Row {
    case: &'static str,
    slug: &'static str,
    named: Named,
    /// Whether the statement withholds the reads consuming the queue takes.
    withholds: bool,
}

fn rows() -> [Row; 4] {
    [
        Row {
            case: "the queue denies the receive to every principal",
            slug: "every",
            named: Named::EveryPrincipal,
            withholds: true,
        },
        Row {
            case: "the queue denies the receive to every principal named under the AWS key",
            slug: "every-aws",
            named: Named::EveryAwsPrincipal,
            withholds: true,
        },
        Row {
            case: "the queue denies the receive to the consuming account's root",
            slug: "account-root",
            named: Named::AccountRoot,
            withholds: true,
        },
        Row {
            case: "the queue denies the receive to the execution role itself",
            slug: "role",
            named: Named::ExecutionRole,
            withholds: false,
        },
    ]
}

/// The document a row attaches to its own queue: one `Deny` of the receive, naming its
/// principal, on that queue.
fn document(row: &Row, role_arn: &str, queue_arn: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Deny",
            "Principal": row.named.element(role_arn),
            "Action": RECEIVE_ACTION,
            "Resource": queue_arn,
        }],
    })
}

/// The sentence Amazon SQS refuses such a call with: the principal the call speaks for, the
/// action it performs — case-folded, as this service words a refusal — the queue it addressed,
/// and the document the decision rested on.
fn refusal(caller: &str, queue_arn: &str) -> String {
    format!(
        "User: {caller} is not authorized to perform: {} on resource: {queue_arn} with an \
         explicit deny in a resource-based policy",
        RECEIVE_ACTION.to_lowercase()
    )
}

/// RULE: on the emulator a client STARTS, the source queue's own `Policy` decides the reads its
/// mapping's poller makes — a `Deny` about the queue's READERS withholds them, so nothing is
/// delivered, invoked or taken off the queue while it stands, and the same statement refuses the
/// caller's own receive with 403 `AccessDenied`; a `Deny` aimed at the execution role alone
/// withholds none of them; and a message withheld is delivered once the document is gone.
#[test]
fn a_queue_policy_deny_suppresses_its_mappings_delivery_on_the_emulator_a_client_starts() {
    let setup = "a consumer per statement about the queue's readers";
    let emulator = Started::start();
    let caller = caller_arn(&emulator, setup);

    let queues: Vec<(String, String)> = rows()
        .iter()
        .map(|row| given_queue(&emulator, setup, &format!("{STACK}-{}", row.slug)))
        .collect();
    let table = format!("{STACK}-items");
    let table_arn = given_table(&emulator, setup, &table);

    let queue_arns: Vec<String> = queues.iter().map(|(_, arn)| arn.clone()).collect();
    let template = wiring(&queue_arns, &table, &table_arn).to_string();
    let outputs = deployed(&emulator, setup, STACK, &template);
    let function = output(&outputs, setup, "FunctionName");
    let role_arn = output(&outputs, setup, "RoleArn");

    // One mapping per queue, each polling one message per batch, all of them Enabled before any
    // document is in force — so every row starts from a pipe that is known to work.
    let mut uuids = Vec::new();
    for ((_, queue_arn), row) in queues.iter().zip(rows()) {
        let (status, created) = lambda(
            &emulator,
            "POST",
            MAPPINGS_URI,
            Some(&json!({
                "FunctionName": function,
                "EventSourceArn": queue_arn,
                "BatchSize": 1,
                "Enabled": true,
            })),
        );
        assert_eq!(
            status,
            202,
            "case {:?}: CreateEventSourceMapping must answer 202, got {status} with {created}; \
             the log:\n{}",
            row.case,
            emulator.log()
        );
        let uuid = created["UUID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: the mapping reports no UUID: {created}", row.case))
            .to_string();
        await_state(&emulator, row.case, &uuid, STATE_ENABLED);
        uuids.push(uuid);
    }

    // The calibration: with nothing in force every mapping consumes what it is sent, so the
    // handler's item is in the table for each of them.
    for ((url, queue_arn), row) in queues.iter().zip(rows()) {
        let body = format!("calibration-{}", row.slug);
        sqs(
            &emulator,
            row.case,
            "SendMessage",
            &json!({ "QueueUrl": url, "MessageBody": &body }),
        );
        let delivered = delivered_item(&emulator, row.case, &table, &body);
        assert_eq!(
            delivered,
            json!({ KEY: { "S": body }, SOURCE_ATTRIBUTE: { "S": queue_arn } }),
            "case {:?}: the calibration record must reach the handler and be written with the \
             source it came from, got {delivered}",
            row.case
        );
        // And the pass that delivered it deleted it, which is what leaves each row's own counts
        // below about the one message its document is in force for.
        drained(&emulator, row.case, url);
    }

    for (((url, queue_arn), row), uuid) in queues.iter().zip(rows()).zip(&uuids) {
        let case = row.case;
        let document = document(&row, &role_arn, queue_arn);
        set_queue_policy(&emulator, case, url, Some(&document));
        let body = format!("fenced-{}", row.slug);
        sqs(
            &emulator,
            case,
            "SendMessage",
            &json!({ "QueueUrl": url, "MessageBody": &body }),
        );
        let expected = json!({ KEY: { "S": &body }, SOURCE_ATTRIBUTE: { "S": queue_arn } });

        if !row.withholds {
            // A statement about an identity the poller is NOT withholds none of its reads, so
            // the delivery runs on under it.
            let delivered = delivered_item(&emulator, case, &table, &body);
            assert_eq!(
                delivered, expected,
                "case {case:?}: the statement is about the calls that role itself signs and not \
                 about the poller's reads, so the handler must have written {expected}, got \
                 {delivered}"
            );
            // And it is about nobody else either: this suite's own receive is served.
            let (status, served) = sqs_call(
                &emulator,
                "ReceiveMessage",
                &json!({ "QueueUrl": url, "VisibilityTimeout": 0 }),
            );
            assert_eq!(
                status, 200,
                "case {case:?}: a deny naming another principal decides nothing about this \
                 caller's own receive, got {status} with {served}"
            );
            continue;
        }

        // The same statement refuses the CALLER's own receive, because a resource-based policy
        // decides every principal's call on the resource.
        let (status, refused) = sqs_call(&emulator, "ReceiveMessage", &json!({ "QueueUrl": url }));
        let shape = refused["__type"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            (status, shape.contains(ACCESS_DENIED_SHAPE)),
            (ACCESS_DENIED_STATUS, true),
            "case {case:?}: the queue's own deny must refuse this caller's receive with \
             {ACCESS_DENIED_STATUS} {ACCESS_DENIED_SHAPE}, got {status} with {refused}"
        );
        assert_eq!(
            refused["Message"].as_str().or(refused["message"].as_str()),
            Some(refusal(&caller, queue_arn).as_str()),
            "case {case:?}: that refusal names this caller, the action it performed and the \
             queue it addressed, got {refused}"
        );

        // And the poller's own read is withheld just as silently: nothing is delivered however
        // long this looks, the message is still the queue's own to hand over, and the mapping is
        // the enabled mapping it was.
        let quiet_until = Instant::now() + QUIET_WINDOW;
        loop {
            let held = held_item(&emulator, case, &table, &body);
            assert_eq!(
                held,
                Value::Null,
                "case {case:?}: the queue denies its readers the receive, so no delivery may be \
                 made and the table must hold nothing for {body:?}, got {held}; the log:\n{}",
                emulator.log()
            );
            if Instant::now() >= quiet_until {
                break;
            }
            std::thread::sleep(LOOK_INTERVAL);
        }
        let waiting = visible(&emulator, case, url);
        assert_eq!(
            waiting, 1,
            "case {case:?}: a withheld read takes nothing out of the queue, so the message must \
             still be waiting on it, got {waiting} visible"
        );
        let (status, reading) = lambda(&emulator, "GET", &format!("{MAPPINGS_URI}/{uuid}"), None);
        assert_eq!(
            (status, reading["State"].as_str()),
            (200, Some(STATE_ENABLED)),
            "case {case:?}: nothing of the withhold reaches a caller watching the mapping, which \
             must still report {STATE_ENABLED}, got {status} with {reading}"
        );

        // The document is read afresh on every pass, so removing it releases that same message.
        set_queue_policy(&emulator, case, url, None);
        let released = delivered_item(&emulator, case, &table, &body);
        assert_eq!(
            released, expected,
            "case {case:?}: with the document gone the withheld message must be delivered, \
             expected {expected}, got {released}"
        );
    }
}

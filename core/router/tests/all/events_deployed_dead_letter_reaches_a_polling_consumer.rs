// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation-deployed EventBridge rule whose Amazon SQS target carries a
//! `DeadLetterConfig` makes every stage of its pipeline OBSERVABLE to the consumer that reads
//! it: the stack settles to a terminal status carrying the outputs that name both queues, the
//! target reads back with its per-target documents, and the envelope the target queue's own
//! policy refused is on the dead-letter queue by the time `PutEvents` answers — so the FIRST
//! receive a consumer makes hands it over, with no later call, retry timer or further poll
//! owed. End to end over the real `MultiServiceRouter` with CloudFormation, EventBridge and
//! Amazon SQS mounted on one engine.
//!
//! The rule pinned here: a delivery EventBridge could not hand over is dead-lettered by the
//! `PutEvents` call that decided it, so the dead letter is already enqueued when that call
//! answers; and a receive's wait — the `WaitTimeSeconds` the request names, or the queue's own
//! `ReceiveMessageWaitTimeSeconds` when the request names none — bounds only how long an EMPTY
//! queue is waited on ("the duration (in seconds) for which the call waits for a message to
//! arrive in the queue before returning. If a message is available, the call returns sooner
//! than `WaitTimeSeconds`", `ReceiveMessageRequest$WaitTimeSeconds`), so it never delays a
//! message already there and a wait that does expire still ANSWERS, carrying no `Messages`.
//! That is what makes the whole deployed pipeline reach a verdict for a consumer polling it:
//! the same stack update that grants the target queue the send restores delivery, and the
//! event published after it is handed over by the first receive on the target queue just the
//! same.
//!
//! The rows differ along what the rule generalises over and nothing else — the form the
//! consumer's wait takes: none at all on either the request or the queue (a short poll), a
//! zero named on the request, the five seconds a long-polling consumer names, the longest wait
//! the queue attribute publishes ("an integer from 0 to 20 (seconds)",
//! `SetQueueAttributesRequest$Attributes`), that longest wait supplied by the QUEUE rather
//! than by the request, and a request naming zero over a queue whose own wait is that
//! maximum. Every row is read on the queue a client reads, with the projection a dead-letter
//! consumer uses (`MaxNumberOfMessages` 10, every message attribute).
//!
//! Three crates have to agree for that to hold — CloudFormation provisions the bus, the two
//! queues, the dead-letter queue's policy and the rule with its per-target
//! `RetryPolicy`/`DeadLetterConfig`; EventBridge decides the send against the target queue's
//! document and parks what it could not hand over; Amazon SQS holds both queues and serves
//! every wait form — so the suite lives here rather than in any one crate.
//!
//! `tests/all/cloudformation_events_queue_target_dead_letter_boundary.rs` is the suite for
//! WHAT that dead letter says and which document shapes admit the send; this one is the suite
//! for the dead letter being THERE for the consumer's first look, under every wait form a
//! consumer reads it with.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, outputs_of};

/// The Region every request here is signed for — the one `wait_for_stack_status` polls in.
const REGION: &str = "us-east-1";

/// The one stack this suite deploys.
const STACK: &str = "events-dlq-polling-consumer";

/// The `source` the deployed rule matches on.
const SOURCE: &str = "sim2real.events.dlq.polling-consumer";

/// The `detail-type` every event this suite publishes carries.
const DETAIL_TYPE: &str = "Dead Letter Polling Probe";

/// The service principal EventBridge hands a resource-policy-governed target over as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The action a delivery to a queue target performs on that queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The stack statuses this suite waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The per-target retry bounds the template declares, which the deployed target must read
/// back with.
const MAXIMUM_RETRY_ATTEMPTS: i64 = 3;
const MAXIMUM_EVENT_AGE_IN_SECONDS: i64 = 3600;

/// The dead-letter message attributes "EventBridge adds … to the dead-letter message".
const RULE_ARN_ATTRIBUTE: &str = "RULE_ARN";
const TARGET_ARN_ATTRIBUTE: &str = "TARGET_ARN";
const ERROR_CODE_ATTRIBUTE: &str = "ERROR_CODE";
const ERROR_MESSAGE_ATTRIBUTE: &str = "ERROR_MESSAGE";

/// The class EventBridge records for a delivery the target's own document refused: the class of
/// the code Amazon SQS answered under, which is its own not-found one, because it does not
/// disclose a queue it will not let the caller write to.
const NO_RESOURCE: &str = "NO_RESOURCE";

/// The fixed sentence that answer carries, with the status and the error code beside it
/// (`smithy_query(query="shape", shape="QueueDoesNotExist",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`)
/// — stated here rather than read from any implementation, so a wrong answer cannot make this
/// suite pass.
const QUEUE_NOT_DISCLOSED_SENTENCE: &str =
    "The specified queue does not exist or you do not have access to it.";
const QUEUE_NOT_DISCLOSED_CODE: &str = "AWS.SimpleQueueService.NonExistentQueue";
const QUEUE_NOT_DISCLOSED_STATUS: u16 = 400;

/// What closes that answer, after the id of the refused call.
const ANSWER_TAIL: &str = "; Proxy: null)";

/// The whole of that answer up to the id of the ONE refused call: its fixed text inside the
/// metadata block naming that service, the status and the code.
fn withheld_answer_head() -> String {
    format!(
        "{QUEUE_NOT_DISCLOSED_SENTENCE} (Service: AmazonSQS; Status Code: \
         {QUEUE_NOT_DISCLOSED_STATUS}; Error Code: {QUEUE_NOT_DISCLOSED_CODE}; Request ID: "
    )
}

/// The queue attribute a receive's wait defaults from: "the length of time, in seconds, for
/// which a `ReceiveMessage` action waits for a message to arrive. Valid values: An integer from
/// 0 to 20 (seconds). Default: 0" (`SetQueueAttributesRequest$Attributes`).
const RECEIVE_MESSAGE_WAIT_TIME_SECONDS: &str = "ReceiveMessageWaitTimeSeconds";

/// The bounds that attribute publishes: the default a queue carries, and the longest wait it
/// admits.
const NO_WAIT: i64 = 0;
const LONGEST_WAIT: i64 = 20;

/// The wait a long-polling consumer of a dead-letter queue names.
const CONSUMERS_WAIT: i64 = 5;

/// The smallest non-zero wait the attribute admits, used for the one receive here that is made
/// on a queue holding nothing: it is the SERVICE's own wait, named so the empty long poll is
/// shown to end in an answer rather than to hang.
const SHORTEST_NON_ZERO_WAIT: i64 = 1;

/// How many messages a dead-letter consumer asks for at once.
const BATCH: i64 = 10;

/// CloudFormation, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One CloudFormation `awsQuery` call that must answer 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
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
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with {text}"
    );
    text
}

/// One `X-Amz-Target` RPC call that must answer 200, as its parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`).
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`).
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "sqs", "AmazonSQS", "1.0", operation, body).await
}

/// ONE receive on the queue at `url`, in the projection a dead-letter consumer reads with, and
/// everything it handed over. `wait` is the `WaitTimeSeconds` the request names, or `None` for
/// a request that names none and so takes the queue's own.
async fn receive(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait: Option<i64>,
) -> Vec<Value> {
    let mut body = json!({
        "QueueUrl": url,
        "MaxNumberOfMessages": BATCH,
        "MessageAttributeNames": ["All"],
    });
    if let Some(wait) = wait {
        body["WaitTimeSeconds"] = json!(wait);
    }
    let answered = sqs(router, case, "ReceiveMessage", &body).await;
    answered["Messages"].as_array().cloned().unwrap_or_default()
}

/// Put the queue at `url` on the wait `seconds`, and read it back: the row's queue-side wait is
/// in force only if the queue reports it.
async fn put_queue_on_wait(router: &MultiServiceRouter, case: &str, url: &str, seconds: i64) {
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "Attributes": { RECEIVE_MESSAGE_WAIT_TIME_SECONDS: seconds.to_string() },
        }),
    )
    .await;
    let read_back = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "AttributeNames": [RECEIVE_MESSAGE_WAIT_TIME_SECONDS],
        }),
    )
    .await;
    let reported = read_back["Attributes"][RECEIVE_MESSAGE_WAIT_TIME_SECONDS]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        reported,
        seconds.to_string(),
        "case {case:?}: expected the queue to report the wait it was put on, got \
         {read_back}"
    );
}

/// Take `message` off the queue at `url`, so the next receive there reports what arrived after
/// it rather than the same message again.
async fn delete(router: &MultiServiceRouter, case: &str, url: &str, message: &Value) {
    let handle = message["ReceiptHandle"].as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected a received message to carry a ReceiptHandle, got {message:?}")
    });
    sqs(
        router,
        case,
        "DeleteMessage",
        &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
    )
    .await;
}

/// The string value of one message attribute.
fn attribute(message: &Value, name: &str) -> String {
    message["MessageAttributes"][name]["StringValue"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Publish one matching entry onto `bus` and answer the `EventId` EventBridge minted for it:
/// the envelope a target is handed — and the one a dead letter parks — carries that id as its
/// `id`.
async fn publish(router: &MultiServiceRouter, case: &str, bus: &str, marker: &str) -> String {
    let answered = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "EventBusName": bus,
                "Detail": json!({ "probe": marker }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the entry to be accepted, got {answered}"
    );
    answered["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the accepted entry to carry an EventId, got {answered}")
        })
        .to_string()
}

/// One row of the table: the wait form the consumer reads the queue with.
struct Row {
    case: &'static str,
    /// The `WaitTimeSeconds` the receive names, or `None` for a receive that names none.
    request_wait: Option<i64>,
    /// The `ReceiveMessageWaitTimeSeconds` the queue is put on before the receive.
    queue_wait: i64,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a short poll: no wait on the request and none on the queue",
            request_wait: None,
            queue_wait: NO_WAIT,
        },
        Row {
            case: "a wait of zero named on the request",
            request_wait: Some(NO_WAIT),
            queue_wait: NO_WAIT,
        },
        Row {
            case: "the five-second wait a long-polling consumer names",
            request_wait: Some(CONSUMERS_WAIT),
            queue_wait: NO_WAIT,
        },
        Row {
            case: "the longest wait the attribute admits, named on the request",
            request_wait: Some(LONGEST_WAIT),
            queue_wait: NO_WAIT,
        },
        Row {
            case: "no wait on the request, the queue's own supplying the longest one",
            request_wait: None,
            queue_wait: LONGEST_WAIT,
        },
        Row {
            case: "a request naming no wait at all over a queue whose own wait is the longest",
            request_wait: Some(NO_WAIT),
            queue_wait: LONGEST_WAIT,
        },
    ]
}

/// One statement allowing this service the send on the queue `logical_id` declares.
fn grant(logical_id: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": SEND_MESSAGE,
            "Resource": { "Fn::GetAtt": [logical_id, "Arn"] },
        }],
    })
}

/// The template this suite deploys: a custom event bus, the target queue, the dead-letter
/// queue with a grant on IT alone, and a rule on that bus whose one target is the target
/// queue, carrying a `RetryPolicy` and the `DeadLetterConfig` naming the dead-letter queue.
///
/// `restored` is `false` for the create — where the target queue carries no document at all —
/// and `true` for the update that adds the queue policy granting it the send.
fn template(restored: bool) -> String {
    let mut resources = json!({
        "Bus": {
            "Type": "AWS::Events::EventBus",
            "Properties": { "Name": format!("{STACK}-bus") },
        },
        "Queue": {
            "Type": "AWS::SQS::Queue",
            "Properties": { "QueueName": format!("{STACK}-target") },
        },
        "Dlq": {
            "Type": "AWS::SQS::Queue",
            "Properties": { "QueueName": format!("{STACK}-dlq") },
        },
        "DlqPolicy": {
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": "Dlq" }],
                "PolicyDocument": grant("Dlq"),
            },
        },
        "Rule": {
            "Type": "AWS::Events::Rule",
            "Properties": {
                "Name": format!("{STACK}-rule"),
                "EventBusName": { "Ref": "Bus" },
                "EventPattern": { "source": [SOURCE] },
                "State": "ENABLED",
                "Targets": [{
                    "Id": "queue",
                    "Arn": { "Fn::GetAtt": ["Queue", "Arn"] },
                    "RetryPolicy": {
                        "MaximumRetryAttempts": MAXIMUM_RETRY_ATTEMPTS,
                        "MaximumEventAgeInSeconds": MAXIMUM_EVENT_AGE_IN_SECONDS,
                    },
                    "DeadLetterConfig": { "Arn": { "Fn::GetAtt": ["Dlq", "Arn"] } },
                }],
            },
        },
    });
    if restored {
        resources["QueuePolicy"] = json!({
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": "Queue" }],
                "PolicyDocument": grant("Queue"),
            },
        });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            "QueueUrl": { "Value": { "Ref": "Queue" } },
            "QueueArn": { "Value": { "Fn::GetAtt": ["Queue", "Arn"] } },
            "DlqUrl": { "Value": { "Ref": "Dlq" } },
            "DlqArn": { "Value": { "Fn::GetAtt": ["Dlq", "Arn"] } },
            "RuleName": { "Value": { "Ref": "Rule" } },
            "RuleArn": { "Value": { "Fn::GetAtt": ["Rule", "Arn"] } },
            "BusName": { "Value": { "Ref": "Bus" } },
        },
    })
    .to_string()
}

/// The dead letter the deployed pipeline parks is there for the consumer's FIRST receive under
/// every wait form, nothing reaches the target queue the stack granted nothing, and the stack
/// update that grants it the send makes the next matching event arrive there — read with those
/// same wait forms.
#[tokio::test]
async fn a_deployed_dead_letter_is_there_for_the_first_receive_under_every_wait_form() {
    let case = "the deployed pipeline";
    let router = build_router();
    let account = engine::emulator_account_id();

    cloudformation(
        &router,
        case,
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template(false))],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, STACK, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {status} with {described}"
    );
    let outputs = outputs_of(&described);
    let published = |name: &str| {
        outputs.get(name).cloned().unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish {name}, got {described}")
        })
    };
    let queue_url = published("QueueUrl");
    let queue_arn = published("QueueArn");
    let dlq_url = published("DlqUrl");
    let dlq_arn = published("DlqArn");
    let rule_name = published("RuleName");
    let rule_arn = published("RuleArn");
    let bus = published("BusName");
    assert_eq!(
        rule_arn,
        format!("arn:aws:events:{REGION}:{account}:rule/{bus}/{rule_name}"),
        "case {case:?}: expected the deployed rule on a custom bus to carry that bus in its \
         ARN, got {rule_arn:?}"
    );

    // The deployed target reads back with both per-target documents, which is what the
    // dead-letter path is governed by.
    let listed = events(
        &router,
        case,
        "ListTargetsByRule",
        &json!({ "Rule": rule_name, "EventBusName": bus }),
    )
    .await;
    let targets = listed["Targets"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        targets.len(),
        1,
        "case {case:?}: expected the deployed rule to carry exactly one target, got {listed}"
    );
    let target = &targets[0];
    assert_eq!(
        target["Arn"].as_str(),
        Some(queue_arn.as_str()),
        "case {case:?}: expected the target to name the deployed queue, got {listed}"
    );
    assert_eq!(
        target["RetryPolicy"],
        json!({
            "MaximumRetryAttempts": MAXIMUM_RETRY_ATTEMPTS,
            "MaximumEventAgeInSeconds": MAXIMUM_EVENT_AGE_IN_SECONDS,
        }),
        "case {case:?}: expected the target to read back with its RetryPolicy, got {listed}"
    );
    assert_eq!(
        target["DeadLetterConfig"]["Arn"].as_str(),
        Some(dlq_arn.as_str()),
        "case {case:?}: expected the target's DeadLetterConfig to name the deployed \
         dead-letter queue, got {listed}"
    );

    // Every row: the envelope the target queue's want of a document refused is on the
    // dead-letter queue when `PutEvents` answers, so the FIRST receive — made with this row's
    // wait form and no looking again — hands it over.
    for row in rows() {
        let case = row.case;
        put_queue_on_wait(&router, case, &dlq_url, row.queue_wait).await;
        let withheld = publish(&router, case, &bus, case).await;
        let parked = receive(&router, case, &dlq_url, row.request_wait).await;
        assert_eq!(
            parked.len(),
            1,
            "case {case:?}: expected the first receive on the dead-letter queue to hand over \
             exactly the one dead letter, got {parked:?}"
        );
        let dead_letter = &parked[0];
        assert!(
            dead_letter["Body"]
                .as_str()
                .is_some_and(|body| body.contains(&withheld)),
            "case {case:?}: expected the dead-lettered body to be the envelope carrying the \
             published event's id {withheld:?}, got {dead_letter:?}"
        );
        for (name, expected) in [
            (RULE_ARN_ATTRIBUTE, rule_arn.clone()),
            (TARGET_ARN_ATTRIBUTE, queue_arn.clone()),
            (ERROR_CODE_ATTRIBUTE, NO_RESOURCE.to_string()),
        ] {
            let actual = attribute(dead_letter, name);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the dead letter's {name} {expected:?}, got {actual:?} \
                 in {dead_letter:?}"
            );
        }
        let reported = attribute(dead_letter, ERROR_MESSAGE_ATTRIBUTE);
        let head = withheld_answer_head();
        assert!(
            reported.starts_with(head.as_str()) && reported.ends_with(ANSWER_TAIL),
            "case {case:?}: expected the dead letter's {ERROR_MESSAGE_ATTRIBUTE} to be the \
             answer that service gives a send it will not disclose the queue of, got \
             {reported:?}"
        );
        // What varies in that answer is the id of the ONE refused call, and nothing else: an
        // AWS request id is a UUID in the canonical 8-4-4-4-12 form.
        let request_id = reported
            .strip_prefix(head.as_str())
            .and_then(|rest| rest.strip_suffix(ANSWER_TAIL))
            .unwrap_or_default();
        let widths: Vec<usize> = request_id.split('-').map(str::len).collect();
        assert_eq!(
            widths,
            vec![8, 4, 4, 4, 12],
            "case {case:?}: expected the refused call's own request id between the fixed text, \
             got {request_id:?}"
        );
        delete(&router, case, &dlq_url, dead_letter).await;

        // Nothing reached the queue no document admits the send to. Read with no wait at all,
        // because what such a queue holds is settled by the `PutEvents` that has already
        // answered.
        let delivered = receive(&router, case, &queue_url, Some(NO_WAIT)).await;
        assert!(
            delivered.is_empty(),
            "case {case:?}: expected nothing on the target queue no document admits the send \
             to, got {delivered:?}"
        );
    }

    // A wait that DOES expire still answers, carrying no messages: the service's own wait on a
    // queue holding nothing ends in an answer rather than leaving the consumer with nothing to
    // read.
    let expired = receive(&router, case, &queue_url, Some(SHORTEST_NON_ZERO_WAIT)).await;
    assert!(
        expired.is_empty(),
        "case {case:?}: expected a wait on a queue holding nothing to answer with no messages, \
         got {expired:?}"
    );

    // The dead-letter queue goes back to the wait it was created with, so the update below
    // changes only what the template changes.
    put_queue_on_wait(&router, case, &dlq_url, NO_WAIT).await;

    // The update adds only the missing grant: the rule and the queues stay where they are.
    cloudformation(
        &router,
        case,
        "UpdateStack",
        &[("StackName", STACK), ("TemplateBody", &template(true))],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, STACK, UPDATE_COMPLETE).await;
    assert_eq!(
        status, UPDATE_COMPLETE,
        "case {case:?}: expected the update to settle, got {status} with {described}"
    );
    let updated = outputs_of(&described);
    for (name, expected) in [
        ("RuleArn", &rule_arn),
        ("QueueArn", &queue_arn),
        ("QueueUrl", &queue_url),
        ("DlqUrl", &dlq_url),
    ] {
        let actual = updated.get(name).cloned().unwrap_or_default();
        assert_eq!(
            actual, *expected,
            "case {case:?}: expected the update to leave the {name} output unchanged at \
             {expected:?}, got {actual:?}"
        );
    }

    // Every row again, on the queue the update granted the send: the delivery is there for the
    // first receive just as the dead letter was, and nothing is dead-lettered any more.
    for row in rows() {
        let case = row.case;
        put_queue_on_wait(&router, case, &queue_url, row.queue_wait).await;
        let restored = publish(&router, case, &bus, case).await;
        let delivered = receive(&router, case, &queue_url, row.request_wait).await;
        assert_eq!(
            delivered.len(),
            1,
            "case {case:?}: expected the first receive on the target queue to hand over \
             exactly the restored delivery, got {delivered:?}"
        );
        assert!(
            delivered[0]["Body"]
                .as_str()
                .is_some_and(|body| body.contains(&restored)),
            "case {case:?}: expected the event published after the update to be delivered to \
             the target queue, got {delivered:?}"
        );
        delete(&router, case, &queue_url, &delivered[0]).await;

        let parked = receive(&router, case, &dlq_url, Some(NO_WAIT)).await;
        assert!(
            parked.is_empty(),
            "case {case:?}: expected a delivery the target accepted to dead-letter nothing, \
             got {parked:?}"
        );
    }
}

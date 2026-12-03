// SPDX-License-Identifier: CC0-1.0

//! An alarm STATE CHANGE that the Amazon SQS target of its EventBridge rule will not take is
//! dead-lettered under the class of the ANSWER that target's own service gave.
//!
//! The RULE asserted here: **EventBridge assumes no role for a queue target — "for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based
//! policies" (`PutTargets`) — so the documents in force over the destination decide the send, and
//! the dead letter's `ERROR_CODE` is the class of the error code the destination's service
//! answered that send with: the RESOURCE class for a not-found code and the PERMISSION class for
//! an authorization code, whatever form the withholding took. Amazon SQS models no authorization
//! failure on `SendMessage` at all — its errors are `InvalidAddress`, `InvalidMessageContents`,
//! `InvalidSecurity`, the `Kms*` family, `QueueDoesNotExist`, `RequestThrottled` and
//! `UnsupportedOperation` (`smithy_query(query="operation", operation="SendMessage",
//! model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`)
//! — because it does not disclose a queue it will not let the caller write to: every send the
//! queue's own document withheld, an explicit `Deny` and a missing `Allow` alike, is answered
//! `QueueDoesNotExist`, HTTP 400 under the `awsQueryError` code
//! `AWS.SimpleQueueService.NonExistentQueue` (`smithy_query(query="shape",
//! shape="QueueDoesNotExist", model_path="...")`), so such a delivery is the RESOURCE class. The
//! one refusal of a send that service answers as an authorization failure is the key an encrypted
//! queue's messages are sealed under, which it relays under `KMS.AccessDeniedException` — so that
//! delivery is the PERMISSION class.** The dead-letter message attributes themselves are not
//! modelled, so the token and the sentence below are stated here as text.
//!
//! The producer is this service's own emission: every change of an alarm's `StateValue` publishes
//! one `aws.cloudwatch` / `CloudWatch Alarm State Change` event onto the account's default bus, so
//! the event a rule matches here is the one a client's `SetAlarmState` really made — and the
//! outcome is read where a client reads it, off the message attributes of the dead letter on the
//! target's `DeadLetterConfig` queue.
//!
//! The rows differ along what the rule generalises over — the FORM in which the destination
//! withholds the send (no document at all, an explicit `Deny` of the delivering service principal,
//! an explicit `Deny` scoped by `aws:SourceArn` to the delivering rule, a grant to another service
//! principal, a grant of another action, a grant scoped to another rule) and WHICH service answers
//! the refusal (the queue's own document, or the key its messages are sealed under) — and each row
//! states both the class it expects and the code the answer inside its own `ERROR_MESSAGE` must
//! carry, so a row whose class and answer disagreed would fail whichever of the two was wrong.
//!
//! Every row also pins the facts around that one: the same transition reaches the healthy sibling
//! rule's queue, nothing is enqueued on the destination itself, the refused handover is counted on
//! the failing rule's `FailedInvocations` and on no other rule's, and the destination repaired
//! afterwards takes the NEXT transition with nothing else touched.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE reader of the FORM an AWS request id carries, which the refusal inside the dead
// letter's message names the refused call by.
use service_common::query_error_envelope::is_request_id;

// This crate's own wire, queue setup, alarm driver and wait constants, reached rather than
// restated: one definition of how a suite here calls a service and how long it looks.
use crate::harness::{
    given_queue, rpc, set_alarm_state, Emulator, LOOK_INTERVAL, QUIET_WATCH, REGION,
    TARGET_PREFIX, WORK_WAIT,
};

/// The envelope an alarm state change is published under, spelled out here rather than imported,
/// so a wrong constant in the implementation cannot make this suite pass.
const SOURCE: &str = "aws.cloudwatch";
const DETAIL_TYPE: &str = "CloudWatch Alarm State Change";

/// The service principal EventBridge hands a resource-policy-governed target over as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The action a delivery to a queue target performs on that queue, and one it does not.
const SEND_MESSAGE: &str = "sqs:SendMessage";
const OTHER_QUEUE_ACTION: &str = "sqs:ReceiveMessage";

/// The dead-letter message attributes EventBridge adds to an undeliverable event.
const RULE_ARN_ATTRIBUTE: &str = "RULE_ARN";
const TARGET_ARN_ATTRIBUTE: &str = "TARGET_ARN";
const ERROR_CODE_ATTRIBUTE: &str = "ERROR_CODE";
const ERROR_MESSAGE_ATTRIBUTE: &str = "ERROR_MESSAGE";

/// The classes EventBridge reports a refused delivery under, stated here in the test rather than
/// read from any implementation: the permission one for an answer given under an authorization
/// code, the resource one for an answer given under a not-found code.
const NO_PERMISSIONS: &str = "NO_PERMISSIONS";
const NO_RESOURCE: &str = "NO_RESOURCE";

/// The name Amazon SQS's own error metadata carries, and the answer it gives a sender no document
/// in force over the queue permitted: its not-found class, under fixed text in its entirety —
/// nothing of the request, of the queue or of the account appears in it.
const SQS_SERVICE_NAME: &str = "AmazonSQS";
const QUEUE_NOT_DISCLOSED_CODE: &str = "AWS.SimpleQueueService.NonExistentQueue";
const QUEUE_NOT_DISCLOSED_STATUS: &str = "400";
const QUEUE_NOT_DISCLOSED_SENTENCE: &str =
    "The specified queue does not exist or you do not have access to it.";

/// The code that service relays when the key an ENCRYPTED queue's messages are sealed under
/// withholds the data key — the one refusal of a send it really does answer as an authorization
/// failure (`smithy_query(query="shape", shape="KmsAccessDenied",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`)
/// — the HTTP status it answers that under (`KmsAccessDenied` carries `httpError` 400), and the
/// call it is about.
const KEY_WITHHELD_CODE: &str = "KMS.AccessDeniedException";
const KEY_WITHHELD_STATUS: &str = "400";
const DATA_KEY_ACTION: &str = "kms:GenerateDataKey";

/// WHICH codes a queue target's service answers a withheld send under, stated here in the test: the
/// two answers above — the not-found code it gives a sender it has not authorized, because it does
/// not disclose such a queue, and the authorization code it relays for the key an encrypted queue
/// is sealed under. A code outside this list is a refusal no service of a queue delivery answers.
const WITHHELD_SEND_CODES: [&str; 3] = [
    QUEUE_NOT_DISCLOSED_CODE,
    "QueueDoesNotExist",
    KEY_WITHHELD_CODE,
];

/// What opens and closes the metadata block an AWS error carries.
const BLOCK_HEAD: &str = "(Service: ";
const BLOCK_TAIL: &str = "; Proxy: null)";

/// The AWS/Events counters a handover is counted on, the dimensions they are reported under and the
/// bus the rules live on.
const METRIC_NAMESPACE: &str = "AWS/Events";
const FAILED_INVOCATIONS_METRIC: &str = "FailedInvocations";
const INVOCATIONS_METRIC: &str = "Invocations";
const EVENT_BUS_NAME_DIMENSION: &str = "EventBusName";
const RULE_NAME_DIMENSION: &str = "RuleName";
const DEFAULT_EVENT_BUS: &str = "default";

/// The series every row's alarm watches: a namespace of the client's own, because `PutMetricData`
/// refuses an `AWS/` one. Nothing is published into it, and the alarm keeps whatever state it is in
/// while its data is missing ("ignore: the current alarm state is maintained",
/// `PutMetricAlarmInput$TreatMissingData`), so the only transitions below are the ones this suite
/// asks for.
const NAMESPACE: &str = "Custom/AlarmStateChanges";
const METRIC: &str = "Backlog";
const TREAT_MISSING: &str = "ignore";

/// The period those alarms aggregate over, as the modelled seconds member carries it.
const PERIOD: i64 = 60;

/// The two states each row drives the alarm through: the transition whose delivery is refused, and
/// the transition after the repair.
const ALARM: &str = "ALARM";
const OK: &str = "OK";

/// The state a new alarm reports, which the refused transition moves it out of.
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";


/// CloudWatch, EventBridge, Amazon SQS and KMS over ONE engine, as `core/router/src/lib.rs` mounts
/// them: the publication this service makes through the in-process callback reaches EventBridge's
/// own handler, which matches it against this account's rules and hands each matching rule's target
/// over to the service that owns it.
fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    Emulator { router, engine }
}

/// One CloudWatch call over this crate's own wire, requiring a 200.
async fn monitoring(emulator: &Emulator, operation: &str, body: &Value) -> Value {
    rpc(emulator, "monitoring", TARGET_PREFIX, operation, body).await
}

/// One Amazon SQS call, requiring a 200: that service serves the same `awsJson` version this one
/// does, so this crate's wire serves it too.
async fn sqs(emulator: &Emulator, operation: &str, body: &Value) -> Value {
    rpc(emulator, "sqs", "AmazonSQS", operation, body).await
}

/// One `awsJson1_1` call, requiring a 200: EventBridge and KMS both serve that version where this
/// service serves `awsJson1_0`, so the request is built here — the content type is part of it.
async fn json11(
    emulator: &Emulator,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call, requiring a 200.
async fn events(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    json11(emulator, case, "events", "AWSEvents", operation, body).await
}

/// One KMS call, requiring a 200.
async fn kms(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    json11(emulator, case, "kms", "TrentService", operation, body).await
}

/// A statement list wrapped as a policy document.
fn document(statements: Value) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// One statement about a service principal: `effect` of `action` on `resource`, scoped by
/// `condition` when the caller states one.
fn statement(
    effect: &str,
    principal: &str,
    action: &str,
    resource: &str,
    condition: Option<Value>,
) -> Value {
    let mut written = json!({
        "Effect": effect,
        "Principal": { "Service": principal },
        "Action": action,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        written["Condition"] = condition;
    }
    written
}

/// The condition a least-privilege queue policy scopes a grant by: the deliveries of ONE rule.
fn from_rule(rule_arn: &str) -> Value {
    json!({ "ArnEquals": { "aws:SourceArn": rule_arn } })
}

/// The document that admits this delivery's send on `queue_arn` and nothing else — what the
/// dead-letter queue and the sibling rule's queue carry from the start, and what each row's
/// destination is repaired with.
fn admitting(queue_arn: &str) -> String {
    document(json!([statement(
        "Allow",
        EVENTS_PRINCIPAL,
        SEND_MESSAGE,
        queue_arn,
        None,
    )]))
}

/// Write one queue attribute, the way a client governs a queue.
async fn set_queue_attribute(emulator: &Emulator, url: &str, name: &str, value: &str) {
    sqs(
        emulator,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { name: value } }),
    )
    .await;
}

/// A queue called `name` carrying the document that admits this delivery: its url and ARN.
async fn given_admitting_queue(emulator: &Emulator, name: &str) -> (String, String) {
    let (url, arn) = given_queue(emulator, name).await;
    set_queue_attribute(emulator, &url, "Policy", &admitting(&arn)).await;
    (url, arn)
}

/// A customer managed key carrying only the policy `CreateKey` writes, which admits no service
/// principal at all; answers its ARN.
async fn given_key(emulator: &Emulator, case: &str) -> String {
    let created = kms(emulator, case, "CreateKey", &json!({})).await;
    created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a KeyMetadata.Arn in {created}"))
        .to_string()
}

/// The key policy that admits this delivery the data key an encrypted queue's send needs, beside
/// the account root's own authority over the key — the statement `CreateKey` writes and the one a
/// replacement has to keep.
async fn admit_the_data_key(emulator: &Emulator, case: &str, key_arn: &str) {
    let policy = json!({
        "Version": "2012-10-17",
        "Id": "key-default",
        "Statement": [
            {
                "Sid": "Enable IAM policies",
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()) },
                "Action": "kms:*",
                "Resource": "*",
            },
            statement("Allow", EVENTS_PRINCIPAL, "kms:GenerateDataKey*", "*", None),
        ],
    })
    .to_string();
    kms(
        emulator,
        case,
        "PutKeyPolicy",
        &json!({ "KeyId": key_arn, "PolicyName": "default", "Policy": policy }),
    )
    .await;
}

/// The pattern a rule carries to match the STATE changes of ONE alarm.
fn pattern(alarm: &str) -> String {
    json!({
        "source": [SOURCE],
        "detail-type": [DETAIL_TYPE],
        "detail": { "alarmName": [alarm] },
    })
    .to_string()
}

/// An ENABLED rule called `name` matching the state changes of `alarm`, carrying one queue target —
/// dead-lettering to `dead_letter_arn` with no retries when one is stated. Answers the ARN
/// EventBridge reports for the rule, read back from its own state.
async fn given_rule(
    emulator: &Emulator,
    case: &str,
    name: &str,
    alarm: &str,
    queue_arn: &str,
    dead_letter_arn: Option<&str>,
) -> String {
    events(
        emulator,
        case,
        "PutRule",
        &json!({ "Name": name, "EventPattern": pattern(alarm), "State": "ENABLED" }),
    )
    .await;
    let mut target = json!({ "Id": "q", "Arn": queue_arn });
    if let Some(dead_letter_arn) = dead_letter_arn {
        // "MaximumRetryAttempts: the maximum number of retry attempts to make before the request
        // fails" — none, so the refusal below is dead-lettered once.
        target["RetryPolicy"] = json!({ "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 });
        target["DeadLetterConfig"] = json!({ "Arn": dead_letter_arn });
    }
    let wired = events(
        emulator,
        case,
        "PutTargets",
        &json!({ "Rule": name, "Targets": [target] }),
    )
    .await;
    assert_eq!(
        wired["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the queue target of {name:?} to be accepted, got {wired}"
    );
    let described = events(emulator, case, "DescribeRule", &json!({ "Name": name })).await;
    described["Arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an Arn for the rule {name:?} in {described}")
        })
        .to_string()
}

/// The alarm each row drives: a static threshold over a series nothing publishes into. Answers the
/// ARN CloudWatch reports for it.
async fn given_alarm(emulator: &Emulator, case: &str, name: &str) -> String {
    monitoring(
        emulator,
        "PutMetricAlarm",
        &json!({
            "AlarmName": name,
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": [{ "Name": "Row", "Value": name }],
            "Statistic": "Maximum",
            "Period": PERIOD,
            "EvaluationPeriods": 1,
            "Threshold": 1.0,
            "ComparisonOperator": "GreaterThanThreshold",
            "TreatMissingData": TREAT_MISSING,
        }),
    )
    .await;
    let described = monitoring(emulator, "DescribeAlarms", &json!({ "AlarmNames": [name] })).await;
    described["MetricAlarms"][0]["AlarmArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an AlarmArn in {described}"))
        .to_string()
}

/// Everything waiting on the queue at `url` right now, with its message attributes, taken OFF the
/// queue — so a later look reports what arrived after it rather than the same message again.
async fn take(emulator: &Emulator, url: &str) -> Vec<Value> {
    let answered = sqs(
        emulator,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "MessageAttributeNames": ["All"],
        }),
    )
    .await;
    let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    messages
}

/// Look at the queue at `url` until it has handed over `wanted` messages or [`WORK_WAIT`] has
/// passed, answering everything it handed over meanwhile. The wait is for the CONDITION against a
/// generous deadline, so a slow host delays a row instead of breaking it.
async fn until_received(emulator: &Emulator, url: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + WORK_WAIT;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(take(emulator, url).await);
        if held.len() >= wanted || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Everything the queue at `url` handed over while it was watched, for a queue that must hand over
/// nothing: the watch this crate's suites give a thing they expect NOT to happen
/// ([`crate::harness::QUIET_WATCH`]), which spans several of the delivering clock's own wake-ups.
async fn stayed_quiet(emulator: &Emulator, url: &str) -> Vec<Value> {
    let deadline = Instant::now() + QUIET_WATCH;
    let mut held: Vec<Value> = Vec::new();
    while Instant::now() < deadline {
        held.extend(take(emulator, url).await);
        if !held.is_empty() {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// The string value of one message attribute.
fn attribute(message: &Value, name: &str) -> String {
    message["MessageAttributes"][name]["StringValue"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The envelope a message's body carries.
fn envelope(case: &str, message: &Value) -> Value {
    let body = message["Body"].as_str().unwrap_or_default();
    serde_json::from_str(body)
        .unwrap_or_else(|_| panic!("case {case:?}: expected an event envelope in {body:?}"))
}

/// One metadata block of a relayed AWS answer.
#[derive(Debug)]
struct AnswerBlock {
    service: String,
    status: String,
    code: String,
    request_id: String,
}

/// Every metadata block `message` carries, in the order the answer nests them — so the LAST is the
/// answer the delivery itself got from the target's own service.
fn answer_blocks(message: &str) -> Vec<AnswerBlock> {
    let mut blocks = Vec::new();
    let mut rest = message;
    while let Some(at) = rest.find(BLOCK_HEAD) {
        let after = &rest[at + BLOCK_HEAD.len()..];
        let Some(end) = after.find(BLOCK_TAIL) else {
            break;
        };
        let mut fields = after[..end].split("; ");
        let field = |fields: &mut std::str::Split<'_, &str>, prefix: &str| {
            fields
                .next()
                .and_then(|field| field.strip_prefix(prefix))
                .unwrap_or_default()
                .to_string()
        };
        blocks.push(AnswerBlock {
            service: fields.next().unwrap_or_default().to_string(),
            status: field(&mut fields, "Status Code: "),
            code: field(&mut fields, "Error Code: "),
            request_id: field(&mut fields, "Request ID: "),
        });
        rest = &after[end + BLOCK_TAIL.len()..];
    }
    blocks
}

/// The `Sum` of the AWS/Events counter `metric` for the rule `rule` of the default bus, over a
/// window around now.
async fn counter(emulator: &Emulator, metric: &str, rule: &str) -> f64 {
    let now = crate::harness::now_secs();
    let read = monitoring(
        emulator,
        "GetMetricStatistics",
        &json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricName": metric,
            "Dimensions": [
                { "Name": EVENT_BUS_NAME_DIMENSION, "Value": DEFAULT_EVENT_BUS },
                { "Name": RULE_NAME_DIMENSION, "Value": rule },
            ],
            "StartTime": now - 300.0,
            "EndTime": now + 300.0,
            "Period": 600,
            "Statistics": ["Sum"],
        }),
    )
    .await;
    read["Datapoints"]
        .as_array()
        .map(|points| {
            points
                .iter()
                .filter_map(|point| point["Sum"].as_f64())
                .sum::<f64>()
        })
        .unwrap_or_default()
}

/// Look until the counter `metric` of `rule` has reached `wanted` or [`WORK_WAIT`] has passed,
/// answering what it read last.
async fn until_counted(emulator: &Emulator, metric: &str, rule: &str, wanted: f64) -> f64 {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let read = counter(emulator, metric, rule).await;
        if read >= wanted || Instant::now() >= deadline {
            return read;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The answer a row expects the delivery to have got from the destination's service.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// Amazon SQS's own not-found refusal, which it answers a sender its documents did not permit
    /// without disclosing the queue: fixed text in its entirety, in one metadata block.
    QueueNotDisclosed,
    /// The refusal the KEY an encrypted queue is sealed under decided, relayed by that service under
    /// its own code: the one authorization failure a send really is answered with.
    KeyWithheld,
}

/// One row: the FORM in which the destination withholds the send, and the answer the delivery
/// therefore reads.
struct Row {
    case: &'static str,
    /// The document the target queue carries, over its own ARN, the delivering rule's ARN and the
    /// ARN of another rule of the same account — `None` for a queue carrying no document at all.
    policy: fn(&str, &str, &str) -> Option<String>,
    /// Whether the target queue's messages are sealed under a key whose policy admits nobody.
    encrypted: bool,
    /// The answer the refusal carries, and the class the row expects beside it.
    answer: Answer,
    class: &'static str,
}

/// RULE: an alarm state change this service publishes that a queue target will not take is
/// dead-lettered under the class of the answer THAT service gave — the resource class for a send it
/// answers under its not-found code without disclosing the queue, and the permission class where it
/// relays the key's own authorization refusal — while the same transition still reaches a healthy
/// sibling rule's queue, is counted on the failing rule alone, and the destination repaired
/// afterwards takes the next transition.
#[tokio::test]
async fn an_alarm_transition_a_queue_target_withholds_is_classed_by_that_services_answer() {
    let rows = [
        Row {
            case: "a document denying the send of this service outright",
            policy: |queue_arn, _, _| {
                Some(document(json!([statement(
                    "Deny",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    queue_arn,
                    None,
                )])))
            },
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a document denying the send, scoped by aws:SourceArn to the delivering rule, \
                   beside a grant of it",
            policy: |queue_arn, rule_arn, _| {
                Some(document(json!([
                    statement("Allow", EVENTS_PRINCIPAL, SEND_MESSAGE, queue_arn, None),
                    statement(
                        "Deny",
                        EVENTS_PRINCIPAL,
                        SEND_MESSAGE,
                        queue_arn,
                        Some(from_rule(rule_arn)),
                    ),
                ])))
            },
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a queue carrying no document at all",
            policy: |_, _, _| None,
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a grant of the send to another service principal",
            policy: |queue_arn, _, _| {
                Some(document(json!([statement(
                    "Allow",
                    "s3.amazonaws.com",
                    SEND_MESSAGE,
                    queue_arn,
                    None,
                )])))
            },
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a grant of another action of the same service",
            policy: |queue_arn, _, _| {
                Some(document(json!([statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    OTHER_QUEUE_ACTION,
                    queue_arn,
                    None,
                )])))
            },
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a grant of the send scoped by aws:SourceArn to another rule",
            policy: |queue_arn, _, other_rule_arn| {
                Some(document(json!([statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    queue_arn,
                    Some(from_rule(other_rule_arn)),
                )])))
            },
            encrypted: false,
            answer: Answer::QueueNotDisclosed,
            class: NO_RESOURCE,
        },
        Row {
            case: "a queue granting the send, its messages sealed under a key admitting nobody",
            policy: |queue_arn, _, _| Some(admitting(queue_arn)),
            encrypted: true,
            answer: Answer::KeyWithheld,
            class: NO_PERMISSIONS,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();

        // The queues: the destination the row governs, the dead-letter queue its target names, and
        // the queue of a healthy sibling rule matched by the same event. Both of the latter admit
        // this delivery's send, so nothing about them can withhold what the row is about.
        let (dead_letter_url, dead_letter_arn) =
            given_admitting_queue(&emulator, &format!("cw-state-dlq-{index}")).await;
        let (sibling_url, sibling_arn) =
            given_admitting_queue(&emulator, &format!("cw-state-sibling-{index}")).await;
        let (target_url, target_arn) =
            given_queue(&emulator, &format!("cw-state-target-{index}")).await;

        // The alarm, and the two rules its transitions are matched by: the row's destination and
        // the healthy sibling. A new alarm reports insufficient data and holds it while its series
        // stays empty, so the first forced state below is the row's one transition.
        let alarm = format!("alarm-state-{index}");
        let alarm_arn = given_alarm(&emulator, case, &alarm).await;
        let reported = monitoring(&emulator, "DescribeAlarms", &json!({ "AlarmNames": [&alarm] }))
            .await["MetricAlarms"][0]["StateValue"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            reported, INSUFFICIENT_DATA,
            "case {case:?}: expected a new alarm to report {INSUFFICIENT_DATA}, got {reported:?}"
        );
        let sibling_rule = format!("cw-state-sibling-rule-{index}");
        let sibling_rule_arn =
            given_rule(&emulator, case, &sibling_rule, &alarm, &sibling_arn, None).await;
        let rule = format!("cw-state-rule-{index}");
        let rule_arn = given_rule(
            &emulator,
            case,
            &rule,
            &alarm,
            &target_arn,
            Some(&dead_letter_arn),
        )
        .await;

        // The destination as the row leaves it: the document it carries, and the key its messages
        // are sealed under.
        let key_arn = if row.encrypted {
            let key_arn = given_key(&emulator, case).await;
            set_queue_attribute(&emulator, &target_url, "KmsMasterKeyId", &key_arn).await;
            Some(key_arn)
        } else {
            None
        };
        if let Some(policy) = (row.policy)(&target_arn, &rule_arn, &sibling_rule_arn) {
            set_queue_attribute(&emulator, &target_url, "Policy", &policy).await;
        }

        // ONE transition, which publishes ONE event matched by both rules.
        set_alarm_state(&emulator, &alarm, ALARM).await;

        // The sibling rule's delivery: the event was produced, matched and handed over, so what the
        // row is about is the destination and nothing else.
        let sibling_held = until_received(&emulator, &sibling_url, 1).await;
        assert_eq!(
            sibling_held.len(),
            1,
            "case {case:?}: expected the transition on the sibling rule's queue, got {sibling_held:?}"
        );
        let sibling_event = envelope(case, &sibling_held[0]);
        assert_eq!(
            sibling_event.pointer("/detail/state/value"),
            Some(&json!(ALARM)),
            "case {case:?}: expected the sibling rule's copy to report the transition into \
             {ALARM}, got {sibling_event}"
        );

        // The dead letter, which is where the refusal is read.
        let letters = until_received(&emulator, &dead_letter_url, 1).await;
        assert_eq!(
            letters.len(),
            1,
            "case {case:?}: expected exactly one dead letter for a delivery that is not retried, \
             got {letters:?}"
        );
        let letter = &letters[0];

        // What it carries is the event the destination did not take, named by the rule that routed
        // it and the target it was routed to — both read from the services' own state.
        let dead_event = envelope(case, letter);
        for (pointer, expected) in [
            ("/source", json!(SOURCE)),
            ("/detail-type", json!(DETAIL_TYPE)),
            ("/region", json!(REGION)),
            ("/resources", json!([&alarm_arn])),
            ("/detail/alarmName", json!(&alarm)),
            ("/detail/state/value", json!(ALARM)),
            ("/detail/previousState/value", json!(INSUFFICIENT_DATA)),
        ] {
            let actual = dead_event.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the dead letter's {pointer} to be {expected}, got \
                 {actual} in {dead_event}"
            );
        }
        for (name, expected) in [
            (RULE_ARN_ATTRIBUTE, &rule_arn),
            (TARGET_ARN_ATTRIBUTE, &target_arn),
        ] {
            let actual = attribute(letter, name);
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected the dead letter's {name} to be {expected:?}, got \
                 {actual:?} in {letter}"
            );
        }

        // The answer beside the class, and the class the code INSIDE that answer belongs to.
        let message = attribute(letter, ERROR_MESSAGE_ATTRIBUTE);
        let blocks = answer_blocks(&message);
        let answered = blocks.last().unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the {ERROR_MESSAGE_ATTRIBUTE} to carry the answer the \
                 destination's service gave, got {message:?}"
            )
        });
        for block in &blocks {
            assert!(
                is_request_id(&block.request_id),
                "case {case:?}: expected each refused call's request id in the 8-4-4-4-12 form, \
                 got {:?} in {message:?}",
                block.request_id
            );
        }
        match row.answer {
            Answer::QueueNotDisclosed => {
                // Fixed text in its entirety but for the id of the one refused call: nothing of the
                // request, of the queue or of the account appears in it.
                let expected = format!(
                    "{QUEUE_NOT_DISCLOSED_SENTENCE} {BLOCK_HEAD}{SQS_SERVICE_NAME}; Status Code: \
                     {QUEUE_NOT_DISCLOSED_STATUS}; Error Code: {QUEUE_NOT_DISCLOSED_CODE}; \
                     Request ID: {}{BLOCK_TAIL}",
                    answered.request_id
                );
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the destination's own not-found refusal, got \
                     {message:?}"
                );
            }
            Answer::KeyWithheld => {
                assert_eq!(
                    (
                        answered.service.as_str(),
                        answered.status.as_str(),
                        answered.code.as_str()
                    ),
                    (
                        SQS_SERVICE_NAME,
                        KEY_WITHHELD_STATUS,
                        KEY_WITHHELD_CODE
                    ),
                    "case {case:?}: expected the destination's service to relay the key's \
                     refusal, got {message:?}"
                );
                assert!(
                    message.contains(DATA_KEY_ACTION) && message.contains(EVENTS_PRINCIPAL),
                    "case {case:?}: expected the relayed refusal to name the data-key call it was \
                     made for, got {message:?}"
                );
            }
        }
        assert!(
            WITHHELD_SEND_CODES.contains(&answered.code.as_str()),
            "case {case:?}: no service of a queue delivery answers the code {:?}, read from \
             {message:?}",
            answered.code
        );
        let class = attribute(letter, ERROR_CODE_ATTRIBUTE);
        assert_eq!(
            class.as_str(),
            row.class,
            "case {case:?}: expected the {ERROR_CODE_ATTRIBUTE} {:?} for the answer {message:?}, \
             got {class:?}",
            row.class
        );

        // Nothing was enqueued on the destination itself.
        let withheld = stayed_quiet(&emulator, &target_url).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: a withheld send enqueues nothing on the destination, got {withheld:?}"
        );

        // The refused handover is counted on the rule it was refused for, and on no other rule.
        let failed = until_counted(&emulator, FAILED_INVOCATIONS_METRIC, &rule, 1.0).await;
        assert!(
            failed >= 1.0,
            "case {case:?}: expected the refused handover to be counted on {rule:?}'s \
             {FAILED_INVOCATIONS_METRIC}, got {failed}"
        );
        let sibling_failed = counter(&emulator, FAILED_INVOCATIONS_METRIC, &sibling_rule).await;
        assert_eq!(
            sibling_failed, 0.0,
            "case {case:?}: the sibling rule's delivery was made, so none of it may be counted on \
             its {FAILED_INVOCATIONS_METRIC}, got {sibling_failed}"
        );
        let sibling_invocations =
            until_counted(&emulator, INVOCATIONS_METRIC, &sibling_rule, 1.0).await;
        assert!(
            sibling_invocations >= 1.0,
            "case {case:?}: expected the sibling rule's delivery on its {INVOCATIONS_METRIC}, got \
             {sibling_invocations}"
        );

        // The repair: the document or the key that withheld the send now admits it, and the NEXT
        // transition arrives on the destination with nothing else changed.
        match key_arn.as_deref() {
            Some(key_arn) => admit_the_data_key(&emulator, case, key_arn).await,
            None => {
                set_queue_attribute(&emulator, &target_url, "Policy", &admitting(&target_arn)).await;
            }
        }
        set_alarm_state(&emulator, &alarm, OK).await;
        let repaired = until_received(&emulator, &target_url, 1).await;
        assert_eq!(
            repaired.len(),
            1,
            "case {case:?}: expected the transition after the repair on the destination, got \
             {repaired:?}"
        );
        let repaired_event = envelope(case, &repaired[0]);
        assert_eq!(
            repaired_event.pointer("/detail/state/value"),
            Some(&json!(OK)),
            "case {case:?}: expected the delivery after the repair to report the transition into \
             {OK}, got {repaired_event}"
        );
        let dead_again = stayed_quiet(&emulator, &dead_letter_url).await;
        assert!(
            dead_again.is_empty(),
            "case {case:?}: a delivery that was made is dead-lettered nowhere, got {dead_again:?}"
        );
    }
}

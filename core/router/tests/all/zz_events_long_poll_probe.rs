// SPDX-License-Identifier: CC0-1.0

//! Probe: what the WAIT a consumer names on `ReceiveMessage` does to a delivery an EventBridge
//! rule made onto its Amazon SQS target, against the emulator a customer STARTS — the built
//! binary, on its own TLS port, with every call signed as an SDK signs it.
//!
//! The one fact isolated here, which every polling consumer of a custom bus's target depends on
//! (`crate::events_custom_bus_delivery_for_a_long_polling_consumer` reads both of its rules
//! through it): a wait bounds only how long an EMPTY queue is waited on — "the duration (in
//! seconds) for which the call waits for a message to arrive in the queue before returning. If a
//! message is available, the call returns sooner than `WaitTimeSeconds`"
//! (`ReceiveMessageRequest$WaitTimeSeconds`) — so a message the rule has already parked is
//! handed to the FIRST look whatever wait that look names, and a look at a queue holding nothing
//! still ANSWERS, carrying no `Messages` rather than a refusal or a held connection.
//!
//! The rows are the wait forms a consumer writes: none at all on the request, a zero, and the
//! five seconds a long-polling consumer names.

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// The Region every call below is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The bus, the rule on it and the queue that rule targets.
const BUS: &str = "wait-form-bus";
const RULE: &str = "wait-form-rule";

/// The `Source` and `DetailType` the published entry carries.
const SOURCE: &str = "com.example.wait-form";
const DETAIL_TYPE: &str = "Wait Form Probe";

/// The service principal a delivery to a resource-policy-governed target is made as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// One EventBridge call that must answer 200.
fn events(started: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.call_in_region(
        REGION,
        "events",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("AWSEvents.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {answered}"
    );
    answered
}

/// One Amazon SQS call that must answer 200.
fn sqs(started: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.call_in_region(
        REGION,
        "sqs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &format!("AmazonSQS.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with \
         {answered}"
    );
    answered
}

/// ONE receive, with the row's wait form — `None` for a consumer that names none at all — as the
/// messages it handed over.
fn look(started: &Started, case: &str, url: &str, wait: Option<u32>) -> Vec<Value> {
    let mut request = json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 });
    if let Some(wait) = wait {
        request["WaitTimeSeconds"] = json!(wait);
    }
    let answered = sqs(started, case, "ReceiveMessage", &request);
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// RULE: a delivery already parked on the target is handed to the first look under every wait
/// form, and a look at a queue holding nothing answers with no `Messages`.
#[test]
fn a_parked_delivery_is_handed_to_the_first_look_under_every_wait_form() {
    let started = Started::start();
    let case = "setup";
    events(&started, case, "CreateEventBus", &json!({ "Name": BUS }));
    let ruled = events(
        &started,
        case,
        "PutRule",
        &json!({
            "Name": RULE,
            "EventBusName": BUS,
            "EventPattern": json!({ "source": [SOURCE] }).to_string(),
            "State": "ENABLED",
        }),
    );
    let rule_arn = ruled["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {ruled}"))
        .to_string();

    let created = sqs(
        &started,
        case,
        "CreateQueue",
        &json!({ "QueueName": "wait-form-queue" }),
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        &started,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": &rule_arn } },
        }],
    })
    .to_string();
    sqs(
        &started,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    );
    let targeted = events(
        &started,
        case,
        "PutTargets",
        &json!({
            "Rule": RULE,
            "EventBusName": BUS,
            "Targets": [{ "Id": "queue", "Arn": &arn }],
        }),
    );
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );

    // The wait forms a consumer writes.
    let rows: [(&str, Option<u32>); 3] = [
        ("no wait named at all", None),
        ("a zero wait", Some(0)),
        ("the five seconds a long-polling consumer names", Some(5)),
    ];

    for (case, wait) in rows {
        // A queue holding nothing still answers, carrying no messages.
        let empty = look(&started, case, &url, wait);
        assert!(
            empty.is_empty(),
            "case {case:?}: a look at a queue holding nothing answers with no messages, got \
             {empty:?}"
        );

        // One matching event, published and parked by the publication that routed it: the next
        // look hands it over, with no further call, retry timer or poll owed.
        let marker = format!("parked-{}", wait.unwrap_or_default());
        let published = events(
            &started,
            case,
            "PutEvents",
            &json!({ "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "marker": &marker }).to_string(),
                "EventBusName": BUS,
            }]}),
        );
        assert_eq!(
            published["FailedEntryCount"],
            json!(0),
            "case {case:?}: the entry must be accepted, got {published}"
        );
        let handed = look(&started, case, &url, wait);
        let markers: Vec<String> = handed
            .iter()
            .filter_map(|message| {
                let body = message["Body"].as_str()?;
                let envelope: Value = serde_json::from_str(body).ok()?;
                Some(envelope.pointer("/detail/marker")?.as_str()?.to_string())
            })
            .collect();
        assert_eq!(
            markers,
            vec![marker.clone()],
            "case {case:?}: expected the parked delivery on the first look, got {markers:?} from \
             {handed:?}"
        );
        for message in &handed {
            let handle = message["ReceiptHandle"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no ReceiptHandle in {message}"));
            sqs(
                &started,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": &url, "ReceiptHandle": handle }),
            );
        }
    }
}

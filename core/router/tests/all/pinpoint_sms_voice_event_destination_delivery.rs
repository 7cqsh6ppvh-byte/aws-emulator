// SPDX-License-Identifier: CC0-1.0

//! What an accepted VOICE MESSAGE leaves in the Amazon SNS topic, the Amazon Data Firehose
//! delivery stream and the CloudWatch Logs log group its configuration set's event
//! destinations name, across the services that have to agree for a client to read what the
//! call did.
//!
//! RULE: an accepted `SendVoiceMessage` publishes the events of the call it placed — dialled,
//! ringing, answered and completed, the last carrying the `isFinal` marker — to every event
//! destination of the configuration set it named that is `Enabled` and whose
//! `MatchingEventTypes` name that event's type, because "an event destination is a location
//! that you publish information about your voice calls to" and "if the event destination is
//! enabled, then Amazon Pinpoint sends response data to the specified event destination". Each
//! event is one JSON record naming the `MessageId` the send was answered with, the numbers the
//! request carried and the country the destination number belongs to, and it goes to the
//! target the destination's own kind names: an Amazon SNS topic is published to, a delivery
//! stream takes one data record per event, and a log group takes them as log events. A
//! destination that is not enabled, or that watches events the call does not reach, takes
//! nothing.
//!
//! Only a cross-service suite can pin this: the configuration set, its event destinations and
//! the send are Amazon Pinpoint SMS and Voice's, while whether a notification, a delivered
//! object or a log event exists is Amazon SNS's, Amazon SQS's, Amazon Data Firehose's, Amazon
//! S3's and CloudWatch Logs' — over ONE engine, exactly as `core/router/src/lib.rs` mounts
//! them. Every assertion reads the record back out of the service that holds it: a message
//! waiting on a queue subscribed to the topic, an object the stream delivered, a log event
//! `FilterLogEvents` reports.
//!
//! The rows span what the rule generalises over: the destination KIND (all three), the
//! `MatchingEventTypes` it declares (one event of the call, two of them, and events the call
//! never reaches), whether it is enabled, and the destination number the send names.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::events_rule_firehose_target_delivery::{given_role, send, REGION};
use crate::firehose_buffer_flush_carries_mid_interval_arrivals::{body_of, json_call, keys_under};
use crate::query_wire::{element, form_encode};

/// How long a reader waits for the records a send published, and how often it looks again.
/// Generous: the suite waits for the CONDITION, never for a fixed time, so a loaded machine
/// cannot turn a publication into a timing assertion.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`DELIVERY_DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// The service principal Amazon SNS fans a notification out to a subscribed queue as, which
/// the queue's own policy has to allow that send for.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The numbers every send below carries: the call goes to a United States number, from one of
/// the same country, so every record reports that country.
const DESTINATION_NUMBER: &str = "+14255550182";
/// See [`DESTINATION_NUMBER`].
const ORIGINATION_NUMBER: &str = "+12065550100";
/// See [`DESTINATION_NUMBER`].
const DESTINATION_COUNTRY: &str = "US";

/// The emulator this suite drives: the services a voice event travels through, on ONE engine,
/// with the account holding the entitlement this legacy API's resource-scoped actions need
/// (the entitlement itself is pinned in the service crate's own suites).
fn emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        std::sync::Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_firehose_firehose_20150804::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        std::sync::Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    engine
        .state::<service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
        .lock()
        .legacy_surface_entitled = true;
    router
}

/// One Amazon Pinpoint SMS and Voice call (`restJson1`, `POST /v1/sms-voice/…`) that must be
/// served, as its parsed body.
async fn sms_voice(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &Value,
) -> Value {
    let (status, answered) = send(
        router,
        "sms-voice",
        method,
        path,
        &[("content-type", "application/json")],
        body.to_string().into_bytes(),
    )
    .await;
    let text = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {method} {path}, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must be served.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = send(
        router,
        "sqs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &format!("AmazonSQS.{operation}")),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    let text = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SNS `awsQuery` call (API version 2010-03-31) that must be served, as its XML.
async fn sns(router: &MultiServiceRouter, case: &str, action: &str, members: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = send(
        router,
        "sns",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await;
    let text = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SNS {action}, got {status} {text}"
    );
    text
}

/// A topic of this account, and a queue subscribed to it whose policy admits the fan-out:
/// answers `(topic ARN, queue url)`.
async fn given_subscribed_topic(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sns(router, case, "CreateTopic", &[("Name", name)]).await;
    let topic_arn = element(&created, "TopicArn");
    assert!(
        !topic_arn.is_empty(),
        "case {case:?}: CreateTopic must answer a TopicArn, got {created}"
    );

    let queue = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue answers a QueueUrl, got {queue}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the queue reports a QueueArn, got {attributes}")
        })
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": { "Service": SNS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": &topic_arn } },
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    sns(
        router,
        case,
        "Subscribe",
        &[
            ("TopicArn", &topic_arn),
            ("Protocol", "sqs"),
            ("Endpoint", &queue_arn),
            ("ReturnSubscriptionArn", "true"),
        ],
    )
    .await;
    (topic_arn, url)
}

/// Take every message waiting on the queue at `url` and answer the RECORDS they carried: a
/// notification Amazon SNS fanned out arrives inside its envelope, whose `Message` is the
/// record a subscriber reads.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let mut records = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        let envelope: Value =
            serde_json::from_str(message["Body"].as_str().unwrap_or_default()).unwrap_or(Value::Null);
        let record = match envelope["Message"].as_str() {
            Some(nested) => serde_json::from_str(nested).unwrap_or(Value::Null),
            None => envelope,
        };
        records.push(record);
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    records
}

/// Look at the queue at `url` until `wanted` records have arrived, or fail once
/// [`DELIVERY_DEADLINE`] has passed.
async fn records_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(router, case, url).await);
        if arrived.len() >= wanted {
            return arrived;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} published records on {url}, got {arrived:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The `eventType` values `records` report, in the order the records were read.
fn event_types(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| {
            record["eventType"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Assert that `record` is the voice event of `event_type` about the send answered with
/// `message_id`: the envelope the layout fixes, and the values the send itself carried.
fn assert_voice_event(case: &str, record: &Value, event_type: &str, message_id: &str) {
    for (member, expected) in [
        ("eventType", json!(event_type)),
        ("eventVersion", json!("1.0")),
        ("isFinal", json!(event_type == "COMPLETED_CALL")),
        ("messageId", json!(message_id)),
        ("destinationPhoneNumber", json!(DESTINATION_NUMBER)),
        ("originationPhoneNumber", json!(ORIGINATION_NUMBER)),
        ("isoCountryCode", json!(DESTINATION_COUNTRY)),
        ("awsAccountId", json!(engine::emulator_account_id())),
    ] {
        assert_eq!(
            record[member], expected,
            "case {case:?} ({event_type}): expected {member} {expected}, got {record}"
        );
    }
    assert!(
        record["eventTimestamp"].as_i64().is_some_and(|at| at > 0),
        "case {case:?} ({event_type}): the record stamps the instant the event happened, got \
         {record}"
    );
}

/// Create the configuration set `set` and, on it, one event destination `name` defined by
/// `definition`.
async fn given_destination(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    name: &str,
    definition: Value,
) {
    sms_voice(
        router,
        case,
        "POST",
        &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
        &json!({ "EventDestinationName": name, "EventDestination": definition }),
    )
    .await;
}

/// Create the configuration set `set`.
async fn given_configuration_set(router: &MultiServiceRouter, case: &str, set: &str) {
    sms_voice(
        router,
        case,
        "POST",
        "/v1/sms-voice/configuration-sets",
        &json!({ "ConfigurationSetName": set }),
    )
    .await;
}

/// Place one call through `set` and answer the `MessageId` it was accepted under.
async fn send_voice_message(router: &MultiServiceRouter, case: &str, set: &str) -> String {
    let answered = sms_voice(
        router,
        case,
        "POST",
        "/v1/sms-voice/voice/message",
        &json!({
            "ConfigurationSetName": set,
            "DestinationPhoneNumber": DESTINATION_NUMBER,
            "OriginationPhoneNumber": ORIGINATION_NUMBER,
            "Content": { "PlainTextMessage": { "Text": "a call a client wants the events of" } },
        }),
    )
    .await;
    answered["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the send answers a MessageId, got {answered}"))
        .to_string()
}

/// RULE over the Amazon SNS kind: the topic a matching destination names receives one
/// notification per event it watches, while a destination watching other events and a
/// destination that is not enabled receive nothing.
#[tokio::test]
async fn an_sns_event_destination_receives_the_events_it_watches() {
    let router = emulator();
    let case = "an SNS destination watching two of the call's events";
    let set = "voice-events-sns";

    let (watching_topic, watching_queue) =
        given_subscribed_topic(&router, case, "voice-events-watching").await;
    let (other_topic, other_queue) =
        given_subscribed_topic(&router, case, "voice-events-other").await;
    let (disabled_topic, disabled_queue) =
        given_subscribed_topic(&router, case, "voice-events-disabled").await;

    given_configuration_set(&router, case, set).await;
    given_destination(
        &router,
        case,
        set,
        "a-watching",
        json!({
            "Enabled": true,
            "MatchingEventTypes": ["INITIATED_CALL", "COMPLETED_CALL"],
            "SnsDestination": { "TopicArn": &watching_topic },
        }),
    )
    .await;
    // A destination of the same set watching only the outcomes of a call that reached no
    // answer: it must report nothing, which is what makes the matching reading observable
    // rather than "every destination takes everything".
    given_destination(
        &router,
        case,
        set,
        "b-other-events",
        json!({
            "Enabled": true,
            "MatchingEventTypes": ["BUSY", "FAILED", "NO_ANSWER"],
            "SnsDestination": { "TopicArn": &other_topic },
        }),
    )
    .await;
    given_destination(
        &router,
        case,
        set,
        "c-disabled",
        json!({
            "Enabled": false,
            "MatchingEventTypes": ["INITIATED_CALL", "RINGING", "ANSWERED", "COMPLETED_CALL"],
            "SnsDestination": { "TopicArn": &disabled_topic },
        }),
    )
    .await;

    let message_id = send_voice_message(&router, case, set).await;
    let published = records_until(&router, case, &watching_queue, 2).await;
    let reported = event_types(&published);
    assert_eq!(
        reported,
        vec!["INITIATED_CALL".to_string(), "COMPLETED_CALL".to_string()],
        "case {case:?}: expected the two watched events, in the order the call reached them, \
         got {reported:?}"
    );
    for record in &published {
        let event_type = record["eventType"].as_str().unwrap_or_default().to_string();
        assert_voice_event(case, record, &event_type, &message_id);
    }

    // The publication is made before the send is answered, so by now both other destinations
    // have been passed over: one look each is the whole evidence.
    for (which, queue) in [
        ("watching only the outcomes of an unanswered call", &other_queue),
        ("not enabled", &disabled_queue),
    ] {
        let unwanted = drain(&router, case, queue).await;
        assert!(
            unwanted.is_empty(),
            "case {case:?}: a destination {which} must receive nothing, got {unwanted:?}"
        );
    }
}

/// One CloudWatch Logs call that must be served.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    json_call(
        router,
        case,
        "logs",
        &format!("Logs_20140328.{operation}"),
        body,
    )
    .await
}

/// The records of `log_group` naming `message_id`, as a client correlating a call with its
/// events reads them: `FilterLogEvents` under the JSON pattern that selects on the record's own
/// `messageId`, each as `(log stream, the record)`.
async fn log_records_for(
    router: &MultiServiceRouter,
    case: &str,
    log_group: &str,
    message_id: &str,
) -> Vec<(String, Value)> {
    let answered = logs(
        router,
        case,
        "FilterLogEvents",
        json!({
            "logGroupName": log_group,
            "filterPattern": format!("{{ $.messageId = \"{message_id}\" }}"),
        }),
    )
    .await;
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| {
            let message = event["message"].as_str()?;
            Some((
                event["logStreamName"].as_str().unwrap_or_default().to_string(),
                serde_json::from_str(message).unwrap_or_else(|error| {
                    panic!("case {case:?}: every published record is JSON, got {error} in {message}")
                }),
            ))
        })
        .collect()
}

/// RULE over the CloudWatch Logs kind: the log group a matching destination names takes one log
/// event per watched event, in the destination's own stream, and a group whose destination
/// watches other events stays empty.
#[tokio::test]
async fn a_cloudwatch_logs_event_destination_takes_the_events_it_watches() {
    let router = emulator();
    let case = "a CloudWatch Logs destination watching the middle of the call";
    let set = "voice-events-logs";
    let account = engine::emulator_account_id();
    let watching_group = "/aws/sms-voice/voice-events-watching";
    let other_group = "/aws/sms-voice/voice-events-other";
    for group in [watching_group, other_group] {
        logs(&router, case, "CreateLogGroup", json!({ "logGroupName": group })).await;
    }

    given_configuration_set(&router, case, set).await;
    given_destination(
        &router,
        case,
        set,
        "to-logs",
        json!({
            "Enabled": true,
            "MatchingEventTypes": ["RINGING", "ANSWERED"],
            "CloudWatchLogsDestination": {
                "IamRoleArn": format!("arn:aws:iam::{account}:role/voice-events"),
                "LogGroupArn": format!(
                    "arn:aws:logs:{REGION}:{account}:log-group:{watching_group}"
                ),
            },
        }),
    )
    .await;
    given_destination(
        &router,
        case,
        set,
        "to-logs-other-events",
        json!({
            "Enabled": true,
            "MatchingEventTypes": ["BUSY"],
            "CloudWatchLogsDestination": {
                "IamRoleArn": format!("arn:aws:iam::{account}:role/voice-events"),
                "LogGroupArn": format!("arn:aws:logs:{REGION}:{account}:log-group:{other_group}"),
            },
        }),
    )
    .await;

    let message_id = send_voice_message(&router, case, set).await;
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let delivered = loop {
        let found = log_records_for(&router, case, watching_group, &message_id).await;
        if found.len() >= 2 {
            break found;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected both watched events in {watching_group}, got {found:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    };

    let reported: Vec<String> = delivered
        .iter()
        .map(|(_, record)| record["eventType"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        reported,
        vec!["RINGING".to_string(), "ANSWERED".to_string()],
        "case {case:?}: expected the two watched events in the order the call reached them, got \
         {reported:?}"
    );
    for (stream, record) in &delivered {
        let event_type = record["eventType"].as_str().unwrap_or_default().to_string();
        assert_voice_event(case, record, &event_type, &message_id);
        assert_eq!(
            stream,
            &format!("{set}/to-logs"),
            "case {case:?} ({event_type}): the stream names the destination that wrote it, got \
             {stream:?}"
        );
    }

    let unwanted = log_records_for(&router, case, other_group, &message_id).await;
    assert!(
        unwanted.is_empty(),
        "case {case:?}: a destination watching BUSY must write nothing for an answered call, \
         got {unwanted:?}"
    );
}

/// The bucket the delivery stream of the Firehose row writes into.
const DELIVERED_BUCKET: &str = "pinpoint-sms-voice-events";

/// RULE over the Amazon Data Firehose kind: the delivery stream a matching destination names
/// takes one data record per watched event, which the stream then delivers to its own
/// destination — where a client reads it as newline-delimited JSON.
#[tokio::test]
async fn a_firehose_event_destination_takes_the_events_it_watches() {
    let router = emulator();
    let case = "a Firehose destination watching the call's outcome";
    let set = "voice-events-firehose";
    let account = engine::emulator_account_id();
    let stream = "voice-events-stream";
    let prefix = format!("{stream}/");

    // The bucket the stream delivers into, and the role it delivers under.
    let (status, body) = send(
        &router,
        "s3",
        "PUT",
        &format!("/{DELIVERED_BUCKET}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: the destination bucket must be created, got {status} {}",
        String::from_utf8_lossy(&body)
    );
    let delivery_role = given_role(
        &router,
        case,
        "voice-events-delivery-role",
        "firehose.amazonaws.com",
        Some("s3:PutObject"),
    )
    .await;
    json_call(
        &router,
        case,
        "firehose",
        "Firehose_20150804.CreateDeliveryStream",
        json!({
            "DeliveryStreamName": stream,
            "DeliveryStreamType": "DirectPut",
            "ExtendedS3DestinationConfiguration": {
                "RoleARN": delivery_role,
                "BucketARN": format!("arn:aws:s3:::{DELIVERED_BUCKET}"),
                "Prefix": &prefix,
                // The shortest buffering the hints admit, so the suite waits for the
                // emulator's own delivery span and nothing longer.
                "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
            },
        }),
    )
    .await;
    // A stream still CREATING takes no record, so wait for the status, never for a span.
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let described = json_call(
            &router,
            case,
            "firehose",
            "Firehose_20150804.DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
        let status = described["DeliveryStreamDescription"]["DeliveryStreamStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == "ACTIVE" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the delivery stream must become ACTIVE, got {status:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    given_configuration_set(&router, case, set).await;
    given_destination(
        &router,
        case,
        set,
        "to-firehose",
        json!({
            "Enabled": true,
            "MatchingEventTypes": ["COMPLETED_CALL"],
            "KinesisFirehoseDestination": {
                "DeliveryStreamArn": format!(
                    "arn:aws:firehose:{REGION}:{account}:deliverystream/{stream}"
                ),
                "IamRoleArn": delivery_role,
            },
        }),
    )
    .await;

    let message_id = send_voice_message(&router, case, set).await;
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let delivered = loop {
        let mut lines: Vec<Value> = Vec::new();
        for key in keys_under(&router, case, DELIVERED_BUCKET, &prefix).await {
            let object = body_of(&router, case, DELIVERED_BUCKET, &key).await;
            for line in object.lines().filter(|line| !line.trim().is_empty()) {
                lines.push(serde_json::from_str(line).unwrap_or_else(|error| {
                    panic!("case {case:?}: every delivered record is JSON, got {error} in {line}")
                }));
            }
        }
        if !lines.is_empty() {
            break lines;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the watched event delivered under {prefix}, got nothing"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    };

    let reported = event_types(&delivered);
    assert_eq!(
        reported,
        vec!["COMPLETED_CALL".to_string()],
        "case {case:?}: expected the one watched event, got {reported:?}"
    );
    assert_voice_event(case, &delivered[0], "COMPLETED_CALL", &message_id);
}

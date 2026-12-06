// SPDX-License-Identifier: CC0-1.0

//! An AWS IoT topic rule's `sns` action, observed where a client observes it: as the
//! notification every SQS SUBSCRIBER of the action's target topic receives.
//!
//! The RULE asserted here: a message the IoT data plane accepts is evaluated against every
//! ENABLED topic rule whose `FROM`-clause filter covers the published topic, and a rule that
//! SELECTS the message has each of its actions performed for the message its statement selected
//! — for an `sns` action, one `sns:Publish` of that selected message (the statement's
//! projection, not the published payload) to the topic `SnsAction$targetArn` names, under the
//! role `SnsAction$roleArn` names — after which Amazon SNS fans that one notification out to
//! each of the topic's own subscribers inside its notification envelope, so every subscriber of
//! the topic reads the same `Type` `Notification`, the same `TopicArn` and the same `Message`. A
//! message the statement does not select — one its `WHERE` condition does not satisfy, or one on
//! a topic the filter does not cover — is published nothing for, so no subscriber receives
//! anything for it. None of it changes the data plane's answer to the publisher, which is why
//! every assertion below is made on a QUEUE.
//!
//! Five crates have to agree for that to hold — the IoT data plane takes the publish, the IoT
//! control plane holds the rule and runs the engine, IAM holds the action's role, Amazon SNS
//! takes the publish and fans it out, and Amazon SQS takes the delivery — so the suite lives
//! here rather than beside one of them: the crate-local suite of the IoT service can only see
//! the action's own side of the hop.
//!
//! The first table's rows differ along what the rule generalises over: the form of the topic
//! filter (the single-level `+`, the multi-level `#`, one the topic does not match), what the
//! statement SELECTS (the whole message, a projection of named attributes, a projection naming a
//! topic segment, an aliased attribute), the segment index the projection names, the operator a
//! `WHERE` condition is written with and whether the message satisfies it, and the form of the
//! payload (a document, and text that is no document). Every row fans the one notification out
//! to TWO subscribers of the topic and judges both.
//!
//! The second table varies the NUMBER of subscribers the topic carries, from one to three, over
//! a rule that selects a projection under a condition: each subscriber receives exactly the
//! notification for the message the condition selected, and none for the message it withheld.
//!
//! No assertion waits on a span: every one of them publishes a SENTINEL to the topic AFTER the
//! publish it is judging and reads each queue until that sentinel has arrived and a further look
//! finds nothing, so a case expecting NOTHING is judged against a queue that has already taken a
//! later message rather than against one nothing has reached yet.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::rules_engine::sns_action::PUBLISH_ACTION;
use service_com_amazonaws_iot_awsiotservice::state::{
    rules_engine::SQS_SEND_MESSAGE_ACTION, SERVICE_PRINCIPAL,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for, and so the Region every resource it makes
/// belongs to.
const REGION: &str = "us-east-1";

/// The SQL version every rule here is stored with (`TopicRulePayload$awsIotSqlVersion`).
const SQL_VERSION: &str = "2016-03-23";

/// The awsQuery API versions of the two services called over that protocol here: Amazon SNS's
/// and IAM's.
const SNS_API_VERSION: &str = "2010-03-31";
const IAM_API_VERSION: &str = "2010-05-08";

/// The topic every `sns` action of this suite publishes to, and the rule that does it. A rule
/// name carries letters, digits and underscores alone (`RuleName`, `pattern ^[a-zA-Z0-9_]+$`).
const TOPIC: &str = "iot-rule-fan-out";
const RULE: &str = "to_the_topic";

/// The role every `sns` action here names: it trusts the rules engine's service principal and
/// grants the publish on the topic the action targets.
const PUBLISHER_ROLE: &str = "iot-rule-topic-publisher";

/// The message put on the topic AFTER the publish a case is judging, so a case expecting nothing
/// is judged against a queue that has already taken a later message.
const SENTINEL: &str = "the sentinel of this case";

/// How many messages one read of a queue takes, and how long that read waits: nothing, so the
/// waiting is this suite's own poll loop rather than a receive that blocks.
const RECEIVE_BATCH: u64 = 10;
const WAIT_TIME_SECONDS: u64 = 0;

/// How long a queue is read for before a case gives up on its sentinel, and how long it pauses
/// between two looks. Generous beside the work a case does — every hop below is made in process,
/// before the publish is answered — because what is waited for is a CONDITION and never a span.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`DELIVERY_DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The emulator these cases run against: the IoT control plane, the IoT data plane, Amazon SNS,
/// Amazon SQS and IAM on ONE engine — the shape `core/router/src/lib.rs` mounts them in.
struct Emulator {
    router: MultiServiceRouter,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the front door's concern, not this suite's: the credential
    // scope is what routes a request here.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iot_awsiotservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iotdataplane_iotmoonrakerservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    Emulator { router }
}

/// A SigV4 credential scope naming `signing_name` in [`REGION`] — the signal the router picks
/// the owning service by. The signature itself is never checked in this harness.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

impl Emulator {
    /// One in-process API call through the whole router, as its status and body.
    async fn send(
        &self,
        method: &str,
        uri: &str,
        signing_name: &str,
        content_type: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (u16, String) {
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("authorization", authorization(signing_name))
            .header("content-type", content_type);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(bytes::Bytes::from(body))
                    .expect("a well-formed request"),
            )
            .await;
        let status = response.status().as_u16();
        let rendered = String::from_utf8_lossy(response.body()).to_string();
        (status, rendered)
    }

    /// `CreateTopicRule`: the restJson1 `POST /rules/{ruleName}` of the IoT control plane, whose
    /// body IS the `topicRulePayload` (the member is the operation's HTTP payload).
    async fn create_topic_rule(&self, case: &str, payload: &Value) {
        let (status, rendered) = self
            .send(
                "POST",
                &format!("/rules/{RULE}"),
                "iot",
                "application/json",
                &[],
                serde_json::to_vec(payload).expect("the payload serializes"),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateTopicRule({RULE}) answered {status} with {rendered}"
        );
    }

    /// `GetTopicRule` (`GET /rules/{ruleName}`): the rule as the store holds it, which is what
    /// proves the action performed below is the one that was persisted.
    async fn get_topic_rule(&self, case: &str) -> Value {
        let (status, rendered) = self
            .send(
                "GET",
                &format!("/rules/{RULE}"),
                "iot",
                "application/json",
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetTopicRule({RULE}) answered {status} with {rendered}"
        );
        serde_json::from_str(&rendered).unwrap_or(Value::Null)
    }

    /// `Publish` of the IoT data plane (`POST /topics/{topic}` at QoS 1), the call the rules
    /// engine runs on. An accepted publish is a 200 whatever the rules did with it.
    ///
    /// A `{topic}` path label carries no `/` of its own, so a topic name's separators travel
    /// percent-encoded, which is how an SDK sends a topic name holding slashes.
    async fn publish(&self, case: &str, topic: &str, payload: &[u8]) {
        let (status, rendered) = self
            .send(
                "POST",
                &format!("/topics/{}?qos=1", form_encode(topic)),
                "iotdata",
                "application/octet-stream",
                &[],
                payload.to_vec(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: Publish({topic}) answered {status} with {rendered}"
        );
    }

    /// One Amazon SQS call (`awsJson1_0`) that must be served, answered with its document.
    async fn sqs(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, rendered) = self
            .send(
                "POST",
                "/",
                "sqs",
                "application/x-amz-json-1.0",
                &[("x-amz-target", &format!("AmazonSQS.{operation}"))],
                serde_json::to_vec(body).expect("the request serializes"),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: SQS {operation} answered {status} with {rendered}"
        );
        serde_json::from_str(&rendered).unwrap_or(Value::Null)
    }

    /// One Amazon SNS call over the `awsQuery` protocol that must be served, answered with its
    /// XML body.
    async fn sns(&self, case: &str, action: &str, params: &[(&str, &str)]) -> String {
        self.query(case, "sns", SNS_API_VERSION, action, params)
            .await
    }

    /// One IAM call over that same protocol.
    async fn iam(&self, case: &str, action: &str, params: &[(&str, &str)]) -> String {
        self.query(case, "iam", IAM_API_VERSION, action, params)
            .await
    }

    /// The form both awsQuery services above are called over.
    async fn query(
        &self,
        case: &str,
        signing_name: &str,
        version: &str,
        action: &str,
        params: &[(&str, &str)],
    ) -> String {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in params {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let (status, rendered) = self
            .send(
                "POST",
                "/",
                signing_name,
                "application/x-www-form-urlencoded",
                &[],
                body.into_bytes(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: {signing_name} {action} answered {status} with {rendered}"
        );
        rendered
    }

    /// One read of the queue at `queue_url`: the bodies it served this time, which is none once
    /// everything delivered to it has been read.
    async fn read_once(&self, case: &str, queue_url: &str) -> Vec<String> {
        let received = self
            .sqs(
                case,
                "ReceiveMessage",
                &json!({
                    "QueueUrl": queue_url,
                    "MaxNumberOfMessages": RECEIVE_BATCH,
                    "WaitTimeSeconds": WAIT_TIME_SECONDS,
                }),
            )
            .await;
        received["Messages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// Everything the queue at `queue_url` holds BESIDE the sentinel, read once the sentinel is
    /// in it and a further look finds nothing.
    async fn bodies_once_the_sentinel_arrives(&self, case: &str, queue_url: &str) -> Vec<String> {
        let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
        let mut held: Vec<String> = Vec::new();
        loop {
            let batch = self.read_once(case, queue_url).await;
            let nothing_this_look = batch.is_empty();
            held.extend(batch);
            if nothing_this_look && held.iter().any(|body| is_sentinel(body)) {
                break;
            }
            if Instant::now() >= giving_up_at {
                break;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        assert!(
            held.iter().any(|body| is_sentinel(body)),
            "case {case:?}: the sentinel never reached {queue_url}, so what that queue holds \
             says nothing about this case; it held {held:?}"
        );
        held.retain(|body| !is_sentinel(body));
        held
    }

    /// The notifications EACH subscriber received for the publish just made, in the order the
    /// subscribers were given: one sentinel is published to the topic, and every envelope ahead
    /// of it on a queue is that queue's answer for this case.
    async fn notifications(
        &self,
        case: &str,
        queue_urls: &[String],
        topic_arn: &str,
    ) -> Vec<Vec<Value>> {
        self.sns(
            case,
            "Publish",
            &[("TopicArn", topic_arn), ("Message", SENTINEL)],
        )
        .await;
        let mut per_subscriber = Vec::with_capacity(queue_urls.len());
        for queue_url in queue_urls {
            let envelopes = self
                .bodies_once_the_sentinel_arrives(case, queue_url)
                .await
                .iter()
                .map(|body| {
                    serde_json::from_str(body).unwrap_or_else(|error| {
                        panic!(
                            "case {case:?}: a delivered body is no document ({error}): {body:?}"
                        )
                    })
                })
                .collect();
            per_subscriber.push(envelopes);
        }
        per_subscriber
    }
}

/// Whether one queued body is a case's sentinel: the `Message` of the envelope it arrived in.
fn is_sentinel(body: &str) -> bool {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|document| {
            document
                .get("Message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .as_deref()
        == Some(SENTINEL)
}

/// Whether `actual` is the message `expected` names: the same JSON document where both are
/// documents — so a projection is judged by its members and not by the order they were written
/// in — and the same text otherwise.
fn same_message(expected: &str, actual: &str) -> bool {
    match (
        serde_json::from_str::<Value>(expected),
        serde_json::from_str::<Value>(actual),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => expected == actual,
    }
}

/// The suite's target topic, answered with the ARN an action and a grant name it by.
async fn given_topic(emulator: &Emulator, case: &str) -> String {
    let created = emulator.sns(case, "CreateTopic", &[("Name", TOPIC)]).await;
    element(&created, "TopicArn")
}

/// One SQS subscriber of `topic_arn`, answered with the url its notifications are read on.
///
/// The queue carries the policy AWS documents for an SQS subscriber — "you must ensure that the
/// Amazon SQS queue policy allows the Amazon SNS topic to send messages to the queue" — because
/// that is what admits the delivery.
async fn given_subscriber(
    emulator: &Emulator,
    case: &str,
    topic_arn: &str,
    name: &str,
) -> String {
    let created = emulator
        .sqs(case, "CreateQueue", &json!({ "QueueName": name }))
        .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue({name}) reported no QueueUrl"))
        .to_string();
    let attributes = emulator
        .sqs(
            case,
            "GetQueueAttributes",
            &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
        )
        .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn for {name} in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "sns.amazonaws.com" },
            "Action": SQS_SEND_MESSAGE_ACTION,
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": topic_arn } },
        }],
    })
    .to_string();
    emulator
        .sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
        )
        .await;
    let subscribed = emulator
        .sns(
            case,
            "Subscribe",
            &[
                ("TopicArn", topic_arn),
                ("Protocol", "sqs"),
                ("Endpoint", &queue_arn),
            ],
        )
        .await;
    let subscription = element(&subscribed, "SubscriptionArn");
    assert!(
        subscription.contains(':'),
        "case {case:?}: an SQS subscription is confirmed at once, got {subscription:?}"
    );
    url
}

/// `count` subscribers of `topic_arn`, each its own queue, in the order they were made.
async fn given_subscribers(
    emulator: &Emulator,
    case: &str,
    topic_arn: &str,
    count: usize,
) -> Vec<String> {
    let mut urls = Vec::with_capacity(count);
    for index in 0..count {
        urls.push(
            given_subscriber(
                emulator,
                case,
                topic_arn,
                &format!("iot-rule-subscriber-{index}"),
            )
            .await,
        );
    }
    urls
}

/// The role an `sns` action names: trusting the rules engine's service principal and granting
/// the publish on the topic the action targets, which is what admits the publish at all.
async fn given_publisher_role(emulator: &Emulator, case: &str, topic_arn: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = emulator
        .iam(
            case,
            "CreateRole",
            &[
                ("RoleName", PUBLISHER_ROLE),
                ("AssumeRolePolicyDocument", &trust),
            ],
        )
        .await;
    let role_arn = element(&created, "Arn");
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": PUBLISH_ACTION,
            "Resource": topic_arn,
        }],
    })
    .to_string();
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", PUBLISHER_ROLE),
                ("PolicyName", "rule-action"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
    role_arn
}

/// The rule a case stores: one `sns` action publishing what `sql` selects to `topic_arn` as
/// `role_arn`, stored enabled.
fn rule_payload(sql: &str, topic_arn: &str, role_arn: &str) -> Value {
    json!({
        "sql": sql,
        "awsIotSqlVersion": SQL_VERSION,
        "ruleDisabled": false,
        "actions": [{ "sns": { "targetArn": topic_arn, "roleArn": role_arn } }],
    })
}

/// Assert `envelopes` is the notification sequence `expected` names, each inside Amazon SNS's
/// own envelope for `topic_arn`.
fn assert_notifications(
    case: &str,
    whose: &str,
    envelopes: &[Value],
    expected: &[&str],
    topic_arn: &str,
) {
    assert_eq!(
        envelopes.len(),
        expected.len(),
        "case {case:?}: {whose} expected {} notification(s), got {envelopes:?}",
        expected.len()
    );
    for (message, envelope) in expected.iter().zip(envelopes.iter()) {
        assert_eq!(
            envelope["Type"].as_str(),
            Some("Notification"),
            "case {case:?}: {whose} expected Amazon SNS's notification envelope, got {envelope}"
        );
        assert_eq!(
            envelope["TopicArn"].as_str(),
            Some(topic_arn),
            "case {case:?}: {whose} expected the notification to name the rule's target topic \
             {topic_arn}, got {envelope}"
        );
        let delivered = envelope["Message"].as_str().unwrap_or_default();
        assert!(
            same_message(message, delivered),
            "case {case:?}: {whose} expected the message {message:?}, got {delivered:?}"
        );
    }
}

/// One row of the selection table: the rule stored, the message published, and the notification
/// every subscriber of the target topic must then have received.
struct Row {
    case: &'static str,
    /// The rule's `sql`.
    sql: &'static str,
    /// The topic the message is published to.
    topic: &'static str,
    /// The payload, as published.
    payload: &'static str,
    /// The `Message` of each notification every subscriber must receive, in order.
    expected: &'static [&'static str],
}

/// What a rule's statement SELECTS is what its `sns` action publishes, and what it does not
/// select is published nothing for — read at every subscriber of the action's target topic.
#[tokio::test]
async fn every_subscriber_of_the_target_topic_receives_the_selected_message() {
    let rows: &[Row] = &[
        Row {
            case: "the whole message under a single-level filter",
            sql: "SELECT * FROM 'fanout/plain/+'",
            topic: "fanout/plain/dev7",
            payload: r#"{"temp":41,"humidity":77,"serial":"s-1"}"#,
            expected: &[r#"{"temp":41,"humidity":77,"serial":"s-1"}"#],
        },
        Row {
            case: "a projection of one attribute beside the topic segment it names",
            sql: "SELECT temp, topic(3) AS device FROM 'fanout/projected/+'",
            topic: "fanout/projected/dev7",
            payload: r#"{"temp":41,"humidity":77,"serial":"s-1"}"#,
            expected: &[r#"{"temp":41,"device":"dev7"}"#],
        },
        Row {
            case: "an aliased attribute beside a deeper topic segment under a multi-level filter",
            sql: "SELECT humidity AS rh, topic(4) AS device FROM 'fanout/deep/#'",
            topic: "fanout/deep/room2/dev9",
            payload: r#"{"temp":41,"humidity":77}"#,
            expected: &[r#"{"rh":77,"device":"dev9"}"#],
        },
        Row {
            case: "a condition the message satisfies",
            sql: "SELECT temp FROM 'fanout/warm/+' WHERE temp > 40",
            topic: "fanout/warm/dev7",
            payload: r#"{"temp":41,"humidity":77}"#,
            expected: &[r#"{"temp":41}"#],
        },
        Row {
            case: "a condition the message does not satisfy",
            sql: "SELECT temp FROM 'fanout/warm/+' WHERE temp > 40",
            topic: "fanout/warm/dev7",
            payload: r#"{"temp":7,"humidity":77}"#,
            expected: &[],
        },
        Row {
            case: "a condition over text that the message satisfies",
            sql: "SELECT serial FROM 'fanout/kind/+' WHERE kind = 'sensor'",
            topic: "fanout/kind/dev7",
            payload: r#"{"kind":"sensor","serial":"s-1"}"#,
            expected: &[r#"{"serial":"s-1"}"#],
        },
        Row {
            case: "a condition over text that the message does not satisfy",
            sql: "SELECT serial FROM 'fanout/kind/+' WHERE kind = 'sensor'",
            topic: "fanout/kind/dev7",
            payload: r#"{"kind":"gateway","serial":"s-1"}"#,
            expected: &[],
        },
        Row {
            case: "a payload that is no document at all, selected whole",
            sql: "SELECT * FROM 'fanout/plain/+'",
            topic: "fanout/plain/dev7",
            payload: "47",
            expected: &["47"],
        },
        Row {
            case: "a topic the rule's own filter does not cover",
            sql: "SELECT * FROM 'fanout/plain/+'",
            topic: "elsewhere/plain/dev7",
            payload: r#"{"temp":41}"#,
            expected: &[],
        },
    ];

    for row in rows {
        let emulator = emulator();
        let topic_arn = given_topic(&emulator, row.case).await;
        let queue_urls = given_subscribers(&emulator, row.case, &topic_arn, 2).await;
        let role_arn = given_publisher_role(&emulator, row.case, &topic_arn).await;
        let payload = rule_payload(row.sql, &topic_arn, &role_arn);
        emulator.create_topic_rule(row.case, &payload).await;
        // The round trip: the action performed below is the one the store holds.
        let read = emulator.get_topic_rule(row.case).await;
        assert_eq!(
            read["rule"]["actions"], payload["actions"],
            "case {:?}: the rule must report exactly the persisted action, got {read}",
            row.case
        );

        emulator
            .publish(row.case, row.topic, row.payload.as_bytes())
            .await;

        let per_subscriber = emulator
            .notifications(row.case, &queue_urls, &topic_arn)
            .await;
        for (index, envelopes) in per_subscriber.iter().enumerate() {
            assert_notifications(
                row.case,
                &format!("subscriber {index}"),
                envelopes,
                row.expected,
                &topic_arn,
            );
        }
    }
}

/// Every subscriber the target topic carries receives the one notification the rule published,
/// whatever their number — and none for the message the rule's condition withheld.
#[tokio::test]
async fn the_notification_reaches_each_subscriber_whatever_their_number() {
    // The rule is the same in every case; what varies is how many subscribers the action's
    // target topic carries when the notification is published.
    let sql = "SELECT temp, topic(3) AS device FROM 'fanout/counted/+' WHERE temp > 40";
    let topic = "fanout/counted/dev7";
    let selected = r#"{"temp":41,"humidity":77}"#;
    let withheld = r#"{"temp":7,"humidity":77}"#;
    let expected = r#"{"temp":41,"device":"dev7"}"#;

    for count in 1..=3_usize {
        let case = format!("{count} subscriber(s) of the action's target topic");
        let emulator = emulator();
        let topic_arn = given_topic(&emulator, &case).await;
        let queue_urls = given_subscribers(&emulator, &case, &topic_arn, count).await;
        let role_arn = given_publisher_role(&emulator, &case, &topic_arn).await;
        emulator
            .create_topic_rule(&case, &rule_payload(sql, &topic_arn, &role_arn))
            .await;

        emulator.publish(&case, topic, withheld.as_bytes()).await;
        emulator.publish(&case, topic, selected.as_bytes()).await;

        let per_subscriber = emulator.notifications(&case, &queue_urls, &topic_arn).await;
        assert_eq!(
            per_subscriber.len(),
            count,
            "case {case:?}: expected one answer per subscriber, got {per_subscriber:?}"
        );
        for (index, envelopes) in per_subscriber.iter().enumerate() {
            assert_notifications(
                &case,
                &format!("subscriber {index}"),
                envelopes,
                &[expected],
                &topic_arn,
            );
        }
    }
}

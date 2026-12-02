// SPDX-License-Identifier: CC0-1.0

//! `Action$sns`, "Publish to an Amazon SNS topic", end to end over the wire through the real
//! `MultiServiceRouter`, with the IoT data plane, Amazon SNS, Amazon SQS and IAM mounted on the
//! same engine — the shape `core/router/src/lib.rs` mounts them in — so the action's effect is
//! observed where a client observes it: as the notification the target topic's own queue
//! subscriber receives.
//!
//! The RULE asserted here: a message published to a topic an ENABLED topic rule's `FROM`-clause
//! filter covers has each of that rule's actions performed for the message its statement
//! SELECTED — for an `sns` action, one `sns:Publish` of that selected message to the topic the
//! action's `targetArn` names, structured by delivery protocol only under the modelled `JSON`
//! message format and carried as one message for every protocol otherwise — and the action is
//! performed only where its `roleArn` both admits the IoT service principal and carries a grant
//! for that call on that topic. An action that was REFUSED is what the rule's `errorAction` is
//! handed: "the action to take when an error occurs" (`TopicRulePayload$errorAction`) receives
//! the rule-failure report naming the rule, the topic, the published payload and the failure,
//! so a role that withholds the publish is a report rather than silence. The publisher is
//! answered 200 either way, which is why every assertion below is made on a queue.
//!
//! The tables span the class rather than one recorded case:
//!
//! * the first varies what decides WHETHER and WHAT is published — the message format (the two
//!   values `MessageFormat` accepts and the member left out), the projection the statement
//!   names, a `WHERE` condition that holds and one that does not, a payload that is no document,
//!   and a topic the rule's filter does not cover;
//! * the second varies what the action's ROLE says about the publish — the grant, another
//!   action, another topic's ARN, a wildcard grant, no inline policy at all, a trust policy
//!   naming another service principal, and a permissions boundary that caps the publish away;
//! * the third is the authorization-dependent TRANSITION a client diagnoses a rule with: while
//!   the role withholds `sns:Publish` the rule's `errorAction` receives the failure report and
//!   the topic's subscriber receives nothing, and once the grant is in place the notification
//!   arrives and the error action reports nothing further.
//!
//! No assertion waits on a span: every one of them publishes a SENTINEL to the queue it is
//! about AFTER the row's own publish — through the topic for the subscriber queue and directly
//! for the error-action queue — and reads the queue until that sentinel has arrived and a
//! further look finds nothing, so a row expecting NOTHING is judged against a queue that has
//! already taken a later message.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::rules_engine::{
    sns_action::PUBLISH_ACTION, ROLE_SESSION_NAME, SQS_SEND_MESSAGE_ACTION,
};
use service_com_amazonaws_iot_awsiotservice::state::SERVICE_PRINCIPAL;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The two helpers this suite shares with the rules-engine suites beside it: the percent
// encoder and the awsQuery/XML readers one crate root already owns, and the JSON-document
// comparison a projected message is judged by.
use crate::data_endpoint_mqtt_transport::same_message;
use crate::topic_rule_kinesis_action::{encode_component, form_encode, xml_text};

/// The region every call below is signed for.
const REGION: &str = "us-east-1";

/// The SQL version every rule of this suite is written against.
const SQL_VERSION: &str = "2016-03-23";

/// Amazon SNS's awsQuery API version
/// (`smithy_query(query="service_info", model_path="services/
/// service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/
/// com-amazonaws-sns-amazonsimplenotificationservice.json")`), and IAM's.
const SNS_API_VERSION: &str = "2010-03-31";
const IAM_API_VERSION: &str = "2010-05-08";

/// The topic every rule of this suite publishes to, the queue subscribed to it, and the queue a
/// rule's `errorAction` sends its failure report to.
const TOPIC: &str = "rule-notifications";
const SUBSCRIBER_QUEUE: &str = "rule-notifications-queue";
const ERROR_QUEUE: &str = "rule-failures-queue";

/// The role an `sns` action names unless a case names its own, and the role a rule's
/// `errorAction` names.
const PUBLISHER_ROLE: &str = "rule-topic-publisher";
const ERROR_ACTION_ROLE: &str = "rule-failure-sender";

/// The message a case puts on the queue it is about AFTER the publish it is judging, so a case
/// expecting nothing is judged against a queue that has already taken a later message.
const SENTINEL: &str = "the sentinel of this case";

/// How many messages one read of a queue takes, and how long the wait for a read is: zero, so
/// the waiting is this suite's own poll loop rather than a receive that blocks.
const RECEIVE_BATCH: u64 = 10;
const WAIT_TIME_SECONDS: u64 = 0;

/// How long a queue is read for before the case gives up on its sentinel, and how long it
/// pauses between two looks. Generous: what is being waited for is a CONDITION, and every
/// delivery below is made in process.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The emulator: the IoT control plane, the IoT data plane, Amazon SNS, Amazon SQS and IAM on
/// ONE engine.
struct Emulator {
    router: MultiServiceRouter,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the front door's concern, not this suite's: the credential
    // scope is what routes a request here.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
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
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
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
    async fn create_topic_rule(&self, case: &str, rule_name: &str, payload: &Value) {
        let (status, rendered) = self
            .send(
                "POST",
                &format!("/rules/{rule_name}"),
                "iot",
                "application/json",
                &[],
                serde_json::to_vec(payload).expect("the payload serializes"),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateTopicRule({rule_name}) answered {status} with {rendered}"
        );
    }

    /// `GetTopicRule` (`GET /rules/{ruleName}`): the rule as the store holds it, which is what
    /// proves the action was persisted as written before anything is published.
    async fn get_topic_rule(&self, case: &str, rule_name: &str) -> Value {
        let (status, rendered) = self
            .send(
                "GET",
                &format!("/rules/{rule_name}"),
                "iot",
                "application/json",
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetTopicRule({rule_name}) answered {status} with {rendered}"
        );
        serde_json::from_str(&rendered).unwrap_or(Value::Null)
    }

    /// `Publish` of the IoT data plane (`POST /topics/{topic}` at QoS 1), the call the rules
    /// engine runs on. An accepted publish is a 200 whatever the rules did with it.
    async fn publish(&self, case: &str, topic: &str, payload: &[u8]) {
        let (status, rendered) = self
            .send(
                "POST",
                &format!("/topics/{}?qos=1", encode_component(topic)),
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

    /// One IAM call over the same protocol.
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
    /// everything sent to it has been read.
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
    ///
    /// The sentinel is put on the queue by the caller AFTER the publish the case is judging, so
    /// a case that expects NOTHING is judged against a queue that has already taken a later
    /// message rather than against one nothing has reached yet.
    async fn bodies_once_the_sentinel_arrives(&self, case: &str, queue_url: &str) -> Vec<String> {
        let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
        let mut held: Vec<String> = Vec::new();
        loop {
            let batch = self.read_once(case, queue_url).await;
            let empty = batch.is_empty();
            held.extend(batch);
            if empty && held.iter().any(|body| is_sentinel(body)) {
                break;
            }
            if Instant::now() >= giving_up_at {
                break;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        assert!(
            held.iter().any(|body| is_sentinel(body)),
            "case {case:?}: the sentinel never arrived, so what the queue holds says nothing \
             about this case; it held {held:?}"
        );
        held.retain(|body| !is_sentinel(body));
        held
    }

    /// The notifications the topic's subscriber received for the publish just made: a sentinel
    /// is published to the topic itself, and every envelope ahead of it is the case's.
    async fn notifications(&self, case: &str, queue_url: &str, topic_arn: &str) -> Vec<Value> {
        self.sns(
            case,
            "Publish",
            &[("TopicArn", topic_arn), ("Message", SENTINEL)],
        )
        .await;
        self.bodies_once_the_sentinel_arrives(case, queue_url)
            .await
            .iter()
            .map(|body| {
                serde_json::from_str(body).unwrap_or_else(|error| {
                    panic!("case {case:?}: a delivered body is no document ({error}): {body:?}")
                })
            })
            .collect()
    }

    /// The rule-failure reports the `errorAction` queue received for the publish just made: the
    /// sentinel goes on that queue directly, since no topic feeds it.
    async fn error_reports(&self, case: &str, queue_url: &str) -> Vec<Value> {
        self.sqs(
            case,
            "SendMessage",
            &json!({ "QueueUrl": queue_url, "MessageBody": SENTINEL }),
        )
        .await;
        self.bodies_once_the_sentinel_arrives(case, queue_url)
            .await
            .iter()
            .map(|body| {
                serde_json::from_str(body).unwrap_or_else(|error| {
                    panic!("case {case:?}: a failure report is no document ({error}): {body:?}")
                })
            })
            .collect()
    }
}

/// Whether one queued body is the case's sentinel: the text itself for a message sent to the
/// queue directly, and the `Message` of the envelope for one that arrived through the topic.
fn is_sentinel(body: &str) -> bool {
    body == SENTINEL
        || serde_json::from_str::<Value>(body)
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

/// A queue called `name`: its url and the ARN a policy or a subscription names it by.
async fn given_queue(emulator: &Emulator, case: &str, name: &str) -> (String, String) {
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
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn for {name} in {attributes}"))
        .to_string();
    (url, arn)
}

/// The suite's target topic with its SQS subscriber: the topic's ARN and the url the
/// notifications are then read on.
///
/// The queue carries the policy AWS documents for an SQS subscriber — "you must ensure that the
/// Amazon SQS queue policy allows the Amazon SNS topic to send messages to the queue" — because
/// that is what admits the delivery.
async fn given_topic_with_subscriber(emulator: &Emulator, case: &str) -> (String, String) {
    let created = emulator.sns(case, "CreateTopic", &[("Name", TOPIC)]).await;
    let topic_arn = xml_text(&created, "TopicArn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateTopic reported no TopicArn: {created}"));
    let (url, queue_arn) = given_queue(emulator, case, SUBSCRIBER_QUEUE).await;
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
                ("TopicArn", &topic_arn),
                ("Protocol", "sqs"),
                ("Endpoint", &queue_arn),
            ],
        )
        .await;
    let subscription = xml_text(&subscribed, "SubscriptionArn").unwrap_or_else(|| {
        panic!("case {case:?}: Subscribe reported no SubscriptionArn: {subscribed}")
    });
    assert!(
        subscription.contains(':'),
        "case {case:?}: an SQS subscription is confirmed at once, got {subscription:?}"
    );
    (topic_arn, url)
}

/// A trust policy admitting one service principal, written as a client sends it.
fn trust_policy(principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principal },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity policy allowing one action on one resource.
fn identity_policy(action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": action, "Resource": resource }],
    })
    .to_string()
}

/// A role trusting `principal`, carrying an inline policy allowing `allowed` on `resource` when
/// the case names one; answered with the ARN IAM persisted.
async fn given_role(
    emulator: &Emulator,
    case: &str,
    name: &str,
    principal: &str,
    allowed: Option<(&str, &str)>,
) -> String {
    let trust = trust_policy(principal);
    let created = emulator
        .iam(
            case,
            "CreateRole",
            &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
        )
        .await;
    let arn = xml_text(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole reported no Arn: {created}"));
    if let Some((action, resource)) = allowed {
        given_inline_policy(emulator, case, name, action, resource).await;
    }
    arn
}

/// Put the inline policy allowing `action` on `resource` on the role `name` — the call a client
/// repairs a role with after a rule's action was refused.
async fn given_inline_policy(
    emulator: &Emulator,
    case: &str,
    name: &str,
    action: &str,
    resource: &str,
) {
    let document = identity_policy(action, resource);
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name),
                ("PolicyName", "rule-action"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
}

/// Cap the role `name` by a permissions boundary allowing `action` on every resource: a managed
/// policy of this account, attached as the role's boundary the way a client does it.
async fn given_boundary(emulator: &Emulator, case: &str, name: &str, action: &str) {
    let document = identity_policy(action, "*");
    let created = emulator
        .iam(
            case,
            "CreatePolicy",
            &[
                ("PolicyName", "rule-action-boundary"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
    let arn = xml_text(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreatePolicy reported no Arn: {created}"));
    emulator
        .iam(
            case,
            "PutRolePermissionsBoundary",
            &[("RoleName", name), ("PermissionsBoundary", &arn)],
        )
        .await;
}

/// One `sns` action of a rule, as a client writes it: the target topic, the role and the
/// message format when the case names one.
fn sns_action(topic_arn: &str, role_arn: &str, message_format: Option<&str>) -> Value {
    let mut action = json!({ "targetArn": topic_arn, "roleArn": role_arn });
    if let Some(format) = message_format {
        action["messageFormat"] = json!(format);
    }
    json!({ "sns": action })
}

/// The ARN of a topic this account does not hold, which a grant may name instead of the one the
/// action publishes to: built off the real ARN, so no literal from any one run appears here.
fn other_topic_arn(topic_arn: &str) -> String {
    topic_arn.replace(TOPIC, "another-topic")
}

/// One row of the publish table: the rule the case stores, the message it publishes, and the
/// notification messages the subscriber must then have received.
struct Row {
    case: &'static str,
    /// The rule's `sql`.
    sql: &'static str,
    /// The `messageFormat` the action names, and `None` for an action naming none.
    message_format: Option<&'static str>,
    /// The topic the message is published to.
    topic: &'static str,
    /// The payload, as published.
    payload: &'static str,
    /// The `Message` of each notification the subscriber must receive, in order.
    expected: &'static [&'static str],
}

/// An `sns` action publishes the message its rule's statement selected to the topic it names,
/// in the format it names — and publishes nothing for a message the statement does not select.
#[tokio::test]
async fn an_sns_action_publishes_the_selected_message_to_its_target_topic() {
    let rows: &[Row] = &[
        Row {
            case: "an action naming no messageFormat, which is the documented RAW default",
            sql: "SELECT * FROM 'notify/plain/+'",
            message_format: None,
            topic: "notify/plain/dev7",
            payload: r#"{"temp":41,"humidity":77}"#,
            expected: &[r#"{"temp":41,"humidity":77}"#],
        },
        Row {
            case: "the modelled RAW format, which carries the body as it stands",
            sql: "SELECT * FROM 'notify/raw/+'",
            message_format: Some("RAW"),
            topic: "notify/raw/dev7",
            payload: r#"{"temp":41,"humidity":77}"#,
            expected: &[r#"{"temp":41,"humidity":77}"#],
        },
        Row {
            case: "a projection naming attributes and a topic segment",
            sql: "SELECT temp, topic(3) AS device FROM 'notify/projected/+'",
            message_format: Some("RAW"),
            topic: "notify/projected/dev7",
            payload: r#"{"temp":41,"humidity":77,"serial":"s-1"}"#,
            expected: &[r#"{"temp":41,"device":"dev7"}"#],
        },
        Row {
            case: "a condition the message satisfies",
            sql: "SELECT * FROM 'notify/warm/+' WHERE temp > 40",
            message_format: Some("RAW"),
            topic: "notify/warm/dev7",
            payload: r#"{"temp":41}"#,
            expected: &[r#"{"temp":41}"#],
        },
        Row {
            case: "a condition the message does not satisfy",
            sql: "SELECT * FROM 'notify/warm/+' WHERE temp > 40",
            message_format: Some("RAW"),
            topic: "notify/warm/dev7",
            payload: r#"{"temp":7}"#,
            expected: &[],
        },
        Row {
            case: "the modelled JSON format, whose body SNS reads one message per protocol out of",
            sql: "SELECT * FROM 'notify/structured/+'",
            message_format: Some("JSON"),
            topic: "notify/structured/dev7",
            payload: r#"{"default":"for every protocol","sqs":"for the queue alone"}"#,
            expected: &["for the queue alone"],
        },
        Row {
            case: "a payload that is no document at all, selected whole",
            sql: "SELECT * FROM 'notify/plain/+'",
            message_format: Some("RAW"),
            topic: "notify/plain/dev7",
            payload: "47",
            expected: &["47"],
        },
        Row {
            case: "a topic the rule's own filter does not cover",
            sql: "SELECT * FROM 'notify/plain/+'",
            message_format: Some("RAW"),
            topic: "elsewhere/plain/dev7",
            payload: r#"{"temp":41}"#,
            expected: &[],
        },
    ];

    for row in rows {
        let emulator = emulator();
        let (topic_arn, queue_url) = given_topic_with_subscriber(&emulator, row.case).await;
        let role_arn = given_role(
            &emulator,
            row.case,
            PUBLISHER_ROLE,
            SERVICE_PRINCIPAL,
            Some((PUBLISH_ACTION, &topic_arn)),
        )
        .await;
        let action = sns_action(&topic_arn, &role_arn, row.message_format);
        emulator
            .create_topic_rule(
                row.case,
                "to_the_topic",
                &json!({
                    "sql": row.sql,
                    "awsIotSqlVersion": SQL_VERSION,
                    "ruleDisabled": false,
                    "actions": [action.clone()],
                }),
            )
            .await;
        // The round trip: the action the rule performs is the one the store holds.
        let read = emulator.get_topic_rule(row.case, "to_the_topic").await;
        assert_eq!(
            read["rule"]["actions"],
            json!([action]),
            "case {:?}: the rule must report exactly the persisted action, got {read}",
            row.case
        );

        emulator
            .publish(row.case, row.topic, row.payload.as_bytes())
            .await;

        let delivered = emulator
            .notifications(row.case, &queue_url, &topic_arn)
            .await;
        assert_eq!(
            delivered.len(),
            row.expected.len(),
            "case {:?}: expected {} notification(s), got {delivered:?}",
            row.case,
            row.expected.len()
        );
        for (expected, envelope) in row.expected.iter().zip(delivered.iter()) {
            assert_eq!(
                envelope["Type"].as_str(),
                Some("Notification"),
                "case {:?}: expected the SNS notification envelope, got {envelope}",
                row.case
            );
            assert_eq!(
                envelope["TopicArn"].as_str(),
                Some(topic_arn.as_str()),
                "case {:?}: the notification must name the rule's target topic, got {envelope}",
                row.case
            );
            let message = envelope["Message"].as_str().unwrap_or_default();
            assert!(
                same_message(expected, message),
                "case {:?}: expected the message {expected:?}, got {message:?}",
                row.case
            );
        }
    }
}

/// One row of the role table: what the role says about the publish, and whether the
/// notification is then published at all.
struct RoleRow {
    case: &'static str,
    /// The service principal the role's trust document admits.
    principal: &'static str,
    /// The inline grant the role carries: the action, and the resource (`""` for the topic the
    /// action publishes to, `"other"` for a topic of this account it does not).
    allowed: Option<(&'static str, &'static str)>,
    /// The action a permissions boundary caps the role by, when the row attaches one.
    boundary: Option<&'static str>,
    /// Whether the notification must reach the topic's subscriber.
    published: bool,
}

/// An `sns` action is performed only where its role admits the IoT service principal and grants
/// `sns:Publish` on the topic it names; otherwise nothing is published.
#[tokio::test]
async fn an_sns_actions_role_decides_whether_the_notification_is_published() {
    let rows: &[RoleRow] = &[
        RoleRow {
            case: "the role grants the publish on that topic",
            principal: SERVICE_PRINCIPAL,
            allowed: Some((PUBLISH_ACTION, "")),
            boundary: None,
            published: true,
        },
        RoleRow {
            case: "the role grants every SNS action on every resource",
            principal: SERVICE_PRINCIPAL,
            allowed: Some(("sns:*", "*")),
            boundary: None,
            published: true,
        },
        RoleRow {
            case: "the role carries no inline policy at all",
            principal: SERVICE_PRINCIPAL,
            allowed: None,
            boundary: None,
            published: false,
        },
        RoleRow {
            case: "the role's policy names another action on that topic",
            principal: SERVICE_PRINCIPAL,
            allowed: Some(("sns:Subscribe", "")),
            boundary: None,
            published: false,
        },
        RoleRow {
            case: "the role's policy grants the publish on another topic",
            principal: SERVICE_PRINCIPAL,
            allowed: Some((PUBLISH_ACTION, "other")),
            boundary: None,
            published: false,
        },
        RoleRow {
            case: "the role does not trust the IoT service principal",
            principal: "lambda.amazonaws.com",
            allowed: Some((PUBLISH_ACTION, "")),
            boundary: None,
            published: false,
        },
        RoleRow {
            case: "a permissions boundary that covers the publish",
            principal: SERVICE_PRINCIPAL,
            allowed: Some((PUBLISH_ACTION, "")),
            boundary: Some("sns:*"),
            published: true,
        },
        RoleRow {
            case: "a permissions boundary that caps the publish away",
            principal: SERVICE_PRINCIPAL,
            allowed: Some((PUBLISH_ACTION, "")),
            boundary: Some("sns:Subscribe"),
            published: false,
        },
    ];

    const MESSAGE: &str = r#"{"temp":41,"marker":"m-1"}"#;

    for row in rows {
        let emulator = emulator();
        let (topic_arn, queue_url) = given_topic_with_subscriber(&emulator, row.case).await;
        let other = other_topic_arn(&topic_arn);
        let allowed = row.allowed.map(|(action, resource)| {
            let resource = match resource {
                "" => topic_arn.as_str(),
                "other" => other.as_str(),
                literal => literal,
            };
            (action, resource)
        });
        let role_arn =
            given_role(&emulator, row.case, PUBLISHER_ROLE, row.principal, allowed).await;
        if let Some(action) = row.boundary {
            given_boundary(&emulator, row.case, PUBLISHER_ROLE, action).await;
        }
        emulator
            .create_topic_rule(
                row.case,
                "to_the_topic",
                &json!({
                    "sql": "SELECT * FROM 'notify/role/one'",
                    "awsIotSqlVersion": SQL_VERSION,
                    "ruleDisabled": false,
                    "actions": [sns_action(&topic_arn, &role_arn, Some("RAW"))],
                }),
            )
            .await;

        emulator
            .publish(row.case, "notify/role/one", MESSAGE.as_bytes())
            .await;

        let delivered = emulator
            .notifications(row.case, &queue_url, &topic_arn)
            .await;
        if row.published {
            assert_eq!(
                delivered.len(),
                1,
                "case {:?}: expected one notification for a publish the role grants, got \
                 {delivered:?}",
                row.case
            );
            let message = delivered[0]["Message"].as_str().unwrap_or_default();
            assert!(
                same_message(MESSAGE, message),
                "case {:?}: expected the selected message {MESSAGE:?}, got {message:?}",
                row.case
            );
        } else {
            assert!(
                delivered.is_empty(),
                "case {:?}: expected no notification for a publish the role does not grant, got \
                 {delivered:?}",
                row.case
            );
        }
    }
}

/// While the action's role withholds `sns:Publish` the rule's `errorAction` receives the
/// rule-failure report and the topic's subscriber receives nothing; once the grant is in place
/// the notification arrives and the error action reports nothing further.
#[tokio::test]
async fn a_refused_sns_action_reaches_the_rules_error_action_until_the_role_grants_it() {
    let case = "an sns action whose role withholds the publish, then grants it";
    let emulator = emulator();
    let (topic_arn, queue_url) = given_topic_with_subscriber(&emulator, case).await;
    let (error_url, error_arn) = given_queue(&emulator, case, ERROR_QUEUE).await;
    // The action's role: trusted by this service, but carrying NO grant for the publish yet.
    let role_arn = given_role(&emulator, case, PUBLISHER_ROLE, SERVICE_PRINCIPAL, None).await;
    // The error action's own role, which may always make its send: what the error action is
    // about is the OTHER action's failure, not its own permissions.
    let error_role_arn = given_role(
        &emulator,
        case,
        ERROR_ACTION_ROLE,
        SERVICE_PRINCIPAL,
        Some((SQS_SEND_MESSAGE_ACTION, &error_arn)),
    )
    .await;
    let rule = "to_the_topic_or_the_error_queue";
    let topic = "notify/errors/dev1";
    let payload = r#"{"temp":41,"marker":"m-1"}"#;
    emulator
        .create_topic_rule(
            case,
            rule,
            &json!({
                "sql": "SELECT * FROM 'notify/errors/+'",
                "awsIotSqlVersion": SQL_VERSION,
                "ruleDisabled": false,
                "actions": [sns_action(&topic_arn, &role_arn, Some("RAW"))],
                "errorAction": {
                    "sqs": { "roleArn": error_role_arn, "queueUrl": error_url, "useBase64": false },
                },
            }),
        )
        .await;

    emulator.publish(case, topic, payload.as_bytes()).await;

    // The refused publish is REPORTED: one failure record naming the rule, the topic, the
    // published payload and the action that failed.
    let reports = emulator.error_reports(case, &error_url).await;
    assert_eq!(
        reports.len(),
        1,
        "case {case:?}: expected one failure report for the refused publish, got {reports:?}"
    );
    let report = &reports[0];
    assert_eq!(
        report["ruleName"].as_str(),
        Some(rule),
        "case {case:?}: the report must name the rule that failed, got {report}"
    );
    assert_eq!(
        report["topic"].as_str(),
        Some(topic),
        "case {case:?}: the report must name the topic published to, got {report}"
    );
    assert_eq!(
        report["base64OriginalPayload"].as_str(),
        Some(aws_smithy_types::base64::encode(payload).as_str()),
        "case {case:?}: the report must carry the published payload, got {report}"
    );
    let failures = report["failures"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        failures.len(),
        1,
        "case {case:?}: expected exactly the one failed action, got {report}"
    );
    assert_eq!(
        failures[0]["failedAction"].as_str(),
        // The name AWS IoT's own failure report spells the SNS action by, which is not the
        // capitalisation of the model's shape id.
        Some("SNSAction"),
        "case {case:?}: the report must name the action AWS names, got {report}"
    );
    assert_eq!(
        failures[0]["failedResource"].as_str(),
        Some(topic_arn.as_str()),
        "case {case:?}: the report must name the topic the publish was refused on, got {report}"
    );
    // The refusal is the shared identity-based sentence about the SESSION the rules engine
    // performs the action as, which is what every role refusal of this engine is worded by.
    let expected_refusal = service_common::iam_authorization::not_authorized_by_identity_policy(
        &service_common::iam_role::assumed_role_session_arn(&role_arn, ROLE_SESSION_NAME),
        PUBLISH_ACTION,
        &topic_arn,
        &service_common::iam_authorization::no_identity_policy_allows(PUBLISH_ACTION),
    );
    assert_eq!(
        failures[0]["errorMessage"].as_str(),
        Some(expected_refusal.as_str()),
        "case {case:?}: expected the refusal {expected_refusal:?}, got {report}"
    );
    // And nothing reached the topic's subscriber while the role withheld the publish.
    let withheld = emulator.notifications(case, &queue_url, &topic_arn).await;
    assert!(
        withheld.is_empty(),
        "case {case:?}: expected no notification while the role withholds the publish, got \
         {withheld:?}"
    );

    // The client repairs the role, and the very next publish is delivered.
    given_inline_policy(
        &emulator,
        case,
        PUBLISHER_ROLE,
        PUBLISH_ACTION,
        &topic_arn,
    )
    .await;
    emulator.publish(case, topic, payload.as_bytes()).await;

    let delivered = emulator.notifications(case, &queue_url, &topic_arn).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the notification once the role grants the publish, got \
         {delivered:?}"
    );
    let message = delivered[0]["Message"].as_str().unwrap_or_default();
    assert!(
        same_message(payload, message),
        "case {case:?}: expected the selected message {payload:?}, got {message:?}"
    );
    let after = emulator.error_reports(case, &error_url).await;
    assert!(
        after.is_empty(),
        "case {case:?}: expected no further failure report once the publish succeeds, got \
         {after:?}"
    );
}

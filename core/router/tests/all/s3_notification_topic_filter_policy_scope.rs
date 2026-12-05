// SPDX-License-Identifier: CC0-1.0

//! Filtering an Amazon S3 event notification AT THE TOPIC: which of a topic's subscriptions a
//! bucket's object event reaches, once each of them carries a filter policy of its own.
//!
//! The rule under test: **a subscription's filter policy is applied to the part of the
//! publication its `FilterPolicyScope` names — the message body under `MessageBody`, the
//! message attributes under the `MessageAttributes` default — so a publication that carries a
//! JSON document as its `Message` and NO message attributes, which is what Amazon S3 publishes
//! an object event as, reaches exactly those subscriptions whose body-scoped policy that
//! document satisfies, and no attribute-scoped one.**
//!
//! Three crates have to agree for that to hold — S3 builds the event document and publishes it
//! as the notification's message, SNS applies each subscription's policy under its own scope,
//! SQS holds the subscribed queues — so the suite lives here. The SNS crate's own
//! `filter_policy_delivery` and `subscription_filter_policy_matching` suites pin the matching
//! grammar against a message a client published directly, and
//! [`crate::s3_object_events_fan_out_through_sns`] pins the S3 -> SNS hop onto an UNFILTERED
//! subscription; what only this suite reaches is the filtered fan-out of an S3 notification,
//! where the body is the one S3 wrote and there are no attributes to read at all.
//!
//! The rows differ along what the rule generalises over: which scope the subscription states
//! (`MessageBody`, `MessageAttributes`, none at all), how deep into the event document the
//! policy reaches (a member of the record, a member two and three levels inside it), which
//! operator decides it (an exact value, `prefix`, `suffix`, `numeric`, `anything-but`,
//! `exists`), whether the policy mirrors the document's own shape or names a record member at
//! the top level, and whether the subscription carries a policy at all. Each row is judged
//! TWICE over, against two different object changes on the same bucket — a write and a delete —
//! because the document those produce differs in the very members the policies read.
//!
//! Every value a policy below names comes from the Amazon S3 event message structure's record
//! (`eventSource`, `eventName`, `s3.bucket.name`, `s3.object.key`, `s3.object.size`,
//! `glacierEventData`), not from one recorded delivery.
//!
//! The awsQuery form encoder and the XML element readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request here is signed for, and so the Region the bucket, the topic and the
/// queues belong to.
const REGION: &str = "us-west-2";

/// The XML namespace a client's S3 payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The service principal Amazon S3 publishes notifications under, and the one Amazon SNS
/// delivers to a subscribed queue under — each the identity the destination's own policy has to
/// grant for that delivery to be made.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The action S3 performs on a topic destination, and the one SNS performs on a subscribed
/// queue.
const PUBLISH_ACTION: &str = "sns:Publish";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The subscription attributes a row writes: "FilterPolicy – The simple JSON object that lets
/// your subscriber receive only a subset of messages" and "FilterPolicyScope – This attribute
/// lets you choose the filtering scope" (`SubscribeInput$Attributes` doc).
const FILTER_POLICY: &str = "FilterPolicy";
const FILTER_POLICY_SCOPE: &str = "FilterPolicyScope";

/// The two filtering scopes SNS defines: "MessageAttributes (default) – The filter is applied
/// on the message attributes. MessageBody – The filter is applied on the message body"
/// (`GetSubscriptionAttributesResponse$Attributes` doc).
const MESSAGE_BODY_SCOPE: &str = "MessageBody";
const MESSAGE_ATTRIBUTES_SCOPE: &str = "MessageAttributes";

/// The object every change below is made on, and the bytes a write stores — so the size a
/// record reports has one expected value and the key carries the suffix a row filters on.
const OBJECT_KEY: &str = "orders/2026/order-1.json";
const OBJECT_BODY: &str = "{\"order\":1}";

/// The `Id` the configuration carries, the `eventSource` of every record S3 publishes about an
/// object, and the `eventName` of the two changes the rows are judged against — each without
/// the `s3:` prefix the configuration's `Event` values carry, which is how a record names it.
const CONFIGURATION_ID: &str = "body-scope";
const EVENT_SOURCE: &str = "aws:s3";
const WRITTEN_EVENT_NAME: &str = "ObjectCreated:Put";
const DELETED_EVENT_NAME: &str = "ObjectRemoved:Delete";

/// How long a wait for an asynchronous delivery lasts before giving up, and how long ONE
/// `ReceiveMessage` of that wait asks Amazon SQS to hold the call open for: "the duration (in
/// seconds) for which the call waits for a message to arrive in the queue before returning. If
/// a message is available, the call returns sooner" (`ReceiveMessageRequest$WaitTimeSeconds`),
/// whose documented maximum is 20 seconds. Nothing here sleeps: the wait is the queue's own,
/// and it ends the moment the delivery lands.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const DELIVERY_WAIT_SECONDS: u64 = 20;

/// How long a row that must receive NOTHING holds its queue's long poll open for, after every
/// delivery the same change owed elsewhere has already been observed.
const QUIET_WAIT_SECONDS: u64 = 2;

/// The whole emulator over one engine, exactly as the binary assembles it — so which service
/// claims each call, S3's and SNS's own in-process calls included, is decided by the production
/// mount rather than by a hand-picked set.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must answer 200, as its
/// parsed body.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("authorization", authorization("sqs"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon SNS awsQuery call (API version 2010-03-31) that must answer 200, as its XML body.
async fn sns(router: &MultiServiceRouter, case: &str, action: &str, members: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("authorization", authorization("sns"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SNS {action}, got {status} with {text}"
    );
    text
}

/// One response of S3's REST surface: its status and its body as text.
struct Answer {
    status: u16,
    body: String,
}

/// Dispatch one request against S3's REST surface, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> Answer {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/xml")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).into_owned(),
    }
}

/// `PUT /<bucket>` — `CreateBucket`, in the Region every call here is signed for.
async fn create_bucket(router: &MultiServiceRouter, case: &str, bucket: &str) {
    let answer = s3(
        router,
        "PUT",
        &format!("/{bucket}"),
        &format!(
            "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        ),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: CreateBucket({bucket:?}) must succeed, got {} with {}",
        answer.status, answer.body
    );
}

/// The object change one phase of a row makes on the configured bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// `PUT /<bucket>/<key>` — `PutObject`.
    Written,
    /// `DELETE /<bucket>/<key>` — `DeleteObject`, whose modelled success is 204.
    Deleted,
}

impl Change {
    /// How this suite names the change in a case.
    fn named(self) -> &'static str {
        match self {
            Self::Written => "an object written",
            Self::Deleted => "the object deleted",
        }
    }

    /// The `eventName` the record of this change carries.
    fn event_name(self) -> &'static str {
        match self {
            Self::Written => WRITTEN_EVENT_NAME,
            Self::Deleted => DELETED_EVENT_NAME,
        }
    }

    /// Make the change, which must succeed.
    async fn make(self, router: &MultiServiceRouter, bucket: &str) {
        let (method, body, expected) = match self {
            Self::Written => ("PUT", OBJECT_BODY, 200),
            Self::Deleted => ("DELETE", "", 204),
        };
        let answer = s3(router, method, &format!("/{bucket}/{OBJECT_KEY}"), body).await;
        assert_eq!(
            answer.status,
            expected,
            "case {:?}: the change must be made, got {} with {}",
            self.named(),
            answer.status,
            answer.body
        );
    }
}

/// `PUT /<bucket>?notification` with ONE `TopicConfiguration` naming `topic_arn` for `events`.
///
/// The elements are the `xmlName`s the model puts on `NotificationConfiguration` and on the
/// topic configuration's ARN member (`smithy_query(query="shape",shape="TopicConfiguration")`:
/// `TopicArn` is bound as `Topic`).
async fn put_topic_notification(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    topic_arn: &str,
    events: &[&str],
) {
    let mut body = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\"><TopicConfiguration>\
         <Id>{CONFIGURATION_ID}</Id><Topic>{topic_arn}</Topic>"
    );
    for event in events {
        body.push_str(&format!("<Event>{event}</Event>"));
    }
    body.push_str("</TopicConfiguration></NotificationConfiguration>");
    let answer = s3(router, "PUT", &format!("/{bucket}?notification"), &body).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the topic configuration must be recorded, got {} with {}",
        answer.status, answer.body
    );
}

/// Everything waiting on the queue at `url`, holding the queue's own long poll open for
/// `wait_seconds`, each body parsed as the JSON it carries and DELETED as it is read — so
/// nothing one phase received comes back into view for the next.
async fn received(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait_seconds: u64,
) -> Vec<Value> {
    let answer = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait_seconds,
        }),
    )
    .await;
    let messages = answer["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::with_capacity(messages.len());
    for message in &messages {
        let handle = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a ReceiptHandle, got {message}"));
        sqs(
            router,
            case,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
        let body = message["Body"].as_str().unwrap_or_default();
        bodies.push(serde_json::from_str(body).unwrap_or(Value::Null));
    }
    bodies
}

/// The ONE message the queue receives, waiting up to [`DELIVERY_BUDGET`] for the delivery on
/// the queue's own long poll, or `None` when none arrives in that time.
///
/// One object change is published once, so the batch that carries it holds exactly one envelope:
/// a second copy of the same notification is a fan-out made twice, which this reads rather than
/// discards.
async fn delivered(router: &MultiServiceRouter, case: &str, url: &str) -> Option<Value> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let mut messages = received(router, case, url, DELIVERY_WAIT_SECONDS).await;
        if !messages.is_empty() {
            assert_eq!(
                messages.len(),
                1,
                "case {case:?}: the change was published once, so exactly one envelope must \
                 reach this subscriber, got {messages:?}"
            );
            return Some(messages.remove(0));
        }
        if Instant::now() >= deadline {
            return None;
        }
    }
}

/// Whatever the queue receives over one [`QUIET_WAIT_SECONDS`] long poll, which is how a row
/// asserts that NOTHING reached it.
async fn nothing_delivered(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    received(router, case, url, QUIET_WAIT_SECONDS).await
}

/// The message one SNS envelope on the queue carries, parsed as the document S3 published.
fn published_document(case: &str, envelope: &Value) -> Value {
    assert_eq!(
        envelope["Type"].as_str(),
        Some("Notification"),
        "case {case:?}: what arrived must be an Amazon SNS notification envelope, got {envelope}"
    );
    let message = envelope["Message"].as_str().unwrap_or_default();
    serde_json::from_str(message).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the envelope's message must be the document S3 published \
             ({error}): {message}"
        )
    })
}

/// A one-or-many statement list wrapped as a policy document.
fn document(statements: Value) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// A statement allowing `principal` to perform `action` on `resource`.
fn grant(sid: &str, principal: &str, action: &str, resource: &str) -> Value {
    json!({
        "Sid": sid,
        "Effect": "Allow",
        "Principal": { "Service": principal },
        "Action": action,
        "Resource": resource,
    })
}

/// A queue whose own policy admits the Amazon SNS delivery — "you must ensure that the Amazon
/// SQS queue policy allows the Amazon SNS topic to send messages to the queue" — as its url and
/// its ARN.
async fn queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string();
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn, got {reported}"))
        .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "Attributes": {
                "Policy": document(json!([grant(
                    "AllowSnsDelivery",
                    SNS_PRINCIPAL,
                    SEND_MESSAGE_ACTION,
                    &arn,
                )])),
            },
        }),
    )
    .await;
    (url, arn)
}

/// One row of the table: the subscription's filtering scope and policy, and whether the
/// notification of each object change must reach it.
struct Row {
    case: &'static str,
    /// `None` leaves `FilterPolicyScope` unset, which is the documented `MessageAttributes`
    /// default.
    scope: Option<&'static str>,
    /// `None` subscribes with no filter policy at all, which receives every message published
    /// to the topic. The argument is the publishing bucket's name, which one policy names.
    policy: Option<fn(&str) -> Value>,
    on_write: bool,
    on_delete: bool,
}

impl Row {
    /// Whether the notification of `change` must reach this row's subscription.
    fn delivered(&self, change: Change) -> bool {
        match change {
            Change::Written => self.on_write,
            Change::Deleted => self.on_delete,
        }
    }
}

/// The table, over the class the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a body-scoped policy naming the write's own event type",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| json!({ "Records": { "eventName": [WRITTEN_EVENT_NAME] } })),
            on_write: true,
            on_delete: false,
        },
        Row {
            case: "a body-scoped policy on the prefix every creation's event type carries",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({ "Records": { "eventName": [{ "prefix": "ObjectCreated:" }] } })
            }),
            on_write: true,
            on_delete: false,
        },
        Row {
            case: "a body-scoped policy on the prefix every removal's event type carries",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({ "Records": { "eventName": [{ "prefix": "ObjectRemoved:" }] } })
            }),
            on_write: false,
            on_delete: true,
        },
        Row {
            case: "a body-scoped policy reaching the publishing bucket's name three levels in",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|bucket| {
                json!({ "Records": { "s3": { "bucket": { "name": [bucket] } } } })
            }),
            on_write: true,
            on_delete: true,
        },
        Row {
            case: "a body-scoped policy on the suffix of the changed object's key",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({ "Records": { "s3": { "object": { "key": [{ "suffix": ".json" }] } } } })
            }),
            on_write: true,
            on_delete: true,
        },
        Row {
            // "A removal reports no size, exactly as S3's own record omits it": the member is
            // there for a write and absent for a delete, so a numeric condition on it holds of
            // one and not the other.
            case: "a body-scoped policy on a size the changed object has to report",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({
                    "Records": { "s3": { "object": { "size": [{ "numeric": [">", 0] }] } } },
                })
            }),
            on_write: true,
            on_delete: false,
        },
        Row {
            case: "a body-scoped policy excluding the event source every S3 record carries",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({ "Records": { "eventSource": [{ "anything-but": [EVENT_SOURCE] }] } })
            }),
            on_write: false,
            on_delete: false,
        },
        Row {
            // "The `glacierEventData` key is only visible for `s3:ObjectRestore:Completed`
            // events" (Amazon S3 User Guide, *Event message structure*), so no record of an
            // object change carries it.
            case: "a body-scoped policy requiring a member only a restore's record carries",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| {
                json!({ "Records": { "glacierEventData": [{ "exists": true }] } })
            }),
            on_write: false,
            on_delete: false,
        },
        Row {
            case: "a body-scoped policy naming a record member at the document's top level",
            scope: Some(MESSAGE_BODY_SCOPE),
            policy: Some(|_| json!({ "eventName": [WRITTEN_EVENT_NAME] })),
            on_write: false,
            on_delete: false,
        },
        Row {
            case: "the same policy scoped to the message attributes",
            scope: Some(MESSAGE_ATTRIBUTES_SCOPE),
            policy: Some(|_| json!({ "eventName": [WRITTEN_EVENT_NAME] })),
            on_write: false,
            on_delete: false,
        },
        Row {
            case: "the same policy with no filtering scope stated at all",
            scope: None,
            policy: Some(|_| json!({ "eventName": [WRITTEN_EVENT_NAME] })),
            on_write: false,
            on_delete: false,
        },
        Row {
            case: "a subscription carrying no filter policy",
            scope: None,
            policy: None,
            on_write: true,
            on_delete: true,
        },
    ]
}

/// Subscribe a queue of its own to `topic_arn` under this row's attributes, as that queue's url.
async fn subscribe(
    router: &MultiServiceRouter,
    topic_arn: &str,
    bucket: &str,
    name: &str,
    row: &Row,
) -> String {
    let case = row.case;
    let (url, arn) = queue(router, case, name).await;
    let policy = row.policy.map(|build| build(bucket).to_string());
    let mut members: Vec<(&str, &str)> = vec![
        ("TopicArn", topic_arn),
        ("Protocol", "sqs"),
        ("Endpoint", &arn),
        ("ReturnSubscriptionArn", "true"),
    ];
    if let Some(policy) = policy.as_deref() {
        members.push(("Attributes.entry.1.key", FILTER_POLICY));
        members.push(("Attributes.entry.1.value", policy));
    }
    if let Some(scope) = row.scope {
        members.push(("Attributes.entry.2.key", FILTER_POLICY_SCOPE));
        members.push(("Attributes.entry.2.value", scope));
    }
    sns(router, case, "Subscribe", &members).await;
    url
}

/// The whole path: a bucket publishing its object events to one topic, whose subscriptions each
/// filter under a scope and a policy of their own. Each change is delivered to exactly the
/// subscriptions whose body-scoped policy the event document satisfies.
#[tokio::test]
async fn an_s3_notification_reaches_the_subscriptions_whose_body_scoped_policy_it_satisfies() {
    let setup = "a bucket publishing its object events to one filtered topic";
    let bucket = "s3-topic-body-scope-fan-out";
    let router = router();
    create_bucket(&router, setup, bucket).await;

    let created = sns(&router, setup, "CreateTopic", &[("Name", bucket)]).await;
    let topic_arn = element(&created, "TopicArn");
    sns(
        &router,
        setup,
        "SetTopicAttributes",
        &[
            ("TopicArn", &topic_arn),
            ("AttributeName", "Policy"),
            (
                "AttributeValue",
                &document(json!([grant(
                    "AllowS3Publish",
                    S3_PRINCIPAL,
                    PUBLISH_ACTION,
                    &topic_arn,
                )])),
            ),
        ],
    )
    .await;

    // Configured BEFORE any subscription exists: the test notification the configuring call
    // publishes to a validated destination then has nothing to fan out, so no row has to
    // account for a message that is not about an object change.
    put_topic_notification(
        &router,
        setup,
        bucket,
        &topic_arn,
        &["s3:ObjectCreated:*", "s3:ObjectRemoved:*"],
    )
    .await;

    let rows = rows();
    let mut queues = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = format!("{bucket}-{index}");
        queues.push(subscribe(&router, &topic_arn, bucket, &name, row).await);
    }

    for change in [Change::Written, Change::Deleted] {
        change.make(&router, bucket).await;

        // Every row this change must reach, waited for on its queue's own long poll.
        for (index, row) in rows.iter().enumerate() {
            if !row.delivered(change) {
                continue;
            }
            let case = format!("{}: {}", change.named(), row.case);
            let envelope = delivered(&router, &case, &queues[index])
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the notification to reach this subscriber \
                         within {DELIVERY_BUDGET:?}, nothing arrived"
                    )
                });
            assert!(
                envelope.get("MessageAttributes").is_none(),
                "case {case:?}: an Amazon S3 notification sets no message attributes, so the \
                 envelope must carry none, got {envelope}"
            );
            let document = published_document(&case, &envelope);
            let record = &document["Records"][0];
            assert_eq!(
                (
                    record["eventSource"].as_str(),
                    record["eventName"].as_str(),
                    record["s3"]["bucket"]["name"].as_str(),
                    record["s3"]["object"]["key"].as_str(),
                ),
                (
                    Some(EVENT_SOURCE),
                    Some(change.event_name()),
                    Some(bucket),
                    Some(OBJECT_KEY),
                ),
                "case {case:?}: expected the record of this change, got {document}"
            );
        }

        // And every row it must NOT reach, asked after the deliveries above were observed, so
        // the fan-out this change owed has already been made.
        for (index, row) in rows.iter().enumerate() {
            if row.delivered(change) {
                continue;
            }
            let case = format!("{}: {}", change.named(), row.case);
            let held = nothing_delivered(&router, &case, &queues[index]).await;
            assert!(
                held.is_empty(),
                "case {case:?}: this subscriber's filter policy does not admit the \
                 notification, so its queue must stay empty, got {held:?}"
            );
        }
    }
}

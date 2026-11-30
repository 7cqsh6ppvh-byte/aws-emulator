// SPDX-License-Identifier: CC0-1.0

//! The Amazon SNS half of this crate's invocation suites: the emulator a schedule whose
//! target is a TOPIC — or whose UNIVERSAL target names one of that service's operations —
//! is asserted on, and the topic, the subscriber and the documents those suites stand up.
//!
//! No test of its own: it is the one place this crate talks to Amazon SNS, so the suites
//! that need a topic share one spelling of that service's calls rather than each
//! hand-rolling the same form POST. Amazon SNS's protocol is `awsQuery`, so a call is a
//! form POST naming the action and an answer is XML.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{sqs, REGION};
use crate::wire_harness::{encode_label, xml_text};

/// The API version Amazon SNS's own model declares, which a form POST to it names.
const SNS_API_VERSION: &str = "2010-03-31";

/// The emulator the topic suites run on: EventBridge Scheduler, Amazon SNS, the queue
/// service a subscriber and a dead-letter queue live in, and IAM — on ONE engine, the
/// shape `core/router/src/lib.rs` mounts them in.
pub(crate) fn emulator_with_sns() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(engine),
    );
    router
}

/// One `awsQuery` call to Amazon SNS, answered as the status and the XML text it carries.
pub(crate) async fn sns_answered(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={SNS_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&encode_label(name));
        body.push('=');
        body.push_str(&encode_label(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/sns/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// The same call, which has to be served: the XML it answered.
pub(crate) async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, text) = sns_answered(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Amazon SNS to serve {action}, got {status} {text}"
    );
    text
}

/// The text of the first element called `name` of an answer.
pub(crate) fn element(case: &str, answered: &str, name: &str) -> String {
    xml_text(answered, name)
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {answered}"))
}

/// A topic called `name`, answered as its ARN.
pub(crate) async fn given_topic(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = sns(router, case, "CreateTopic", &[("Name", name)]).await;
    element(case, &created, "TopicArn")
}

/// The queue `queue_arn` names, subscribed to `topic_arn` so a publish to the topic lands
/// on that queue as the published text ITSELF: "RawMessageDelivery – When set to true,
/// enables raw message delivery to Amazon SQS endpoints", which is what lets a suite read
/// the delivered payload rather than the notification envelope around it.
///
/// The queue's own `Policy` is written to admit that topic's deliveries, because the
/// delivery is a `sqs:SendMessage` Amazon SNS makes on the topic's behalf.
pub(crate) async fn given_topic_subscriber(
    router: &MultiServiceRouter,
    case: &str,
    topic_arn: &str,
    queue_url: &str,
    queue_arn: &str,
) {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "sns.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": topic_arn } },
        }],
    })
    .to_string();
    let (status, written) = sqs(
        router,
        "SetQueueAttributes",
        &json!({ "QueueUrl": queue_url, "Attributes": { "Policy": policy } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SetQueueAttributes answered {status} {written}"
    );
    let subscribed = sns(
        router,
        case,
        "Subscribe",
        &[
            ("TopicArn", topic_arn),
            ("Protocol", "sqs"),
            ("Endpoint", queue_arn),
            ("ReturnSubscriptionArn", "true"),
            ("Attributes.entry.1.key", "RawMessageDelivery"),
            ("Attributes.entry.1.value", "true"),
        ],
    )
    .await;
    let subscription = element(case, &subscribed, "SubscriptionArn");
    assert!(
        subscription.starts_with(topic_arn),
        "case {case:?}: expected the subscription to belong to {topic_arn:?}, got \
         {subscription:?}"
    );
}

/// The topic's own access policy, written as its `Policy` attribute — "the JSON
/// serialization of the topic's access control policy" — which is the document in force on
/// a publish to it.
pub(crate) async fn set_topic_policy(
    router: &MultiServiceRouter,
    case: &str,
    topic_arn: &str,
    policy: &str,
) {
    sns(
        router,
        case,
        "SetTopicAttributes",
        &[
            ("TopicArn", topic_arn),
            ("AttributeName", "Policy"),
            ("AttributeValue", policy),
        ],
    )
    .await;
}

/// The INNER text of each `<tag>` element of an answer, in document order.
///
/// A list member's open tag carries the envelope's default namespace
/// (`<member xmlns="http://sns.amazonaws.com/doc/2010-03-31/">`), so an opening is
/// matched up to its first `>` rather than as a bare tag — and a tag whose name merely
/// STARTS with the one asked for is not it.
pub(crate) fn elements(body: &str, tag: &str) -> Vec<String> {
    let opening = format!("<{tag}");
    let closing = format!("</{tag}>");
    let mut found = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find(&opening) {
        let after = &rest[start + opening.len()..];
        let Some(open_end) = after.find('>') else {
            break;
        };
        let attributes = &after[..open_end];
        let inner = &after[open_end + 1..];
        if !(attributes.is_empty() || attributes.starts_with(char::is_whitespace)) {
            rest = inner;
            continue;
        }
        let Some(end) = inner.find(&closing) else {
            break;
        };
        found.push(inner[..end].to_string());
        rest = &inner[end + closing.len()..];
    }
    found
}

/// The tags the topic `topic_arn` holds, as the map `ListTagsForResource` reports.
pub(crate) async fn topic_tags(
    router: &MultiServiceRouter,
    case: &str,
    topic_arn: &str,
) -> BTreeMap<String, String> {
    let listed = sns(
        router,
        case,
        "ListTagsForResource",
        &[("ResourceArn", topic_arn)],
    )
    .await;
    let mut held = BTreeMap::new();
    for entry in elements(&listed, "member") {
        let (Some(key), Some(value)) = (xml_text(&entry, "Key"), xml_text(&entry, "Value")) else {
            continue;
        };
        held.insert(key, value);
    }
    held
}

/// The value the topic `topic_arn` carries for the attribute `name`, as
/// `GetTopicAttributes` reports it, and the empty text for a topic carrying none.
pub(crate) async fn topic_attribute(
    router: &MultiServiceRouter,
    case: &str,
    topic_arn: &str,
    name: &str,
) -> String {
    let answered = sns(
        router,
        case,
        "GetTopicAttributes",
        &[("TopicArn", topic_arn)],
    )
    .await;
    // The attributes come back as `<entry><key>…</key><value>…</value></entry>` pairs, so
    // the one asked for is the entry naming it.
    elements(&answered, "entry")
        .into_iter()
        .find(|entry| xml_text(entry, "key").as_deref() == Some(name))
        .and_then(|entry| xml_text(&entry, "value"))
        .unwrap_or_default()
}

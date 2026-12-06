// SPDX-License-Identifier: CC0-1.0

//! What a call that asks an EXISTING resource to change the type it was created as answers —
//! asserted across both services that have such a type, over the production service set
//! (`aws_emulator_router::build_router` on one engine, exactly as the binary assembles it).
//!
//! RULE under test: **the attribute that designates a resource's type is supplied when the
//! resource is created and is none of the names the update accepts, so an update naming it is
//! refused `400` by naming THAT attribute and the change the service does not perform —
//! `Invalid parameter: <Name>: Modifying topic type is not supported` for a topic
//! (`InvalidParameter`), `Invalid value for the parameter <Name>. Reason: Modifying queue type
//! is not supported.` for a queue (`InvalidAttributeValue`) — whatever value it asks for;
//! where the resource has no attribute of that name at all the same update draws that
//! service's unknown-NAME refusal instead; and either way the resource keeps the type it was
//! created with and goes on serving that type's semantics.**
//!
//! `FifoTopic` is provided "only during topic creation" and `FifoQueue` "only during queue
//! creation. You can't change it for an existing queue" (`CreateTopicInput$Attributes` and
//! `CreateQueueRequest$Attributes` docs); neither name is listed by the update's own attribute
//! member (`SetTopicAttributesInput$AttributeName`, `SetQueueAttributesRequest$Attributes`).
//! A resource of the ordered type REPORTS its designator, so the caller named a real attribute
//! of it and what the service will not do is move it; a resource of the ordinary type reports
//! none — absence is how each service reports a resource that is not ordered — so for that one
//! the name really is one it does not have.
//!
//! The sentences are spelled out here rather than imported from the serving crates, so a wrong
//! constant in a service cannot make a row pass.
//!
//! What this suite adds to each service's own cover
//! (`services/service-com-amazonaws-sns-amazonsimplenotificationservice/tests/all/unsettable_topic_kind.rs`
//! and `services/service-com-amazonaws-sqs-amazonsqs/tests/all/queue_type_immutability.rs`,
//! which hold each half over its own tables) is the CROSSING on the assembled emulator: the
//! two refusals are read side by side from one wiring, and the FIFO topic whose type a caller
//! failed to change is then shown still ordering for the FIFO queue subscribed to it — the
//! group it requires of a publish, and the group and deduplication token the queue records for
//! the notification that arrives.
//!
//! The rows differ along what the rule generalises over: the service the update addresses, the
//! type of the resource it addresses (ordered and ordinary), and the value the update asks the
//! designator for (the other type, the type the resource already is, a word no flag takes, and
//! no text at all).

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{authorization, router};
use crate::query_wire::{decoded_entries, element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The service principal Amazon SNS delivers to a subscribed queue as, which is the identity
/// that queue's own policy has to grant for a notification to reach it.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The attribute each service designates a resource's type with, and the one value that
/// designates the ordered type.
const TOPIC_TYPE: &str = "FifoTopic";
const QUEUE_TYPE: &str = "FifoQueue";
const DESIGNATES: &str = "true";

/// The attribute names the two updates DO accept on an ordered resource, used as the controls
/// that keep the rule from reading as "refuse everything".
const TOPIC_SETTABLE: (&str, &str) = ("ContentBasedDeduplication", "true");
const QUEUE_SETTABLE: (&str, &str) = ("VisibilityTimeout", "45");

/// The values an update asks the designator for: the ordinary type, the type the resource
/// already is, a word the flag's own domain does not hold, and no text at all. The refusal is
/// about the ATTRIBUTE, so none of them is accepted.
const ASKED_VALUES: &[(&str, &str)] = &[
    ("the ordinary type", "false"),
    ("the type it already is", DESIGNATES),
    ("a word no flag takes", "perhaps"),
    ("no text at all", ""),
];

/// How long a wait for a delivery that MUST arrive may take, and how often it looks again.
/// Generous: nothing here measures how fast the host runs, and the wait fails only by the
/// delivery never arriving.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// One Amazon SNS `awsQuery` call (API version 2010-03-31), as its status and XML body — a
/// refusal is an answer this suite reads rather than a failure.
async fn sns_call(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("authorization", authorization("sns", REGION))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One Amazon SNS call that must answer 200, as its XML body.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = sns_call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SNS {action}, got {status} with {body}"
    );
    body
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`), as its status and parsed body.
async fn sqs_call(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("authorization", authorization("sqs", REGION))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = sqs_call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// A topic named `name` carrying `attributes`: its ARN.
async fn given_topic(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    attributes: &[(&str, &str)],
) -> String {
    let mut params: Vec<(String, String)> = vec![("Name".to_string(), name.to_string())];
    for (index, (key, value)) in attributes.iter().enumerate() {
        let entry = index + 1;
        params.push((format!("Attributes.entry.{entry}.key"), (*key).to_string()));
        params.push((format!("Attributes.entry.{entry}.value"), (*value).to_string()));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    element(&sns(router, case, "CreateTopic", &borrowed).await, "TopicArn")
}

/// A queue named `name` carrying `attributes`, with the policy that lets Amazon SNS deliver to
/// it: its url and the ARN a subscription names it by.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    attributes: &Value,
) -> (String, String) {
    let created = sqs(
        router,
        case,
        "CreateQueue",
        &json!({ "QueueName": name, "Attributes": attributes }),
    )
    .await;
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
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": SNS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, arn)
}

/// Every attribute the topic at `arn` reports right now.
async fn topic_attributes(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> std::collections::BTreeMap<String, String> {
    decoded_entries(&sns(router, case, "GetTopicAttributes", &[("TopicArn", arn)]).await)
}

/// Every attribute the queue at `url` reports right now.
async fn queue_attributes(router: &MultiServiceRouter, case: &str, url: &str) -> Map<String, Value> {
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["All"] }),
    )
    .await;
    reported["Attributes"].as_object().cloned().unwrap_or_default()
}

/// The refusal class and sentence a refused Amazon SNS call stated, read off the `awsQuery`
/// envelope.
fn sns_refusal(body: &str) -> (Option<String>, Option<String>) {
    (opt_element(body, "Code"), opt_element(body, "Message"))
}

/// The refusal class and sentence a refused Amazon SQS call stated: the local name of the
/// shape in the `awsJson` discriminator, and the member that carries the sentence.
fn sqs_refusal(parsed: &Value) -> (Option<String>, Option<String>) {
    let class = parsed
        .get("__type")
        .and_then(Value::as_str)
        .and_then(|shape| shape.rsplit(['#', '/']).next())
        .map(ToString::to_string);
    let message = parsed
        .get("message")
        .or_else(|| parsed.get("Message"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    (class, message)
}

/// The sentence a service refuses a change of a TOPIC's type with: the attribute the request
/// named, and the change the service does not perform.
fn topic_type_not_modifiable(attribute: &str) -> String {
    format!("Invalid parameter: {attribute}: Modifying topic type is not supported")
}

/// The sentence a service refuses a change of a QUEUE's type with, in that service's own
/// template: the attribute the request named, and the reason.
fn queue_type_not_modifiable(attribute: &str) -> String {
    format!(
        "Invalid value for the parameter {attribute}. Reason: Modifying queue type is not \
         supported."
    )
}

/// The refusal Amazon SNS states for an attribute name its single-attribute write does not
/// write at all: the input member the name arrived in, with nothing of the request in it.
const SNS_UNKNOWN_NAME: &str = "Invalid parameter: AttributeName";

/// The refusal Amazon SQS states for an attribute name a queue does not have, naming it.
fn sqs_unknown_name(attribute: &str) -> String {
    format!("Unknown Attribute {attribute}.")
}

/// RULE: the attribute designating a resource's type is one only the create supplies, so an
/// update naming it is refused `400` — for the CHANGE it asks for where the resource reports
/// that attribute, and for the NAME where it reports none — whatever value the update asks
/// for, and the resource is left exactly as it was.
///
/// The rows span the service the update addresses, the type of the resource it addresses, and
/// the value it asks the designator for; the controls pin that each update still writes an
/// attribute it does accept on the very resources the rows refused.
#[tokio::test]
async fn an_update_naming_the_resource_type_is_refused_by_each_service_in_its_own_words() {
    let router = router();
    let case = "setup";
    let ordered_topic = given_topic(
        &router,
        case,
        "immutable-type-ordered.fifo",
        &[(TOPIC_TYPE, DESIGNATES)],
    )
    .await;
    let ordinary_topic = given_topic(&router, case, "immutable-type-ordinary", &[]).await;
    let (ordered_queue, _) = given_queue(
        &router,
        case,
        "immutable-type-ordered.fifo",
        &json!({ QUEUE_TYPE.to_string(): DESIGNATES }),
    )
    .await;
    let (ordinary_queue, _) =
        given_queue(&router, case, "immutable-type-ordinary", &json!({})).await;

    // What each resource reported before any row ran: a refused update leaves exactly this.
    let before_ordered_topic = topic_attributes(&router, case, &ordered_topic).await;
    let before_ordinary_topic = topic_attributes(&router, case, &ordinary_topic).await;
    let before_ordered_queue = queue_attributes(&router, case, &ordered_queue).await;
    let before_ordinary_queue = queue_attributes(&router, case, &ordinary_queue).await;

    // A resource of the ordered type REPORTS its designator; one of the ordinary type reports
    // none at all, which is the premise the two refusals differ on.
    assert_eq!(
        before_ordered_topic.get(TOPIC_TYPE).map(String::as_str),
        Some(DESIGNATES),
        "case the ordered topic: expected it to report {TOPIC_TYPE}, got \
         {before_ordered_topic:?}"
    );
    assert_eq!(
        before_ordinary_topic.get(TOPIC_TYPE),
        None,
        "case the ordinary topic: expected it to report no {TOPIC_TYPE}, got \
         {before_ordinary_topic:?}"
    );
    assert_eq!(
        before_ordered_queue.get(QUEUE_TYPE).and_then(Value::as_str),
        Some(DESIGNATES),
        "case the ordered queue: expected it to report {QUEUE_TYPE}, got \
         {before_ordered_queue:?}"
    );
    assert_eq!(
        before_ordinary_queue.get(QUEUE_TYPE),
        None,
        "case the ordinary queue: expected it to report no {QUEUE_TYPE}, got \
         {before_ordinary_queue:?}"
    );

    for (value_case, value) in ASKED_VALUES {
        // The topic half: one attribute written BY NAME, so a name the call does not write is
        // refused by naming the member it arrived in.
        for (kind, topic, reports_it) in [
            ("the ordered topic", &ordered_topic, true),
            ("the ordinary topic", &ordinary_topic, false),
        ] {
            let case = format!("{kind} asked for {value_case} ({value:?})");
            let (status, body) = sns_call(
                &router,
                "SetTopicAttributes",
                &[
                    ("TopicArn", topic),
                    ("AttributeName", TOPIC_TYPE),
                    ("AttributeValue", value),
                ],
            )
            .await;
            let wanted = if reports_it {
                topic_type_not_modifiable(TOPIC_TYPE)
            } else {
                SNS_UNKNOWN_NAME.to_string()
            };
            assert_eq!(
                status, 400,
                "case {case}: the update must be refused, got {status} with {body}"
            );
            let (code, stated) = sns_refusal(&body);
            assert_eq!(
                (code.as_deref(), stated.as_deref()),
                (Some("InvalidParameter"), Some(wanted.as_str())),
                "case {case}: expected the InvalidParameter class stating {wanted:?}, got {body}"
            );
        }

        // The queue half: attributes written as a MAP, and the designator is an attribute that
        // service has — so the refusal is about the value's change where the queue carries it.
        for (kind, url, reports_it) in [
            ("the ordered queue", &ordered_queue, true),
            ("the ordinary queue", &ordinary_queue, false),
        ] {
            let case = format!("{kind} asked for {value_case} ({value:?})");
            let (status, parsed) = sqs_call(
                &router,
                "SetQueueAttributes",
                &json!({ "QueueUrl": url, "Attributes": { QUEUE_TYPE.to_string(): value } }),
            )
            .await;
            let (wanted_class, wanted) = if reports_it {
                ("InvalidAttributeValue", queue_type_not_modifiable(QUEUE_TYPE))
            } else {
                ("InvalidAttributeName", sqs_unknown_name(QUEUE_TYPE))
            };
            assert_eq!(
                status, 400,
                "case {case}: the update must be refused, got {status} with {parsed}"
            );
            let (class, stated) = sqs_refusal(&parsed);
            assert_eq!(
                (class.as_deref(), stated.as_deref()),
                (Some(wanted_class), Some(wanted.as_str())),
                "case {case}: expected the {wanted_class} class stating {wanted:?}, got {parsed}"
            );
        }
    }

    // Nothing the rows asked for was written: each resource reports exactly what it did.
    assert_eq!(
        topic_attributes(&router, case, &ordered_topic).await,
        before_ordered_topic,
        "case the ordered topic: a refused update must leave every attribute as it was"
    );
    assert_eq!(
        topic_attributes(&router, case, &ordinary_topic).await,
        before_ordinary_topic,
        "case the ordinary topic: a refused update must leave every attribute as it was"
    );
    assert_eq!(
        queue_attributes(&router, case, &ordered_queue).await,
        before_ordered_queue,
        "case the ordered queue: a refused update must leave every attribute as it was"
    );
    assert_eq!(
        queue_attributes(&router, case, &ordinary_queue).await,
        before_ordinary_queue,
        "case the ordinary queue: a refused update must leave every attribute as it was"
    );

    // The controls: each update still writes an attribute it DOES accept, on the very
    // resources whose type it refused to change.
    sns(
        &router,
        "the control write on the ordered topic",
        "SetTopicAttributes",
        &[
            ("TopicArn", &ordered_topic),
            ("AttributeName", TOPIC_SETTABLE.0),
            ("AttributeValue", TOPIC_SETTABLE.1),
        ],
    )
    .await;
    let reported = topic_attributes(&router, case, &ordered_topic).await;
    assert_eq!(
        reported.get(TOPIC_SETTABLE.0).map(String::as_str),
        Some(TOPIC_SETTABLE.1),
        "case the control write on the ordered topic: expected {} to read back as {:?}, got \
         {reported:?}",
        TOPIC_SETTABLE.0,
        TOPIC_SETTABLE.1
    );
    sqs(
        &router,
        "the control write on the ordered queue",
        "SetQueueAttributes",
        &json!({
            "QueueUrl": ordered_queue,
            "Attributes": { QUEUE_SETTABLE.0.to_string(): QUEUE_SETTABLE.1 },
        }),
    )
    .await;
    let reported = queue_attributes(&router, case, &ordered_queue).await;
    assert_eq!(
        reported.get(QUEUE_SETTABLE.0).and_then(Value::as_str),
        Some(QUEUE_SETTABLE.1),
        "case the control write on the ordered queue: expected {} to read back as {:?}, got \
         {reported:?}",
        QUEUE_SETTABLE.0,
        QUEUE_SETTABLE.1
    );
}

/// One message read off a queue: its body and the system attributes the queue reports for it.
#[derive(Debug, Clone)]
struct Received {
    body: String,
    attributes: Map<String, Value>,
}

/// Every message waiting on the queue at `url`, deleted as it is read, so a later look reads
/// only what arrived since.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Received> {
    let answered = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "MessageSystemAttributeNames": ["All"],
        }),
    )
    .await;
    let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
    let mut held = Vec::with_capacity(messages.len());
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
        held.push(Received {
            body: message["Body"].as_str().unwrap_or_default().to_string(),
            attributes: message["Attributes"].as_object().cloned().unwrap_or_default(),
        });
    }
    held
}

/// The messages on the queue at `url` once it holds at least `wanted`, looking again until it
/// does or [`DELIVERY_BUDGET`] has passed.
///
/// A fan-out this emulator performs inline is on the queue by the time the publish answered,
/// so this normally returns on its first look; it waits for the CONDITION rather than assuming
/// that, so a delivery path that ever hands over off the request's own task makes this slower
/// rather than flaky.
async fn delivered(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
) -> Vec<Received> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut held: Vec<Received> = Vec::new();
    loop {
        held.extend(drain(router, case, url).await);
        if held.len() >= wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} message(s) on the subscribed queue, got {held:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// RULE: a resource keeps the type it was created with through an update that failed to change
/// it, so the ordered pair goes on behaving as the ordered type does: the topic requires a
/// group of every publish ("The MessageGroupId parameter is required for FIFO topics") and the
/// FIFO queue subscribed to it records, for each notification, the group it was published
/// under and the deduplication token the topic derived for it.
///
/// The rows differ along what the rule generalises over: the group each publish names, so the
/// group a queue records is the publisher's own rather than one value that happens to match.
#[tokio::test]
async fn the_ordered_pair_still_orders_after_each_type_change_was_refused() {
    let router = router();
    let case = "the ordered pair";
    // The topic is created WITHOUT content-based deduplication, so the control write below is
    // an attribute of the ordered type that the update really does accept.
    let topic = given_topic(
        &router,
        case,
        "ordered-pair-topic.fifo",
        &[(TOPIC_TYPE, DESIGNATES), (TOPIC_SETTABLE.0, "false")],
    )
    .await;
    let (url, queue_arn) = given_queue(
        &router,
        case,
        "ordered-pair-queue.fifo",
        &json!({ QUEUE_TYPE.to_string(): DESIGNATES }),
    )
    .await;
    sns(
        &router,
        case,
        "Subscribe",
        &[
            ("TopicArn", &topic),
            ("Protocol", "sqs"),
            ("Endpoint", &queue_arn),
            ("Attributes.entry.1.key", "RawMessageDelivery"),
            ("Attributes.entry.1.value", "true"),
            ("ReturnSubscriptionArn", "true"),
        ],
    )
    .await;

    // The attribute of the ordered type the update DOES write, so the publishes below need no
    // deduplication token of their own.
    sns(
        &router,
        case,
        "SetTopicAttributes",
        &[
            ("TopicArn", &topic),
            ("AttributeName", TOPIC_SETTABLE.0),
            ("AttributeValue", TOPIC_SETTABLE.1),
        ],
    )
    .await;
    let reported = topic_attributes(&router, case, &topic).await;
    assert_eq!(
        reported.get(TOPIC_SETTABLE.0).map(String::as_str),
        Some(TOPIC_SETTABLE.1),
        "case {case:?}: expected {} to read back as {:?}, got {reported:?}",
        TOPIC_SETTABLE.0,
        TOPIC_SETTABLE.1
    );

    // Each service refuses the change of its resource's type, in its own words.
    let (status, body) = sns_call(
        &router,
        "SetTopicAttributes",
        &[
            ("TopicArn", &topic),
            ("AttributeName", TOPIC_TYPE),
            ("AttributeValue", "false"),
        ],
    )
    .await;
    let wanted = topic_type_not_modifiable(TOPIC_TYPE);
    assert_eq!(
        (status, sns_refusal(&body).1.as_deref()),
        (400, Some(wanted.as_str())),
        "case {case:?}: expected the topic's type refused with {wanted:?}, got {status} with \
         {body}"
    );
    let (status, parsed) = sqs_call(
        &router,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { QUEUE_TYPE.to_string(): "false" } }),
    )
    .await;
    let wanted = queue_type_not_modifiable(QUEUE_TYPE);
    assert_eq!(
        (status, sqs_refusal(&parsed).1.as_deref()),
        (400, Some(wanted.as_str())),
        "case {case:?}: expected the queue's type refused with {wanted:?}, got {status} with \
         {parsed}"
    );

    // Both still report the type they were created with.
    let reported = topic_attributes(&router, case, &topic).await;
    assert_eq!(
        reported.get(TOPIC_TYPE).map(String::as_str),
        Some(DESIGNATES),
        "case {case:?}: the topic must keep the type it was created with, got {reported:?}"
    );
    let held = queue_attributes(&router, case, &url).await;
    assert_eq!(
        held.get(QUEUE_TYPE).and_then(Value::as_str),
        Some(DESIGNATES),
        "case {case:?}: the queue must keep the type it was created with, got {held:?}"
    );

    // And the topic goes on requiring of a publish what the ordered type requires: a group.
    let (status, body) = sns_call(
        &router,
        "Publish",
        &[("TopicArn", &topic), ("Message", "no group")],
    )
    .await;
    let wanted = "Invalid parameter: The MessageGroupId parameter is required for FIFO topics";
    let (code, stated) = sns_refusal(&body);
    assert_eq!(
        (status, code.as_deref(), stated.as_deref()),
        (400, Some("InvalidParameter"), Some(wanted)),
        "case {case:?}: expected a groupless publish refused with {wanted:?}, got {status} with \
         {body}"
    );

    // A publish that names its group reaches the FIFO queue carrying that group and the token
    // the topic derived from the message.
    let groups: &[(&str, &str)] = &[
        ("one group", "orders"),
        ("another group, punctuated", "orders-2.eu"),
    ];
    let mut tokens: Vec<String> = Vec::new();
    for (group_case, group) in groups {
        let body = format!("published under {group}");
        sns(
            &router,
            group_case,
            "Publish",
            &[
                ("TopicArn", &topic),
                ("Message", body.as_str()),
                ("MessageGroupId", group),
            ],
        )
        .await;
        let held = delivered(&router, group_case, &url, 1).await;
        assert_eq!(
            held.len(),
            1,
            "case {group_case:?}: expected exactly one notification on the queue, got {held:?}"
        );
        assert_eq!(
            held[0].body, body,
            "case {group_case:?}: expected the published body on the queue, got {held:?}"
        );
        assert_eq!(
            held[0].attributes.get("MessageGroupId").and_then(Value::as_str),
            Some(*group),
            "case {group_case:?}: expected the queue to record the publisher's group, got {:?}",
            held[0].attributes
        );
        let token = held[0]
            .attributes
            .get("MessageDeduplicationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            !token.is_empty(),
            "case {group_case:?}: expected the queue to record a deduplication token, got {:?}",
            held[0].attributes
        );
        tokens.push(token);
    }
    // The token is derived from the message, so two different messages carry different ones:
    // a token the emulator copied from one recording would not vary with the publish.
    assert_ne!(
        tokens[0], tokens[1],
        "case {case:?}: expected a token derived from each message, got {tokens:?}"
    );
}

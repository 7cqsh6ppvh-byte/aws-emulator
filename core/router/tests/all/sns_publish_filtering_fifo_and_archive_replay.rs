// SPDX-License-Identifier: CC0-1.0

//! What Amazon SNS does with a publish once a topic's own configuration and a
//! subscription's filter policy have had their say, asserted over the production service set
//! (`aws_emulator_router::build_router` on one engine, exactly as the binary assembles it)
//! and read where a consumer reads it: on the subscribed Amazon SQS queue.
//!
//! The rules pinned here, each over a table whose rows differ along what that rule
//! generalises over:
//!
//! * a message attribute's type is one of the prefixes the service defines ("String,
//!   String.Array, Number, and Binary", `MessageAttributeValue$DataType` doc), and a publish
//!   naming another is refused with `InvalidParameterValueException` (awsQuery
//!   `ParameterValueInvalid`, HTTP 400) in ONE sentence whose only variable part is the
//!   attribute's name — the same sentence whichever publishing operation carried it;
//! * a notification a subscription's `ReplayPolicy` redelivered from the topic's archive
//!   ("ReplayPolicy – Adds or updates an inline policy document for a subscription to replay
//!   messages stored in the specified Amazon SNS topic", `SubscribeInput$Attributes` doc)
//!   says so in its envelope, and a live one carries no such member;
//! * the `cidr` operand of a filter policy matches an address against a NETWORK, so a block
//!   whose prefix covers the whole address is refused at the write and the narrowest block
//!   the operand takes matches every address in it;
//! * `{"exists": …}` asks about a PROPERTY of the part of the message the policy reads, so
//!   neither flag holds of a message carrying nothing of that part, and under
//!   `FilterPolicyScope: MessageBody` it reads leaf values rather than the nodes above them;
//! * a body-scoped policy whose path traverses an ARRAY of objects holds when any element
//!   satisfies it, which is the shape an event notification carries;
//! * a topic's type is fixed when the topic is created, so `SetTopicAttributes` refuses
//!   `FifoTopic` as a modification it does not perform rather than as a name it does not
//!   define;
//! * `MessageGroupId` reaches a subscribed queue only where that queue has a use for it:
//!   "For standard topics: The MessageGroupId is … forwarded only to Amazon SQS standard
//!   subscriptions to activate fair queues" (`PublishInput$MessageGroupId` doc), and for a
//!   FIFO topic it is the ordering tag a FIFO queue orders by;
//! * a topic's `MaximumMessageSize` is the per-message and per-batch ceiling, "Valid values
//!   are 1024 to 1048576 (1 MiB)" (`SetTopicAttributesInput$AttributeName` doc), so a topic
//!   that raised it carries a payload the default would refuse — and a batch past it is
//!   refused `BatchRequestTooLongException` (awsQuery `BatchRequestTooLong`, HTTP 400).
//!
//! What this suite adds to each service's own cover is the CROSSING on the assembled
//! emulator: every decision is made by the SNS the production router mounts and observed on
//! the SQS it mounts beside it.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{decoded_entries, element, form_encode, opt_element, xml_escape};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The service principal Amazon SNS delivers to a subscribed queue as, which is the identity
/// a queue policy has to grant for a notification to reach the queue at all.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The member a notification redelivered by a replay carries, and the value it carries
/// there.
const REPLAYED_MEMBER: &str = "Replayed";
const REPLAYED: &str = "true";

/// The system attribute a subscribed queue reports the publisher's message group under.
const MESSAGE_GROUP_ID: &str = "MessageGroupId";

/// The whole emulator over one engine, as the binary assembles it, so which service claims
/// each call — SNS's own in-process call into Amazon SQS included — is the production mount's
/// decision rather than a hand-picked set.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature itself is never checked here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One Amazon SNS awsQuery call (API version 2010-03-31), with whatever status it answered:
/// the call every SNS request of this suite goes through, and the one a REFUSED call is read
/// from.
async fn sns_call(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("sns"))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// One Amazon SNS call that must answer 200, as its XML body.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, text) = sns_call(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SNS {action}, got {status} with {text}"
    );
    text
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`), with whatever status it
/// answered.
async fn sqs_call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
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

/// The queue policy AWS documents for a queue subscribed to an SNS topic: the service
/// principal, allowed `sqs:SendMessage` on that queue.
fn grant_to_sns(queue_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": SNS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
        }],
    })
    .to_string()
}

/// A queue called `name` an SNS topic may deliver to, created with `attributes` beside the
/// policy that grants the delivery: its url and the ARN a subscription names it by.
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
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": grant_to_sns(&arn) } }),
    )
    .await;
    (url, arn)
}

/// A plain standard queue of this suite.
async fn given_standard_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    given_queue(router, case, name, &json!({})).await
}

/// A FIFO queue of this suite: content-based deduplication, so a redelivered body the queue
/// has not seen is a message of its own.
async fn given_fifo_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String) {
    given_queue(
        router,
        case,
        &format!("{name}.fifo"),
        &json!({"FifoQueue": "true", "ContentBasedDeduplication": "true"}),
    )
    .await
}

/// A topic called `name` carrying `attributes`: its ARN.
async fn given_topic(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    attributes: &[(&str, &str)],
) -> String {
    let mut members: Vec<(String, String)> = vec![("Name".to_string(), name.to_string())];
    for (index, (key, value)) in attributes.iter().enumerate() {
        let entry = index + 1;
        members.push((format!("Attributes.entry.{entry}.key"), (*key).to_string()));
        members.push((format!("Attributes.entry.{entry}.value"), (*value).to_string()));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    element(&sns(router, case, "CreateTopic", &borrowed).await, "TopicArn")
}

/// A FIFO topic called `<name>.fifo` with content-based deduplication, so a publish to it
/// needs no deduplication token of its own.
async fn given_fifo_topic(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    given_topic(
        router,
        case,
        &format!("{name}.fifo"),
        &[("FifoTopic", "true"), ("ContentBasedDeduplication", "true")],
    )
    .await
}

/// Subscribe the queue `queue_arn` to `topic` with the subscription attributes `attributes`:
/// the subscription's ARN.
async fn subscribe(
    router: &MultiServiceRouter,
    case: &str,
    topic: &str,
    queue_arn: &str,
    attributes: &[(&str, &str)],
) -> String {
    let (status, body) = subscribe_call(router, topic, queue_arn, attributes).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Subscribe, got {status} with {body}"
    );
    element(&body, "SubscriptionArn")
}

/// The same `Subscribe` call, with whatever status it answered — the one a REFUSED subscribe
/// is read from.
async fn subscribe_call(
    router: &MultiServiceRouter,
    topic: &str,
    queue_arn: &str,
    attributes: &[(&str, &str)],
) -> (u16, String) {
    let mut members: Vec<(String, String)> = vec![
        ("TopicArn".to_string(), topic.to_string()),
        ("Protocol".to_string(), "sqs".to_string()),
        ("Endpoint".to_string(), queue_arn.to_string()),
        ("ReturnSubscriptionArn".to_string(), "true".to_string()),
    ];
    for (index, (key, value)) in attributes.iter().enumerate() {
        let entry = index + 1;
        members.push((format!("Attributes.entry.{entry}.key"), (*key).to_string()));
        members.push((format!("Attributes.entry.{entry}.value"), (*value).to_string()));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    sns_call(router, "Subscribe", &borrowed).await
}

/// How long a wait for a delivery that MUST arrive may take, and how often it looks again.
/// Generous: nothing here measures how fast the host runs, and a wait fails only by the
/// delivery never arriving.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// One message read off a queue: its body and the system attributes the queue reports for it.
#[derive(Debug, Clone)]
struct Received {
    body: String,
    attributes: Map<String, Value>,
}

/// Every message waiting on the queue at `url`, DELETED as it is read, so what a later stage
/// reads is what that stage's own call left. The system attributes are asked for, because
/// which of them a notification carries is one of the rules asserted here.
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
        held.push(Received {
            body: message["Body"].as_str().unwrap_or_default().to_string(),
            attributes: message["Attributes"]
                .as_object()
                .cloned()
                .unwrap_or_default(),
        });
    }
    held
}

/// The messages on the queue at `url` once it holds at least `wanted`, looking again until it
/// does or [`DELIVERY_BUDGET`] has passed.
///
/// A fan-out this emulator performs inline is on the queue by the time the publish answered,
/// so this normally returns on its first look; it waits for the CONDITION rather than assuming
/// that, so a delivery path that ever hands over off the request's own task makes a row slower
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
            "case {case:?}: expected {wanted} message(s) on the subscribed queue, got {}",
            held.len()
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Assert that the queue at `url` holds NOTHING: a withheld message is the absence of a
/// delivery.
///
/// The fan-out this emulator performs is inline — a notification is on the queue by the time
/// the publish answered, which is what [`delivered`] normally finds on its first look — so a
/// message the policy admitted would already be there, and one read showing an empty queue is
/// the absence itself rather than a race with it.
async fn withheld(router: &MultiServiceRouter, case: &str, url: &str) {
    let held = drain(router, case, url).await;
    assert!(
        held.is_empty(),
        "case {case:?}: the policy must withhold the message, got {held:?}"
    );
}

/// The awsQuery error code and message a refused call answered with.
fn refusal(body: &str) -> (Option<String>, Option<String>) {
    (opt_element(body, "Code"), opt_element(body, "Message"))
}

/// The envelope `body` is, as a JSON object; panics quoting the body when it is not one.
fn envelope_of(case: &str, body: &str) -> Map<String, Value> {
    let parsed: Value = serde_json::from_str(body).unwrap_or_else(|error| {
        panic!("case {case:?}: the body is not the notification envelope ({error}): {body}")
    });
    parsed
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the envelope must be a JSON object, got {body}"))
}

/// The sentence SNS states for a message attribute whose type is none of the prefixes it
/// defines, written out here rather than taken from the serving crate, so a change of WORDING
/// is a failure of this suite and not something it follows. Its one variable part is the
/// attribute's own name.
///
/// Answered as the awsQuery document carries it: the sentence quotes the attribute's name
/// between apostrophes, which the XML serializer escapes, so the expectation goes through the
/// suite-shared escaper rather than hard-coding the entity.
fn invalid_type_sentence(attribute: &str) -> String {
    xml_escape(&format!(
        "The message attribute '{attribute}' has an invalid message attribute type, the set \
         of supported type prefixes is Binary, Number, and String."
    ))
}

/// RULE: a message attribute's type is one of the prefixes the service defines, and a publish
/// naming another is refused with the one sentence SNS states for that condition — whichever
/// publishing operation carried it: a single `Publish` as the call's own refusal, and a
/// `PublishBatch` as the REQUEST's refusal too, since a batch publish validates every entry's
/// parameters before it publishes any of them, so an attribute it will not take publishes
/// none of the batch.
///
/// The rows differ along what the rule generalises over: the operation the attribute arrived
/// in, the attribute's name (the sentence's only variable part), and the shape of the type
/// that names no prefix (an unknown type, an unknown type with a custom label, and a prefix
/// that only looks like one of the three).
#[tokio::test]
async fn an_unsupported_message_attribute_type_is_refused_in_one_sentence() {
    let router = router();
    let topic = given_topic(&router, "setup", "attribute-type-refusals", &[]).await;

    // (case, attribute name, the data type published)
    let types: &[(&str, &str, &str)] = &[
        ("a type the service does not define", "flag", "Boolean"),
        ("an undefined type with a custom label", "when", "NotAType.custom"),
        ("a prefix that only looks like a defined one", "count", "Numeric"),
        ("a defined prefix spelled in another case", "label", "string"),
    ];

    for (case, attribute, data_type) in types {
        let publish = &[
            ("TopicArn", topic.as_str()),
            ("Message", "m"),
            ("MessageAttributes.entry.1.Name", attribute),
            ("MessageAttributes.entry.1.Value.DataType", data_type),
            ("MessageAttributes.entry.1.Value.StringValue", "v"),
        ];
        let entry = "PublishBatchRequestEntries.member.1";
        let id = format!("{entry}.Id");
        let message = format!("{entry}.Message");
        let name = format!("{entry}.MessageAttributes.entry.1.Name");
        let typed = format!("{entry}.MessageAttributes.entry.1.Value.DataType");
        let value = format!("{entry}.MessageAttributes.entry.1.Value.StringValue");
        let batch: Vec<(&str, &str)> = vec![
            ("TopicArn", topic.as_str()),
            (id.as_str(), "e1"),
            (message.as_str(), "m"),
            (name.as_str(), attribute),
            (typed.as_str(), data_type),
            (value.as_str(), "v"),
        ];

        for (action, members) in [
            ("Publish", publish.to_vec()),
            ("PublishBatch", batch),
        ] {
            let case = format!("{case} through {action}");
            let (status, body) = sns_call(&router, action, &members).await;
            // Both calls answer the same refusal: the batched one validates its entries
            // before it publishes any of them, so an attribute it will not take is the
            // request's own refusal.
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 for an undefined attribute type, got {status} \
                 with {body}"
            );
            let (code, sentence) = refusal(&body);
            assert_eq!(
                code.as_deref(),
                Some("ParameterValueInvalid"),
                "case {case:?}: expected the ParameterValueInvalid code, got {body}"
            );
            assert_eq!(
                sentence.as_deref(),
                Some(invalid_type_sentence(attribute).as_str()),
                "case {case:?}: expected the service's own sentence, got {sentence:?}"
            );
            assert!(
                opt_element(&body, "MessageId").is_none(),
                "case {case:?}: an entry the service refused mints no message id, got {body}"
            );
        }
    }
}

/// RULE: a notification a `ReplayPolicy` redelivered from the topic's archive carries the
/// member that says so, and a notification delivered live carries no such member.
///
/// The rows this pins differ along what the rule generalises over: how many archived messages
/// one replay redelivers, and whether the notification was replayed or published live to the
/// same subscription.
#[tokio::test]
async fn a_replayed_notification_says_so_and_a_live_one_does_not() {
    let case = "archive replay";
    let router = router();
    let topic = given_topic(
        &router,
        case,
        "replay-marked.fifo",
        &[
            ("FifoTopic", "true"),
            ("ContentBasedDeduplication", "true"),
            ("ArchivePolicy", r#"{"MessageRetentionPeriod":"1"}"#),
        ],
    )
    .await;
    let beginning = decoded_entries(&sns(&router, case, "GetTopicAttributes", &[("TopicArn", &topic)]).await)
        .get("BeginningArchiveTime")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the archiving topic reports no BeginningArchiveTime"));

    // Two messages published BEFORE any subscription exists: nothing received them, and the
    // archive holds them both.
    let archived = ["first", "second"];
    for body in archived {
        sns(
            &router,
            case,
            "Publish",
            &[
                ("TopicArn", &topic),
                ("Message", body),
                ("MessageGroupId", "orders"),
            ],
        )
        .await;
    }

    // The subscription takes the ENVELOPE (no raw delivery), because the marker is a member
    // of that document.
    let (url, arn) = given_fifo_queue(&router, case, "replay-marked").await;
    let policy = format!(
        r#"{{"PointType":"Timestamp","StartingPoint":"{beginning}"}}"#
    );
    subscribe(
        &router,
        case,
        &topic,
        &arn,
        &[("ReplayPolicy", policy.as_str())],
    )
    .await;

    let replayed = delivered(&router, case, &url, archived.len()).await;
    let mut bodies: Vec<String> = Vec::new();
    for received in &replayed {
        let envelope = envelope_of(case, &received.body);
        assert_eq!(
            envelope.get(REPLAYED_MEMBER).and_then(Value::as_str),
            Some(REPLAYED),
            "case {case:?}: a replayed notification must carry {REPLAYED_MEMBER}={REPLAYED}, \
             got {envelope:?}"
        );
        bodies.push(
            envelope
                .get("Message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        );
    }
    assert_eq!(
        bodies,
        archived.map(str::to_string).to_vec(),
        "case {case:?}: the replay must redeliver the archive in publish order, got {bodies:?}"
    );

    // The same subscription, the same queue: a message published LIVE afterwards is not a
    // replay and says nothing of the kind.
    sns(
        &router,
        case,
        "Publish",
        &[
            ("TopicArn", &topic),
            ("Message", "live"),
            ("MessageGroupId", "orders"),
        ],
    )
    .await;
    let live = delivered(&router, case, &url, 1).await;
    let envelope = envelope_of(case, &live[0].body);
    assert_eq!(
        envelope.get("Message").and_then(Value::as_str),
        Some("live"),
        "case {case:?}: the live notification must carry the published body, got {envelope:?}"
    );
    assert!(
        !envelope.contains_key(REPLAYED_MEMBER),
        "case {case:?}: a live notification must carry no {REPLAYED_MEMBER} member, got \
         {envelope:?}"
    );
}

/// RULE: the `cidr` operand matches an address against a NETWORK, so its argument is a block
/// whose prefix is shorter than the address it is written for — a prefix covering the whole
/// address names one host and is refused at the write, whichever call carries it, leaving the
/// policy the subscription held.
///
/// The rows differ along what the rule generalises over: the IP version, the prefix length
/// (the whole-address prefix of each version, the narrowest block each version admits, a
/// length between, and the block covering everything) and the call the policy arrived in.
#[tokio::test]
async fn a_cidr_operand_takes_a_block_wider_than_one_address() {
    let router = router();
    let topic = given_topic(&router, "setup", "cidr-bounds", &[]).await;
    let (_, queue_arn) = given_standard_queue(&router, "setup", "cidr-bounds-queue").await;
    let held = r#"{"source":[{"cidr":"10.0.0.0/24"}]}"#;
    let subscription = subscribe(
        &router,
        "setup",
        &topic,
        &queue_arn,
        &[("FilterPolicy", held)],
    )
    .await;
    // The policy the subscription holds, which every refusal below has to leave standing: it
    // moves only where a row's write is accepted.
    let mut standing = held.to_string();

    // (case, the block, whether the operand takes it)
    let blocks: &[(&str, &str, bool)] = &[
        ("an IPv4 block covering one address", "192.168.4.9/32", false),
        ("an IPv6 block covering one address", "2001:db8::1/128", false),
        ("the narrowest IPv4 block", "192.168.4.8/31", true),
        ("the narrowest IPv6 block", "2001:db8::/127", true),
        ("an IPv4 block between the bounds", "198.51.100.0/24", true),
        ("an IPv6 block between the bounds", "2001:db8::/32", true),
        ("the block covering every IPv4 address", "0.0.0.0/0", true),
    ];

    for (case, block, taken) in blocks {
        let policy = format!(r#"{{"source":[{{"cidr":"{block}"}}]}}"#);
        let (status, body) = sns_call(
            &router,
            "SetSubscriptionAttributes",
            &[
                ("SubscriptionArn", &subscription),
                ("AttributeName", "FilterPolicy"),
                ("AttributeValue", policy.as_str()),
            ],
        )
        .await;
        if *taken {
            assert_eq!(
                status, 200,
                "case {case:?}: a block wider than one address must be accepted, got {status} \
                 with {body}"
            );
            // …and the write that was accepted is the policy the subscription now holds, so
            // the next row's refusal is judged against a stored policy of its own.
            let stored = stored_policy(&router, case, &subscription).await;
            assert_eq!(
                stored.as_deref(),
                Some(policy.as_str()),
                "case {case:?}: an accepted policy must read back as it was written, got \
                 {stored:?}"
            );
            standing = policy;
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a block covering the whole address must be refused, got {status} \
             with {body}"
        );
        let (code, _) = refusal(&body);
        assert_eq!(
            code.as_deref(),
            Some("InvalidParameter"),
            "case {case:?}: expected the InvalidParameter code, got {body}"
        );
        let stored = stored_policy(&router, case, &subscription).await;
        assert_eq!(
            stored.as_deref(),
            Some(standing.as_str()),
            "case {case:?}: a refused write must leave the stored policy as it was, got \
             {stored:?}"
        );

        // The same policy on a SUBSCRIBE, which is the other call that writes one: no
        // subscription is created for it.
        let (status, body) = subscribe_call(
            &router,
            &topic,
            &queue_arn,
            &[("FilterPolicy", policy.as_str())],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: Subscribe must refuse the same block, got {status} with {body}"
        );
        let (code, _) = refusal(&body);
        assert_eq!(
            code.as_deref(),
            Some("InvalidParameter"),
            "case {case:?}: expected the InvalidParameter code from Subscribe, got {body}"
        );
    }
}

/// The `FilterPolicy` one subscription reads back as.
async fn stored_policy(
    router: &MultiServiceRouter,
    case: &str,
    subscription: &str,
) -> Option<String> {
    decoded_entries(
        &sns(
            router,
            case,
            "GetSubscriptionAttributes",
            &[("SubscriptionArn", subscription)],
        )
        .await,
    )
    .get("FilterPolicy")
    .cloned()
}

/// RULE: the narrowest block the operand takes matches every address in it and no address
/// outside it — the matching behaviour the write above leaves available.
#[tokio::test]
async fn the_narrowest_cidr_block_delivers_its_pair() {
    let case = "the narrowest block";
    let router = router();
    let topic = given_topic(&router, case, "cidr-pair", &[]).await;
    let (url, queue_arn) = given_standard_queue(&router, case, "cidr-pair-queue").await;
    subscribe(
        &router,
        case,
        &topic,
        &queue_arn,
        &[
            ("FilterPolicy", r#"{"source":[{"cidr":"192.168.4.8/31"}]}"#),
            ("RawMessageDelivery", "true"),
        ],
    )
    .await;

    // (case, the address published, whether it lies in the block)
    let addresses: &[(&str, &str, bool)] = &[
        ("the first address of the pair", "192.168.4.8", true),
        ("the second address of the pair", "192.168.4.9", true),
        ("the address past the pair", "192.168.4.10", false),
        ("the address before the pair", "192.168.4.7", false),
    ];

    for (case, address, inside) in addresses {
        sns(
            &router,
            case,
            "Publish",
            &[
                ("TopicArn", &topic),
                ("Message", address),
                ("MessageAttributes.entry.1.Name", "source"),
                ("MessageAttributes.entry.1.Value.DataType", "String"),
                ("MessageAttributes.entry.1.Value.StringValue", address),
            ],
        )
        .await;
        if *inside {
            let held = delivered(&router, case, &url, 1).await;
            assert_eq!(
                held[0].body, *address,
                "case {case:?}: an address inside the block must be delivered, got {held:?}"
            );
        } else {
            withheld(&router, case, &url).await;
        }
    }
}

/// RULE: `{"exists": …}` asks about a property of the part of the message the policy reads —
/// the message attributes, under the documented default scope — so `exists: false` matches a
/// message that carries attributes and not the named one, and a message published with NO
/// attributes at all satisfies neither flag.
///
/// The rows differ along what the rule generalises over: the flag the policy asks for, whether
/// the message carries the named attribute, another attribute, or none at all.
#[tokio::test]
async fn an_attribute_scoped_exists_reads_the_attributes_the_message_carries() {
    let router = router();

    // (case, the flag the policy asks for, the attribute published — `None` for a publish
    //  carrying no attributes at all — and whether the subscriber receives the message)
    let rows: &[(&str, bool, Option<&str>, bool)] = &[
        ("exists false, no attributes at all", false, None, false),
        ("exists false, another attribute", false, Some("other"), true),
        ("exists false, the named attribute", false, Some("store"), false),
        ("exists true, the named attribute", true, Some("store"), true),
        ("exists true, another attribute", true, Some("other"), false),
        ("exists true, no attributes at all", true, None, false),
    ];

    for (index, (case, flag, attribute, admitted)) in rows.iter().enumerate() {
        let topic = given_topic(&router, case, &format!("exists-attributes-{index:02}"), &[]).await;
        let (url, queue_arn) =
            given_standard_queue(&router, case, &format!("exists-attributes-{index:02}")).await;
        let policy = format!(r#"{{"store":[{{"exists":{flag}}}]}}"#);
        subscribe(
            &router,
            case,
            &topic,
            &queue_arn,
            &[
                ("FilterPolicy", policy.as_str()),
                ("RawMessageDelivery", "true"),
            ],
        )
        .await;

        let body = format!("published-{index:02}");
        let mut members: Vec<(&str, &str)> =
            vec![("TopicArn", topic.as_str()), ("Message", body.as_str())];
        if let Some(attribute) = attribute {
            members.push(("MessageAttributes.entry.1.Name", attribute));
            members.push(("MessageAttributes.entry.1.Value.DataType", "String"));
            members.push(("MessageAttributes.entry.1.Value.StringValue", "any"));
        }
        sns(&router, case, "Publish", &members).await;

        if *admitted {
            let held = delivered(&router, case, &url, 1).await;
            assert_eq!(
                held[0].body, body,
                "case {case:?}: the policy must admit the message, got {held:?}"
            );
        } else {
            withheld(&router, case, &url).await;
        }
    }
}

/// RULE: under `FilterPolicyScope: MessageBody`, `exists` reads LEAF values: a key present
/// with a scalar (or a list holding one) satisfies `exists: true`, and a key whose value is an
/// intermediate node satisfies neither flag — the message is withheld.
///
/// The rows differ along what the rule generalises over: the type of the value the key holds
/// (text, a number, a flag, a list of scalars, an object, a list of objects) and the key being
/// absent altogether.
#[tokio::test]
async fn a_body_scoped_exists_reads_a_leaf_and_not_a_node_above_it() {
    let router = router();

    // (case, the published body, whether `{"order":[{"exists":true}]}` admits it)
    let rows: &[(&str, &str, bool)] = &[
        ("a leaf of text", r#"{"order":"ord-1"}"#, true),
        ("a leaf that is a number", r#"{"order":17}"#, true),
        ("a leaf that is a flag", r#"{"order":true}"#, true),
        ("a list of leaves", r#"{"order":["ord-1","ord-2"]}"#, true),
        ("an intermediate object node", r#"{"order":{"id":"ord-1"}}"#, false),
        ("a list of object nodes", r#"{"order":[{"id":"ord-1"}]}"#, false),
        ("a body naming another key", r#"{"other":"ord-1"}"#, false),
    ];

    for (index, (case, body, admitted)) in rows.iter().enumerate() {
        let topic = given_topic(&router, case, &format!("exists-body-{index:02}"), &[]).await;
        let (url, queue_arn) =
            given_standard_queue(&router, case, &format!("exists-body-{index:02}")).await;
        subscribe(
            &router,
            case,
            &topic,
            &queue_arn,
            &[
                ("FilterPolicyScope", "MessageBody"),
                ("FilterPolicy", r#"{"order":[{"exists":true}]}"#),
                ("RawMessageDelivery", "true"),
            ],
        )
        .await;
        sns(
            &router,
            case,
            "Publish",
            &[("TopicArn", &topic), ("Message", body)],
        )
        .await;

        if *admitted {
            let held = delivered(&router, case, &url, 1).await;
            assert_eq!(
                held[0].body, *body,
                "case {case:?}: a key holding a leaf must admit the message, got {held:?}"
            );
        } else {
            withheld(&router, case, &url).await;
        }
    }
}

/// RULE: a body-scoped policy whose path traverses an ARRAY of objects holds when ANY element
/// satisfies it — the shape an event notification carries, where the records are a list.
///
/// The rows differ along what the rule generalises over: the depth the path reaches under the
/// array (a key of the element itself, and a key three levels below it), the operator the leaf
/// condition uses (an exact value and a prefix), how many elements the array holds and which
/// of them satisfies the condition.
#[tokio::test]
async fn a_body_scoped_policy_traverses_an_array_of_objects() {
    let router = router();

    /// One row: the case, the policy, the published body and whether the subscriber receives
    /// it.
    struct Row<'a> {
        case: &'a str,
        policy: &'a str,
        body: Value,
        admitted: bool,
    }

    let rows: &[Row<'_>] = &[
        Row {
            case: "a prefix three levels under the array, the only element matching",
            policy: r#"{"Records":{"s3":{"object":{"key":[{"prefix":"images/"}]}}}}"#,
            body: json!({"Records": [{"eventName": "ObjectCreated:Put",
                                      "s3": {"object": {"key": "images/cat.png"}}}]}),
            admitted: true,
        },
        Row {
            case: "a prefix three levels under the array, no element matching",
            policy: r#"{"Records":{"s3":{"object":{"key":[{"prefix":"images/"}]}}}}"#,
            body: json!({"Records": [{"eventName": "ObjectCreated:Put",
                                      "s3": {"object": {"key": "logs/app.log"}}}]}),
            admitted: false,
        },
        Row {
            case: "a prefix three levels under the array, the second element matching",
            policy: r#"{"Records":{"s3":{"object":{"key":[{"prefix":"images/"}]}}}}"#,
            body: json!({"Records": [{"s3": {"object": {"key": "logs/app.log"}}},
                                     {"s3": {"object": {"key": "images/dog.png"}}}]}),
            admitted: true,
        },
        Row {
            case: "an exact value on a key of the element itself",
            policy: r#"{"Records":{"eventName":["ObjectCreated:Put"]}}"#,
            body: json!({"Records": [{"eventName": "ObjectCreated:Put"}]}),
            admitted: true,
        },
        Row {
            case: "an exact value no element of the array carries",
            policy: r#"{"Records":{"eventName":["ObjectCreated:Put"]}}"#,
            body: json!({"Records": [{"eventName": "ObjectRemoved:Delete"}]}),
            admitted: false,
        },
        Row {
            case: "an array holding no object at all",
            policy: r#"{"Records":{"eventName":["ObjectCreated:Put"]}}"#,
            body: json!({"Records": ["ObjectCreated:Put"]}),
            admitted: false,
        },
        Row {
            case: "the same path over a single object rather than an array",
            policy: r#"{"Records":{"eventName":["ObjectCreated:Put"]}}"#,
            body: json!({"Records": {"eventName": "ObjectCreated:Put"}}),
            admitted: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let topic = given_topic(&router, case, &format!("body-array-{index:02}"), &[]).await;
        let (url, queue_arn) =
            given_standard_queue(&router, case, &format!("body-array-{index:02}")).await;
        subscribe(
            &router,
            case,
            &topic,
            &queue_arn,
            &[
                ("FilterPolicyScope", "MessageBody"),
                ("FilterPolicy", row.policy),
                ("RawMessageDelivery", "true"),
            ],
        )
        .await;
        let body = row.body.to_string();
        sns(
            &router,
            case,
            "Publish",
            &[("TopicArn", &topic), ("Message", body.as_str())],
        )
        .await;

        if row.admitted {
            let held = delivered(&router, case, &url, 1).await;
            assert_eq!(
                held[0].body, body,
                "case {case:?}: an element satisfying the path must admit the message, got \
                 {held:?}"
            );
        } else {
            withheld(&router, case, &url).await;
        }
    }
}

/// RULE: a topic's TYPE is decided when the topic is created, so it is not among the names
/// `SetTopicAttributes` writes: the write is refused `400 InvalidParameter` and the topic keeps
/// the type it has. WHICH sentence it is refused with follows from whether the topic HAS an
/// attribute of that name: a FIFO topic reports its type, so it is told the attribute it named
/// cannot be modified, while a standard topic reports none at all — absence is how the service
/// reports a topic that is not ordered — so it is told the call does not write that name, the
/// bare sentence naming the request MEMBER that every name the call does not accept takes.
///
/// The rows differ along what the rule generalises over: the kind of topic written to, the
/// value the write asks for (the other type and the type the topic already has) and, as the
/// control, a name the service defines for no topic at all.
#[tokio::test]
async fn set_topic_attributes_refuses_the_topic_type_as_immutable() {
    let router = router();
    let fifo = given_fifo_topic(&router, "setup", "immutable-type").await;
    let standard = given_topic(&router, "setup", "immutable-type-standard", &[]).await;

    // The sentence a topic that HAS the attribute takes, and the one a topic that has no
    // attribute of that name takes.
    let immutable = "Invalid parameter: FifoTopic: Modifying topic type is not supported";
    let unwritten = "Invalid parameter: AttributeName";
    // (case, the topic, the attribute, the value, the sentence the write is refused with)
    let rows: &[(&str, &str, &str, &str, &str)] = &[
        ("a FIFO topic converted to standard", &fifo, "FifoTopic", "false", immutable),
        ("a FIFO topic given the type it has", &fifo, "FifoTopic", "true", immutable),
        ("a standard topic converted to FIFO", &standard, "FifoTopic", "true", unwritten),
        (
            "a name the service defines for no topic",
            &fifo,
            "NotAnAttribute",
            "true",
            unwritten,
        ),
    ];

    for (case, topic, attribute, value, sentence) in rows {
        let (status, body) = sns_call(
            &router,
            "SetTopicAttributes",
            &[
                ("TopicArn", topic),
                ("AttributeName", attribute),
                ("AttributeValue", value),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the write must be refused, got {status} with {body}"
        );
        let (code, stated) = refusal(&body);
        assert_eq!(
            code.as_deref(),
            Some("InvalidParameter"),
            "case {case:?}: expected the InvalidParameter code, got {body}"
        );
        assert_eq!(
            stated.as_deref(),
            Some(*sentence),
            "case {case:?}: expected the service's own sentence, got {stated:?}"
        );
    }

    // The refused writes changed nothing: each topic still reports the type it was created
    // with, which is what `FifoTopic` is read back as.
    for (case, topic, expected) in [
        ("the FIFO topic", &fifo, Some("true")),
        ("the standard topic", &standard, None),
    ] {
        let held = decoded_entries(
            &sns(&router, case, "GetTopicAttributes", &[("TopicArn", topic)]).await,
        );
        assert_eq!(
            held.get("FifoTopic").map(String::as_str),
            expected,
            "case {case:?}: the topic must keep the type it was created with, got {held:?}"
        );
    }
}

/// RULE: `MessageGroupId` reaches a subscribed queue only where that queue has a use for it —
/// a FIFO queue, which orders by it, and a STANDARD queue only for a standard topic's publish,
/// which is where SQS reads it as the fair-queues tag. A FIFO topic's notification therefore
/// reaches a standard queue carrying the ordinary system attributes and no group.
///
/// The rows differ along what the rule generalises over: the kind of topic published to and the
/// kind of queue subscribed to it.
#[tokio::test]
async fn a_message_group_reaches_only_a_queue_that_has_a_use_for_it() {
    let router = router();
    let group = "orders";

    // (case, whether the topic is FIFO, whether the queue is FIFO, whether the queue's
    //  message must carry the group)
    let rows: &[(&str, bool, bool, bool)] = &[
        ("a FIFO topic and a FIFO queue", true, true, true),
        ("a FIFO topic and a standard queue", true, false, false),
        ("a standard topic and a standard queue", false, false, true),
    ];

    for (index, (case, fifo_topic, fifo_queue, carries)) in rows.iter().enumerate() {
        let topic = if *fifo_topic {
            given_fifo_topic(&router, case, &format!("group-projection-{index:02}")).await
        } else {
            given_topic(&router, case, &format!("group-projection-{index:02}"), &[]).await
        };
        let (url, queue_arn) = if *fifo_queue {
            given_fifo_queue(&router, case, &format!("group-projection-{index:02}")).await
        } else {
            given_standard_queue(&router, case, &format!("group-projection-{index:02}")).await
        };
        subscribe(
            &router,
            case,
            &topic,
            &queue_arn,
            &[("RawMessageDelivery", "true")],
        )
        .await;

        let body = format!("grouped-{index:02}");
        sns(
            &router,
            case,
            "Publish",
            &[
                ("TopicArn", &topic),
                ("Message", body.as_str()),
                ("MessageGroupId", group),
            ],
        )
        .await;

        let held = delivered(&router, case, &url, 1).await;
        assert_eq!(
            held[0].body, body,
            "case {case:?}: the published body must reach the queue, got {held:?}"
        );
        let carried = held[0].attributes.get(MESSAGE_GROUP_ID).and_then(Value::as_str);
        if *carries {
            assert_eq!(
                carried,
                Some(group),
                "case {case:?}: the queue's message must carry the publisher's group, got \
                 {:?}",
                held[0].attributes
            );
        } else {
            assert_eq!(
                carried, None,
                "case {case:?}: the queue's message must carry no {MESSAGE_GROUP_ID}, got {:?}",
                held[0].attributes
            );
        }
        // Whichever way the group went, the attributes a queue records for every message are
        // there: what differs between the rows is the FIFO member alone.
        assert!(
            held[0].attributes.contains_key("SentTimestamp"),
            "case {case:?}: the queue's message must carry its ordinary system attributes, \
             got {:?}",
            held[0].attributes
        );
    }
}

/// A body of exactly `bytes` bytes carrying `marker`, padded with ASCII letters so the form
/// encoding of the request is one byte per byte of the body.
fn body_of(bytes: usize, marker: &str) -> String {
    let mut body = String::with_capacity(bytes);
    body.push_str(marker);
    while body.len() < bytes {
        body.push('x');
    }
    body.truncate(bytes);
    body
}

/// RULE: a topic's `MaximumMessageSize` is the ceiling a publish to that topic is judged
/// against, in either direction — a topic that raised it carries a message the default would
/// refuse, delivered to its subscriber whole.
///
/// The rows differ along what the rule generalises over: the body's size relative to the
/// raised ceiling (well inside it, at it, and one byte past it).
#[tokio::test]
async fn a_raised_topic_maximum_message_size_carries_the_larger_publish() {
    let case = "a raised ceiling";
    let router = router();
    // The documented ceiling of the attribute's range, read as the figure the rows are built
    // from rather than written into each of them.
    let raised: usize = 1_048_576;
    let topic = given_topic(
        &router,
        case,
        "raised-ceiling",
        &[("MaximumMessageSize", &raised.to_string())],
    )
    .await;
    let (url, queue_arn) = given_standard_queue(&router, case, "raised-ceiling-queue").await;
    subscribe(
        &router,
        case,
        &topic,
        &queue_arn,
        &[("RawMessageDelivery", "true")],
    )
    .await;

    // (case, the body's byte count, whether the publish is accepted)
    let rows: &[(&str, usize, bool)] = &[
        ("a body past the default ceiling", 300_000, true),
        ("a body at the raised ceiling", raised, true),
        ("a body one byte past the raised ceiling", raised + 1, false),
    ];

    for (index, (case, bytes, accepted)) in rows.iter().enumerate() {
        let body = body_of(*bytes, &format!("row-{index:02}-"));
        assert_eq!(
            body.len(),
            *bytes,
            "case {case:?}: the row's body must be {bytes} bytes"
        );
        let (status, answer) = sns_call(
            &router,
            "Publish",
            &[("TopicArn", &topic), ("Message", body.as_str())],
        )
        .await;
        if !*accepted {
            assert_eq!(
                status, 400,
                "case {case:?}: a body past the topic's ceiling must be refused, got {status}"
            );
            let (code, sentence) = refusal(&answer);
            assert_eq!(
                (code.as_deref(), sentence.as_deref()),
                (Some("InvalidParameter"), Some("Invalid parameter: Message too long")),
                "case {case:?}: expected the service's own refusal, got {answer}"
            );
            withheld(&router, case, &url).await;
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: a body inside the topic's ceiling must be accepted, got {status} \
             with {answer}"
        );
        let held = delivered(&router, case, &url, 1).await;
        assert_eq!(
            held[0].body.len(),
            body.len(),
            "case {case:?}: the delivered message must carry the published body whole, got {} \
             bytes",
            held[0].body.len()
        );
        assert_eq!(
            held[0].body, body,
            "case {case:?}: the delivered message must carry the published body byte for byte"
        );
    }
}

/// RULE: the same ceiling bounds a BATCH: "the combined size of all messages in the batch,
/// including each message's body and attributes, must not exceed the topic's
/// MaximumMessageSize" (the `PublishBatch` doc) — so a batch totalling exactly the raised
/// ceiling is published and one byte past it is refused `BatchRequestTooLong` in the sentence
/// the service states for that condition.
///
/// The rows differ along what the rule generalises over: how many entries the batch holds and
/// how their combined size compares to the ceiling (inside it, exactly at it, and one byte
/// past it).
#[tokio::test]
async fn a_batch_is_bounded_by_the_topics_raised_maximum_message_size() {
    let case = "a raised ceiling, batched";
    let router = router();
    let raised: usize = 1_048_576;
    let topic = given_topic(
        &router,
        case,
        "raised-ceiling-batch",
        &[("MaximumMessageSize", &raised.to_string())],
    )
    .await;

    // The sentence SNS states for a batch past the ceiling, written out here so a change of
    // WORDING is a failure of this suite rather than something it follows.
    let too_long = "The length of all the messages put together is more than the limit.";

    // (case, the entries' byte counts, whether the batch is accepted)
    let rows: &[(&str, &[usize], bool)] = &[
        ("two entries well inside the ceiling", &[1_024, 2_048], true),
        ("two entries totalling exactly the ceiling", &[524_288, 524_288], true),
        ("two entries one byte past the ceiling", &[524_288, 524_289], false),
        ("one entry at the ceiling", &[1_048_576], true),
        ("one entry one byte past the ceiling", &[1_048_577], false),
    ];

    for (index, (case, sizes, accepted)) in rows.iter().enumerate() {
        let total: usize = sizes.iter().sum();
        let mut members: Vec<(String, String)> =
            vec![("TopicArn".to_string(), topic.clone())];
        for (entry, bytes) in sizes.iter().enumerate() {
            let prefix = format!("PublishBatchRequestEntries.member.{}", entry + 1);
            members.push((format!("{prefix}.Id"), format!("e{entry}")));
            members.push((
                format!("{prefix}.Message"),
                body_of(*bytes, &format!("row-{index:02}-entry-{entry}-")),
            ));
        }
        let borrowed: Vec<(&str, &str)> = members
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let (status, body) = sns_call(&router, "PublishBatch", &borrowed).await;
        if *accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a batch of {total} bytes is inside the ceiling and must be \
                 published, got {status}"
            );
            // Every entry is reported as published: the answer's `Successful` list carries one
            // message id per entry and the `Failed` list is empty.
            let ids: Vec<String> = body
                .split("<Successful>")
                .nth(1)
                .unwrap_or_default()
                .split("<MessageId>")
                .skip(1)
                .filter_map(|rest| rest.split("</MessageId>").next())
                .map(str::to_string)
                .collect();
            assert_eq!(
                ids.len(),
                sizes.len(),
                "case {case:?}: every entry must be answered with a message id, got {ids:?}"
            );
            assert!(
                ids.iter().all(|id| !id.is_empty()),
                "case {case:?}: every message id must be a value, got {ids:?}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a batch of {total} bytes is past the ceiling and must be refused, \
             got {status}"
        );
        let (code, sentence) = refusal(&body);
        assert_eq!(
            (code.as_deref(), sentence.as_deref()),
            (Some("BatchRequestTooLong"), Some(too_long)),
            "case {case:?}: expected the service's own refusal, got {body}"
        );
    }
}

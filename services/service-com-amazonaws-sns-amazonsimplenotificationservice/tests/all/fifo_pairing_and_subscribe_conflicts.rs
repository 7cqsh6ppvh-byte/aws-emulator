// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what `Subscribe` refuses about the PAIRING it is asked for and
//! about a subscription that already exists.
//!
//! The rules asserted here:
//!
//! 1. an SQS queue whose name carries the FIFO suffix may be subscribed only to a FIFO
//!    topic — it is delivered to in the published order, which only a FIFO topic's
//!    messages carry — so the pairing with a standard topic is refused
//!    `InvalidParameter` (HTTP 400) before any subscription record or subscription
//!    counter is written, while the same queue on a FIFO topic, and a standard queue on
//!    either topic, are accepted;
//! 2. a FLAG-valued attribute takes the two words and nothing else, and the refusal names
//!    the attribute and echoes the value it rejected in brackets;
//! 3. `Subscribe` is idempotent only in a request that asks for what the subscription
//!    already holds: one asking for any other attribute set is refused, the stored
//!    subscription keeps its attributes and keeps delivering in the format they state,
//!    and the identical request answers the original subscription's ARN;
//! 4. a FIFO topic is subscribed over the ONE protocol SNS has an ordered delivery for —
//!    the Amazon SQS queue — so every other protocol is refused `InvalidParameter` (HTTP
//!    400) naming the protocol it was asked for, nothing is written, and the same
//!    protocol, endpoint and attributes on a STANDARD topic are accepted.
//!
//! The rows differ along what the rules generalise over: the kind of queue and the kind
//! of topic each pairing names, which value a flag is refused for, which protocol (and
//! so which form of endpoint) the subscription is asked for, and which way a
//! re-subscribe differs from the subscription that already exists (a value of its own, an
//! attribute the subscription does not hold, the removal of one it does).
//!
//! Every call goes over the wire through the router the emulator serves in production, so
//! nothing but persisted state carries information between calls.

use super::topics_subscriptions_publish::{attribute_map, Answer, Sns};

/// The sentence SNS refuses a FIFO SQS queue subscribed to a standard topic with.
const FIFO_PAIRING_REFUSAL: &str = "Invalid parameter: Invalid parameter: Endpoint Reason: FIFO \
                                    SQS Queues can not be subscribed to standard SNS topics";

/// The sentence SNS refuses a re-subscribe that asks for other attributes with.
const CONFLICT_REFUSAL: &str =
    "Invalid parameter: Attributes Reason: Subscription already exists with different attributes";

/// The suffix the name of a FIFO queue — and of a FIFO topic — carries
/// (`CreateQueueInput$QueueName` / `CreateTopicInput$Name` docs).
const FIFO_SUFFIX: &str = ".fifo";

/// Subscribe `endpoint` over `protocol` to `topic` with the attributes given, answering
/// the call.
async fn subscribe(
    sns: &Sns,
    topic: &str,
    protocol: &str,
    endpoint: &str,
    attributes: &[(&str, &str)],
) -> Answer {
    let mut params: Vec<(String, String)> = vec![
        ("TopicArn".to_string(), topic.to_string()),
        ("Protocol".to_string(), protocol.to_string()),
        ("Endpoint".to_string(), endpoint.to_string()),
        ("ReturnSubscriptionArn".to_string(), "true".to_string()),
    ];
    for (index, (name, value)) in attributes.iter().enumerate() {
        params.push((
            format!("Attributes.entry.{}.key", index + 1),
            (*name).to_string(),
        ));
        params.push((
            format!("Attributes.entry.{}.value", index + 1),
            (*value).to_string(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    sns.call("Subscribe", &borrowed).await
}

/// A topic of the given kind, with its ARN: a FIFO topic is created by the attribute SNS
/// documents for it, beside the name suffix it requires.
async fn topic(sns: &Sns, name: &str, fifo: bool) -> String {
    if !fifo {
        return sns.topic(name).await;
    }
    let fifo_name = format!("{name}{FIFO_SUFFIX}");
    let answer = sns
        .call(
            "CreateTopic",
            &[
                ("Name", &fifo_name),
                ("Attributes.entry.1.key", "FifoTopic"),
                ("Attributes.entry.1.value", "true"),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "CreateTopic {fifo_name}: expected 200, got {} / {}",
        answer.status, answer.body
    );
    answer
        .element("TopicArn")
        .unwrap_or_else(|| panic!("CreateTopic {fifo_name}: no TopicArn in {}", answer.body))
}

/// The three subscription counters a topic reports.
async fn counters(sns: &Sns, topic: &str) -> (String, String, String) {
    let answer = sns.call("GetTopicAttributes", &[("TopicArn", topic)]).await;
    assert_eq!(
        answer.status, 200,
        "GetTopicAttributes {topic}: expected 200, got {} / {}",
        answer.status, answer.body
    );
    let held = attribute_map(&answer);
    let counter = |name: &str| held.get(name).cloned().unwrap_or_default();
    (
        counter("SubscriptionsConfirmed"),
        counter("SubscriptionsPending"),
        counter("SubscriptionsDeleted"),
    )
}

/// The subscription ARNs a topic lists.
async fn listed(sns: &Sns, topic: &str) -> Vec<String> {
    let answer = sns
        .call("ListSubscriptionsByTopic", &[("TopicArn", topic)])
        .await;
    assert_eq!(
        answer.status, 200,
        "ListSubscriptionsByTopic {topic}: expected 200, got {} / {}",
        answer.status, answer.body
    );
    answer.elements("SubscriptionArn")
}

/// One pairing row: the case, whether the queue is a FIFO one, whether the topic is, and
/// whether SNS subscribes it.
type Pairing = (&'static str, bool, bool, bool);

/// A FIFO queue subscribes only to a FIFO topic; every other pairing of queue and topic
/// kind is accepted, and the refused one writes neither a subscription nor a counter.
#[tokio::test]
async fn a_fifo_queue_subscribes_only_to_a_fifo_topic() {
    let sns = Sns::new();
    let rows: &[Pairing] = &[
        ("a standard queue on a standard topic", false, false, true),
        ("a standard queue on a FIFO topic", false, true, true),
        ("a FIFO queue on a FIFO topic", true, true, true),
        ("a FIFO queue on a standard topic", true, false, false),
    ];

    for (index, (case, fifo_queue, fifo_topic, accepted)) in rows.iter().enumerate() {
        let topic = topic(&sns, &format!("pairing-{index:02}"), *fifo_topic).await;
        let queue = format!(
            "arn:aws:sqs:us-east-1:000000000000:pairing-{index:02}{}",
            if *fifo_queue { FIFO_SUFFIX } else { "" }
        );
        let before = counters(&sns, &topic).await;
        let answer = subscribe(&sns, &topic, "sqs", &queue, &[]).await;

        if *accepted {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected 200, got {} / {}",
                answer.status, answer.body
            );
            let arn = answer.element("SubscriptionArn").unwrap_or_default();
            assert_eq!(
                listed(&sns, &topic).await,
                vec![arn.clone()],
                "case {case:?}: the topic must hold the subscription it accepted"
            );
            let after = counters(&sns, &topic).await;
            assert_eq!(
                after,
                ("1".to_string(), "0".to_string(), "0".to_string()),
                "case {case:?}: the accepted subscription must move the topic's confirmed \
                 count, got {after:?}"
            );
            continue;
        }

        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "InvalidParameter",
            "case {case:?}: expected the InvalidParameter code, got {}",
            answer.body
        );
        assert_eq!(
            answer.element("Message").unwrap_or_default(),
            FIFO_PAIRING_REFUSAL,
            "case {case:?}: expected SNS's own sentence, got {}",
            answer.body
        );
        assert!(
            listed(&sns, &topic).await.is_empty(),
            "case {case:?}: the refused pairing must leave the topic's subscription list \
             empty"
        );
        assert_eq!(
            counters(&sns, &topic).await,
            before,
            "case {case:?}: the refused pairing must move no counter"
        );
    }
}

/// A flag-valued attribute takes the two words in any case and nothing else, and the
/// refusal names the attribute and echoes the value it rejected — framed by the member the
/// value arrived in: the `Attributes` map of `Subscribe`, or the attribute name
/// `SetSubscriptionAttributes` was given.
#[tokio::test]
async fn a_flag_attribute_refusal_echoes_the_value_it_rejected() {
    let sns = Sns::new();
    // The values a flag does NOT take: a word of its own, a number, a quoted literal, a
    // word with punctuation, and the empty value (a flag is no policy document, so an
    // empty value removes nothing and names no word either).
    let refused = ["yes", "no", "1", "0", "\"true\"", "true.", "t r u e", ""];

    for (index, value) in refused.iter().enumerate() {
        let case = format!("RawMessageDelivery of {value:?}");
        let topic = sns.topic(&format!("flag-value-{index:02}")).await;
        let queue = format!("arn:aws:sqs:us-east-1:000000000000:flag-value-{index:02}");
        let reason = format!("RawMessageDelivery: Invalid value [{value}]. Must be true or false.");
        // `Subscribe` read the value out of its `Attributes` map, so the sentence names
        // that member before the attribute.
        let expected = format!("Invalid parameter: Attributes Reason: {reason}");
        // `SetSubscriptionAttributes` was given the attribute BY NAME, so the name is the
        // whole input and the sentence carries no member frame.
        let expected_by_name = format!("Invalid parameter: {reason}");

        let answer = subscribe(
            &sns,
            &topic,
            "sqs",
            &queue,
            &[("RawMessageDelivery", value)],
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "InvalidParameter",
            "case {case:?}: expected the InvalidParameter code, got {}",
            answer.body
        );
        assert_eq!(
            answer.element("Message").unwrap_or_default(),
            expected,
            "case {case:?}: expected {expected:?}, got {}",
            answer.body
        );
        assert!(
            listed(&sns, &topic).await.is_empty(),
            "case {case:?}: the refused Subscribe must leave the topic with no subscriber"
        );

        // `SetSubscriptionAttributes` refuses the same value, stating the same condition
        // under its own member.
        let accepted = subscribe(&sns, &topic, "sqs", &queue, &[("RawMessageDelivery", "true")])
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: the control Subscribe expected 200, got {} / {}",
            accepted.status, accepted.body
        );
        let arn = accepted.element("SubscriptionArn").unwrap_or_default();
        let written = sns
            .call(
                "SetSubscriptionAttributes",
                &[
                    ("SubscriptionArn", &arn),
                    ("AttributeName", "RawMessageDelivery"),
                    ("AttributeValue", value),
                ],
            )
            .await;
        assert_eq!(
            written.status, 400,
            "case {case:?}: SetSubscriptionAttributes expected 400, got {} / {}",
            written.status, written.body
        );
        assert_eq!(
            written.element("Message").unwrap_or_default(),
            expected_by_name,
            "case {case:?}: SetSubscriptionAttributes must state the condition under the \
             attribute it was given, got {}",
            written.body
        );
        // And the accepted word reads back in its canonical form, so the refusal above is
        // the value's doing.
        let held = attribute_map(
            &sns.call("GetSubscriptionAttributes", &[("SubscriptionArn", &arn)])
                .await,
        );
        assert_eq!(
            held.get("RawMessageDelivery").map(String::as_str),
            Some("true"),
            "case {case:?}: the accepted word must read back, got {held:?}"
        );
    }
}

/// One re-subscribe row: the case, the attributes the second call carries, and whether it
/// asks for what the subscription already holds.
type ReSubscribe = (&'static str, &'static [(&'static str, &'static str)], bool);

/// The filter policy the original subscription is created with.
const FILTER_POLICY: &str = r#"{"kind":["alert"]}"#;

/// A re-subscribe of one (topic, protocol, endpoint) triple answers the original
/// subscription only for the attributes it already holds; any other attribute set is
/// refused and the stored subscription is untouched.
#[tokio::test]
async fn a_conflicting_re_subscribe_is_refused_and_the_original_is_unchanged() {
    let sns = Sns::new();
    let rows: &[ReSubscribe] = &[
        (
            "the identical request",
            &[
                ("RawMessageDelivery", "true"),
                ("FilterPolicy", FILTER_POLICY),
            ],
            true,
        ),
        (
            "the same flag written in another case",
            &[
                ("RawMessageDelivery", "TRUE"),
                ("FilterPolicy", FILTER_POLICY),
            ],
            true,
        ),
        ("no attributes at all", &[], true),
        (
            "one of the attributes it holds, at the value it holds",
            &[("RawMessageDelivery", "true")],
            true,
        ),
        (
            "the other value of the flag it holds",
            &[("RawMessageDelivery", "false")],
            false,
        ),
        (
            "another document for the policy it holds",
            &[("FilterPolicy", r#"{"kind":["warning"]}"#)],
            false,
        ),
        (
            "the removal of the policy it holds",
            &[("FilterPolicy", "")],
            false,
        ),
        (
            "an attribute the subscription does not hold",
            &[("FilterPolicyScope", "MessageBody")],
            false,
        ),
        (
            "the flag it holds beside an attribute it does not",
            &[
                ("RawMessageDelivery", "true"),
                ("RedrivePolicy", r#"{"deadLetterTargetArn":"arn:aws:sqs:us-east-1:000000000000:dlq"}"#),
            ],
            false,
        ),
    ];

    for (index, (case, attributes, idempotent)) in rows.iter().enumerate() {
        let topic = sns.topic(&format!("conflict-{index:02}")).await;
        let queue = format!("arn:aws:sqs:us-east-1:000000000000:conflict-{index:02}");
        let first = subscribe(
            &sns,
            &topic,
            "sqs",
            &queue,
            &[
                ("RawMessageDelivery", "true"),
                ("FilterPolicy", FILTER_POLICY),
            ],
        )
        .await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: the first Subscribe expected 200, got {} / {}",
            first.status, first.body
        );
        let arn = first.element("SubscriptionArn").unwrap_or_default();

        let again = subscribe(&sns, &topic, "sqs", &queue, attributes).await;
        if *idempotent {
            assert_eq!(
                again.status, 200,
                "case {case:?}: expected 200, got {} / {}",
                again.status, again.body
            );
            assert_eq!(
                again.element("SubscriptionArn").unwrap_or_default(),
                arn,
                "case {case:?}: an identical re-subscribe must answer the original ARN"
            );
        } else {
            assert_eq!(
                again.status, 400,
                "case {case:?}: expected 400, got {} / {}",
                again.status, again.body
            );
            assert_eq!(
                again.code(),
                "InvalidParameter",
                "case {case:?}: expected the InvalidParameter code, got {}",
                again.body
            );
            assert_eq!(
                again.element("Message").unwrap_or_default(),
                CONFLICT_REFUSAL,
                "case {case:?}: expected SNS's own sentence, got {}",
                again.body
            );
        }

        // Either way the topic holds the ONE subscription the first call created, with
        // the attributes that call gave it and no others.
        assert_eq!(
            listed(&sns, &topic).await,
            vec![arn.clone()],
            "case {case:?}: the topic must still hold exactly the original subscription"
        );
        let held = attribute_map(
            &sns.call("GetSubscriptionAttributes", &[("SubscriptionArn", &arn)])
                .await,
        );
        assert_eq!(
            held.get("RawMessageDelivery").map(String::as_str),
            Some("true"),
            "case {case:?}: the original subscription must keep its flag, got {held:?}"
        );
        assert_eq!(
            held.get("FilterPolicy").map(String::as_str),
            Some(FILTER_POLICY),
            "case {case:?}: the original subscription must keep its policy, got {held:?}"
        );
        assert_eq!(
            held.get("RedrivePolicy"),
            None,
            "case {case:?}: the refused re-subscribe must store no RedrivePolicy, got {held:?}"
        );
        // The filtering scope is the documented default the policy is matched under: a
        // refused re-subscribe asking for the other scope did not change it.
        assert_eq!(
            held.get("FilterPolicyScope").map(String::as_str),
            Some("MessageAttributes"),
            "case {case:?}: the policy must still be matched under the default scope, got \
             {held:?}"
        );
    }
}

/// The account every ARN below belongs to: the one this emulator serves.
const ACCOUNT: &str = "000000000000";

/// The protocol SNS has an ordered delivery for, so the one a FIFO topic is subscribed
/// over.
const ORDERED_PROTOCOL: &str = "sqs";

/// EVERY protocol `SubscribeInput$Protocol` lists — "Supported protocols include: http,
/// https, email, email-json, sms, sqs, application, lambda, firehose" — beside an endpoint
/// in the form `SubscribeInput$Endpoint` gives for it (a URL under the protocol's own
/// scheme, an email address, a phone number of an SMS-enabled device, or the ARN of the
/// resource the protocol names). The whole catalog, so the rule is asserted on the
/// protocols a FIFO topic refuses as well as on the one it takes.
fn protocol_catalog() -> Vec<(&'static str, String)> {
    vec![
        ("http", "http://subscriber.test/hook".to_string()),
        ("https", "https://subscriber.test/hook".to_string()),
        ("email", "ops@subscriber.test".to_string()),
        ("email-json", "ops@subscriber.test".to_string()),
        ("sms", "+15550100".to_string()),
        (
            ORDERED_PROTOCOL,
            format!("arn:aws:sqs:us-east-1:{ACCOUNT}:catalog-queue"),
        ),
        (
            "application",
            format!(
                "arn:aws:sns:us-east-1:{ACCOUNT}:endpoint/GCM/catalog-app/\
                 00000000-0000-4000-8000-000000000000"
            ),
        ),
        (
            "lambda",
            format!("arn:aws:lambda:us-east-1:{ACCOUNT}:function:catalog-function"),
        ),
        (
            "firehose",
            format!("arn:aws:firehose:us-east-1:{ACCOUNT}:deliverystream/catalog-stream"),
        ),
    ]
}

/// The sentence SNS refuses a protocol a FIFO topic has no delivery for with: fixed text
/// whose one variable part is the protocol the request asked for.
fn protocol_refusal(protocol: &str) -> String {
    format!("Invalid parameter: Invalid protocol type: {protocol}")
}

/// A FIFO topic takes a subscription over the queue protocol and over no other: every
/// other protocol the model lists is refused `InvalidParameter` naming that protocol,
/// with neither a subscription nor a counter written — while the SAME protocol, endpoint
/// and attributes on a standard topic are accepted, so the refusal is the topic's kind
/// and nothing else.
#[tokio::test]
async fn a_fifo_topic_subscribes_only_over_the_ordered_protocol() {
    let sns = Sns::new();
    // "Specifying a valid ARN for this attribute is required for Firehose delivery stream
    // subscriptions": the one protocol of the catalog that carries an attribute of its own.
    let role = format!("arn:aws:iam::{ACCOUNT}:role/sns-delivery");

    for (index, (protocol, endpoint)) in protocol_catalog().into_iter().enumerate() {
        let attributes: Vec<(&str, &str)> = if protocol == "firehose" {
            vec![("SubscriptionRoleArn", role.as_str())]
        } else {
            Vec::new()
        };

        let case = format!("{protocol:?} on a FIFO topic");
        let fifo = topic(&sns, &format!("catalog-{index:02}"), true).await;
        let before = counters(&sns, &fifo).await;
        let answer = subscribe(&sns, &fifo, protocol, &endpoint, &attributes).await;

        if protocol == ORDERED_PROTOCOL {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected 200, got {} / {}",
                answer.status, answer.body
            );
            let arn = answer.element("SubscriptionArn").unwrap_or_default();
            assert_eq!(
                listed(&sns, &fifo).await,
                vec![arn],
                "case {case:?}: the FIFO topic must hold the subscription it accepted"
            );
        } else {
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected 400, got {} / {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code(),
                "InvalidParameter",
                "case {case:?}: expected the InvalidParameter code, got {}",
                answer.body
            );
            assert_eq!(
                answer.element("Message").unwrap_or_default(),
                protocol_refusal(protocol),
                "case {case:?}: expected {:?}, got {}",
                protocol_refusal(protocol),
                answer.body
            );
            assert!(
                listed(&sns, &fifo).await.is_empty(),
                "case {case:?}: the refused protocol must leave the FIFO topic with no \
                 subscriber, got {:?}",
                listed(&sns, &fifo).await
            );
            let after = counters(&sns, &fifo).await;
            assert_eq!(
                after, before,
                "case {case:?}: the refused protocol must move no counter, got {after:?} \
                 after {before:?}"
            );
        }

        // The control: the same protocol, the same endpoint and the same attributes on a
        // STANDARD topic, which SNS accepts — so what the FIFO topic refused above is the
        // kind of the topic rather than the protocol, the endpoint or the attributes.
        let standard_case = format!("{protocol:?} on a standard topic");
        let standard = topic(&sns, &format!("catalog-standard-{index:02}"), false).await;
        let accepted = subscribe(&sns, &standard, protocol, &endpoint, &attributes).await;
        assert_eq!(
            accepted.status, 200,
            "case {standard_case:?}: expected 200, got {} / {}",
            accepted.status, accepted.body
        );
        let arn = accepted.element("SubscriptionArn").unwrap_or_default();
        assert!(
            arn.starts_with(&format!("{standard}:")),
            "case {standard_case:?}: expected a subscription ARN of the topic, got {arn:?}"
        );
        assert_eq!(
            listed(&sns, &standard).await.len(),
            1,
            "case {standard_case:?}: the standard topic must hold the subscription it \
             accepted, got {:?}",
            listed(&sns, &standard).await
        );
        // And it reads back as what was asked for: "If the endpoint type is HTTP/S or
        // email … the endpoint owner must run the ConfirmSubscription action to confirm
        // the subscription" (`Subscribe`), so those protocols alone are pending — every
        // other one addresses a resource of the caller's own and is confirmed at once.
        let held = attribute_map(
            &sns.call("GetSubscriptionAttributes", &[("SubscriptionArn", &arn)])
                .await,
        );
        let pending = matches!(protocol, "http" | "https" | "email" | "email-json");
        assert_eq!(
            (
                held.get("Protocol").map(String::as_str),
                held.get("Endpoint").map(String::as_str),
                held.get("PendingConfirmation").map(String::as_str),
            ),
            (
                Some(protocol),
                Some(endpoint.as_str()),
                Some(if pending { "true" } else { "false" }),
            ),
            "case {standard_case:?}: the subscription must read back as the one asked \
             for, got {held:?}"
        );
    }

    // The topic's kind is judged BEFORE the attributes the protocol itself requires, so a
    // Firehose subscription of a FIFO topic is answered the protocol sentence whether or
    // not it carries the role that protocol cannot be subscribed without.
    let case = "\"firehose\" with no subscription role on a FIFO topic";
    let fifo = topic(&sns, "catalog-roleless", true).await;
    let stream = format!("arn:aws:firehose:us-east-1:{ACCOUNT}:deliverystream/roleless-stream");
    let answer = subscribe(&sns, &fifo, "firehose", &stream, &[]).await;
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected 400, got {} / {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.element("Message").unwrap_or_default(),
        protocol_refusal("firehose"),
        "case {case:?}: expected {:?}, got {}",
        protocol_refusal("firehose"),
        answer.body
    );
    assert!(
        listed(&sns, &fifo).await.is_empty(),
        "case {case:?}: the refused protocol must leave the FIFO topic with no subscriber"
    );
}

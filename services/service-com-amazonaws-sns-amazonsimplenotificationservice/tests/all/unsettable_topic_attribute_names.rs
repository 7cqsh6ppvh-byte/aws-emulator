// SPDX-License-Identifier: CC0-1.0

//! The attribute NAMES a write of one topic attribute by name accepts.
//!
//! `SetTopicAttributes` writes the closed set of names its own `AttributeName` member
//! documents. Every other name — one SNS defines for no topic attribute, one it computes
//! rather than stores, one it defines for a subscription, and one only `CreateTopic`
//! writes (the topic's kind) — is outside that set and is refused the same way: HTTP 400,
//! `InvalidParameter`, and the bare sentence naming the request MEMBER the name arrived
//! in, with nothing of the request echoed back. The topic keeps every attribute it held.
//!
//! The attribute-framed `Invalid parameter: <Name>: <reason>` form belongs to the other
//! condition — a VALUE a settable attribute does not take — and the controls below pin
//! that it stays there.
//!
//! Every call goes over the wire through the router the emulator serves in production, so
//! nothing but persisted state carries information between calls.

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::{
    INVALID_ATTRIBUTE_NAME_REFUSAL, TOPIC_ATTRIBUTE_NAMES,
};

use super::topics_subscriptions_publish::{attribute_map, Sns};

/// One name a write by name does not accept: the case, the attribute name, and the value
/// the refused write asks for.
type UnsettableCase<'a> = (&'a str, &'a str, &'a str);

/// The names `SetTopicAttributesInput$AttributeName` does NOT document as settable, one
/// row per way a name can fall outside that set. The computed names come from
/// `GetTopicAttributesResponse$Attributes` (`Owner`, `TopicArn`, the subscription
/// counters, `EffectiveDeliveryPolicy`), which reports them though no caller writes them;
/// the subscription names come from `SetSubscriptionAttributesInput$AttributeName`.
const UNSETTABLE_NAMES: &[UnsettableCase<'_>] = &[
    ("the creation-only topic kind, turned on", "FifoTopic", "true"),
    (
        "the creation-only topic kind, turned off",
        "FifoTopic",
        "false",
    ),
    (
        "the creation-only topic kind, with a value no flag takes",
        "FifoTopic",
        "perhaps",
    ),
    (
        "a name SNS defines for no topic attribute",
        "NotAnAttribute",
        "v",
    ),
    (
        "a defined name spelled in another case",
        "fifotopic",
        "true",
    ),
    ("the computed owner", "Owner", "123456789012"),
    (
        "the computed topic ARN",
        "TopicArn",
        "arn:aws:sns:us-east-1:123456789012:another-topic",
    ),
    (
        "a computed subscription counter",
        "SubscriptionsConfirmed",
        "7",
    ),
    (
        "the computed effective delivery policy",
        "EffectiveDeliveryPolicy",
        "{}",
    ),
    (
        "an attribute SNS defines for a subscription",
        "RawMessageDelivery",
        "true",
    ),
    (
        "a subscription filter policy",
        "FilterPolicy",
        r#"{"colour":["blue"]}"#,
    ),
];

/// A name no write accepts is refused with the member-framed sentence, whatever the kind
/// of topic it is aimed at, and the topic's attributes are exactly what they were.
#[tokio::test]
async fn set_topic_attributes_refuses_every_name_it_does_not_write() {
    let sns = Sns::new();
    // Both kinds of topic: the name is outside the settable set either way, so neither a
    // standard topic nor a FIFO one (which already holds the creation-only value the row
    // asks for) takes the write.
    for topic_name in ["unsettable-standard", "unsettable-ordered.fifo"] {
        let arn = sns.topic(topic_name).await;
        for (case, name, value) in UNSETTABLE_NAMES {
            let case = format!("{case} on {topic_name}");
            let before = attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
            let answer = sns
                .call(
                    "SetTopicAttributes",
                    &[
                        ("TopicArn", &arn),
                        ("AttributeName", name),
                        ("AttributeValue", value),
                    ],
                )
                .await;
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} / {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.code(),
                "InvalidParameter",
                "case {case:?}: expected error code InvalidParameter, got {:?}",
                answer.code()
            );
            assert_eq!(
                answer.element("Message").as_deref(),
                Some(INVALID_ATTRIBUTE_NAME_REFUSAL),
                "case {case:?}: expected the member-framed refusal {INVALID_ATTRIBUTE_NAME_REFUSAL:?}, \
                 got {:?}",
                answer.element("Message")
            );
            let after = attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
            assert_eq!(
                after, before,
                "case {case:?}: a refused write must leave the attributes unchanged, got {after:?}"
            );
            assert_eq!(
                after.get(*name).map(String::as_str),
                before.get(*name).map(String::as_str),
                "case {case:?}: a refused write must not land {name}, got {:?}",
                after.get(*name)
            );
        }
    }
}

/// A standard topic reports NO `FifoTopic` at all — absence is how SNS reports a topic
/// that is not ordered — and a refused write of it leaves that absence in place.
#[tokio::test]
async fn a_standard_topic_reports_no_topic_kind_before_or_after_the_refusal() {
    let sns = Sns::new();
    let arn = sns.topic("unsettable-kind-absent").await;
    for stage in ["before the refused write", "after the refused write"] {
        let reported = attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
        assert!(
            !reported.contains_key("FifoTopic"),
            "case {stage:?}: a standard topic must report no FifoTopic, got {reported:?}"
        );
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &arn),
                    ("AttributeName", "FifoTopic"),
                    ("AttributeValue", "true"),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 400,
            "case {stage:?}: the write must stay refused, got {} / {}",
            answer.status, answer.body
        );
    }
    let stored = sns.state();
    let stored = stored.lock();
    let topic = stored.topics.get(&arn).expect("the topic must be stored");
    assert!(
        !topic.is_fifo,
        "a refused write of the topic kind must leave the topic standard, got is_fifo {}",
        topic.is_fifo
    );
}

/// The refusal is about the NAME, not the call: a settable name on the same topic still
/// lands and reads back, before and after a refused write. The rows differ in which
/// settable attribute is written and what value it takes.
#[tokio::test]
async fn a_settable_attribute_still_lands_around_a_refused_name() {
    let sns = Sns::new();
    let arn = sns.topic("unsettable-control").await;
    let cases: &[(&str, &str, &str)] = &[
        ("a display name", "DisplayName", "first-display-name"),
        ("another display name", "DisplayName", "second-display-name"),
        ("a signature version", "SignatureVersion", "2"),
        ("a tracing mode", "TracingConfig", "Active"),
        ("a maximum message size", "MaximumMessageSize", "1024"),
    ];
    for (case, name, value) in cases {
        let refused = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &arn),
                    ("AttributeName", "FifoTopic"),
                    ("AttributeValue", "true"),
                ],
            )
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: the creation-only write must be refused, got {} / {}",
            refused.status, refused.body
        );
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &arn),
                    ("AttributeName", name),
                    ("AttributeValue", value),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: writing {name} must be accepted, got {} / {}",
            answer.status, answer.body
        );
        let reported = attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
        assert_eq!(
            reported.get(*name).map(String::as_str),
            Some(*value),
            "case {case:?}: {name} must read back as {value:?}, got {:?}",
            reported.get(*name)
        );
        assert!(
            TOPIC_ATTRIBUTE_NAMES.contains(name),
            "case {case:?}: {name} must be one of the names SNS defines for a topic"
        );
    }
}

/// A VALUE a settable attribute does not take keeps the ATTRIBUTE-framed form: the
/// sentence names the attribute at fault, so a client can tell it from the member-framed
/// refusal of a name this call does not write at all. The rows differ in the attribute
/// and in how its value is at fault (a closed value set, a numeric range, a document
/// that does not parse, a length).
#[tokio::test]
async fn a_value_fault_on_a_settable_attribute_stays_attribute_framed() {
    let sns = Sns::new();
    let arn = sns.topic("unsettable-value-fault").await;
    let long_display_name = "d".repeat(101);
    let cases: &[(&str, &str, &str)] = &[
        (
            "a signature version SNS does not publish",
            "SignatureVersion",
            "3",
        ),
        (
            "a sample rate above the range",
            "SQSSuccessFeedbackSampleRate",
            "101",
        ),
        (
            "a maximum message size below the bound",
            "MaximumMessageSize",
            "1023",
        ),
        ("a policy that is not a document", "Policy", "null"),
        (
            "a display name past the bound",
            "DisplayName",
            &long_display_name,
        ),
    ];
    for (case, name, value) in cases {
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &arn),
                    ("AttributeName", name),
                    ("AttributeValue", value),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "InvalidParameter",
            "case {case:?}: expected error code InvalidParameter, got {:?}",
            answer.code()
        );
        let message = answer.element("Message").unwrap_or_default();
        assert!(
            message.starts_with(&format!("Invalid parameter: {name}")),
            "case {case:?}: a value fault must name the attribute, got {message:?}"
        );
        assert_ne!(
            message, INVALID_ATTRIBUTE_NAME_REFUSAL,
            "case {case:?}: a value fault must not take the member-framed refusal"
        );
    }
}

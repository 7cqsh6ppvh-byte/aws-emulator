// SPDX-License-Identifier: CC0-1.0

//! How `SetTopicAttributes` refuses a write of an attribute SNS fixes when the topic is
//! MINTED — its kind — and what decides which of the two refusals that write takes.
//!
//! RULE under test:
//!
//! > A name outside the closed set `SetTopicAttributesInput$AttributeName` documents is
//! > refused `400 InvalidParameter`, and WHICH sentence it takes follows from whether the
//! > topic HAS an attribute of that name. A topic that reports the attribute has one, so the
//! > write is refused by naming that attribute and the change the service does not support —
//! > `Invalid parameter: <Name>: Modifying topic type is not supported` — whatever value the
//! > write asks for. A topic that reports none has no such attribute at all, which is the
//! > condition SNS refuses with the bare sentence naming the request MEMBER the name arrived
//! > in, exactly as it refuses a name it defines for nothing
//! > (`unsettable_topic_attribute_names.rs` is the suite for that one). Either way the topic
//! > keeps its kind and every attribute it held.
//!
//! A topic's kind is the one attribute of this class SNS defines: a FIFO topic reports
//! `FifoTopic`, and a standard topic reports none at all — absence is how SNS reports a topic
//! that is not ordered.
//!
//! The rows span what the rule generalises over: the KIND of topic the write lands on (a FIFO
//! topic, which has the attribute, and a standard one, which has none), the VALUE the refused
//! write asks for (the other kind, the kind the topic already is, and a value no flag takes),
//! and the spelling of the name (the defined one, beside names differing from it only in case
//! or in a letter, which SNS defines for nothing on either kind of topic).
//!
//! Every call goes over the wire through the router the emulator serves in production, so
//! nothing but persisted state carries information between calls.

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::{
    topic_type_not_modifiable_refusal, CREATE_ONLY_TOPIC_ATTRIBUTES,
    INVALID_ATTRIBUTE_NAME_REFUSAL,
};

use super::topics_subscriptions_publish::{attribute_map, Sns};

/// The values a refused write of the topic's kind asks for: the flag turned on, turned off,
/// and a value the flag's own domain does not hold — the refusal is about the attribute, so
/// none of them changes it.
const REFUSED_VALUES: &[(&str, &str)] = &[
    ("the kind turned on", "true"),
    ("the kind turned off", "false"),
    ("a value no flag takes", "perhaps"),
];

/// A write of an attribute SNS fixes at creation is refused `400 InvalidParameter` with the
/// sentence the TOPIC decides, whatever value it asks for — and the topic is exactly what it
/// was.
#[tokio::test]
async fn a_write_of_a_creation_only_attribute_is_refused_as_the_topic_decides() {
    let sns = Sns::new();
    // (the topic's name, whether a topic of that kind reports the attribute at all)
    let topics: &[(&str, bool)] = &[
        ("topic-kind-ordered.fifo", true),
        ("topic-kind-standard", false),
    ];
    for (topic_name, reports_it) in topics {
        let arn = sns.topic(topic_name).await;
        for name in CREATE_ONLY_TOPIC_ATTRIBUTES {
            for (value_case, value) in REFUSED_VALUES {
                let case = format!("{name} {value_case} on {topic_name}");
                let before =
                    attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
                assert_eq!(
                    before.contains_key(*name),
                    *reports_it,
                    "case {case:?}: expected the topic to report {name} == {reports_it}, got \
                     {before:?}"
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
                // A topic that HAS the attribute is told it cannot move; one that has none is
                // told the call does not write that name at all.
                let expected = if *reports_it {
                    topic_type_not_modifiable_refusal(name)
                } else {
                    INVALID_ATTRIBUTE_NAME_REFUSAL.to_string()
                };
                assert_eq!(
                    answer.element("Message").as_deref(),
                    Some(expected.as_str()),
                    "case {case:?}: expected the refusal {expected:?}, got {:?}",
                    answer.element("Message")
                );
                let after =
                    attribute_map(&sns.call("GetTopicAttributes", &[("TopicArn", &arn)]).await);
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused write must leave the attributes unchanged, got \
                     {after:?}"
                );
            }
        }
    }
}

/// The refused write leaves the topic's STORED kind alone, so the topic a later caller
/// reaches is the kind it was created as — asserted for both kinds, each through its own
/// persisted record.
#[tokio::test]
async fn a_refused_write_of_the_kind_leaves_the_stored_topic_as_it_was() {
    let sns = Sns::new();
    // (the topic's name, whether the topic it names is a FIFO one)
    let rows: &[(&str, bool)] = &[
        ("kind-kept-standard", false),
        ("kind-kept-ordered.fifo", true),
    ];
    for (topic_name, is_fifo) in rows {
        let arn = sns.topic(topic_name).await;
        // The write asks for the OTHER kind, which is the change a caller would make.
        let asked = if *is_fifo { "false" } else { "true" };
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &arn),
                    ("AttributeName", "FifoTopic"),
                    ("AttributeValue", asked),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 400,
            "case {topic_name:?}: the write of the kind must be refused, got {} / {}",
            answer.status, answer.body
        );
        let stored = sns.state();
        let stored = stored.lock();
        let topic = stored
            .topics
            .get(&arn)
            .unwrap_or_else(|| panic!("case {topic_name:?}: the topic must be stored"));
        assert_eq!(
            topic.is_fifo, *is_fifo,
            "case {topic_name:?}: a refused write must leave the topic's kind at {is_fifo}, got \
             {}",
            topic.is_fifo
        );
    }
}

/// A name that differs from a creation-only attribute only in case or in a letter is a name
/// SNS defines for nothing, so it keeps the member-framed refusal on EITHER kind of topic:
/// the attribute-framed sentence belongs to the attribute itself, not to anything that looks
/// like it.
#[tokio::test]
async fn a_name_that_merely_resembles_the_kind_keeps_the_member_framed_refusal() {
    let sns = Sns::new();
    for topic_name in ["kind-lookalike", "kind-lookalike-ordered.fifo"] {
        let arn = sns.topic(topic_name).await;
        for name in ["fifotopic", "FIFOTOPIC", "FifoTopics"] {
            let case = format!("{name} on {topic_name}");
            let answer = sns
                .call(
                    "SetTopicAttributes",
                    &[
                        ("TopicArn", &arn),
                        ("AttributeName", name),
                        ("AttributeValue", "true"),
                    ],
                )
                .await;
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} / {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.element("Message").as_deref(),
                Some(INVALID_ATTRIBUTE_NAME_REFUSAL),
                "case {case:?}: expected the member-framed refusal \
                 {INVALID_ATTRIBUTE_NAME_REFUSAL:?}, got {:?}",
                answer.element("Message")
            );
        }
    }
}

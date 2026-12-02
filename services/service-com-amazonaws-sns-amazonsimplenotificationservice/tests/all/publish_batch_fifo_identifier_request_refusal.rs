// SPDX-License-Identifier: CC0-1.0

//! That `PublishBatch` refuses the WHOLE REQUEST — as a modelled call-level error on the
//! awsQuery wire — when an entry does not carry a FIFO ordering identifier the target topic
//! requires, driven end to end through the router the emulator serves in production.
//!
//! RULE under test: a FIFO topic accepts a publish ON the order and the deduplication
//! identity of each message — "You must associate a non-empty `MessageGroupId` with a
//! message. If you do not provide a `MessageGroupId`, the action fails"
//! (`PublishBatchRequestEntry$MessageGroupId` doc) and "If you create a FIFO topic and this
//! attribute is false, you must specify a value for the `MessageDeduplicationId` parameter"
//! (`GetTopicAttributesResponse$Attributes` doc) — so a batch holding an entry that leaves
//! the topic without one of them is a defect of the REQUEST and not an outcome of one
//! message: the call is answered with the error envelope `InvalidParameterException` carries
//! (HTTP 400, `Sender` fault, awsQuery code `InvalidParameter`) and the sentence a single
//! `Publish` of that entry answers, no `PublishBatchResponse` is serialized at all, and no
//! entry of the batch — not even a well-formed sibling — is published or delivered.
//!
//! The rows differ along what the rule generalises over: WHICH identifier the entry leaves
//! the topic without (the group id, the deduplication id), HOW it does so (absent, or
//! present and empty, which is no identifier either), WHICH topic configuration requires it
//! (the documented default, the default written out, a content-based topic, a topic
//! deduplicating per message group), WHERE the offending entry sits (alone, first, in the
//! middle, last) and HOW MANY entries the batch carries (one up to the ten the operation
//! takes).
//!
//! Beside the refusals, the repair: the very same batch, published once the topic derives the
//! identifier it was missing or once every entry names it, is accepted whole and reaches the
//! subscription. That is what makes each refusal above the missing identifier and not the
//! batch itself.
//!
//! The sentences are written out here rather than taken from the serving crate, so a change
//! of WORDING is a failure of this suite and not something it follows.

use super::topics_subscriptions_publish::{Answer, Sns};

/// The awsQuery code `InvalidParameterException` is stated under
/// (`awsQueryError: {code: InvalidParameter, httpResponseCode: 400}`).
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The sentence SNS refuses a publish to a FIFO topic carrying no `MessageGroupId` with:
/// fixed text for this class, naming no topic, entry or request value.
const GROUP_ID_REQUIRED: &str =
    "Invalid parameter: The MessageGroupId parameter is required for FIFO topics";

/// The sentence SNS refuses a publish that leaves a FIFO topic with no deduplication token
/// with: it states the caller's two ways out and is fixed text for this class.
const DEDUPLICATION_TOKEN_REQUIRED: &str =
    "Invalid parameter: The topic should either have ContentBasedDeduplication enabled or \
     MessageDeduplicationId provided explicitly";

/// The sentence an ordering id that is not of the form its member publishes earns: "The
/// length of MessageGroupId is 128 characters" and it "can contain alphanumeric characters
/// (a-z, A-Z, 0-9) and punctuation" (`PublishBatchRequestEntry$MessageGroupId` doc), so a
/// value of no characters at all is refused for its FORM. Its one variable part is which of
/// the two members carried it.
fn ordering_id_form_refusal(member: &str) -> String {
    format!(
        "Invalid parameter: The {member} parameter can only include alphanumeric and \
         punctuation characters. 1 to 128 in length"
    )
}

/// One entry of a batch as a caller supplies it. A `None` identifier is a member the request
/// does not carry at all; `Some("")` is the member carried with no value.
#[derive(Debug, Clone)]
struct Entry {
    id: String,
    body: String,
    group_id: Option<String>,
    deduplication_id: Option<String>,
}

impl Entry {
    /// An entry naming both ordering identifiers, which every FIFO topic takes.
    fn sound(id: &str, body: &str) -> Self {
        Self {
            id: id.to_string(),
            body: body.to_string(),
            group_id: Some(format!("group-{id}")),
            deduplication_id: Some(format!("token-{id}")),
        }
    }

    /// The same entry with its `MessageGroupId` as given (`None` removes the member).
    fn group(mut self, group_id: Option<&str>) -> Self {
        self.group_id = group_id.map(str::to_string);
        self
    }

    /// The same entry with its `MessageDeduplicationId` as given (`None` removes it).
    fn deduplication(mut self, deduplication_id: Option<&str>) -> Self {
        self.deduplication_id = deduplication_id.map(str::to_string);
        self
    }

    /// The members as entry `at` (zero-based) of a `PublishBatch` spells them.
    fn spelled(&self, at: usize, params: &mut Vec<(String, String)>) {
        let prefix = format!("PublishBatchRequestEntries.member.{}", at + 1);
        params.push((format!("{prefix}.Id"), self.id.clone()));
        params.push((format!("{prefix}.Message"), self.body.clone()));
        if let Some(group_id) = &self.group_id {
            params.push((format!("{prefix}.MessageGroupId"), group_id.clone()));
        }
        if let Some(deduplication_id) = &self.deduplication_id {
            params.push((
                format!("{prefix}.MessageDeduplicationId"),
                deduplication_id.clone(),
            ));
        }
    }
}

/// The owned parameters as the wire harness takes them.
fn borrowed(params: &[(String, String)]) -> Vec<(&str, &str)> {
    params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Publish `entries` as one batch to `topic`.
async fn publish_batch(sns: &Sns, topic: &str, entries: &[Entry]) -> Answer {
    let mut params = vec![("TopicArn".to_string(), topic.to_string())];
    for (at, entry) in entries.iter().enumerate() {
        entry.spelled(at, &mut params);
    }
    sns.call("PublishBatch", &borrowed(&params)).await
}

/// A FIFO topic created with `attributes` beside the FIFO flag the kind requires, with its
/// ARN and the ARN of one confirmed SQS subscription, so what a call published is readable.
async fn fifo_topic(
    sns: &Sns,
    name: &str,
    attributes: &[(&str, &str)],
) -> (String, String) {
    let topic_name = format!("{name}.fifo");
    let mut params: Vec<(String, String)> = vec![
        ("Name".to_string(), topic_name.clone()),
        ("Attributes.entry.1.key".to_string(), "FifoTopic".to_string()),
        ("Attributes.entry.1.value".to_string(), "true".to_string()),
    ];
    for (at, (key, value)) in attributes.iter().enumerate() {
        params.push((
            format!("Attributes.entry.{}.key", at + 2),
            (*key).to_string(),
        ));
        params.push((
            format!("Attributes.entry.{}.value", at + 2),
            (*value).to_string(),
        ));
    }
    let answer = sns.call("CreateTopic", &borrowed(&params)).await;
    assert_eq!(
        answer.status, 200,
        "CreateTopic {topic_name}: expected 200, got {} / {}",
        answer.status, answer.body
    );
    let topic = answer
        .element("TopicArn")
        .unwrap_or_else(|| panic!("CreateTopic {topic_name}: no TopicArn in {}", answer.body));

    let endpoint = format!("arn:aws:sqs:us-east-1:000000000000:{name}-q.fifo");
    let answer = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", topic.as_str()),
                ("Protocol", "sqs"),
                ("Endpoint", endpoint.as_str()),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "Subscribe {endpoint}: expected 200, got {} / {}",
        answer.status, answer.body
    );
    let subscription = answer
        .element("SubscriptionArn")
        .unwrap_or_else(|| panic!("Subscribe {endpoint}: no SubscriptionArn in {}", answer.body));
    (topic, subscription)
}

/// The bodies of the notifications `subscription` holds, in the order they were delivered.
fn delivered(sns: &Sns, subscription: &str) -> Vec<String> {
    let stored = sns.state();
    let stored = stored.lock();
    stored
        .delivered
        .get(subscription)
        .map(|held| held.iter().map(|message| message.message.to_string()).collect())
        .unwrap_or_default()
}

/// Assert `answer` is the request-level refusal this rule earns: the status, the fault, the
/// code, the sentence, and a body that is the error envelope rather than a batch result.
fn assert_request_refused(case: &str, answer: &Answer, sentence: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected the request refused with 400, got {} / {}",
        answer.status, answer.body
    );
    assert!(
        answer.body.contains("<ErrorResponse"),
        "case {case:?}: expected the modelled error envelope, got {}",
        answer.body
    );
    assert_eq!(
        answer.element("Type").unwrap_or_default(),
        "Sender",
        "case {case:?}: a parameter the caller sent is the caller's fault, got {}",
        answer.body
    );
    assert_eq!(
        answer.code(),
        INVALID_PARAMETER,
        "case {case:?}: expected the {INVALID_PARAMETER} code, got {}",
        answer.body
    );
    assert_eq!(
        answer.element("Message").as_deref(),
        Some(sentence),
        "case {case:?}: expected the sentence {sentence:?}, got {}",
        answer.body
    );
    // A refused request has no per-entry vocabulary at all: no response shape, neither of
    // its lists, and no message id for any entry.
    for absent in [
        "<PublishBatchResponse",
        "<Successful>",
        "<Failed>",
        "<MessageId>",
        "<SequenceNumber>",
    ] {
        assert!(
            !answer.body.contains(absent),
            "case {case:?}: a refused request reports no {absent:?}, got {}",
            answer.body
        );
    }
}

/// One row of the refusal table.
struct Row {
    case: &'static str,
    /// The attributes the topic is created with beside `FifoTopic`.
    attributes: &'static [(&'static str, &'static str)],
    entries: Vec<Entry>,
    sentence: String,
}

/// The rows: every way an entry can leave a FIFO topic without an ordering identifier it
/// requires, over the batch sizes, entry positions and topic configurations the rule spans.
fn rows() -> Vec<Row> {
    // The ten entries the operation takes at most, the ninth of which names no group id: the
    // batch's largest shape, with the fault neither first nor last.
    let mut full_batch: Vec<Entry> = (0..10)
        .map(|at| Entry::sound(&format!("e{at}"), &format!("body {at}")))
        .collect();
    let ungrouped = full_batch[8].clone().group(None);
    full_batch[8] = ungrouped;

    vec![
        Row {
            case: "the only entry names no group id",
            attributes: &[],
            entries: vec![Entry::sound("only", "a body").group(None)],
            sentence: GROUP_ID_REQUIRED.to_string(),
        },
        Row {
            case: "the first of two entries names no group id",
            attributes: &[],
            entries: vec![
                Entry::sound("first", "first body").group(None),
                Entry::sound("second", "second body"),
            ],
            sentence: GROUP_ID_REQUIRED.to_string(),
        },
        Row {
            case: "the last of three entries names no group id",
            attributes: &[("ContentBasedDeduplication", "true")],
            entries: vec![
                Entry::sound("first", "first body"),
                Entry::sound("second", "second body"),
                Entry::sound("third", "third body").group(None),
            ],
            sentence: GROUP_ID_REQUIRED.to_string(),
        },
        Row {
            case: "the ninth of ten entries names no group id",
            attributes: &[],
            entries: full_batch,
            sentence: GROUP_ID_REQUIRED.to_string(),
        },
        Row {
            case: "an entry carries the group id with no value",
            attributes: &[],
            entries: vec![
                Entry::sound("first", "first body"),
                Entry::sound("blank", "another body").group(Some("")),
            ],
            sentence: ordering_id_form_refusal("MessageGroupId"),
        },
        Row {
            case: "the only entry names no deduplication id",
            attributes: &[],
            entries: vec![Entry::sound("only", "a body").deduplication(None)],
            sentence: DEDUPLICATION_TOKEN_REQUIRED.to_string(),
        },
        Row {
            case: "the middle of three entries names no deduplication id",
            attributes: &[("ContentBasedDeduplication", "false")],
            entries: vec![
                Entry::sound("first", "first body"),
                Entry::sound("middle", "middle body").deduplication(None),
                Entry::sound("last", "last body"),
            ],
            sentence: DEDUPLICATION_TOKEN_REQUIRED.to_string(),
        },
        Row {
            case: "the last entry names no deduplication id on a topic deduplicating per \
                   message group",
            attributes: &[("FifoThroughputScope", "MessageGroup")],
            entries: vec![
                Entry::sound("first", "first body"),
                Entry::sound("last", "last body").deduplication(None),
            ],
            sentence: DEDUPLICATION_TOKEN_REQUIRED.to_string(),
        },
        Row {
            case: "an entry carries the deduplication id with no value",
            attributes: &[],
            entries: vec![Entry::sound("blank", "a body").deduplication(Some(""))],
            sentence: ordering_id_form_refusal("MessageDeduplicationId"),
        },
        Row {
            case: "an entry names neither identifier",
            attributes: &[],
            entries: vec![
                Entry::sound("first", "first body"),
                Entry::sound("bare", "another body")
                    .group(None)
                    .deduplication(None),
            ],
            // The group id is the first thing the topic needs, so it is the one named.
            sentence: GROUP_ID_REQUIRED.to_string(),
        },
    ]
}

#[tokio::test]
async fn a_fifo_entry_without_its_ordering_identifier_refuses_the_whole_request() {
    let sns = Sns::new();

    for (index, row) in rows().into_iter().enumerate() {
        let (topic, subscription) =
            fifo_topic(&sns, &format!("batch-identifier-{index:02}"), row.attributes).await;

        let answer = publish_batch(&sns, &topic, &row.entries).await;
        assert_request_refused(row.case, &answer, &row.sentence);
        assert!(
            delivered(&sns, &subscription).is_empty(),
            "case {:?}: a refused request delivers nothing, not even a well-formed sibling, \
             got {:?}",
            row.case,
            delivered(&sns, &subscription)
        );

        // The control: the same batch with every entry naming both identifiers is published
        // whole to the same topic, so the refusal above is the missing identifier and not the
        // batch, the topic or its configuration.
        let repaired: Vec<Entry> = row
            .entries
            .iter()
            .enumerate()
            .map(|(at, entry)| Entry::sound(&format!("ok{at}"), &entry.body))
            .collect();
        let answer = publish_batch(&sns, &topic, &repaired).await;
        assert_eq!(
            answer.status, 200,
            "case {:?} repaired: expected the batch published, got {} / {}",
            row.case, answer.status, answer.body
        );
        let bodies: Vec<String> = repaired.iter().map(|entry| entry.body.clone()).collect();
        assert_eq!(
            delivered(&sns, &subscription),
            bodies,
            "case {:?} repaired: expected every entry delivered in request order",
            row.case
        );
    }
}

#[tokio::test]
async fn enabling_content_based_deduplication_publishes_the_batch_it_refused() {
    let sns = Sns::new();
    let case = "a batch of entries carrying no deduplication id";
    let (topic, subscription) = fifo_topic(&sns, "batch-identifier-derived", &[]).await;

    // Three entries naming their group and leaving the token to the topic, which derives
    // none while the attribute is at its documented default.
    let entries: Vec<Entry> = ["first body", "second body", "third body"]
        .iter()
        .enumerate()
        .map(|(at, body)| Entry::sound(&format!("e{at}"), body).deduplication(None))
        .collect();

    let answer = publish_batch(&sns, &topic, &entries).await;
    assert_request_refused(case, &answer, DEDUPLICATION_TOKEN_REQUIRED);
    assert!(
        delivered(&sns, &subscription).is_empty(),
        "case {case:?}: the refused batch must have published nothing, got {:?}",
        delivered(&sns, &subscription)
    );

    // The caller's other way out of the same sentence: let the topic derive the token.
    let answer = sns
        .call(
            "SetTopicAttributes",
            &[
                ("TopicArn", topic.as_str()),
                ("AttributeName", "ContentBasedDeduplication"),
                ("AttributeValue", "true"),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: enabling the attribute must be accepted, got {} / {}",
        answer.status, answer.body
    );

    let answer = publish_batch(&sns, &topic, &entries).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the same batch must be published once the topic derives the token, \
         got {} / {}",
        answer.status, answer.body
    );
    assert_eq!(
        delivered(&sns, &subscription),
        vec![
            "first body".to_string(),
            "second body".to_string(),
            "third body".to_string()
        ],
        "case {case:?}: every entry of the accepted batch must be delivered in request order"
    );
    // Each accepted entry was deduplicated by a token the topic DERIVED from the body — the
    // SHA-256 digest — and not by anything the request named.
    let stored = sns.state();
    let stored = stored.lock();
    let tokens: Vec<Option<String>> = stored
        .delivered
        .get(&subscription)
        .map(|held| {
            held.iter()
                .map(|message| message.message_deduplication_id.clone())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        tokens.len() == entries.len()
            && tokens.iter().all(|token| {
                token
                    .as_ref()
                    .is_some_and(|token| token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()))
            }),
        "case {case:?}: expected a derived digest per entry, got {tokens:?}"
    );
}

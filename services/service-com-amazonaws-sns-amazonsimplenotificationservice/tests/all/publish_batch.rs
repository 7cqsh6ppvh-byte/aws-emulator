// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `PublishBatch`, driven over the wire: every call below is an
//! awsQuery HTTP request dispatched through the router the emulator serves in
//! production, so nothing but persisted state carries information between calls.
//!
//! The rule under test: `PublishBatch` publishes each entry of the batch to the topic
//! its `TopicArn` names, in request order, reporting EVERY entry's own result
//! individually — a `Successful` member carrying that entry's `Id`, a freshly minted
//! `MessageId` and (for a FIFO topic only) an increasing `SequenceNumber`, or a `Failed`
//! member carrying that entry's `Id` and the refusal its own MESSAGE earns — and VALIDATING
//! before it publishes anything both the batch-level conditions the model names
//! (no entries, `EmptyBatchRequestException`; more than ten,
//! `TooManyEntriesInBatchRequestException`; an `Id` outside its documented form,
//! `InvalidBatchEntryIdException`; two entries sharing an `Id`,
//! `BatchEntryIdsNotDistinctException`; a combined size over the topic's ceiling,
//! `BatchRequestTooLongException`; a topic that is not stored, `NotFoundException`) and the
//! parameters of the CALL — the message attributes of every entry, and the ordering
//! parameters a FIFO topic sequences and deduplicates by — which refuse the whole request
//! under the error and in the sentence a single `Publish` of that entry answers, leaving the
//! batch published nowhere.
//!
//! The rows differ in entry count, body size and form, which members an entry carries,
//! topic type and which entry of one batch is unacceptable — what the rule generalises
//! over. The recorded `PublishBatch` call is one row of the first table.

use std::collections::{HashMap, HashSet};

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::{
    ordering_id_refusal, CONTENT_BASED_DEDUPLICATION_OR_DEDUPLICATION_ID_REFUSAL,
    DEDUPLICATION_ID_WRONG_TOPIC_TYPE_REFUSAL, EMPTY_MESSAGE_REFUSAL, INVALID_SUBJECT_REFUSAL,
    JSON_MESSAGE_PARSE_REFUSAL, MESSAGE_GROUP_ID_REQUIRED_REFUSAL, NO_DEFAULT_ENTRY_REFUSAL,
};

use super::topics_subscriptions_publish::{xml_unescape, Answer, Sns};

/// One entry of a batch request, as a caller supplies it.
///
/// `pub(crate)` so a sibling suite of this target spells a batch entry the same way rather
/// than building a second serialiser (`publish_batch_fault_levels.rs`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Entry {
    id: String,
    message: String,
    subject: Option<String>,
    structure: Option<String>,
    group_id: Option<String>,
    deduplication_id: Option<String>,
    /// `(name, data type, string value)` of the single message attribute the entry carries.
    attribute: Option<(String, String, String)>,
}

impl Entry {
    /// The plainest entry: an id and a body.
    pub(crate) fn new(id: &str, message: &str) -> Self {
        Self {
            id: id.to_string(),
            message: message.to_string(),
            ..Self::default()
        }
    }

    /// The `Id` this entry is reported under.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The body this entry publishes.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn subject(mut self, subject: &str) -> Self {
        self.subject = Some(subject.to_string());
        self
    }

    pub(crate) fn structure(mut self, structure: &str) -> Self {
        self.structure = Some(structure.to_string());
        self
    }

    pub(crate) fn group(mut self, group_id: &str) -> Self {
        self.group_id = Some(group_id.to_string());
        self
    }

    pub(crate) fn deduplication(mut self, deduplication_id: &str) -> Self {
        self.deduplication_id = Some(deduplication_id.to_string());
        self
    }

    /// The one message attribute this entry carries.
    pub(crate) fn attribute(mut self, name: &str, data_type: &str, value: &str) -> Self {
        self.attribute = Some((
            name.to_string(),
            data_type.to_string(),
            value.to_string(),
        ));
        self
    }

    /// The members of this entry's MESSAGE, each under the name `PublishInput` spells it
    /// by: the members a batch entry has in common with a single publish.
    ///
    /// One definition of them, used both to spell the entry inside a batch
    /// ([`batch_params`]) and to drive the SAME message through single-entry `Publish`, so
    /// a suite comparing the two operations cannot spell one of them differently
    /// (`publish_batch_message_fault_is_the_entrys_own.rs`).
    pub(crate) fn message_members(&self) -> Vec<(String, String)> {
        let mut members = vec![("Message".to_string(), self.message.clone())];
        for (member, value) in [
            ("Subject", self.subject.as_ref()),
            ("MessageStructure", self.structure.as_ref()),
            ("MessageGroupId", self.group_id.as_ref()),
            ("MessageDeduplicationId", self.deduplication_id.as_ref()),
        ] {
            if let Some(value) = value {
                members.push((member.to_string(), value.clone()));
            }
        }
        members
    }
}

/// The awsQuery form of a batch: one numbered `member` per entry
/// (`PublishBatchRequestEntries.member.<n>.<Member>`).
///
/// `pub(crate)` so a sibling suite of this target that drives a batch through ANOTHER
/// harness — the one with SQS mounted beside SNS, where a delivery is observed on the
/// queue — spells the request the same way rather than building a second serialiser
/// (`publish_batch_message_fault_is_the_entrys_own.rs`).
pub(crate) fn batch_params(topic: &str, entries: &[Entry]) -> Vec<(String, String)> {
    let mut params = vec![("TopicArn".to_string(), topic.to_string())];
    for (index, entry) in entries.iter().enumerate() {
        let prefix = format!("PublishBatchRequestEntries.member.{}", index + 1);
        params.push((format!("{prefix}.Id"), entry.id.clone()));
        for (member, value) in entry.message_members() {
            params.push((format!("{prefix}.{member}"), value));
        }
        if let Some((name, data_type, value)) = &entry.attribute {
            params.push((
                format!("{prefix}.MessageAttributes.entry.1.Name"),
                name.clone(),
            ));
            params.push((
                format!("{prefix}.MessageAttributes.entry.1.Value.DataType"),
                data_type.clone(),
            ));
            params.push((
                format!("{prefix}.MessageAttributes.entry.1.Value.StringValue"),
                value.clone(),
            ));
        }
    }
    params
}

/// Call `PublishBatch` with `entries` against `topic`.
///
/// `pub(crate)` for the same reason [`Entry`] is.
pub(crate) async fn publish_batch(sns: &Sns, topic: &str, entries: &[Entry]) -> Answer {
    let owned = batch_params(topic, entries);
    let borrowed: Vec<(&str, &str)> = owned
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    sns.call("PublishBatch", &borrowed).await
}

/// The members of one result list of the response (`Successful` or `Failed`), in
/// document order, each as its leaf elements.
///
/// [`Answer::elements`] cannot be used here: both lists carry an `Id`, so the two have
/// to be read list by list. `pub(crate)` so a sibling suite of this target reads the two
/// lists the same way rather than building a second reader
/// (`publish_batch_fault_levels.rs`).
pub(crate) fn result_entries(answer: &Answer, list: &str) -> Vec<HashMap<String, String>> {
    let open = format!("<{list}>");
    let close = format!("</{list}>");
    let Some(start) = answer.body.find(&open) else {
        return Vec::new();
    };
    let rest = &answer.body[start + open.len()..];
    let Some(end) = rest.find(&close) else {
        return Vec::new();
    };
    rest[..end]
        .split("<member")
        .skip(1)
        .map(|member| {
            // Drop the rest of the opening tag: the first member of a list carries the
            // envelope's `xmlns` attribute.
            let member = member
                .split_once('>')
                .map_or("", |(_attributes, after)| after);
            let member = member.split("</member>").next().unwrap_or_default();
            let mut fields = HashMap::new();
            let mut rest = member;
            while let Some(opened) = rest.find('<') {
                rest = &rest[opened + 1..];
                let Some(name_end) = rest.find('>') else { break };
                let name = rest[..name_end].to_string();
                rest = &rest[name_end + 1..];
                let closing = format!("</{name}>");
                let Some(value_end) = rest.find(&closing) else {
                    break;
                };
                fields.insert(name, xml_unescape(&rest[..value_end]));
                rest = &rest[value_end + closing.len()..];
            }
            fields
        })
        .collect()
}

/// The `Id` of every member of one result list, in document order.
pub(crate) fn ids(answer: &Answer, list: &str) -> Vec<String> {
    result_entries(answer, list)
        .into_iter()
        .map(|fields| fields.get("Id").cloned().unwrap_or_default())
        .collect()
}

/// Every entry of a batch is published to each confirmed subscription of the topic and
/// reported, in request order, with an id of its own — whatever the batch's shape.
#[tokio::test]
async fn publish_batch_publishes_every_entry_to_each_confirmed_subscription() {
    let sns = Sns::new();
    let topic = sns.topic("batch-fanout-topic").await;
    let mut confirmed = Vec::new();
    for endpoint in [
        "arn:aws:sqs:us-east-1:000000000000:batch-q",
        "arn:aws:lambda:us-east-1:000000000000:function:batch-fn",
    ] {
        let protocol = if endpoint.contains(":sqs:") {
            "sqs"
        } else {
            "lambda"
        };
        confirmed.push(
            sns.call(
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", protocol),
                    ("Endpoint", endpoint),
                ],
            )
            .await
            .element("SubscriptionArn")
            .expect("a subscription ARN"),
        );
    }
    // An endpoint that has to confirm first: it receives nothing.
    let pending = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "email"),
                ("Endpoint", "ops@example.test"),
                ("ReturnSubscriptionArn", "true"),
            ],
        )
        .await
        .element("SubscriptionArn")
        .expect("a subscription ARN");

    let ten: Vec<Entry> = (1..=10)
        .map(|n| Entry::new(&format!("e{n}"), &format!("body {n}")))
        .collect();
    let large = "x".repeat(100_000);
    let cases: Vec<(&str, Vec<Entry>)> = vec![
        ("one entry", vec![Entry::new("only", "hello")]),
        (
            "two entries, one of them with a subject",
            vec![
                Entry::new("a", "first"),
                Entry::new("b", "second").subject("hi there"),
            ],
        ),
        ("the ten entry maximum", ten),
        (
            "a json structured entry beside a plain one",
            vec![
                Entry::new("plain", "plain body"),
                Entry::new("json", r#"{"default":"d","http":"h"}"#).structure("json"),
            ],
        ),
        (
            "a group id, which a standard topic forwards rather than refuses",
            vec![Entry::new("grouped", "grouped body").group("g1")],
        ),
        (
            "a large body",
            vec![Entry::new("big", &large), Entry::new("small", "s")],
        ),
    ];

    let mut published = 0usize;
    let mut message_ids: HashSet<String> = HashSet::new();
    for (case, entries) in &cases {
        let answer = publish_batch(&sns, &topic, entries).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} / {}",
            answer.status, answer.body
        );
        let successful = result_entries(&answer, "Successful");
        assert_eq!(
            successful.len(),
            entries.len(),
            "case {case:?}: every entry must be reported successful, got {}",
            answer.body
        );
        assert!(
            ids(&answer, "Failed").is_empty(),
            "case {case:?}: no entry must fail, got {}",
            answer.body
        );
        assert_eq!(
            ids(&answer, "Successful"),
            entries
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>(),
            "case {case:?}: the results must come back in request order, got {}",
            answer.body
        );
        for (entry, fields) in entries.iter().zip(&successful) {
            let message_id = fields.get("MessageId").cloned().unwrap_or_default();
            assert!(
                !message_id.is_empty(),
                "case {case:?}: entry {:?} must carry a MessageId, got {fields:?}",
                entry.id
            );
            assert!(
                message_ids.insert(message_id.clone()),
                "case {case:?}: entry {:?} must carry a fresh MessageId, got {message_id:?}",
                entry.id
            );
            // "This parameter applies only to FIFO (first-in-first-out) topics"
            // (`PublishBatchResultEntry$SequenceNumber` doc).
            assert_eq!(
                fields.get("SequenceNumber"),
                None,
                "case {case:?}: entry {:?} on a standard topic must carry no \
                 SequenceNumber, got {fields:?}",
                entry.id
            );
        }
        published += entries.len();
    }

    let stored = sns.state();
    let stored = stored.lock();
    for subscription in &confirmed {
        let delivered = stored
            .delivered
            .get(subscription)
            .map(Vec::as_slice)
            .unwrap_or_default();
        assert_eq!(
            delivered.len(),
            published,
            "case {subscription:?}: expected every batched message to be delivered, got {}",
            delivered.len()
        );
        assert_eq!(
            delivered
                .iter()
                .map(|message| message.message_id.clone())
                .collect::<HashSet<_>>(),
            message_ids,
            "case {subscription:?}: the delivered message ids must be the reported ones"
        );
        assert!(
            delivered
                .iter()
                .any(|message| message.subject.as_deref() == Some("hi there")),
            "case {subscription:?}: a delivered message must keep its subject"
        );
        assert!(
            delivered
                .iter()
                .any(|message| message.message.len() == large.len()),
            "case {subscription:?}: a delivered message must keep its whole body"
        );
        assert!(
            delivered
                .iter()
                .any(|message| message.message_group_id.as_deref() == Some("g1")),
            "case {subscription:?}: a delivered message must keep its group id"
        );
    }
    assert!(
        !stored.delivered.contains_key(&pending),
        "an unconfirmed subscription must receive nothing, got {:?}",
        stored.delivered.get(&pending)
    );
}

/// The batch-level refusals: each one is about the batch as a whole, so it answers an
/// error rather than a per-entry result, and publishes nothing at all.
#[tokio::test]
async fn publish_batch_refuses_the_batch_level_failures_the_model_names() {
    let sns = Sns::new();
    let topic = sns.topic("batch-refusal-topic").await;
    let subscription = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", "arn:aws:sqs:us-east-1:000000000000:refusal-q"),
            ],
        )
        .await
        .element("SubscriptionArn")
        .expect("a subscription ARN");

    let eleven: Vec<Entry> = (1..=11)
        .map(|n| Entry::new(&format!("e{n}"), "body"))
        .collect();
    // The topic's ceiling is the documented 256 KiB default, so two bodies of 200 KB
    // are each publishable alone and too long together.
    let half_a_batch = "y".repeat(200_000);
    let id_at_bound = "i".repeat(80);
    let id_past_bound = "i".repeat(81);
    // (case, topic, entries, status, awsQuery code)
    let cases: Vec<(&str, String, Vec<Entry>, u16, &str)> = vec![
        // The awsQuery form has no spelling for a list that is PRESENT and empty: a
        // batch with no entries carries no `PublishBatchRequestEntries.member.*`
        // parameter at all, so the boundary validator refuses the absent required
        // member before the handler's `EmptyBatchRequestException` can apply. The
        // member is not the one that addresses the topic, so the refusal is the
        // validation layer's own, under its `ValidationError` code. Either way the
        // batch is refused with 400 and publishes nothing.
        ("no entries at all", topic.clone(), Vec::new(), 400, "ValidationError"),
        (
            "one past the ten entry maximum",
            topic.clone(),
            eleven,
            400,
            "TooManyEntriesInBatchRequest",
        ),
        (
            "two entries sharing an id",
            topic.clone(),
            vec![Entry::new("same", "a"), Entry::new("same", "b")],
            400,
            "BatchEntryIdsNotDistinct",
        ),
        (
            "an id one past the 80 character bound",
            topic.clone(),
            vec![Entry::new(&id_past_bound, "a")],
            400,
            "InvalidBatchEntryId",
        ),
        (
            "an id carrying punctuation the form excludes",
            topic.clone(),
            vec![Entry::new("not!allowed", "a")],
            400,
            "InvalidBatchEntryId",
        ),
        (
            "an empty id",
            topic.clone(),
            vec![Entry::new("", "a")],
            400,
            "InvalidBatchEntryId",
        ),
        (
            "a combined size over the topic's ceiling",
            topic.clone(),
            vec![
                Entry::new("first-half", &half_a_batch),
                Entry::new("second-half", &half_a_batch),
            ],
            400,
            "BatchRequestTooLong",
        ),
        (
            "a topic that is not stored",
            "arn:aws:sns:us-east-1:000000000000:absent-topic".to_string(),
            vec![Entry::new("a", "body")],
            404,
            "NotFound",
        ),
        (
            "a TopicArn that is not an ARN",
            "batch-refusal-topic".to_string(),
            vec![Entry::new("a", "body")],
            400,
            "InvalidParameter",
        ),
    ];

    for (case, topic_arn, entries, status, code) in &cases {
        let answer = publish_batch(&sns, topic_arn, entries).await;
        assert_eq!(
            answer.status, *status,
            "case {case:?}: expected {status}, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            &answer.code(),
            code,
            "case {case:?}: expected the {code} code, got {}",
            answer.body
        );
    }

    // The two id forms the rule accepts, on either published bound of its length.
    for (case, id) in [("an id of one character", "i"), ("an id at the 80 character bound", id_at_bound.as_str())] {
        let answer = publish_batch(&sns, &topic, &[Entry::new(id, "body")]).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            ids(&answer, "Successful"),
            vec![id.to_string()],
            "case {case:?}: the entry must be reported under its own id, got {}",
            answer.body
        );
    }

    let stored = sns.state();
    let stored = stored.lock();
    let delivered = stored
        .delivered
        .get(&subscription)
        .map(Vec::as_slice)
        .unwrap_or_default();
    assert_eq!(
        delivered.len(),
        2,
        "only the two accepted batches must have been delivered, got {}",
        delivered.len()
    );
}

/// An entry whose own MESSAGE SNS will not publish is reported in `Failed` under that
/// entry's id — with the code and the sentence a single `Publish` of it answers, and
/// `SenderFault` — while every well-formed sibling of the batch is published and delivered.
#[tokio::test]
async fn publish_batch_fails_the_entry_whose_message_it_cannot_publish_and_delivers_its_siblings()
{
    let sns = Sns::new();
    let topic = sns.topic("batch-mixed-topic").await;
    let subscription = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", "arn:aws:sqs:us-east-1:000000000000:mixed-q"),
            ],
        )
        .await
        .element("SubscriptionArn")
        .expect("a subscription ARN");

    let long_subject = "s".repeat(101);
    let long_ordering_id = "d".repeat(129);
    let ordering_id_refusal = ordering_id_refusal("MessageGroupId");
    // The two entries every row below is batched with, so the refused entry is never the
    // whole batch: what the rows show is that a sibling IS published all the same.
    let siblings: Vec<Entry> = vec![
        Entry::new("ok-first", "first body"),
        Entry::new("ok-last", "last body"),
    ];
    // (case, the entry the batch cannot publish, the sentence its row carries) — the rows
    // differ along the per-message rule the entry breaks: the body, the declared
    // structure, the subject, and each ordering id a standard topic does not take.
    let cases: Vec<(&str, Entry, &str)> = vec![
        ("an empty body", Entry::new("empty", ""), EMPTY_MESSAGE_REFUSAL),
        (
            "a json structure whose body is not JSON",
            Entry::new("structure", "not json").structure("json"),
            JSON_MESSAGE_PARSE_REFUSAL,
        ),
        (
            "a json body with no default member",
            Entry::new("no-default", r#"{"http":"h"}"#).structure("json"),
            NO_DEFAULT_ENTRY_REFUSAL,
        ),
        (
            "a subject one character past the bound",
            Entry::new("subject", "body").subject(&long_subject),
            INVALID_SUBJECT_REFUSAL,
        ),
        (
            "a deduplication id on a standard topic",
            Entry::new("dedup", "body").deduplication("d1"),
            DEDUPLICATION_ID_WRONG_TOPIC_TYPE_REFUSAL,
        ),
        (
            "an ordering id one past the 128 character bound",
            Entry::new("ordering", "body").group(&long_ordering_id),
            ordering_id_refusal.as_str(),
        ),
    ];
    for (case, entry, expected) in &cases {
        // The faulty entry in the MIDDLE of the batch, so what is reported is that entry's
        // own result rather than an outcome of where it sits.
        let mut batch = siblings.clone();
        batch.insert(1, entry.clone());
        let before = delivered_bodies(&sns, &subscription);
        let answer = publish_batch(&sns, &topic, &batch).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an entry's own message fault is a batch RESULT, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            ids(&answer, "Successful"),
            vec!["ok-first".to_string(), "ok-last".to_string()],
            "case {case:?}: every well-formed sibling must be published, got {}",
            answer.body
        );
        let rows = result_entries(&answer, "Failed");
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: exactly the faulty entry must be reported failed, got {}",
            answer.body
        );
        let row = &rows[0];
        let reported = (
            row.get("Id").map(String::as_str),
            row.get("Code").map(String::as_str),
            row.get("Message").map(String::as_str),
            row.get("SenderFault").map(String::as_str),
        );
        assert_eq!(
            reported,
            (
                Some(entry.id.as_str()),
                Some("InvalidParameter"),
                Some(*expected),
                Some("true"),
            ),
            "case {case:?}: expected the row to state the refusal a single publish answers, \
             got {reported:?} in {}",
            answer.body
        );
        let after = delivered_bodies(&sns, &subscription);
        assert_eq!(
            after.len(),
            before.len() + siblings.len(),
            "case {case:?}: the siblings must be delivered and the failed entry must not, got \
             {after:?}"
        );
    }

    // Every entry unpublishable: still a batch result, with one row per entry in request
    // order and nothing published at all.
    let all_bad: Vec<Entry> = cases
        .iter()
        .map(|(_, entry, _)| entry.clone())
        .collect();
    let before = delivered_bodies(&sns, &subscription);
    let answer = publish_batch(&sns, &topic, &all_bad).await;
    assert_eq!(
        answer.status, 200,
        "a batch of none but unpublishable entries is still answered 200, got {} / {}",
        answer.status, answer.body
    );
    assert!(
        ids(&answer, "Successful").is_empty(),
        "no entry of that batch is publishable, got {}",
        answer.body
    );
    assert_eq!(
        ids(&answer, "Failed"),
        all_bad
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>(),
        "every entry must be reported failed, in request order, got {}",
        answer.body
    );
    assert_eq!(
        delivered_bodies(&sns, &subscription),
        before,
        "a batch nothing of which is publishable delivers nothing"
    );

    let delivered = delivered_bodies(&sns, &subscription);
    assert!(
        delivered
            .iter()
            .all(|body| ["first body", "last body"].contains(&body.as_str())),
        "the message of a failed entry must be delivered nowhere, got {delivered:?}"
    );
}

/// The published messages the subscription `subscription` has been delivered, in order.
pub(crate) fn delivered_bodies(sns: &Sns, subscription: &str) -> Vec<String> {
    let stored = sns.state();
    let stored = stored.lock();
    stored
        .delivered
        .get(subscription)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|message| message.message.to_string())
        .collect()
}

/// A FIFO topic sequences the entries of a batch in request order, "multiple messages
/// within a single batch are published in the order they are sent" (the `PublishBatch`
/// doc), deriving each entry's deduplication id where the topic is content-based.
#[tokio::test]
async fn publish_batch_to_a_fifo_topic_sequences_its_entries_in_request_order() {
    let sns = Sns::new();
    let plain_fifo = sns.topic("batch-ordered.fifo").await;
    let content_fifo = sns
        .call(
            "CreateTopic",
            &[
                ("Name", "batch-hashed.fifo"),
                ("Attributes.entry.1.key", "FifoTopic"),
                ("Attributes.entry.1.value", "true"),
                ("Attributes.entry.2.key", "ContentBasedDeduplication"),
                ("Attributes.entry.2.value", "true"),
            ],
        )
        .await
        .element("TopicArn")
        .expect("the FIFO topic ARN");
    // Both topics keep a confirmed subscription, so what each accepted entry stored is
    // readable afterwards.
    for (topic, queue) in [
        (&plain_fifo, "arn:aws:sqs:us-east-1:000000000000:ordered-q"),
        (&content_fifo, "arn:aws:sqs:us-east-1:000000000000:hashed-q"),
    ] {
        let answer = sns
            .call(
                "Subscribe",
                &[
                    ("TopicArn", topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", queue),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "Subscribe {queue}: expected 200, got {} / {}",
            answer.status, answer.body
        );
    }

    // (case, topic, entries, the ids the batch publishes, the ids it reports failed)
    type FifoCase<'a> = (&'a str, &'a str, Vec<Entry>, Vec<&'a str>, Vec<&'a str>);
    let cases: Vec<FifoCase<'_>> = vec![
        (
            "explicit ordering ids",
            &plain_fifo,
            vec![
                Entry::new("one", "m1").group("g1").deduplication("d1"),
                Entry::new("two", "m2").group("g1").deduplication("d2"),
                Entry::new("three", "m3").group("g2").deduplication("d3"),
            ],
            vec!["one", "two", "three"],
            Vec::new(),
        ),
        (
            "a content based topic derives the deduplication ids",
            &content_fifo,
            vec![
                Entry::new("hashed-one", "m1").group("g1"),
                Entry::new("hashed-two", "m2").group("g1"),
            ],
            vec!["hashed-one", "hashed-two"],
            Vec::new(),
        ),
    ];

    let mut sequence_numbers: Vec<String> = Vec::new();
    for (case, topic, entries, expected_ok, expected_failed) in &cases {
        let answer = publish_batch(&sns, topic, entries).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            ids(&answer, "Successful"),
            expected_ok
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<_>>(),
            "case {case:?}: unexpected successful entries, got {}",
            answer.body
        );
        assert_eq!(
            ids(&answer, "Failed"),
            expected_failed
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<_>>(),
            "case {case:?}: unexpected failed entries, got {}",
            answer.body
        );
        for fields in result_entries(&answer, "Successful") {
            let sequence = fields.get("SequenceNumber").cloned().unwrap_or_default();
            assert!(
                !sequence.is_empty(),
                "case {case:?}: a FIFO entry must carry a SequenceNumber, got {fields:?}"
            );
            sequence_numbers.push(sequence);
        }
    }

    // An entry whose MESSAGE breaks a rule fails that entry alone on a FIFO topic too: its
    // well-formed sibling is published and sequenced, in the order it was sent.
    let partial = publish_batch(
        &sns,
        &plain_fifo,
        &[
            Entry::new("sound", "m4").group("g1").deduplication("d4"),
            Entry::new("empty", "").group("g1").deduplication("d5"),
        ],
    )
    .await;
    assert_eq!(
        partial.status, 200,
        "case \"an entry with an empty body\": expected a batch result, got {} / {}",
        partial.status, partial.body
    );
    assert_eq!(
        ids(&partial, "Successful"),
        vec!["sound".to_string()],
        "case \"an entry with an empty body\": the sound sibling must be published, got {}",
        partial.body
    );
    assert_eq!(
        ids(&partial, "Failed"),
        vec!["empty".to_string()],
        "case \"an entry with an empty body\": the empty entry must be reported failed, got {}",
        partial.body
    );
    for fields in result_entries(&partial, "Successful") {
        let sequence = fields.get("SequenceNumber").cloned().unwrap_or_default();
        assert!(
            !sequence.is_empty(),
            "case \"an entry with an empty body\": the published sibling must carry a \
             SequenceNumber, got {fields:?}"
        );
        sequence_numbers.push(sequence);
    }

    let mut sorted = sequence_numbers.clone();
    sorted.sort();
    assert_eq!(
        sorted, sequence_numbers,
        "sequence numbers must increase with the order the entries were sent in, got \
         {sequence_numbers:?}"
    );
    let unique: HashSet<&String> = sequence_numbers.iter().collect();
    assert_eq!(
        unique.len(),
        sequence_numbers.len(),
        "sequence numbers must be unique, got {sequence_numbers:?}"
    );

    // The deduplication ids a content-based FIFO topic derived are the SHA-256 of each
    // body, not of anything the request named.
    let stored = sns.state();
    let stored = stored.lock();
    let derived: HashSet<Option<String>> = stored
        .delivered
        .values()
        .flat_map(|held| held.iter())
        .filter(|message| message.topic_arn == content_fifo)
        .map(|message| message.message_deduplication_id.clone())
        .collect();
    assert!(
        !derived.is_empty()
            && derived
                .iter()
                .all(|id| id.as_ref().is_some_and(|id| id.len() == 64)),
        "a derived deduplication id must be a SHA-256 digest, got {derived:?}"
    );
}

/// RULE: an ORDERING PARAMETER of a publish to a FIFO topic — `MessageGroupId` or
/// `MessageDeduplicationId` — that the topic cannot order or deduplicate an entry by refuses
/// the WHOLE batch: HTTP 400 under the `InvalidParameter` code, with the sentence a single
/// `Publish` of that entry answers, and nothing of the batch published. A FIFO topic accepts
/// a publish ON the order and the deduplication identity of each message, so an entry whose
/// group id is missing or malformed, or whose deduplication id is missing on a topic that
/// derives none or malformed, is a defect of the request's parameters and not an outcome
/// reportable under one entry's id.
///
/// The rows differ along which ordering parameter the entry breaks and how (absent, past the
/// documented length, carrying a character the member excludes), which topic configuration
/// requires it (a plain FIFO topic and a content-based one, which still requires the group
/// id), where the offending entry sits (alone, first, last) and how many entries the batch
/// carries. The contrasts beside them are a batch every entry of which names both — which IS
/// published — and the same entries on a STANDARD topic, which orders nothing and takes them.
#[tokio::test]
async fn a_fifo_ordering_parameter_refuses_the_whole_request() {
    let sns = Sns::new();
    let plain_fifo = sns.topic("batch-required-ordering.fifo").await;
    let content_fifo = sns
        .call(
            "CreateTopic",
            &[
                ("Name", "batch-required-hashed.fifo"),
                ("Attributes.entry.1.key", "FifoTopic"),
                ("Attributes.entry.1.value", "true"),
                ("Attributes.entry.2.key", "ContentBasedDeduplication"),
                ("Attributes.entry.2.value", "true"),
            ],
        )
        .await
        .element("TopicArn")
        .expect("the FIFO topic ARN");
    let standard = sns.topic("batch-required-standard").await;
    for (topic, queue) in [
        (&plain_fifo, "arn:aws:sqs:us-east-1:000000000000:required-q"),
        (&content_fifo, "arn:aws:sqs:us-east-1:000000000000:hashed-q"),
        (&standard, "arn:aws:sqs:us-east-1:000000000000:standard-q"),
    ] {
        sns.call(
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", "sqs"),
                ("Endpoint", queue),
            ],
        )
        .await;
    }

    // (case, topic, entries, the sentence the refusal states)
    let overlong = "g".repeat(129);
    let group_id_form = ordering_id_refusal("MessageGroupId");
    let deduplication_id_form = ordering_id_refusal("MessageDeduplicationId");
    let cases: Vec<(&str, &String, Vec<Entry>, &str)> = vec![
        (
            "the only entry names no group id",
            &plain_fifo,
            vec![Entry::new("ungrouped", "m1").deduplication("d1")],
            MESSAGE_GROUP_ID_REQUIRED_REFUSAL,
        ),
        (
            "the last of three entries names no group id",
            &plain_fifo,
            vec![
                Entry::new("one", "m1").group("g1").deduplication("d1"),
                Entry::new("two", "m2").group("g1").deduplication("d2"),
                Entry::new("ungrouped", "m3").deduplication("d3"),
            ],
            MESSAGE_GROUP_ID_REQUIRED_REFUSAL,
        ),
        (
            "a content based topic still requires the group id",
            &content_fifo,
            vec![
                Entry::new("ungrouped", "m1"),
                Entry::new("grouped", "m2").group("g1"),
            ],
            MESSAGE_GROUP_ID_REQUIRED_REFUSAL,
        ),
        (
            "the only entry names no deduplication id on a topic that derives none",
            &plain_fifo,
            vec![Entry::new("derived", "m1").group("g1")],
            CONTENT_BASED_DEDUPLICATION_OR_DEDUPLICATION_ID_REFUSAL,
        ),
        (
            "the first of two entries names no deduplication id",
            &plain_fifo,
            vec![
                Entry::new("derived", "m1").group("g1"),
                Entry::new("explicit", "m2").group("g1").deduplication("d1"),
            ],
            CONTENT_BASED_DEDUPLICATION_OR_DEDUPLICATION_ID_REFUSAL,
        ),
        (
            // The group id is judged before the deduplication id, so an entry missing
            // both is refused for the group id.
            "an entry naming neither ordering parameter",
            &plain_fifo,
            vec![Entry::new("bare", "m1")],
            MESSAGE_GROUP_ID_REQUIRED_REFUSAL,
        ),
        (
            "an entry whose group id is one character past the documented length",
            &plain_fifo,
            vec![Entry::new("overlong", "m1")
                .group(&overlong)
                .deduplication("d1")],
            group_id_form.as_str(),
        ),
        (
            "the last entry's group id carries a character the member excludes",
            &content_fifo,
            vec![
                Entry::new("sound", "m1").group("g1"),
                Entry::new("spaced", "m2").group("a group"),
            ],
            group_id_form.as_str(),
        ),
        (
            "an entry whose deduplication id is past the documented length",
            &plain_fifo,
            vec![Entry::new("overlong", "m1")
                .group("g1")
                .deduplication(&overlong)],
            deduplication_id_form.as_str(),
        ),
    ];

    for (case, topic, entries, expected) in &cases {
        let answer = publish_batch(&sns, topic, entries).await;
        assert_eq!(
            (answer.status, answer.code().as_str()),
            (400, "InvalidParameter"),
            "case {case:?}: expected the request itself refused, got {} / {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.element("Message").as_deref(),
            Some(*expected),
            "case {case:?}: expected the sentence {expected:?}, got {}",
            answer.body
        );
        assert!(
            ids(&answer, "Successful").is_empty() && ids(&answer, "Failed").is_empty(),
            "case {case:?}: a refused request reports no per-entry result, got {}",
            answer.body
        );
    }

    // A STANDARD topic requires neither parameter, so the same batches are published
    // there: the rule is the FIFO topic's configuration and not the entry's shape.
    let answer = publish_batch(
        &sns,
        &standard,
        &[Entry::new("bare", "m1"), Entry::new("grouped", "m2").group("g1")],
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case a standard topic: expected the batch published, got {} / {}",
        answer.status, answer.body
    );
    assert_eq!(
        ids(&answer, "Successful"),
        vec!["bare".to_string(), "grouped".to_string()],
        "case a standard topic: expected both entries published, got {}",
        answer.body
    );

    // Nothing of a refused batch reached a subscription, and the batch the standard topic
    // took reached its own.
    let stored = sns.state();
    let stored = stored.lock();
    let published: Vec<&String> = stored
        .delivered
        .values()
        .flat_map(|held| held.iter())
        .map(|message| &message.topic_arn)
        .collect();
    assert_eq!(
        published.iter().filter(|arn| ***arn == standard).count(),
        2,
        "the standard topic's batch must have been delivered, got {published:?}"
    );
    assert!(
        published
            .iter()
            .all(|arn| ***arn != plain_fifo && ***arn != content_fifo),
        "a refused batch publishes nothing, got {published:?}"
    );
}

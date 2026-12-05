// SPDX-License-Identifier: CC0-1.0

//! WHO a fault in the MESSAGE one entry carries is reported to, driven end to end over the
//! wire — awsQuery for SNS, `awsJson1_0` for SQS — with SQS mounted on the same engine, so
//! what reaches a subscriber is observed where a client observes it: on the queue.
//!
//! RULE under test: **a fault in the MESSAGE one batch entry carries — its body, its declared
//! structure, its subject, or an ordering id the topic does not order by — is that entry's OWN
//! reported result, because "the result of publishing each message is reported individually in
//! the response" and a caller "should check for batch errors even when the call returns an HTTP
//! status code of 200" (`smithy_query(query="doc",shape="PublishBatch")`). So `PublishBatch`
//! answers HTTP 200 carrying that entry in `Failed` under its own `Id`, with the awsQuery code
//! and the whole sentence a single `Publish` of the same message is refused with and
//! `SenderFault` set, while every well-formed sibling is published under a freshly minted
//! `MessageId` and delivered to the topic's subscribers — and the partition holds when NO entry
//! is publishable: `Successful` is empty, `Failed` carries one row per entry in request order,
//! and the call is still 200. The SAME message handed to single-entry `Publish` is refused
//! call-level instead: HTTP 400 under that code, with the identical sentence and nothing
//! published.**
//!
//! Each row therefore drives one message-fault class three ways: through `Publish`, where it
//! refuses the call; through a batch that surrounds it with well-formed siblings, where it
//! fails alone; and through a batch of nothing but that fault, where every entry fails and
//! `Successful` is empty. The rows differ along what the rule generalises over — which
//! documented per-message rule the entry breaks (a body of no bytes; a subject past its
//! character bound, of blank space only, and carrying a line break; a declared JSON structure
//! the body does not parse as, one naming no default member, and one whose default names a
//! composite value; a deduplication id a topic that deduplicates nothing does not take; and
//! each ordering id in a form its member does not publish, by character and by length) — and
//! the sentence each class answers. Two of the siblings differ too: one publishes a plain body,
//! the other a structured document whose `sqs` branch is what the subscribed queue receives.
//!
//! The sentences are written out here rather than read from the serving crate, so a change of
//! WORDING fails this suite instead of travelling with it.

use std::collections::HashSet;

use super::publish_batch::{batch_params, ids, result_entries, Entry};
use super::sms_sandbox_downstream_refusal::is_uuid_shaped;
use super::sqs_subscription_delivery::{
    drain, element, emulator, given_queue, sns, sns_call, Emulator,
};
use super::topics_subscriptions_publish::Answer;

/// The awsQuery code `InvalidParameterException` is stated under
/// (`awsQueryError: {code: InvalidParameter, httpResponseCode: 400}`), which is the code one
/// refused entry's `Failed` row carries and the code a single `Publish` of that message is
/// refused under.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The sentence a message of no bytes answers.
const EMPTY_MESSAGE: &str = "Invalid parameter: Empty message";

/// The sentence an unacceptable `Subject` answers: the parameter alone, whichever of the
/// member's rules the value broke.
const INVALID_SUBJECT: &str = "Invalid parameter: Subject";

/// The sentence a declared `json` structure whose body does not parse as the structure
/// answers.
const JSON_PARSE: &str = "Invalid parameter: Message Structure - JSON message body failed to parse";

/// The sentence a declared `json` structure naming no default message answers.
const NO_DEFAULT_ENTRY: &str =
    "Invalid parameter: Message Structure - No default entry in JSON message body";

/// The sentence a `MessageDeduplicationId` on a topic that deduplicates nothing answers.
const DEDUPLICATION_ID_WRONG_TOPIC_TYPE: &str = "Invalid parameter: MessageDeduplicationId Reason: \
                                                 The request includes MessageDeduplicationId \
                                                 parameter that is not valid for this topic type";

/// The sentence an ordering id that is not of the form its member publishes answers: "The
/// MessageGroupId can contain up to 128 alphanumeric characters (a-z, A-Z, 0-9) and
/// punctuation" (`PublishBatchRequestEntry$MessageGroupId` doc), with the member that carried
/// it as its one variable part.
fn ordering_id_form(member: &str) -> String {
    format!(
        "Invalid parameter: The {member} parameter can only include alphanumeric and \
         punctuation characters. 1 to 128 in length"
    )
}

/// An entry carrying no message body at all.
fn empty_body(id: &str) -> Entry {
    Entry::new(id, "")
}

/// An entry whose subject is one character past the documented bound ("less than 100
/// characters long", `PublishInput$Subject` doc).
fn overlong_subject(id: &str) -> Entry {
    Entry::new(id, "a body").subject(&"s".repeat(101))
}

/// An entry whose subject carries no text, only blank space: "Subjects must be UTF-8 text"
/// (`PublishInput$Subject` doc).
fn blank_subject(id: &str) -> Entry {
    Entry::new(id, "a body").subject("   ")
}

/// An entry whose subject carries a line break, which a subject line may not
/// ("with no line breaks or control characters", `PublishInput$Subject` doc).
fn broken_subject(id: &str) -> Entry {
    Entry::new(id, "a body").subject("two\nlines")
}

/// An entry declaring the json structure over a body that is no JSON document at all.
fn unparsable_structure(id: &str) -> Entry {
    Entry::new(id, "not json").structure("json")
}

/// An entry declaring the json structure over a document naming no `default` member.
fn structure_without_default(id: &str) -> Entry {
    Entry::new(id, r#"{"sqs":"only the queue"}"#).structure("json")
}

/// An entry whose `default` names a composite value, which is no message a protocol could
/// receive — so the document names no default entry either.
fn structure_with_composite_default(id: &str) -> Entry {
    Entry::new(id, r#"{"default":{"x":1}}"#).structure("json")
}

/// An entry carrying a `MessageDeduplicationId` on a topic that deduplicates nothing.
fn deduplicated_on_a_standard_topic(id: &str) -> Entry {
    Entry::new(id, "a body").deduplication("d9")
}

/// An entry whose `MessageGroupId` carries a character outside the set the member publishes
/// (a blank space is neither alphanumeric nor punctuation).
fn spaced_group_id(id: &str) -> Entry {
    Entry::new(id, "a body").group("group one")
}

/// An entry whose `MessageGroupId` is one character past the documented length.
fn overlong_group_id(id: &str) -> Entry {
    Entry::new(id, "a body").group(&"g".repeat(129))
}

/// An entry whose `MessageDeduplicationId` is one character past the documented length:
/// "When provided, the same validation rules apply" (`PublishBatchRequestEntry$Id` family
/// docs), so the second ordering id answers the same sentence under its own member name.
fn overlong_deduplication_id(id: &str) -> Entry {
    Entry::new(id, "a body").deduplication(&"d".repeat(129))
}

/// One row: a class of message fault, as a function minting the faulty entry under any `Id`,
/// beside the sentence that class answers at both levels.
struct Row {
    case: &'static str,
    faulty: fn(&str) -> Entry,
    sentence: String,
}

/// The rows: one per documented per-message rule a batch entry can break.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a body of no bytes",
            faulty: empty_body,
            sentence: EMPTY_MESSAGE.to_string(),
        },
        Row {
            case: "a subject one character past its bound",
            faulty: overlong_subject,
            sentence: INVALID_SUBJECT.to_string(),
        },
        Row {
            case: "a subject of blank space, which is no subject line",
            faulty: blank_subject,
            sentence: INVALID_SUBJECT.to_string(),
        },
        Row {
            case: "a subject carrying a line break",
            faulty: broken_subject,
            sentence: INVALID_SUBJECT.to_string(),
        },
        Row {
            case: "a declared json structure over a body that is no JSON document",
            faulty: unparsable_structure,
            sentence: JSON_PARSE.to_string(),
        },
        Row {
            case: "a json document naming no default member",
            faulty: structure_without_default,
            sentence: NO_DEFAULT_ENTRY.to_string(),
        },
        Row {
            case: "a json document whose default names a composite value",
            faulty: structure_with_composite_default,
            sentence: NO_DEFAULT_ENTRY.to_string(),
        },
        Row {
            case: "a deduplication id on a topic that deduplicates nothing",
            faulty: deduplicated_on_a_standard_topic,
            sentence: DEDUPLICATION_ID_WRONG_TOPIC_TYPE.to_string(),
        },
        Row {
            case: "a group id carrying a character the member does not publish",
            faulty: spaced_group_id,
            sentence: ordering_id_form("MessageGroupId"),
        },
        Row {
            case: "a group id one character past its length",
            faulty: overlong_group_id,
            sentence: ordering_id_form("MessageGroupId"),
        },
        Row {
            case: "a deduplication id one character past its length",
            faulty: overlong_deduplication_id,
            sentence: ordering_id_form("MessageDeduplicationId"),
        },
    ]
}

/// `PublishBatch` with `entries`, read as one answered call.
///
/// The request is spelled by the batch serialiser this target already owns
/// ([`batch_params`]) and the answer is read by its result-list readers
/// ([`result_entries`], [`ids`]), so this suite differs from its siblings only in WHICH
/// harness dispatches the call.
async fn batch(emulator: &Emulator, topic: &str, entries: &[Entry]) -> Answer {
    let owned = batch_params(topic, entries);
    let borrowed: Vec<(&str, &str)> = owned
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, body) = sns_call(emulator, "PublishBatch", &borrowed).await;
    Answer {
        status,
        body,
        request_id_header: None,
    }
}

/// Single-entry `Publish` of the MESSAGE `entry` carries, against `topic`.
async fn publish_one(emulator: &Emulator, topic: &str, entry: &Entry) -> Answer {
    let mut owned = vec![("TopicArn".to_string(), topic.to_string())];
    owned.extend(entry.message_members());
    let borrowed: Vec<(&str, &str)> = owned
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, body) = sns_call(emulator, "Publish", &borrowed).await;
    Answer {
        status,
        body,
        request_id_header: None,
    }
}

/// The `(Id, Code, Message, SenderFault)` of every member of the answer's `Failed` list, in
/// document order.
fn failed_rows(answer: &Answer) -> Vec<(String, String, String, String)> {
    result_entries(answer, "Failed")
        .into_iter()
        .map(|fields| {
            let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
            (
                field("Id"),
                field("Code"),
                field("Message"),
                field("SenderFault"),
            )
        })
        .collect()
}

/// RULE (see the module docs): a message fault refuses a single `Publish` call-level, fails
/// its own entry alone inside a batch while the siblings are published and delivered, and
/// leaves `Successful` empty with one `Failed` row per entry when no entry is publishable.
#[tokio::test]
async fn a_message_fault_fails_its_own_entry_and_refuses_a_single_publish() {
    let emulator = emulator();
    let topic = element(
        &sns(&emulator, "CreateTopic", &[("Name", "entry-fault")]).await,
        "TopicArn",
    );
    let (url, arn) = given_queue(&emulator, "entry-fault-queue").await;
    let subscription = element(
        &sns(
            &emulator,
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", &arn),
            ],
        )
        .await,
        "SubscriptionArn",
    );
    // Raw delivery, so each delivered body is the message the queue's protocol selected and
    // nothing around it: the plain sibling's body, and the structured sibling's `sqs` branch.
    sns(
        &emulator,
        "SetSubscriptionAttributes",
        &[
            ("SubscriptionArn", &subscription),
            ("AttributeName", "RawMessageDelivery"),
            ("AttributeValue", "true"),
        ],
    )
    .await;

    // Every message id this suite is answered, so no two publishes share one.
    let mut minted: HashSet<String> = HashSet::new();
    for (at, row) in rows().iter().enumerate() {
        let case = row.case;
        let expected = row.sentence.as_str();

        // 1. The same message through single-entry `Publish`: the call itself is refused,
        //    with that sentence, and the queue is left untouched.
        let refused = publish_one(&emulator, &topic, &(row.faulty)("single")).await;
        assert_eq!(
            (refused.status, refused.code().as_str()),
            (400, INVALID_PARAMETER),
            "case {case:?}: expected Publish refused 400 {INVALID_PARAMETER}, got {} / {}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.element("Message").as_deref(),
            Some(expected),
            "case {case:?}: expected Publish refused with {expected:?}, got {}",
            refused.body
        );
        assert!(
            refused.element("MessageId").is_none(),
            "case {case:?}: a refused publish reports no message id, got {}",
            refused.body
        );
        let after_refusal = drain(&emulator, &url).await;
        assert!(
            after_refusal.is_empty(),
            "case {case:?}: a refused publish delivers nothing, got {after_refusal:?}"
        );

        // 2. The same message as ONE entry of a batch, between two well-formed siblings: a
        //    200 batch result, the faulty entry alone in `Failed`, both siblings published
        //    and delivered — the structured one as the branch its subscriber's protocol
        //    selects.
        let plain = Entry::new("plain", &format!("plain body {at}"));
        let branch = format!("queued body {at}");
        let structured = Entry::new(
            "structured",
            &format!(r#"{{"default":"default body {at}","sqs":"{branch}"}}"#),
        )
        .structure("json");
        let served = batch(
            &emulator,
            &topic,
            &[
                plain.clone(),
                (row.faulty)("faulty"),
                structured.clone(),
            ],
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: an entry's own message fault is a batch RESULT, got {} / {}",
            served.status, served.body
        );
        assert_eq!(
            ids(&served, "Successful"),
            vec!["plain".to_string(), "structured".to_string()],
            "case {case:?}: every well-formed sibling must be published, in request order, \
             got {}",
            served.body
        );
        assert_eq!(
            failed_rows(&served),
            vec![(
                "faulty".to_string(),
                INVALID_PARAMETER.to_string(),
                expected.to_string(),
                "true".to_string(),
            )],
            "case {case:?}: expected exactly the faulty entry reported under its own Id with \
             the sentence a single publish answers, got {}",
            served.body
        );
        for fields in result_entries(&served, "Successful") {
            let id = fields.get("Id").cloned().unwrap_or_default();
            let message_id = fields.get("MessageId").cloned().unwrap_or_default();
            assert!(
                is_uuid_shaped(&message_id),
                "case {case:?}: entry {id:?} must be published under a lowercase UUID message \
                 id, got {message_id:?}"
            );
            assert!(
                minted.insert(message_id.clone()),
                "case {case:?}: entry {id:?} must carry a message id no other publish has, \
                 got {message_id:?}"
            );
        }
        let mut delivered: Vec<String> = drain(&emulator, &url)
            .await
            .into_iter()
            .map(|(body, _attributes)| body)
            .collect();
        delivered.sort();
        let mut wanted = vec![plain.message().to_string(), branch.clone()];
        wanted.sort();
        assert_eq!(
            delivered, wanted,
            "case {case:?}: exactly the well-formed siblings must reach the queue, the \
             structured one as its sqs branch"
        );

        // 3. The same fault in EVERY entry: still a 200 batch result, `Successful` empty,
        //    one `Failed` row per entry in request order, and nothing delivered.
        let all_faulty = batch(
            &emulator,
            &topic,
            &[(row.faulty)("first"), (row.faulty)("second")],
        )
        .await;
        assert_eq!(
            all_faulty.status, 200,
            "case {case:?}: a batch no entry of which is publishable is still 200, got {} / {}",
            all_faulty.status, all_faulty.body
        );
        assert!(
            ids(&all_faulty, "Successful").is_empty(),
            "case {case:?}: no entry of that batch is publishable, got {}",
            all_faulty.body
        );
        assert_eq!(
            failed_rows(&all_faulty),
            vec![
                (
                    "first".to_string(),
                    INVALID_PARAMETER.to_string(),
                    expected.to_string(),
                    "true".to_string(),
                ),
                (
                    "second".to_string(),
                    INVALID_PARAMETER.to_string(),
                    expected.to_string(),
                    "true".to_string(),
                ),
            ],
            "case {case:?}: expected one Failed row per entry, in request order, got {}",
            all_faulty.body
        );
        let after_all_faulty = drain(&emulator, &url).await;
        assert!(
            after_all_faulty.is_empty(),
            "case {case:?}: a batch nothing of which is publishable delivers nothing, got \
             {after_all_faulty:?}"
        );
    }
}

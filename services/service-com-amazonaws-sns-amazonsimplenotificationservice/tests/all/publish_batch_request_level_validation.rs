// SPDX-License-Identifier: CC0-1.0

//! That `PublishBatch` validates the MESSAGE ATTRIBUTES of every entry before it publishes
//! any of the batch, driven end to end over the awsQuery wire.
//!
//! RULE under test: the attributes a published message carries are parameters of the CALL
//! that carries them, validated before the batch is split — a batch carrying an attribute
//! Amazon SNS will not take is refused with the status, the error code and the sentence a
//! single `Publish` of that entry answers, and no entry of the batch is published or
//! delivered. A `Failed` row reports what became of a MESSAGE the service read, which an
//! attribute it refuses never gets to be.
//!
//! The rows differ along what the rule generalises over: WHICH part of the attribute is at
//! fault (its type prefix, its reserved name prefix — under either reserved prefix — its
//! `Number` value, and a character its value may not carry), WHICH modelled error that fault
//! carries (`InvalidParameterValueException`, awsQuery code `ParameterValueInvalid`, and
//! `InvalidParameterException`, code `InvalidParameter`), WHERE the offending entry sits in
//! the batch (first, between two accepted ones, last) and HOW MANY entries the batch carries
//! — beside the same message sent through `Publish`, which has to answer the very same
//! refusal.
//!
//! Source for the sentences: the ones the service builds for an attribute's type, name and
//! value (`state::message_attributes`).

use super::topics_subscriptions_publish::{Answer, Sns};

/// The awsQuery codes the two modelled errors below are stated under.
const PARAMETER_VALUE_INVALID: &str = "ParameterValueInvalid";
const INVALID_PARAMETER: &str = "InvalidParameter";

/// One message as a caller supplies it: the members both publishing calls carry, so one row
/// can be sent through either.
#[derive(Debug, Clone, Default)]
struct Message {
    body: String,
    /// `(name, data type, string value)` of the single attribute the message carries.
    attribute: Option<(String, String, String)>,
}

impl Message {
    /// A message SNS takes: a body and nothing else.
    fn sound(body: &str) -> Self {
        Self {
            body: body.to_string(),
            ..Self::default()
        }
    }

    fn attribute(mut self, name: &str, data_type: &str, value: &str) -> Self {
        self.attribute = Some((
            name.to_string(),
            data_type.to_string(),
            value.to_string(),
        ));
        self
    }

    /// The members as a `Publish` spells them.
    fn single(&self, topic: &str) -> Vec<(String, String)> {
        let mut params = vec![
            ("TopicArn".to_string(), topic.to_string()),
            ("Message".to_string(), self.body.clone()),
        ];
        if let Some((name, data_type, value)) = &self.attribute {
            params.push(("MessageAttributes.entry.1.Name".to_string(), name.clone()));
            params.push((
                "MessageAttributes.entry.1.Value.DataType".to_string(),
                data_type.clone(),
            ));
            params.push((
                "MessageAttributes.entry.1.Value.StringValue".to_string(),
                value.clone(),
            ));
        }
        params
    }

    /// The members as entry `at` (zero-based) of a `PublishBatch` spells them.
    fn in_batch(&self, at: usize, params: &mut Vec<(String, String)>) {
        let prefix = format!("PublishBatchRequestEntries.member.{}", at + 1);
        params.push((format!("{prefix}.Id"), format!("e{at}")));
        params.push((format!("{prefix}.Message"), self.body.clone()));
        if let Some((name, data_type, value)) = &self.attribute {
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
}

/// The owned parameters as the harness takes them.
fn borrowed(params: &[(String, String)]) -> Vec<(&str, &str)> {
    params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Publish `messages` as one batch to `topic`.
async fn publish_batch(sns: &Sns, topic: &str, messages: &[Message]) -> Answer {
    let mut params = vec![("TopicArn".to_string(), topic.to_string())];
    for (at, message) in messages.iter().enumerate() {
        message.in_batch(at, &mut params);
    }
    sns.call("PublishBatch", &borrowed(&params)).await
}

/// How many notifications the topic's one subscription holds.
fn delivered(sns: &Sns, subscription: &str) -> usize {
    let stored = sns.state();
    let stored = stored.lock();
    stored
        .delivered
        .get(subscription)
        .map(Vec::len)
        .unwrap_or_default()
}

/// One row: the fault, the message carrying it, and the error the request earns.
struct Row {
    case: &'static str,
    message: Message,
    code: &'static str,
    sentence: String,
}

/// The rows: one per attribute fault a single `Publish` refuses, over both modelled errors.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an attribute type outside the supported prefixes",
            message: Message::sound("m").attribute("category", "Str", "v"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "The message attribute 'category' has an invalid message attribute \
                       type, the set of supported type prefixes is Binary, Number, and \
                       String."
                .to_string(),
        },
        Row {
            case: "an attribute name on a reserved prefix",
            message: Message::sound("m").attribute("AWS.trace", "String", "v"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Message attribute names starting with 'AWS.' or 'Amazon.' are \
                       reserved for use by Amazon."
                .to_string(),
        },
        Row {
            case: "an attribute name on the other reserved prefix",
            message: Message::sound("m").attribute("Amazon.sqs", "String", "v"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Message attribute names starting with 'AWS.' or 'Amazon.' are \
                       reserved for use by Amazon."
                .to_string(),
        },
        Row {
            case: "a Number attribute whose value is no number",
            message: Message::sound("m").attribute("count", "Number", "not-a-number"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Could not cast message attribute 'count' value to number.".to_string(),
        },
        Row {
            case: "an attribute value the character set excludes",
            message: Message::sound("m").attribute("note", "String", "a\u{FFFE}b"),
            code: INVALID_PARAMETER,
            sentence: "Invalid parameter: Invalid binary character '#xFFFE' was found in \
                       the message attribute 'note' value, the set of allowed characters \
                       is #x9 | #xA | #xD | [#x20 to #xD7FF] | [#xE000 to #xFFFD]"
                .to_string(),
        },
    ]
}

#[tokio::test]
async fn one_entrys_attribute_refuses_the_whole_batch_whatever_the_fault_or_its_position() {
    let sns = Sns::new();
    let topic = sns.topic("request-level-validation").await;
    let subscription = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                (
                    "Endpoint",
                    "arn:aws:sqs:us-east-1:000000000000:request-level-q",
                ),
            ],
        )
        .await
        .element("SubscriptionArn")
        .expect("a subscription ARN");

    // The accepted entries the offending one is batched with, so each row shows that a
    // sibling SNS would have published is withheld too.
    let siblings = [Message::sound("first body"), Message::sound("last body")];

    for row in rows() {
        // The single publish first: what the batch has to answer is this very refusal.
        let single = sns
            .call("Publish", &borrowed(&row.message.single(&topic)))
            .await;
        assert_eq!(
            (single.status, single.code().as_str()),
            (400, row.code),
            "case {:?} through Publish: expected 400 {}, got {} / {}",
            row.case,
            row.code,
            single.status,
            single.body
        );
        assert_eq!(
            single.element("Message").as_deref(),
            Some(row.sentence.as_str()),
            "case {:?} through Publish: expected {:?}, got {}",
            row.case,
            row.sentence,
            single.body
        );

        // The same message as an entry of a batch, in every position it can take.
        for position in 0..=siblings.len() {
            let before = delivered(&sns, &subscription);
            let mut batch: Vec<Message> = siblings.to_vec();
            batch.insert(position, row.message.clone());
            let answer = publish_batch(&sns, &topic, &batch).await;
            let case = format!("{} at position {position}", row.case);
            assert_eq!(
                (answer.status, answer.code().as_str()),
                (400, row.code),
                "case {case:?}: expected the request refused with 400 {}, got {} / {}",
                row.code,
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.element("Message").as_deref(),
                Some(row.sentence.as_str()),
                "case {case:?}: expected the sentence a single publish answers ({:?}), got {}",
                row.sentence,
                answer.body
            );
            // A refusal is not a batch result: neither list is reported at all.
            assert!(
                !answer.body.contains("<Successful>") && !answer.body.contains("<Failed>"),
                "case {case:?}: a refused request reports no entry result, got {}",
                answer.body
            );
            assert_eq!(
                delivered(&sns, &subscription),
                before,
                "case {case:?}: a refused request delivers nothing, not even its siblings"
            );
        }

        // The control: the siblings alone are published, so each refusal above is the
        // offending entry's parameter and not the batch itself.
        let before = delivered(&sns, &subscription);
        let served = publish_batch(&sns, &topic, &siblings).await;
        assert_eq!(
            served.status, 200,
            "case {:?}: the accepted entries alone must be published, got {} / {}",
            row.case, served.status, served.body
        );
        assert_eq!(
            delivered(&sns, &subscription),
            before + siblings.len(),
            "case {:?}: every accepted entry must be delivered",
            row.case
        );
    }
}

#[tokio::test]
async fn a_batch_of_nothing_but_faulty_entries_earns_the_first_entrys_refusal() {
    let sns = Sns::new();
    let topic = sns.topic("request-level-first-fault").await;

    // Judged in request order, so whichever fault stands first is the one stated — and the
    // batch is still refused when every entry is faulty.
    let rows = rows();
    for first in 0..rows.len() {
        let batch: Vec<Message> = rows
            .iter()
            .cycle()
            .skip(first)
            .take(rows.len())
            .map(|row| row.message.clone())
            .collect();
        let answer = publish_batch(&sns, &topic, &batch).await;
        let expected = &rows[first];
        assert_eq!(
            (answer.status, answer.code().as_str()),
            (400, expected.code),
            "case {:?} first: expected 400 {}, got {} / {}",
            expected.case,
            expected.code,
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.element("Message").as_deref(),
            Some(expected.sentence.as_str()),
            "case {:?} first: expected the first faulty entry's sentence, got {}",
            expected.case,
            answer.body
        );
    }
}

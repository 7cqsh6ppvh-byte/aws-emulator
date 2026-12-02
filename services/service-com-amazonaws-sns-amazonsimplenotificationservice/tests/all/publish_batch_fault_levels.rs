// SPDX-License-Identifier: CC0-1.0

//! WHICH LEVEL a `PublishBatch` fault is answered at, driven end to end over the awsQuery
//! wire.
//!
//! RULE under test: **a batch publish is judged at two levels. The parameters of the CALL —
//! the message attributes every entry carries, and on a FIFO topic the ordering parameters
//! that topic sequences and deduplicates by — are validated before the batch is split, so one
//! entry breaking such a rule refuses the WHOLE request with the status, the error code and
//! the sentence a single `Publish` of that entry answers, and nothing of the batch is
//! published. What Amazon SNS makes of the MESSAGE an entry carries — its body, its declared
//! structure, its subject, and an ordering id the topic does not order by — is instead that
//! entry's OWN result: "the result of publishing each message is reported individually in the
//! response" (`smithy_query(query="doc",shape="PublishBatch")`), so the entry is reported in
//! `Failed` under its own `Id`, with the awsQuery code and the sentence a single `Publish`
//! answers and `SenderFault` set, at HTTP 200, while every well-formed sibling is published
//! and delivered.**
//!
//! Each row therefore drives the SAME batch twice: once carrying both a call-level fault and
//! an entry-level one — where the call level dominates and nothing is published — and once
//! with the call-level entry taken out, where the entry-level fault becomes one `Failed` row
//! beside a delivered sibling. The rows differ along what the rule generalises over: which
//! call-level class is at fault (an attribute's type prefix, its reserved name prefix, its
//! `Number` value, and on a FIFO topic a missing deduplication id and a malformed group id),
//! which modelled error that class carries (`InvalidParameterValueException`, code
//! `ParameterValueInvalid`, and `InvalidParameterException`, code `InvalidParameter`), which
//! entry-level class accompanies it (an empty body, a subject past the bound, a declared JSON
//! structure the body is not, and a deduplication id a standard topic does not take), the
//! topic type, and where in the batch each faulty entry sits.

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::{
    ordering_id_refusal, CONTENT_BASED_DEDUPLICATION_OR_DEDUPLICATION_ID_REFUSAL,
    DEDUPLICATION_ID_WRONG_TOPIC_TYPE_REFUSAL, EMPTY_MESSAGE_REFUSAL, INVALID_SUBJECT_REFUSAL,
    JSON_MESSAGE_PARSE_REFUSAL,
};

use super::publish_batch::{delivered_bodies, ids, publish_batch, result_entries, Entry};
use super::topics_subscriptions_publish::Sns;

/// The awsQuery code one entry's `Failed` row states its fault under: the code of
/// `InvalidParameterException`, which is what a single `Publish` of that entry answers.
const ENTRY_FAULT_CODE: &str = "InvalidParameter";

/// The awsQuery code of `InvalidParameterValueException`, the error SNS states a parameter
/// VALUE it will not take under.
const PARAMETER_VALUE_INVALID: &str = "ParameterValueInvalid";

/// One row: the entry whose parameter is the CALL's own, the entry whose own MESSAGE the
/// service refuses, and what each of them earns.
struct Row {
    case: &'static str,
    /// Whether the batch goes to the FIFO topic, which sequences and deduplicates what is
    /// published to it, or to the standard one.
    fifo: bool,
    /// The entry carrying a parameter judged for the whole request.
    call_level: Entry,
    /// The awsQuery code that parameter's refusal carries.
    code: &'static str,
    /// The sentence that refusal states.
    sentence: String,
    /// The entry whose own message the service will not publish.
    entry_level: Entry,
    /// The sentence that entry's `Failed` row states.
    row_sentence: String,
}

/// The rows: each pairs one call-level class with one entry-level class, over both topic
/// types and both modelled errors.
fn rows() -> Vec<Row> {
    let long_subject = "s".repeat(101);
    let long_group_id = "g".repeat(129);
    vec![
        Row {
            case: "an attribute type outside the supported prefixes, beside an empty body",
            fifo: false,
            call_level: Entry::new("typed", "m").attribute("category", "Custom.Type", "x"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "The message attribute 'category' has an invalid message attribute \
                       type, the set of supported type prefixes is Binary, Number, and \
                       String."
                .to_string(),
            entry_level: Entry::new("empty", ""),
            row_sentence: EMPTY_MESSAGE_REFUSAL.to_string(),
        },
        Row {
            case: "an attribute on a reserved name prefix, beside an overlong subject",
            fifo: false,
            call_level: Entry::new("reserved", "m").attribute("AWS.Something", "String", "x"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Message attribute names starting with 'AWS.' or 'Amazon.' are \
                       reserved for use by Amazon."
                .to_string(),
            entry_level: Entry::new("subject", "m").subject(&long_subject),
            row_sentence: INVALID_SUBJECT_REFUSAL.to_string(),
        },
        Row {
            case: "a Number attribute that is no number, beside a body that is no JSON \
                   document",
            fifo: false,
            call_level: Entry::new("counted", "m").attribute("count", "Number", "not-a-number"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Could not cast message attribute 'count' value to number.".to_string(),
            entry_level: Entry::new("structure", "not json").structure("json"),
            row_sentence: JSON_MESSAGE_PARSE_REFUSAL.to_string(),
        },
        Row {
            case: "an attribute on a reserved name prefix, beside a deduplication id a \
                   standard topic does not take",
            fifo: false,
            call_level: Entry::new("reserved", "m").attribute("Amazon.Thing", "String", "x"),
            code: PARAMETER_VALUE_INVALID,
            sentence: "Message attribute names starting with 'AWS.' or 'Amazon.' are \
                       reserved for use by Amazon."
                .to_string(),
            entry_level: Entry::new("deduplicated", "m").deduplication("d9"),
            row_sentence: DEDUPLICATION_ID_WRONG_TOPIC_TYPE_REFUSAL.to_string(),
        },
        Row {
            case: "a FIFO entry naming no deduplication id, beside an empty body",
            fifo: true,
            call_level: Entry::new("underived", "m").group("g1"),
            code: ENTRY_FAULT_CODE,
            sentence: CONTENT_BASED_DEDUPLICATION_OR_DEDUPLICATION_ID_REFUSAL.to_string(),
            entry_level: Entry::new("empty", "").group("g1").deduplication("d2"),
            row_sentence: EMPTY_MESSAGE_REFUSAL.to_string(),
        },
        Row {
            case: "a FIFO entry whose group id is past the documented length, beside an \
                   overlong subject",
            fifo: true,
            call_level: Entry::new("overlong", "m")
                .group(&long_group_id)
                .deduplication("d3"),
            code: ENTRY_FAULT_CODE,
            sentence: ordering_id_refusal("MessageGroupId"),
            entry_level: Entry::new("subject", "m")
                .subject(&long_subject)
                .group("g1")
                .deduplication("d4"),
            row_sentence: INVALID_SUBJECT_REFUSAL.to_string(),
        },
    ]
}

/// RULE (see the module docs): the call-level parameter refuses the whole batch, and with
/// that entry taken out the same batch reports the entry-level fault as that entry's own
/// `Failed` row while its sibling is published.
#[tokio::test]
async fn a_call_level_parameter_refuses_the_batch_while_an_entrys_message_fails_alone() {
    let sns = Sns::new();
    for (at, row) in rows().iter().enumerate() {
        let case = row.case;
        // A topic and a subscription of its own per row, so what one row published can
        // neither be deduplicated against nor counted in another's deliveries.
        let name = if row.fifo {
            format!("fault-levels-{at}.fifo")
        } else {
            format!("fault-levels-{at}")
        };
        let topic = sns.topic(&name).await;
        let subscription = sns
            .call(
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", "sqs"),
                    (
                        "Endpoint",
                        &format!("arn:aws:sqs:us-east-1:000000000000:fault-levels-{at}"),
                    ),
                ],
            )
            .await
            .element("SubscriptionArn")
            .unwrap_or_else(|| panic!("case {case:?}: Subscribe must answer a subscription ARN"));

        // The entry every batch below carries beside the faulty ones: one SNS publishes.
        let clean = if row.fifo {
            Entry::new("clean", "clean body")
                .group("g1")
                .deduplication("d1")
        } else {
            Entry::new("clean", "clean body")
        };

        // Both levels at once: the call-level parameter wins, nothing is published, and
        // neither result list is reported at all.
        let both = vec![
            clean.clone(),
            row.call_level.clone(),
            row.entry_level.clone(),
        ];
        let refused = publish_batch(&sns, &topic, &both).await;
        assert_eq!(
            (refused.status, refused.code().as_str()),
            (400, row.code),
            "case {case:?}: expected the request refused with 400 {}, got {} / {}",
            row.code,
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.element("Message").as_deref(),
            Some(row.sentence.as_str()),
            "case {case:?}: expected the sentence a single publish answers ({:?}), got {}",
            row.sentence,
            refused.body
        );
        assert!(
            ids(&refused, "Successful").is_empty() && ids(&refused, "Failed").is_empty(),
            "case {case:?}: a refused request reports no entry result, got {}",
            refused.body
        );
        assert!(
            delivered_bodies(&sns, &subscription).is_empty(),
            "case {case:?}: a refused request delivers nothing, not even its clean entry"
        );

        // The call-level entry taken out: the entry-level fault is that entry's own row, the
        // clean sibling is published, and the call is a 200 batch result.
        let served = publish_batch(&sns, &topic, &[clean.clone(), row.entry_level.clone()]).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: an entry's own message fault is a batch result, got {} / {}",
            served.status, served.body
        );
        assert_eq!(
            ids(&served, "Successful"),
            vec![clean.id().to_string()],
            "case {case:?}: the clean entry must be published, got {}",
            served.body
        );
        let failed = result_entries(&served, "Failed");
        assert_eq!(
            failed.len(),
            1,
            "case {case:?}: exactly the faulty entry must be reported failed, got {}",
            served.body
        );
        let row_fields = &failed[0];
        let reported = (
            row_fields.get("Id").map(String::as_str),
            row_fields.get("Code").map(String::as_str),
            row_fields.get("Message").map(String::as_str),
            row_fields.get("SenderFault").map(String::as_str),
        );
        assert_eq!(
            reported,
            (
                Some(row.entry_level.id()),
                Some(ENTRY_FAULT_CODE),
                Some(row.row_sentence.as_str()),
                Some("true"),
            ),
            "case {case:?}: expected the row a single publish's refusal states, got {}",
            served.body
        );
        assert_eq!(
            delivered_bodies(&sns, &subscription),
            vec![clean.message().to_string()],
            "case {case:?}: the sibling of a failed entry must be delivered, and the failed \
             entry nowhere"
        );
    }
}

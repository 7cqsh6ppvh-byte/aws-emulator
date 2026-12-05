// SPDX-License-Identifier: CC0-1.0

//! What a client of this endpoint's QUERY-COMPATIBLE surface reads off a SEND, driven over
//! the wire through the shared harness in [`super::support`].
//!
//! The rule under test: **this api serves the legacy AWS QUERY request form — an
//! `application/x-www-form-urlencoded` `POST` whose `Action` field names the operation — and
//! answers it in the serialization the caller ASKED for: that form's own XML for a request
//! that asks for nothing in particular, and the SAME documents carried as JSON for one whose
//! `Accept` names `application/json`:
//! `{"{Action}Response":{"{Action}Result":{…the answer's members…},
//! "ResponseMetadata":{"RequestId":…}}}` for a call it served, and
//! `{"Error":{"Type":…,"Code":…,"Message":…},"RequestId":…}` for one it refused.** The model
//! is why a JSON reader is among this api's callers at all: its protocol trait is
//! `awsJson1_0` and the modifier beside it is `awsQueryCompatible`
//! (`smithy_query(query="service_info",
//! model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`
//! → `{"protocols":["awsJson1_0"],"protocol_modifiers":["awsQueryCompatible"]}`), which is
//! what an api that MIGRATED off the query protocol carries: the legacy error CODES a
//! query-era client knows a class by survive, and a caller that reads documents with a JSON
//! parser is answered JSON.
//!
//! Who reads it: every consumer of a queue fronted by an API Gateway REST `AWS` integration
//! — the documented API-Gateway-to-SQS pattern, whose stage forwards this service's own
//! answer byte for byte and whose integration request assumes `application/json` — reads
//! `$.SendMessageResponse.SendMessageResult.MessageId` and `.MD5OfMessageBody` off an
//! accepted send and `$.Error.Code` / `$.Error.Message` off a refused one, as do the mapping
//! templates API Gateway renders over them.
//!
//! This suite drives the SEND, whose envelope is what such a client correlates and verifies
//! its message by: the digest of the body it carried, the id the queue later hands that
//! message over under, and — for a FIFO queue a send names no message group for — the
//! refusal document and the queue left holding nothing. The rows span what the rule
//! generalises over: the BYTES of the body (ASCII, text outside it, a long one, one carrying
//! the form's own separators), what else a send carries beside them (a deduplication id, a
//! message group, neither), and HOW the request states what it accepts (JSON, JSON with a
//! parameter, nothing at all, another type).
//!
//! The documents of every OTHER operation and of every layer a refusal comes from are
//! [`super::query_compatible_error_envelope`]'s, and the `awsJson1_0` answers to the other
//! request form are too.

use md5::{Digest, Md5};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sqs_amazonsqs::scaffolded::MISSING_PARAMETER;

use super::support::{
    create_ok, emulator, expected_url, fifo_attributes, messages, ok, query_call,
    query_call_accepting, query_document, query_envelope_name, query_member, QueryField,
    WireAnswer, QUERY_JSON_CONTENT_TYPE, XML_CONTENT_TYPE,
};

/// The fault side a refusal the CALLER caused states, which every refusal below is.
const SENDER_FAULT: &str = "Sender";

/// The sentence this surface words an absent parameter with: fixed text naming the member
/// the request has to carry, with no part of it taken from a recording.
fn missing_parameter_sentence(member: &str) -> String {
    format!("The request must contain the parameter {member}.")
}

/// One form field: the name is this suite's own literal read off the model, and the value is
/// what the request carries.
fn param(name: &'static str, value: &str) -> QueryField {
    (name, value.to_string())
}

/// The MD5 hex digest of `body`, computed here by the digest crate rather than read back off
/// the answer: `MD5OfMessageBody` is the digest of "the non-URL-encoded message body string"
/// (`SendMessageResult$MD5OfMessageBody`).
fn md5_hex(body: &str) -> String {
    Md5::digest(body.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Assert that `answer` is the envelope a SERVED call of `action` is answered with, and hand
/// back its document.
fn served_envelope(answer: &WireAnswer, case: &str, action: &str) -> Value {
    let document = query_document(answer, case);
    assert_eq!(
        (answer.status, query_envelope_name(&document)),
        (200, Some(format!("{action}Response"))),
        "case {case}: expected HTTP 200 under {action}Response, got {} with {}",
        answer.status,
        answer.body
    );
    assert!(
        document[format!("{action}Response")]
            .get(format!("{action}Result"))
            .is_some(),
        "case {case}: expected the answer's members under {action}Result, got {}",
        answer.body
    );
    assert!(
        query_member(&document, "RequestId").is_some_and(|id| !id.is_empty()),
        "case {case}: expected the ResponseMetadata to name the request, got {}",
        answer.body
    );
    document
}

/// Assert that `answer` is the document a REFUSED call is answered with, and hand back the
/// `(code, sentence)` it states.
fn refused_document(answer: &WireAnswer, case: &str, status: u16) -> (String, String) {
    let document = query_document(answer, case);
    assert_eq!(
        (
            answer.status,
            query_envelope_name(&document),
            query_member(&document, "Type"),
        ),
        (
            status,
            Some("Error".to_string()),
            Some(SENDER_FAULT.to_string())
        ),
        "case {case}: expected HTTP {status} under an Error stating the {SENDER_FAULT} fault, \
         got {} with {}",
        answer.status,
        answer.body
    );
    assert!(
        document["RequestId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "case {case}: expected the document to name the request beside its Error, got {}",
        answer.body
    );
    (
        document["Error"]["Code"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        document["Error"]["Message"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// A send placed in the query form is answered with the digest of the body it carried and
/// the id of the message the queue then hands over — so a client reading the envelope can
/// verify what it enqueued and correlate it with what it later receives.
///
/// The rows differ along the BYTES the digest and the body are taken from: ASCII, text
/// outside it, a long body, and one carrying the form's own separators.
#[tokio::test]
async fn a_send_states_the_digest_of_its_body_and_the_id_of_its_message() {
    let router = emulator();
    let standard = create_ok(&router, "query-json-digests", &json!({})).await;

    let bodies = [
        ("an ASCII body", "alpha".to_string()),
        ("text outside ASCII", "café — naïve".to_string()),
        ("a long body", "z".repeat(2048)),
        (
            "a body carrying the form's own separators",
            "a=b&c=d+e%2F".to_string(),
        ),
    ];

    for (case, body) in &bodies {
        let answer = query_call(
            &router,
            "SendMessage",
            &[param("QueueUrl", &standard), param("MessageBody", body)],
        )
        .await;
        let document = served_envelope(&answer, case, "SendMessage");
        let result = &document["SendMessageResponse"]["SendMessageResult"];
        assert_eq!(
            result["MD5OfMessageBody"].as_str(),
            Some(md5_hex(body).as_str()),
            "case {case}: expected the digest of the body as sent, got {}",
            answer.body
        );
        let minted = result["MessageId"].as_str().unwrap_or_default().to_string();
        assert!(
            !minted.is_empty(),
            "case {case}: expected the id the queue minted, got {}",
            answer.body
        );
        // The id the envelope named is the id of the message the queue hands over.
        let received = ok(
            &router,
            "ReceiveMessage",
            json!({"QueueUrl": standard, "MaxNumberOfMessages": 1}),
        )
        .await;
        let delivered = messages(&received);
        assert_eq!(
            (
                delivered.len(),
                delivered
                    .first()
                    .and_then(|message| message["MessageId"].as_str())
                    .unwrap_or_default(),
                delivered
                    .first()
                    .and_then(|message| message["Body"].as_str())
                    .unwrap_or_default(),
            ),
            (1, minted.as_str(), body.as_str()),
            "case {case}: expected the queue to hand over the message the envelope named, got \
             {received}"
        );
        ok(
            &router,
            "DeleteMessage",
            json!({
                "QueueUrl": standard,
                "ReceiptHandle": delivered[0]["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
    }
}

/// A FIFO send that names no message group is refused with that class's own document, and
/// the queue is left holding only the sends that DID name one — the configuration an API
/// Gateway stage fronting a FIFO queue reaches when its template renders no `MessageGroupId`.
///
/// The rows differ along what else the send carries: a body alone, a body and a
/// deduplication id, and a body outside ASCII — none of which supplies the group.
#[tokio::test]
async fn a_fifo_send_naming_no_group_is_refused_and_enqueues_nothing() {
    let router = emulator();
    let name = "query-json-groups.fifo";
    let url = create_ok(
        &router,
        name,
        &fifo_attributes(&[("ContentBasedDeduplication", "true")]),
    )
    .await;
    let group = "orders";

    let ungrouped: Vec<(&str, Vec<QueryField>)> = vec![
        (
            "a body alone",
            vec![param("QueueUrl", &url), param("MessageBody", "first")],
        ),
        (
            "a body and a deduplication id",
            vec![
                param("QueueUrl", &url),
                param("MessageBody", "second"),
                param("MessageDeduplicationId", "d-1"),
            ],
        ),
        (
            "a body outside ASCII",
            vec![param("QueueUrl", &url), param("MessageBody", "café")],
        ),
    ];

    for (case, fields) in &ungrouped {
        let answer = query_call(&router, "SendMessage", fields).await;
        let (code, sentence) = refused_document(&answer, case, 400);
        assert_eq!(
            (code.as_str(), sentence.as_str()),
            (
                MISSING_PARAMETER,
                missing_parameter_sentence("MessageGroupId").as_str()
            ),
            "case {case}: expected the absent-parameter class naming MessageGroupId, got {}",
            answer.body
        );
    }

    // The same sends naming a group are served, and the queue holds exactly those.
    let grouped = ["in a group", "in that group too"];
    for body in &grouped {
        let answer = query_call(
            &router,
            "SendMessage",
            &[
                param("QueueUrl", &url),
                param("MessageBody", body),
                param("MessageGroupId", group),
            ],
        )
        .await;
        let document = served_envelope(&answer, body, "SendMessage");
        assert!(
            query_member(&document, "SequenceNumber").is_some_and(|number| !number.is_empty()),
            "case {body}: expected the sequence number a FIFO queue states, got {}",
            answer.body
        );
    }
    assert_eq!(
        drained(&router, &url).await,
        grouped.map(str::to_string).to_vec(),
        "expected the queue to hold only the sends that named a group"
    );
}

/// Every message the queue at `url` holds, by body, in the order it hands them over.
async fn drained(router: &MultiServiceRouter, url: &str) -> Vec<String> {
    let received = ok(
        router,
        "ReceiveMessage",
        json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    messages(&received)
        .iter()
        .filter_map(|message| message["Body"].as_str())
        .map(ToString::to_string)
        .collect()
}

/// WHICH serialization one and the same call is answered in is the caller's ask: the JSON
/// documents for a request whose `Accept` names `application/json`, and this form's own XML
/// for one that asked for nothing in particular — an old SDK, the only kind that sends this
/// form without being asked to.
///
/// The rows span how a request states what it accepts, and each is driven on BOTH a served
/// call and a refused one, so neither half of the envelope can be negotiated on its own.
#[tokio::test]
async fn the_serialization_is_the_one_the_caller_asked_for() {
    let router = emulator();
    let url = create_ok(&router, "query-json-negotiated", &json!({})).await;
    let absent = expected_url("query-json-negotiated-never-created");

    // (case, what the request accepts, whether the answer is the JSON document)
    let rows: [(&str, Option<&str>, bool); 5] = [
        ("a caller asking for JSON", Some(QUERY_JSON_CONTENT_TYPE), true),
        (
            "a caller asking for JSON with a parameter",
            Some("application/json; q=0.8"),
            true,
        ),
        ("a caller asking for nothing at all", None, false),
        ("a caller that accepts anything", Some("*/*"), false),
        ("a caller asking for this form's own XML", Some(XML_CONTENT_TYPE), false),
    ];

    for (case, accepted, as_json) in rows {
        let sent = query_call_accepting(
            &router,
            accepted,
            "SendMessage",
            &[param("QueueUrl", &url), param("MessageBody", "negotiated")],
        )
        .await;
        let refused = query_call_accepting(
            &router,
            accepted,
            "SendMessage",
            &[param("QueueUrl", &absent), param("MessageBody", "negotiated")],
        )
        .await;
        assert_eq!(
            (sent.status, refused.status),
            (200, 400),
            "case {case:?}: the serialization asked for may not change what the call answers, \
             got {} and {}",
            sent.body,
            refused.body
        );
        match as_json {
            true => {
                let served = served_envelope(&sent, case, "SendMessage");
                assert!(
                    query_member(&served, "MessageId").is_some_and(|id| !id.is_empty()),
                    "case {case:?}: expected the id the queue minted, got {}",
                    sent.body
                );
                let (code, sentence) = refused_document(&refused, case, 400);
                assert!(
                    !code.is_empty() && !sentence.is_empty(),
                    "case {case:?}: expected the class and the sentence, got {}",
                    refused.body
                );
            }
            false => {
                for answer in [&sent, &refused] {
                    assert_eq!(
                        answer.content_type.as_deref(),
                        Some(XML_CONTENT_TYPE),
                        "case {case:?}: expected this form's own media type, got {:?} with {}",
                        answer.content_type,
                        answer.body
                    );
                    assert!(
                        answer.body.starts_with("<?xml") || answer.body.starts_with('<'),
                        "case {case:?}: expected this form's own XML document, got {}",
                        answer.body
                    );
                }
                assert!(
                    sent.body.contains("<SendMessageResponse")
                        && sent.body.contains("<MessageId>"),
                    "case {case:?}: expected the operation's own XML envelope, got {}",
                    sent.body
                );
                assert!(
                    refused.body.contains("<ErrorResponse")
                        && refused.body.contains("<Code>")
                        && refused.body.contains("<RequestId>"),
                    "case {case:?}: expected this form's own error envelope naming the request, \
                     got {}",
                    refused.body
                );
            }
        }
    }
}

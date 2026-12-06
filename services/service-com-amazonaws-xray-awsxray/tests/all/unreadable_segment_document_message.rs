// SPDX-License-Identifier: CC0-1.0

//! What `PutTraceSegments` SAYS about a submitted document it could not store — end to end
//! over the wire (the `Xray` harness in [`super::xray_wire`]).
//!
//! The rule under test: every per-document rejection's `Message` is the fixed text of its
//! rejection CLASS followed by the rejection's own `ErrorCode`, restated — nothing of the
//! request or of stored state reaches the sentence, and the code is its only variable part.
//! There are two classes of text:
//!
//! * a document that is READABLE JSON but is no segment or subsegment OBJECT is no entity at
//!   all, and is reported as "Invalid entity. ErrorCode: <code>";
//! * every other refused document was read as a segment — bytes that are no JSON document, a
//!   segment object whose member breaks a rule, a document whose trace is full — and is
//!   reported as "Invalid segment. ErrorCode: <code>".
//!
//! A document that is no entity, either way, carries no `Id`, because it named no entity to
//! key the rejection under, and takes the `ParseError` code; the call itself still answers
//! 200, since a per-document rejection is the only channel this operation has for a bad
//! document (`UnprocessedTraceSegment` carries `Id`, `ErrorCode` and `Message`, and the model
//! publishes no value set for either text,
//! `smithy_query(query="shape",shape="UnprocessedTraceSegment")`).
//!
//! The rows span what the rule generalises over: HOW the document fails — each JSON type that
//! is not an object (array, number, string, boolean, null), bytes that are no JSON document at
//! all (prose, a truncated object, nothing), and the member-rule classes of an entity the
//! service did read — so both texts are asserted beside each other over one batch.

use serde_json::{json, Value};

use service_com_amazonaws_xray_awsxray::state::{
    INVALID_ENTITY_MESSAGE_PREFIX, INVALID_SEGMENT_MESSAGE_PREFIX,
};

use super::xray_wire::{array, root_document, trace_id, Xray};

/// The code X-Ray gives a document it could not read as an entity, whichever way it failed to
/// be one.
const PARSE_ERROR: &str = "ParseError";

/// The instants the complete documents below carry: an interval in the past, read from no
/// clock, so what a case asserts follows from the documents alone.
const STARTED: f64 = 1_700_000_200.0;
const ENDED: f64 = 1_700_000_201.0;

/// The `Message` a rejection of `code` in the class `prefix` has to state.
fn message_for(prefix: &str, code: &str) -> String {
    format!("{prefix}{code}")
}

/// The `UnprocessedTraceSegment` entries of one answer, as (`Id`, `ErrorCode`, `Message`).
fn entries(body: &Value) -> Vec<(Option<&str>, Option<&str>, Option<&str>)> {
    array(body, "UnprocessedTraceSegments")
        .iter()
        .map(|value| {
            (
                value.get("Id").and_then(Value::as_str),
                value.get("ErrorCode").and_then(Value::as_str),
                value.get("Message").and_then(Value::as_str),
            )
        })
        .collect()
}

/// Every way a submitted document fails to be an entity at all, with the class text its
/// rejection is due: readable JSON that is no object is no ENTITY, and bytes that are no JSON
/// document were read as a SEGMENT.
fn unreadable_documents() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "text that is not JSON at all",
            "not a document".to_string(),
            INVALID_SEGMENT_MESSAGE_PREFIX,
        ),
        (
            "a truncated object",
            "{\"trace_id\": ".to_string(),
            INVALID_SEGMENT_MESSAGE_PREFIX,
        ),
        (
            "an empty document",
            String::new(),
            INVALID_SEGMENT_MESSAGE_PREFIX,
        ),
        (
            "an empty JSON array",
            "[]".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "a JSON array of entities",
            json!([{ "id": "aaaaaaaaaaaaaaaa" }]).to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "a JSON number",
            "42".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "a JSON string",
            "\"a segment\"".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "a JSON boolean",
            "true".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
        (
            "JSON null",
            "null".to_string(),
            INVALID_ENTITY_MESSAGE_PREFIX,
        ),
    ]
}

/// RULE: a document that is no entity is reported with the `ParseError` code and no `Id`, and
/// the call still answers 200 — worded as an invalid ENTITY when the document was readable
/// JSON and as an invalid SEGMENT when it was no JSON document at all.
#[tokio::test]
async fn a_document_that_is_no_entity_is_worded_by_whether_it_was_readable_json() {
    for (index, (case, document, prefix)) in unreadable_documents().into_iter().enumerate() {
        let xray = Xray::new();

        // One complete document beside it, so each row shows the batch still landed what it
        // could and the rejection is attributed to the unreadable document alone.
        let good_trace = trace_id(600 + u32::try_from(index).unwrap_or(0));
        let good = root_document(
            "9ab0000000000f01",
            &good_trace,
            "accepted",
            STARTED,
            Some(ENDED),
        )
        .to_string();

        let put = xray.put_segments(&[document.clone(), good]).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: a bad document must not fail the call, got {put:?}"
        );
        let answered = entries(&put.body);
        let expected = message_for(prefix, PARSE_ERROR);
        assert_eq!(
            answered,
            vec![(None, Some(PARSE_ERROR), Some(expected.as_str()))],
            "case {case:?}: expected exactly the unreadable document reported with the \
             Message {expected:?}, got {answered:?}"
        );

        // The complete document of the same batch landed, so the row is about the rejected
        // document rather than a call that stored nothing.
        let read = xray.batch_get(std::slice::from_ref(&good_trace), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: reading the accepted trace back must succeed, got {read:?}"
        );
        assert_eq!(
            array(&read.body, "Traces").len(),
            1,
            "case {case:?}: expected the accepted trace to be stored, got {:?}",
            read.body
        );
    }
}

/// RULE over the whole class, read in ONE batch: the entity text is stated for the document
/// that is readable JSON and no entity, and the segment text for every document the service
/// read as a segment — each followed by that entry's own code, restated.
#[tokio::test]
async fn each_rejection_class_leads_with_its_own_fixed_text() {
    let xray = Xray::new();

    // An entity whose `id` is not "a 64-bit identifier … in 16 hexadecimal digits", one with
    // no `name`, one that is readable JSON but no entity, and bytes that are no JSON document:
    // four rejections, two texts.
    let mut bad_id = root_document("zzzz", &trace_id(610), "bad-id", STARTED, Some(ENDED));
    bad_id["id"] = json!("not-hex");
    let mut nameless = root_document("9ab0000000000f02", &trace_id(611), "x", STARTED, Some(ENDED));
    nameless
        .as_object_mut()
        .expect("an object")
        .remove("name");

    let put = xray
        .put_segments(&[
            "[]".to_string(),
            bad_id.to_string(),
            nameless.to_string(),
            "not a document".to_string(),
        ])
        .await;
    assert_eq!(
        put.status, 200,
        "a batch of defective documents must still answer 200, got {put:?}"
    );

    let answered = entries(&put.body);
    let expected: Vec<(Option<&str>, Option<&str>, String)> = vec![
        (
            None,
            Some(PARSE_ERROR),
            message_for(INVALID_ENTITY_MESSAGE_PREFIX, PARSE_ERROR),
        ),
        (
            Some("not-hex"),
            Some("InvalidId"),
            message_for(INVALID_SEGMENT_MESSAGE_PREFIX, "InvalidId"),
        ),
        (
            Some("9ab0000000000f02"),
            Some("MissingName"),
            message_for(INVALID_SEGMENT_MESSAGE_PREFIX, "MissingName"),
        ),
        (
            None,
            Some(PARSE_ERROR),
            message_for(INVALID_SEGMENT_MESSAGE_PREFIX, PARSE_ERROR),
        ),
    ];
    assert_eq!(
        answered.len(),
        expected.len(),
        "expected one entry per defective document, got {answered:?}"
    );
    for (got, due) in answered.iter().zip(&expected) {
        assert_eq!(
            (got.0, got.1, got.2.unwrap_or_default()),
            (due.0, due.1, due.2.as_str()),
            "case {:?}: expected the Message {:?}, got {got:?}",
            due.1,
            due.2
        );
    }
}

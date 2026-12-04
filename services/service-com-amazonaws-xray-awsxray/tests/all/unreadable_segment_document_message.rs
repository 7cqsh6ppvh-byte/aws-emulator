// SPDX-License-Identifier: CC0-1.0

//! What `PutTraceSegments` SAYS about a submitted document it could not read at all — end to
//! end over the wire (the `Xray` harness in [`super::xray_wire`]).
//!
//! The rule under test: a submitted document is a SEGMENT, so every per-document rejection's
//! `Message` leads with the fixed text for a rejected segment and then restates the
//! rejection's own `ErrorCode` — "Invalid segment. ErrorCode: <code>" — whatever about the
//! document is at fault. A document that could not be read as an entity at all is the
//! `ParseError` class and carries no `Id`, because it named no entity to key the rejection
//! under; the call itself still answers 200, since a per-document rejection is the only
//! channel this operation has for a bad document (`UnprocessedTraceSegment` carries `Id`,
//! `ErrorCode` and `Message`, and the model publishes no value set for either text,
//! `smithy_query(query="shape",shape="UnprocessedTraceSegment")`).
//!
//! The rows span what the rule generalises over: HOW the document fails to be an entity (text
//! that is not JSON at all, a truncated object, and each JSON type that is not an object —
//! array, number, string, boolean, null), and they are read beside the member-rule classes of
//! the same batch, which carry the same fixed prefix with their own codes.

use serde_json::{json, Value};

use service_com_amazonaws_xray_awsxray::state::INVALID_SEGMENT_MESSAGE_PREFIX;

use super::xray_wire::{array, root_document, trace_id, Xray};

/// The code X-Ray gives a document it could not read as an entity.
const PARSE_ERROR: &str = "ParseError";

/// The instants the complete documents below carry: an interval in the past, read from no
/// clock, so what a case asserts follows from the documents alone.
const STARTED: f64 = 1_700_000_200.0;
const ENDED: f64 = 1_700_000_201.0;

/// The `Message` a rejection carrying `code` has to state.
fn message_for(code: &str) -> String {
    format!("{INVALID_SEGMENT_MESSAGE_PREFIX}{code}")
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

/// Every way a submitted document fails to be an entity at all.
fn unreadable_documents() -> Vec<(&'static str, String)> {
    vec![
        ("text that is not JSON at all", "not a document".to_string()),
        ("a truncated object", "{\"trace_id\": ".to_string()),
        ("a JSON array", json!([{ "id": "aaaaaaaaaaaaaaaa" }]).to_string()),
        ("a JSON number", "42".to_string()),
        ("a JSON string", "\"a segment\"".to_string()),
        ("a JSON boolean", "true".to_string()),
        ("JSON null", "null".to_string()),
        ("an empty document", String::new()),
    ]
}

/// RULE: every document that cannot be read as an entity is reported as an invalid SEGMENT
/// carrying the `ParseError` code and no `Id`, and the call still answers 200.
#[tokio::test]
async fn an_unreadable_document_is_reported_as_an_invalid_segment() {
    for (index, (case, document)) in unreadable_documents().into_iter().enumerate() {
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
        assert_eq!(
            answered,
            vec![(
                None,
                Some(PARSE_ERROR),
                Some(message_for(PARSE_ERROR).as_str())
            )],
            "case {case:?}: expected exactly the unreadable document reported as an invalid \
             segment, got {answered:?}"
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

/// RULE over the whole class: the fixed text is the SAME for a document that is no entity and
/// for one that is an entity whose member breaks a rule — only the restated code differs.
#[tokio::test]
async fn every_rejection_class_leads_with_the_same_fixed_text() {
    let xray = Xray::new();

    // An entity whose `id` is not "a 64-bit identifier … in 16 hexadecimal digits", one with
    // no `name`, and one that is no entity at all: three classes, one prefix.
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
        ])
        .await;
    assert_eq!(
        put.status, 200,
        "a batch of defective documents must still answer 200, got {put:?}"
    );

    let answered = entries(&put.body);
    assert_eq!(
        answered.len(),
        3,
        "expected one entry per defective document, got {answered:?}"
    );
    for (id, code, message) in &answered {
        let code = code.unwrap_or_default();
        let message = message.unwrap_or_default();
        assert_eq!(
            message,
            message_for(code),
            "case {id:?}: a rejection's Message restates its ErrorCode after the one fixed \
             text, got {message:?}"
        );
        assert!(
            message.starts_with(INVALID_SEGMENT_MESSAGE_PREFIX),
            "case {id:?}: expected the fixed text {INVALID_SEGMENT_MESSAGE_PREFIX:?}, got \
             {message:?}"
        );
    }
    let codes: Vec<&str> = answered
        .iter()
        .map(|(_, code, _)| code.unwrap_or_default())
        .collect();
    assert_eq!(
        codes,
        vec![PARSE_ERROR, "InvalidId", "MissingName"],
        "expected each document's own code, got {answered:?}"
    );
}

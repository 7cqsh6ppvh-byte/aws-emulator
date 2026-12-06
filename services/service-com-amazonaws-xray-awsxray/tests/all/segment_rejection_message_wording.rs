// SPDX-License-Identifier: CC0-1.0

//! How `PutTraceSegments` WORDS a per-document rejection, over every class of
//! fault a document can be rejected for — end to end over the wire (the `Xray`
//! harness in [`super::xray_wire`]).
//!
//! The rule under test: every `UnprocessedTraceSegment` states the fixed text of
//! its rejection CLASS followed by that entry's own `ErrorCode`, restated, and
//! there are two classes of text — `Invalid entity. ErrorCode: ` for a document
//! that is readable JSON but no segment or subsegment OBJECT, and
//! `Invalid segment. ErrorCode: ` for every document the service read as a
//! segment (bytes that are no JSON document, a member at fault, a trace with no
//! room). The model documents `UnprocessedTraceSegment$Message` only as "The
//! error message" and publishes no value set for it or for `ErrorCode`
//! (`smithy_query(query="shape",shape="com.amazonaws.xray#UnprocessedTraceSegment")`),
//! so the sentences below are recorded behaviour, written out here as literals
//! rather than read from the crate: a suite that borrowed the crate's own
//! constants would agree with whatever text the crate holds.
//!
//! The rows span what the rule generalises over — which class of fault the
//! document has and in which form it arrives: a document that is no segment
//! object at all, in each of the two forms that come to (readable JSON that is no
//! object, and bytes that are no JSON document), one whose documented required
//! member is absent, one whose member is present but unusable (the wrong JSON
//! type, an instant no trace can be recorded at, a value outside the form the
//! member documents, a nesting deeper than this service holds), and one whose
//! trace has no room left — the last of which no other suite words.
//!
//! Each way a document fails to be an ENTITY is enumerated in
//! [`super::unreadable_segment_document_message`], and the classes' codes are
//! pinned beside the rest of that contract in
//! [`super::segment_document_rejections`]; both read the text from the crate's
//! own constant, so this suite is the one that pins the text itself.

use serde_json::{json, Value};

use service_com_amazonaws_xray_awsxray::state::MAX_SEGMENTS_PER_TRACE;

use super::xray_wire::{array, root_document, trace_id, Answer, Xray};

/// The fixed text a rejection of a document read AS a segment leads with, as
/// X-Ray's recorded `PutTraceSegments` responses word it. Written out here, not
/// imported: this is the text under test.
const SEGMENT_MESSAGE_PREFIX: &str = "Invalid segment. ErrorCode: ";

/// The fixed text a rejection of a document that is readable JSON but no entity
/// at all leads with, likewise written out rather than imported.
const ENTITY_MESSAGE_PREFIX: &str = "Invalid entity. ErrorCode: ";

/// The instants the documents below carry: an interval in the past, read from no
/// clock, so what a case asserts follows from the documents alone.
const STARTED: f64 = 1_700_000_100.0;
const ENDED: f64 = 1_700_000_101.0;

/// One row: how the document is at fault, the document as submitted, and the
/// `ErrorCode` due for it.
struct Row {
    case: &'static str,
    document: String,
    code: &'static str,
    /// The fixed text the row's class is worded with.
    prefix: &'static str,
}

/// The `UnprocessedTraceSegment` entries of one answer.
fn unprocessed(answer: &Answer) -> &[Value] {
    array(&answer.body, "UnprocessedTraceSegments")
}

/// One complete segment document, the template a defective row spoils.
fn complete(trace: &str, id: &str) -> Value {
    root_document(id, trace, "svc", STARTED, Some(ENDED))
}

/// What one entry reports: its `ErrorCode` and its `Message`.
fn reported(entry: &Value) -> (Option<&str>, Option<&str>) {
    (
        entry.get("ErrorCode").and_then(Value::as_str),
        entry.get("Message").and_then(Value::as_str),
    )
}

/// Assert the sentence on `entry`: the code the row expects, and its class's
/// fixed text followed by that code restated.
fn assert_worded(case: &str, entry: &Value, expected_code: &str, prefix: &str) {
    let (code, message) = reported(entry);
    assert_eq!(
        code,
        Some(expected_code),
        "case {case:?}: expected ErrorCode {expected_code:?}, got {entry:?}"
    );
    let due = format!("{prefix}{expected_code}");
    assert_eq!(
        message,
        Some(due.as_str()),
        "case {case:?}: expected the Message {due:?}, got {message:?}"
    );
}

/// The documents that are no segment OBJECT at all, which is the parse class:
/// bytes that are no JSON document, worded as a rejected SEGMENT, and a JSON
/// value an object is not, worded as no ENTITY. The full enumeration of those
/// forms is the sibling suite's; these rows are here so each class the
/// recordings are about is pinned against the LITERAL text.
fn unreadable() -> Vec<Row> {
    [
        (
            "text that is not JSON",
            "not a document at all".to_string(),
            SEGMENT_MESSAGE_PREFIX,
        ),
        (
            "a JSON array of segment objects",
            json!([complete(&trace_id(501), "9ab0000000000501")]).to_string(),
            ENTITY_MESSAGE_PREFIX,
        ),
        ("a JSON double", "-0.5".to_string(), ENTITY_MESSAGE_PREFIX),
    ]
    .into_iter()
    .map(|(case, document, prefix)| Row {
        case,
        document,
        code: "ParseError",
        prefix,
    })
    .collect()
}

/// The documents that ARE segment objects but break a member rule: one row per
/// way a member can be at fault — absent, of the wrong JSON type, outside the
/// form the member documents, and a nesting deeper than this service holds.
fn member_faults() -> Vec<Row> {
    type Spoil = fn(&mut Value);
    let spoils: Vec<(&'static str, &'static str, Spoil)> = vec![
        ("name absent", "MissingName", |document| {
            drop_member(document, "name");
        }),
        ("trace_id absent", "MissingTraceId", |document| {
            drop_member(document, "trace_id");
        }),
        ("start_time absent", "MissingStartTime", |document| {
            drop_member(document, "start_time");
        }),
        (
            "neither end_time nor in_progress",
            "MissingEndTime",
            |document| {
                drop_member(document, "end_time");
            },
        ),
        ("name of the wrong JSON type", "InvalidName", |document| {
            document["name"] = json!(7);
        }),
        (
            "start_time of the wrong JSON type",
            "InvalidStartTime",
            |document| {
                document["start_time"] = json!("yesterday");
            },
        ),
        (
            "an end_time further from the epoch than a trace can be recorded at",
            "InvalidEndTime",
            |document| {
                document["end_time"] = json!(1e30);
            },
        ),
        ("an id that is not 16 hex digits", "InvalidId", |document| {
            document["id"] = json!("9ab01");
        }),
        (
            "a trace_id that is not of the documented form",
            "InvalidTraceId",
            |document| {
                document["trace_id"] = json!("not-a-trace-id");
            },
        ),
        (
            "subsegments nested deeper than this service holds",
            "InvalidSubsegments",
            |document| {
                document["subsegments"] = json!([deep_subsegment(32)]);
            },
        ),
    ];

    spoils
        .into_iter()
        .enumerate()
        .map(|(index, (case, code, spoil))| {
            let trace = trace_id(510 + u32::try_from(index).expect("the index fits"));
            let mut document = complete(&trace, &format!("9ab000000000{index:04x}"));
            spoil(&mut document);
            Row {
                case,
                document: document.to_string(),
                code,
                prefix: SEGMENT_MESSAGE_PREFIX,
            }
        })
        .collect()
}

/// Remove `member` from a document a row is spoiling.
fn drop_member(document: &mut Value, member: &str) {
    document
        .as_object_mut()
        .expect("a segment document is a JSON object")
        .remove(member);
}

/// A chain of `levels` nested subsegments, for the row whose nesting is deeper
/// than this service holds.
fn deep_subsegment(levels: usize) -> Value {
    let mut entity = json!({
        "id": "9ab0000000009999",
        "name": "leaf",
        "start_time": STARTED,
        "end_time": ENDED,
    });
    for level in 1..levels {
        entity = json!({
            "id": format!("9ab00000000099{level:02x}"),
            "name": format!("level-{level}"),
            "start_time": STARTED,
            "end_time": ENDED,
            "subsegments": [entity],
        });
    }
    entity
}

#[tokio::test]
async fn every_rejection_class_is_worded_with_its_own_fixed_sentence() {
    let xray = Xray::new();

    let rows: Vec<Row> = unreadable().into_iter().chain(member_faults()).collect();
    let documents: Vec<String> = rows.iter().map(|row| row.document.clone()).collect();
    let put = xray.put_segments(&documents).await;
    assert_eq!(
        put.status, 200,
        "a batch of defective documents still answers 200, got {put:?}"
    );
    let answered = unprocessed(&put);
    assert_eq!(
        answered.len(),
        rows.len(),
        "each of the {} defective documents needs its own entry, got {answered:?}",
        rows.len()
    );
    for (row, entry) in rows.iter().zip(answered) {
        assert_worded(row.case, entry, row.code, row.prefix);
    }
}

#[tokio::test]
async fn a_document_the_trace_has_no_room_for_is_worded_the_same_way() {
    let xray = Xray::new();
    let trace = trace_id(531);

    // Fill the trace to the cap on the documents ONE trace holds of a client's
    // own, in batches of what one call takes, so the next document is the first
    // the trace has no room for.
    let mut stored = 0;
    while stored < MAX_SEGMENTS_PER_TRACE {
        let batch = (MAX_SEGMENTS_PER_TRACE - stored).min(250);
        let documents: Vec<String> = (stored..stored + batch)
            .map(|position| complete(&trace, &format!("9ab0{position:012x}")).to_string())
            .collect();
        let put = xray.put_segments(&documents).await;
        assert_eq!(
            put.status, 200,
            "filling the trace to {MAX_SEGMENTS_PER_TRACE} must succeed, got {put:?}"
        );
        assert!(
            unprocessed(&put).is_empty(),
            "a batch within the cap is accepted whole, got {:?}",
            unprocessed(&put)
        );
        stored += batch;
    }

    let overflow = complete(&trace, "9abf000000000001");
    let put = xray.put_segments(&[overflow.to_string()]).await;
    assert_eq!(
        put.status, 200,
        "the document past the cap still answers 200, got {put:?}"
    );
    let answered = unprocessed(&put);
    assert_eq!(
        answered.len(),
        1,
        "exactly the document past the cap is reported, got {answered:?}"
    );
    assert_worded(
        "a trace with no room left",
        &answered[0],
        "LimitExceeded",
        SEGMENT_MESSAGE_PREFIX,
    );
}

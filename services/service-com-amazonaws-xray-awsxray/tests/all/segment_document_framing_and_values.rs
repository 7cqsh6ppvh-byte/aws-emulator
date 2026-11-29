// SPDX-License-Identifier: CC0-1.0

//! What a client gets back for a segment document it uploaded, and what the
//! members this service DERIVES from that document carry.
//!
//! `PutTraceSegments` takes "a string containing a JSON document defining one or
//! more segments or subsegments", and a `Segment` is "a segment from a trace
//! that has been ingested by the X-Ray service" whose document "can be compiled
//! from documents uploaded with `PutTraceSegments`"
//! (`smithy_query(query="shape",shape="com.amazonaws.xray#Segment")`). So a
//! reader does not hand back the bytes a producer happened to frame its upload
//! as: it renders the ENTITY the service took in. What that rendering carries is
//! every member the upload carried, with the value it carried; what it does not
//! carry is the upload's framing, because the framing is the reader's.
//!
//! Two things follow from that one rule, and each test below checks one of them
//! over the SAME table of uploads, whose rows differ along everything a producer
//! is free to choose and a reader does not keep: how it frames its JSON
//! (compact, spaced separators, or indented across lines), the order it names an
//! entity's members in, how it SPELLS an instant (whole seconds, a decimal
//! fraction, or the exponential form), and how fine the instants it recorded are
//! (two seconds apart, milliseconds apart, finer than a millisecond):
//!
//! * the document a reader answers with reports the uploaded entity in this
//!   service's own framing — so two producers that frame or spell one entity
//!   differently are answered with one rendering of it, carrying the values they
//!   each uploaded; and
//! * the members derived from it — `Trace$Duration`, `TraceSummary$Duration` and
//!   `TraceSummary$ResponseTime`, each documented as a length of time in seconds
//!   between two of the instants the documents recorded — are computed from those
//!   instants at the precision they were recorded with, so a sub-second span
//!   stays a sub-second span rather than collapsing to whole seconds.

use serde_json::Value;

use crate::xray_wire::{array, same_entity, trace_id, Xray};

/// One uploaded segment document: the bytes a producer sent, the document a
/// reader answers for it, and the two instants it recorded.
struct Submission {
    /// What this row is a case of.
    case: &'static str,
    /// The trace the document belongs to.
    trace: String,
    /// The document text, exactly as it travels on the wire.
    document: String,
    /// The document a reader answers with for it.
    answered: String,
    /// The `start_time` the document recorded.
    start: f64,
    /// The `end_time` it recorded.
    end: f64,
}

impl Submission {
    /// The span between the two instants this document recorded, which is what
    /// every duration derived from it covers.
    fn span(&self) -> f64 {
        self.end - self.start
    }
}

/// How close two seconds-valued answers have to be to be the same answer.
///
/// Instants this far into the epoch are held to about half a microsecond by a
/// JSON double, so a span computed from two of them carries that much slack —
/// and every span below is orders of magnitude larger than it, so a span
/// rounded to whole seconds (or dropped) still fails every row.
const TOLERANCE: f64 = 1e-5;

/// Whether `actual` answers `expected`, within [`TOLERANCE`].
fn answers(actual: Option<f64>, expected: f64) -> bool {
    actual.is_some_and(|actual| (actual - expected).abs() < TOLERANCE)
}

/// The table every test below drives: one row per framing, spelling and
/// precision a producer may record a segment with.
///
/// Each document names only members the `PutTraceSegments` documentation gives
/// for a segment — `id`, `name`, `trace_id`, `start_time`, `end_time` — beside
/// the `http` and `annotations` blocks of the segment document schema.
fn submissions() -> Vec<Submission> {
    let compact = trace_id(90);
    let spaced = trace_id(91);
    let millisecond = trace_id(92);
    let finer = trace_id(93);
    let indented = trace_id(94);
    vec![
        Submission {
            case: "a compact document whose instants are in the exponential form",
            document: format!(
                r#"{{"id":"1111111111111111","name":"orders-api","start_time":1.700000123E9,"trace_id":"{compact}","end_time":1.700000125E9,"http":{{"request":{{"url":"http://localhost/orders/o-1001","method":"GET"}},"response":{{"status":200}}}},"annotations":{{"order_id":"o-1001"}}}}"#
            ),
            answered: format!(
                r#"{{"id":"1111111111111111","name":"orders-api","start_time":1.700000123E9,"trace_id":"{compact}","end_time":1.700000125E9,"http":{{"request":{{"url":"http://localhost/orders/o-1001","method":"GET"}},"response":{{"status":200}}}},"annotations":{{"order_id":"o-1001"}}}}"#
            ),
            trace: compact,
            start: 1_700_000_123.0,
            end: 1_700_000_125.0,
        },
        Submission {
            // The SAME entity as the row above, but framed with a space after
            // every separator, with its members and its `http.request` members
            // named in another order, and with its instants spelled as whole
            // seconds: one entity, two producers' framings of it.
            case: "a spaced document whose instants are whole seconds",
            document: format!(
                r#"{{"trace_id": "{spaced}", "id": "2222222222222222", "name": "orders-api", "start_time": 1700000123, "end_time": 1700000125, "http": {{"request": {{"method": "GET", "url": "http://localhost/orders/o-1001"}}, "response": {{"status": 200}}}}, "annotations": {{"order_id": "o-1001"}}}}"#
            ),
            answered: format!(
                r#"{{"id":"2222222222222222","name":"orders-api","start_time":1.700000123E9,"trace_id":"{spaced}","end_time":1.700000125E9,"http":{{"request":{{"url":"http://localhost/orders/o-1001","method":"GET"}},"response":{{"status":200}}}},"annotations":{{"order_id":"o-1001"}}}}"#
            ),
            trace: spaced,
            start: 1_700_000_123.0,
            end: 1_700_000_125.0,
        },
        Submission {
            // The decimal, millisecond-accurate form the documentation gives for
            // an instant ("1480615200.010").
            case: "instants recorded a millisecond apart",
            document: format!(
                r#"{{"id":"3333333333333333","name":"orders-api","trace_id":"{millisecond}","start_time":1480615200.010,"end_time":1480615200.090}}"#
            ),
            answered: format!(
                r#"{{"id":"3333333333333333","name":"orders-api","start_time":1.48061520001E9,"trace_id":"{millisecond}","end_time":1.48061520009E9}}"#
            ),
            trace: millisecond,
            start: 1_480_615_200.010,
            end: 1_480_615_200.090,
        },
        Submission {
            case: "instants recorded finer than a millisecond apart",
            document: format!(
                r#"{{"id":"4444444444444444","name":"orders-api","trace_id":"{finer}","start_time":100.000125,"end_time":100.000875}}"#
            ),
            answered: format!(
                r#"{{"id":"4444444444444444","name":"orders-api","start_time":100.000125,"trace_id":"{finer}","end_time":100.000875}}"#
            ),
            trace: finer,
            start: 100.000_125,
            end: 100.000_875,
        },
        Submission {
            case: "a document framed across lines and indented",
            document: format!(
                "{{\n  \"trace_id\": \"{indented}\",\n  \"id\": \"5555555555555555\",\n  \
                 \"name\": \"orders-api\",\n  \"start_time\": 1.7000001E9,\n  \
                 \"end_time\": 1.7000003E9\n}}"
            ),
            answered: format!(
                r#"{{"id":"5555555555555555","name":"orders-api","start_time":1.7000001E9,"trace_id":"{indented}","end_time":1.7000003E9}}"#
            ),
            trace: indented,
            start: 1_700_000_100.0,
            end: 1_700_000_300.0,
        },
    ]
}

/// Ingest every row of [`submissions`] into `xray`, each document on its own
/// `PutTraceSegments` call, and answer with the rows.
async fn seeded(xray: &Xray) -> Vec<Submission> {
    let rows = submissions();
    for row in &rows {
        let put = xray.put_segments(std::slice::from_ref(&row.document)).await;
        assert_eq!(
            put.status, 200,
            "case {:?}: the document must be accepted, got {put:?}",
            row.case
        );
        assert!(
            array(&put.body, "UnprocessedTraceSegments").is_empty(),
            "case {:?}: the document is well formed, got {put:?}",
            row.case
        );
    }
    rows
}

/// The `Trace` `BatchGetTraces` answers for each row, in the rows' own order —
/// read in ONE call, which is what a client holding the ids of the traces it
/// just reported does.
async fn traces_of(xray: &Xray, rows: &[Submission]) -> Vec<Value> {
    let ids: Vec<String> = rows.iter().map(|row| row.trace.clone()).collect();
    let read = xray.batch_get(&ids, None).await;
    assert_eq!(
        read.status, 200,
        "BatchGetTraces must answer every requested id, got {read:?}"
    );
    rows.iter()
        .map(|row| {
            array(&read.body, "Traces")
                .iter()
                .find(|trace| trace.get("Id").and_then(Value::as_str) == Some(row.trace.as_str()))
                .cloned()
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: the trace {:?} must be answered for, got {read:?}",
                        row.case, row.trace
                    )
                })
        })
        .collect()
}

/// The one `Segment$Document` a `Trace` of these rows carries.
fn document_of(case: &str, trace: &Value) -> String {
    let documents: Vec<&str> = array(trace, "Segments")
        .iter()
        .filter_map(|segment| segment.get("Document").and_then(Value::as_str))
        .collect();
    let [document] = <[&str; 1]>::try_from(documents.as_slice()).unwrap_or_else(|_| {
        panic!("case {case:?}: one uploaded document is answered for once, got {documents:?}")
    });
    document.to_string()
}

#[tokio::test]
async fn a_reader_renders_the_uploaded_entity_in_this_services_own_framing() {
    // A reader answers with this service's rendering of the entity that was
    // uploaded: the members a reader leads with first, no whitespace between the
    // tokens, and each instant spelled as the double it is — carrying every
    // member the upload carried, with the value it carried, and never the
    // service's own clock in place of an instant the caller recorded.
    let xray = Xray::new();
    let rows = seeded(&xray).await;
    let traces = traces_of(&xray, &rows).await;

    for (row, trace) in rows.iter().zip(&traces) {
        let document = document_of(row.case, trace);
        assert_eq!(
            document, row.answered,
            "case {:?}: expected {}, got {document}",
            row.case, row.answered
        );
        assert!(
            same_entity(&document, &row.document),
            "case {:?}: the answer must report the uploaded entity {}, got {document}",
            row.case,
            row.document
        );

        // And the instants it carries are the ones the upload recorded, which is
        // what a client parsing what it read back reads.
        let parsed: Value = serde_json::from_str(&document)
            .unwrap_or_else(|_| panic!("case {:?}: the answer must be JSON", row.case));
        for (member, expected) in [("start_time", row.start), ("end_time", row.end)] {
            let actual = parsed.get(member).and_then(Value::as_f64);
            assert!(
                answers(actual, expected),
                "case {:?}: expected {member} {expected}, got {actual:?}",
                row.case
            );
        }
    }

    // The first two rows uploaded one entity in two framings, each spelling its
    // instants its own way, so both are answered with the same rendering of
    // them: what a reader answers follows from the entity, not from the framing
    // it arrived in.
    let spellings: Vec<String> = rows
        .iter()
        .take(2)
        .zip(&traces)
        .map(|(row, trace)| {
            let document = document_of(row.case, trace);
            serde_json::from_str::<Value>(&document)
                .ok()
                .and_then(|parsed| parsed.get("start_time").map(ToString::to_string))
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(
        spellings.first(),
        spellings.get(1),
        "one instant, uploaded in two spellings, must be answered in one, got {spellings:?}"
    );
}

#[tokio::test]
async fn the_durations_derived_from_a_document_keep_the_precision_it_recorded() {
    // `Trace$Duration` is "the length of time in seconds between the start time
    // of the earliest segment that started and the end time of the last segment
    // that completed", and `TraceSummary$ResponseTime` the same between the root
    // segment's own two instants — both computed from the instants the DOCUMENTS
    // recorded, at the precision they recorded them with. A trace whose segment
    // spans three quarters of a millisecond is reported as that span, not as no
    // span at all.
    let xray = Xray::new();
    let rows = seeded(&xray).await;
    let traces = traces_of(&xray, &rows).await;

    for (row, trace) in rows.iter().zip(&traces) {
        let duration = trace.get("Duration").and_then(Value::as_f64);
        assert!(
            answers(duration, row.span()),
            "case {:?}: expected Duration {}, got {duration:?}",
            row.case,
            row.span()
        );

        // The same span, through the other reader of the same instants: one
        // trace cannot be two lengths long.
        let summary = xray
            .summary_of(row.case, row.start - 1.0, row.end + 1.0, &row.trace)
            .await;
        for member in ["Duration", "ResponseTime"] {
            let reported = summary.get(member).and_then(Value::as_f64);
            assert!(
                answers(reported, row.span()),
                "case {:?}: expected {member} {}, got {reported:?}",
                row.case,
                row.span()
            );
        }
    }
}

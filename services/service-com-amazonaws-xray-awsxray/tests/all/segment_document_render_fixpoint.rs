// SPDX-License-Identifier: CC0-1.0

//! A reader's segment document is a FIXPOINT of ingest: uploading the document a
//! reader answered with is answered with that same document again.
//!
//! A reader of a stored segment renders the entity this service took in rather
//! than the bytes the upload was framed as, so the text it answers is already in
//! this service's own framing. Anything that reads a trace and reports it onward
//! — a relay, a replay of a captured trace, a client re-submitting a segment it
//! completed — hands that text back to `PutTraceSegments`, and what comes out
//! then has to be the same text: a rendering that moved on every round trip
//! would make the document a client reads depend on how many times the trace had
//! been carried rather than on what was recorded.
//!
//! The rows differ along the framing the FIRST upload arrived in — compact with
//! exponential instants, spaced with whole-second instants, and indented across
//! lines — because the fixpoint has to be reached from any of them, in one round
//! trip.

use serde_json::Value;

use crate::xray_wire::{array, same_entity, trace_id, Xray};

/// Upload `document` and answer with the one `Segment$Document` the trace
/// `trace` is then read back with.
async fn round_trip(xray: &Xray, case: &str, trace: &str, document: &str) -> String {
    let put = xray
        .put_segments(std::slice::from_ref(&document.to_string()))
        .await;
    assert_eq!(
        put.status, 200,
        "case {case:?}: the document must be accepted, got {put:?}"
    );
    assert!(
        array(&put.body, "UnprocessedTraceSegments").is_empty(),
        "case {case:?}: the document is well formed, got {put:?}"
    );

    let read = xray.batch_get(&[trace.to_string()], None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the trace must be readable, got {read:?}"
    );
    let documents: Vec<&str> = array(&read.body, "Traces")
        .iter()
        .flat_map(|held| array(held, "Segments"))
        .filter_map(|segment| segment.get("Document").and_then(Value::as_str))
        .collect();
    let [answered] = <[&str; 1]>::try_from(documents.as_slice()).unwrap_or_else(|_| {
        panic!("case {case:?}: the one uploaded entity is answered for once, got {documents:?}")
    });
    answered.to_string()
}

#[tokio::test]
async fn the_document_a_reader_answered_is_uploaded_and_answered_unchanged() {
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a compact upload whose instants are exponential",
            trace_id(70),
            format!(
                r#"{{"id":"1111111111111111","name":"relayed","start_time":1.700000123E9,"trace_id":"{trace}","end_time":1.700000125E9,"http":{{"request":{{"url":"http://localhost/orders","method":"GET"}},"response":{{"status":200}}}}}}"#,
                trace = trace_id(70)
            ),
        ),
        (
            "a spaced upload whose instants are whole seconds",
            trace_id(71),
            format!(
                r#"{{"trace_id": "{trace}", "id": "2222222222222222", "name": "relayed", "start_time": 1700000123, "end_time": 1700000125, "annotations": {{"order_id": "o-1001"}}}}"#,
                trace = trace_id(71)
            ),
        ),
        (
            "an upload framed across lines and indented",
            trace_id(72),
            format!(
                "{{\n  \"name\": \"relayed\",\n  \"id\": \"3333333333333333\",\n  \
                 \"trace_id\": \"{trace}\",\n  \"start_time\": 100.5,\n  \"end_time\": 100.75,\n  \
                 \"subsegments\": [\n    {{\n      \"name\": \"inner\",\n      \
                 \"id\": \"4444444444444444\",\n      \"start_time\": 100.55,\n      \
                 \"end_time\": 100.6\n    }}\n  ]\n}}",
                trace = trace_id(72)
            ),
        ),
    ];

    for (case, trace, uploaded) in rows {
        let xray = Xray::new();
        let answered = round_trip(&xray, case, &trace, &uploaded).await;
        assert!(
            same_entity(&answered, &uploaded),
            "case {case:?}: the answer must report the uploaded entity {uploaded}, got {answered}"
        );

        // The answered document, uploaded again under the same ids, replaces the
        // record it came from — and is answered with itself.
        let again = round_trip(&xray, case, &trace, &answered).await;
        assert_eq!(
            again, answered,
            "case {case:?}: a reader's own document must be answered unchanged, got {again}"
        );
    }
}

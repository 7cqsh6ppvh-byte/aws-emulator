// SPDX-License-Identifier: CC0-1.0

//! What an INGEST call that carries no entry in its batch is answered, end to
//! end over the wire (the `Xray` harness in [`super::xray_wire`]).
//!
//! One rule: an ingest whose required batch member carries NO entry submits
//! nothing, so the call is a mistake in the request rather than the ingest of an
//! empty batch — it is refused with HTTP 400 and the `InvalidRequestException`
//! error shape (`x-amzn-errortype` names it), carrying the operation's own fixed
//! sentence, and it writes nothing into the store. The two ingests of this
//! service are `PutTraceSegments` and `PutTelemetryRecords`; both model their
//! batch member required and neither carries a modelled length bound
//! (`smithy_query(query="closure",operation="PutTraceSegments,PutTelemetryRecords",
//! model_path="services/service-com-amazonaws-xray-awsxray/smithy-model/com-amazonaws-xray-awsxray.json")`).
//!
//! The rows differ along what the rule generalises over: WHICH ingest is called,
//! and what else the request carries beside the empty batch (nothing, one
//! reporter member, every reporter member, an empty-string one) — none of which
//! makes an empty batch a submission. The same tables assert the other side of
//! the rule: the identical request carrying ONE entry is accepted and stored.

use serde_json::{json, Value};
use service_com_amazonaws_xray_awsxray::ops::put_telemetry_records::EMPTY_BATCH_MESSAGE as EMPTY_TELEMETRY_MESSAGE;
use service_com_amazonaws_xray_awsxray::ops::put_trace_segments::EMPTY_BATCH_MESSAGE as EMPTY_SEGMENTS_MESSAGE;
use service_com_amazonaws_xray_awsxray::state::TelemetrySource;
use service_com_amazonaws_xray_awsxray::ComAmazonawsXrayAwsxrayState;

use super::xray_wire::{array, root_document, trace_id, Answer, Xray, ALIGNED};

/// The error shape both refusals carry, as `x-amzn-errortype` names it.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// Whether an answer is the modelled refusal of an invalid request carrying
/// `message` and nothing else of the operation's output.
fn refused_with(answered: &Answer, message: &str) -> bool {
    answered.status == 400
        && answered
            .error_type
            .as_deref()
            .is_some_and(|shape| shape.contains(INVALID_REQUEST))
        && answered.message() == Some(message)
}

// =============================================================================
// 1. PutTraceSegments: an empty document list is refused and stores nothing
// =============================================================================

/// One `PutTraceSegments` call: the label and the documents it submits.
type SegmentRow = (&'static str, Vec<String>);

/// The documents one complete root segment is submitted as.
fn one_document(n: u32) -> Vec<String> {
    let start = ALIGNED + f64::from(n);
    vec![root_document(
        &format!("{n:016x}"),
        &trace_id(n),
        "svc",
        start,
        Some(start + 0.5),
    )
    .to_string()]
}

#[tokio::test]
async fn an_empty_document_list_is_refused_and_ingests_nothing() {
    // Rows differ along how many documents the batch carries: none — the rule's
    // case — and the same call carrying one, which must still be accepted.
    let rows: Vec<SegmentRow> = vec![
        ("an empty document list", Vec::new()),
        ("one complete document", one_document(1)),
    ];

    for (label, documents) in rows {
        let xray = Xray::new();
        let answered = xray.put_segments(&documents).await;
        let window = (ALIGNED - 60.0, ALIGNED + 600.0);
        let read = xray.summaries(window.0, window.1, None).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: the summaries must be readable, got {read:?}"
        );
        let ingested = array(&read.body, "TraceSummaries").len();

        if documents.is_empty() {
            assert!(
                refused_with(&answered, EMPTY_SEGMENTS_MESSAGE),
                "case {label:?}: expected 400 {INVALID_REQUEST} {EMPTY_SEGMENTS_MESSAGE:?}, got \
                 {answered:?}"
            );
            assert!(
                answered.get("UnprocessedTraceSegments").is_null(),
                "case {label:?}: a refused call reports no UnprocessedTraceSegments, got {:?}",
                answered.body
            );
            assert_eq!(
                ingested, 0,
                "case {label:?}: a refused call must ingest nothing, got {read:?}"
            );
        } else {
            assert_eq!(
                answered.status, 200,
                "case {label:?}: a batch carrying a document must be accepted, got {answered:?}"
            );
            assert_eq!(
                ingested,
                documents.len(),
                "case {label:?}: expected {} ingested traces, got {read:?}",
                documents.len()
            );
        }
    }
}

// =============================================================================
// 2. PutTelemetryRecords: an empty record list is refused and stores nothing
// =============================================================================

/// One `PutTelemetryRecords` call: the label, the reporter members it carries
/// and how many records it submits.
type TelemetryRow = (&'static str, Vec<(&'static str, &'static str)>, usize);

/// The request body for `records` records from the reporter `source`.
fn telemetry_body(source: &[(&str, &str)], records: usize) -> Value {
    let submitted: Vec<Value> = (0..records)
        .map(|step| {
            #[allow(clippy::cast_precision_loss)]
            let offset = step as f64;
            json!({"Timestamp": ALIGNED + offset})
        })
        .collect();
    let mut body = json!({"TelemetryRecords": submitted});
    for (member, value) in source {
        body[*member] = json!(value);
    }
    body
}

#[tokio::test]
async fn an_empty_record_list_is_refused_and_records_nothing() {
    // Rows differ along what identifies the reporter beside the empty batch —
    // nothing, one member, every member, an empty-string member — and along the
    // batch itself: the last row carries one record, which is accepted.
    let rows: Vec<TelemetryRow> = vec![
        ("an empty batch and no reporter member", Vec::new(), 0),
        (
            "an empty batch from an EC2 reporter",
            vec![("EC2InstanceId", "i-0123456789abcdef")],
            0,
        ),
        (
            "an empty batch naming every reporter member",
            vec![
                ("EC2InstanceId", "i-0abcdef012345678"),
                ("Hostname", "worker-1.internal"),
                ("ResourceARN", "arn:aws:ecs:us-east-1:123456789012:task/abc"),
            ],
            0,
        ),
        (
            "an empty batch whose reporter members are empty strings",
            vec![("EC2InstanceId", ""), ("Hostname", "")],
            0,
        ),
        (
            "one record from an EC2 reporter",
            vec![("EC2InstanceId", "i-0123456789abcdef")],
            1,
        ),
    ];

    for (label, source, records) in rows {
        let (xray, engine) = Xray::with_engine();
        let answered = xray
            .call("/TelemetryRecords", &telemetry_body(&source, records))
            .await;
        let find = |member: &str| {
            source
                .iter()
                .find(|(name, _)| *name == member)
                .map(|(_, value)| *value)
        };
        let reporter = TelemetrySource::new(
            find("EC2InstanceId"),
            find("Hostname"),
            find("ResourceARN"),
        );
        let stored = engine
            .state::<ComAmazonawsXrayAwsxrayState>()
            .lock()
            .telemetry
            .get(&reporter)
            .map_or(0, |held| held.records.len());

        if records == 0 {
            assert!(
                refused_with(&answered, EMPTY_TELEMETRY_MESSAGE),
                "case {label:?}: expected 400 {INVALID_REQUEST} {EMPTY_TELEMETRY_MESSAGE:?}, got \
                 {answered:?}"
            );
            assert_eq!(
                stored, 0,
                "case {label:?}: a refused call must write no reporting source, got {stored} \
                 stored records"
            );
        } else {
            assert_eq!(
                answered.status, 200,
                "case {label:?}: a batch carrying a record must be accepted, got {answered:?}"
            );
            assert_eq!(
                stored, records,
                "case {label:?}: expected {records} stored records, got {stored}"
            );
        }
    }
}

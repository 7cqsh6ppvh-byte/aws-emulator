// SPDX-License-Identifier: CC0-1.0

//! The FORM of the `RecordId` the ingestion operations answer with, over the real
//! `awsJson1_1` wire.
//!
//! The rule: Firehose answers every record it accepts with an opaque `RecordId` written as
//! a padded standard-base64 word — the alphabet's `A`-`Z`, `a`-`z`, `0`-`9`, `+` and `/`
//! with trailing `=` padding — far longer than 64 characters, one distinct value per
//! accepted record, and the same form whether the record arrived through `PutRecord` or as
//! one entry of a `PutRecordBatch`: `PutRecordOutput$RecordId` and
//! `PutRecordBatchResponseEntry$RecordId` are the one `PutResponseRecordId` shape
//! (`smithy_query(query="operation",operation="PutRecord,PutRecordBatch")`), which the
//! model bounds at one character and gives no character set, so the form is the service's.
//!
//! The table spans what the rule generalises over and what it must not depend on: the
//! operation, the number of records in one call, the size of the payload — the empty record
//! and the largest one the model admits are both rows, `Record$Data` being `@length` min 0
//! max 1024000 (`smithy_query(query="shape",shape="Record")`) — the byte values it carries,
//! repeated identical payloads within one call, and the stream it is put to. The id is also
//! read back off the buffer each record was stored under, so what the caller got is the
//! identity the record really has.
//!
//! The harness is [`crate::delivery_stream_lifecycle`]', reused rather than copied.

use std::collections::BTreeSet;

use base64::Engine as _;
use serde_json::{json, Value};

use super::delivery_stream_lifecycle::Emulator;

/// The stream the single puts go to, which a batch is also put to.
const SINGLE_STREAM: &str = "record-id-single";

/// The stream the batches go to, so no row's ids can come from one stream's own counting.
const BATCH_STREAM: &str = "record-id-batch";

/// The shortest `RecordId` this suite accepts as the long token Firehose hands out: a
/// Firehose `RecordId` is comfortably longer than this, and anything at or below it is the
/// short identifier class the service does not use.
const MIN_RECORD_ID_CHARS: usize = 64;

/// One row of the table: the payloads one call carries, and which ingestion operation
/// carries them.
struct Case {
    /// The case label every assertion names.
    case: &'static str,
    stream: &'static str,
    /// The record payloads, in the order the call carries them. A `PutRecord` row carries
    /// exactly one.
    payloads: Vec<Vec<u8>>,
    /// Whether the row goes through `PutRecordBatch`.
    batch: bool,
}

/// The table.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a single one-byte record",
            stream: SINGLE_STREAM,
            payloads: vec![b"a".to_vec()],
            batch: false,
        },
        Case {
            case: "a single record of a few bytes of text",
            stream: SINGLE_STREAM,
            payloads: vec![b"hello\n".to_vec()],
            batch: false,
        },
        Case {
            case: "a single empty record, the smallest Data the model admits",
            stream: SINGLE_STREAM,
            payloads: vec![Vec::new()],
            batch: false,
        },
        Case {
            case: "a single record carrying every byte value, NUL included",
            stream: SINGLE_STREAM,
            payloads: vec![(0..=u8::MAX).collect()],
            batch: false,
        },
        Case {
            case: "a single record of 1,024,000 bytes, the largest Data the model admits",
            stream: SINGLE_STREAM,
            payloads: vec![vec![b'x'; 1_024_000]],
            batch: false,
        },
        Case {
            case: "a batch of one record",
            stream: BATCH_STREAM,
            payloads: vec![b"only".to_vec()],
            batch: true,
        },
        Case {
            case: "a batch of three records carrying the same bytes",
            stream: BATCH_STREAM,
            payloads: vec![b"same".to_vec(); 3],
            batch: true,
        },
        Case {
            case: "a batch of ten records of growing size",
            stream: BATCH_STREAM,
            payloads: (0..10).map(|power| vec![b'y'; 1 << power]).collect(),
            batch: true,
        },
        Case {
            case: "a batch on the stream the single puts went to",
            stream: SINGLE_STREAM,
            payloads: vec![b"p".to_vec(), b"q".to_vec()],
            batch: true,
        },
    ]
}

/// A record body, base64 as the wire blob requires.
fn record(payload: &[u8]) -> Value {
    json!({ "Data": aws_smithy_types::base64::encode(payload) })
}

/// The `RecordId`s one case's call answered, in the order it carried its payloads.
async fn ingested(emulator: &Emulator, case: &Case) -> Vec<String> {
    if case.batch {
        let (status, answered) = emulator
            .call(
                "PutRecordBatch",
                json!({
                    "DeliveryStreamName": case.stream,
                    "Records": case.payloads.iter().map(|payload| record(payload))
                        .collect::<Vec<Value>>(),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: the batch must be accepted, got {answered:?}",
            case.case
        );
        assert_eq!(
            answered["FailedPutCount"],
            json!(0),
            "case {:?}: every record was accepted, got {answered:?}",
            case.case
        );
        let entries = answered["RequestResponses"]
            .as_array()
            .unwrap_or_else(|| panic!("case {:?}: RequestResponses is a list", case.case));
        assert_eq!(
            entries.len(),
            case.payloads.len(),
            "case {:?}: one entry per record, got {answered:?}",
            case.case
        );
        entries
            .iter()
            .map(|entry| {
                entry["RecordId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!(
                            "case {:?}: every accepted entry carries a RecordId, got {entry:?}",
                            case.case
                        )
                    })
                    .to_string()
            })
            .collect()
    } else {
        let (status, answered) = emulator
            .call(
                "PutRecord",
                json!({
                    "DeliveryStreamName": case.stream,
                    "Record": record(&case.payloads[0]),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: the put must be accepted, got {answered:?}",
            case.case
        );
        vec![answered["RecordId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: an accepted put answers a RecordId, got {answered:?}",
                    case.case
                )
            })
            .to_string()]
    }
}

/// The bytes `id` is the base64 of, having checked `id` IS a padded standard-base64 word
/// longer than [`MIN_RECORD_ID_CHARS`].
///
/// Every check here is about the form of the token and none about its value: the value is
/// per-record and per-run.
fn decoded(case: &str, id: &str) -> Vec<u8> {
    assert!(
        id.len() > MIN_RECORD_ID_CHARS,
        "case {case:?}: expected a RecordId longer than {MIN_RECORD_ID_CHARS} characters, got \
         {} in {id:?}",
        id.len()
    );
    assert!(
        id.len().is_multiple_of(4),
        "case {case:?}: expected a base64 word of whole four-character quanta, got {} \
         characters in {id:?}",
        id.len()
    );
    let body = id.trim_end_matches('=');
    assert!(
        body.len() < id.len(),
        "case {case:?}: expected a PADDED base64 RecordId, got {id:?}"
    );
    assert!(
        body.chars()
            .all(|written| written.is_ascii_alphanumeric() || written == '+' || written == '/'),
        "case {case:?}: expected the standard base64 alphabet (A-Z a-z 0-9 + /), got {id:?}"
    );
    base64::engine::general_purpose::STANDARD
        .decode(id)
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: expected a RecordId that decodes as padded standard base64, got \
                 {id:?} ({error})"
            )
        })
}

#[tokio::test]
async fn every_accepted_record_is_answered_a_long_padded_base64_record_id() {
    let emulator = Emulator::new();
    for stream in [SINGLE_STREAM, BATCH_STREAM] {
        emulator.create_stream(stream, None).await;
    }
    for stream in [SINGLE_STREAM, BATCH_STREAM] {
        emulator.await_active(stream).await;
    }

    let cases = cases();
    // Every id the table's calls answered, and what each decodes to, so the form can be
    // compared ACROSS the rows: one generator feeds both operations, so a batch entry and a
    // single put are indistinguishable in form.
    let mut answered: Vec<(&str, String)> = Vec::new();
    let mut lengths: BTreeSet<(usize, usize)> = BTreeSet::new();
    for case in &cases {
        for id in ingested(&emulator, case).await {
            let bytes = decoded(case.case, &id);
            lengths.insert((id.len(), bytes.len()));
            answered.push((case.case, id));
        }
    }

    assert_eq!(
        lengths.len(),
        1,
        "every RecordId is the same length, whichever operation and payload it was minted \
         for, got (characters, decoded bytes) {lengths:?}"
    );

    let distinct: BTreeSet<&str> = answered.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(
        distinct.len(),
        answered.len(),
        "every accepted record gets a RecordId of its own: {} ids over {} records, \
         {answered:?}",
        distinct.len(),
        answered.len()
    );

    // The id the caller got is the identity the record was really stored under, so a client
    // that correlates on it is correlating on the buffered record and not on a token the
    // response invented.
    for stream in [SINGLE_STREAM, BATCH_STREAM] {
        let buffered: BTreeSet<String> = emulator
            .buffered(stream)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        for (case, id) in answered
            .iter()
            .filter(|(case, _)| cases.iter().any(|row| row.case == *case && row.stream == stream))
        {
            assert!(
                buffered.contains(id),
                "case {case:?}: expected {id:?} to be the id {stream} buffered the record \
                 under, it holds {buffered:?}"
            );
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for reading a stored read set's data back (`GetReadSet`).
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns, the upload helpers are `multipart_read_set_uploads`' and
//! the part and data-read helpers are `read_set_upload_parts`'.
//!
//! The rules under test, over the parts a read set can be formed from:
//!
//! * a read of a read set's data REPORTS: it answers the bytes the part it names was
//!   ingested with and leaves what every later caller sees unchanged — the same read
//!   repeated answers the same bytes, and the read set's own metadata is the same document
//!   before and after a read, a refused read included;
//! * every read is resolved against the one read set the request names inside the one
//!   sequence store it names, so read sets holding different bytes under the same part
//!   number each serve their own, and a read set addressed through a store that does not
//!   hold it is the not-found refusal;
//! * the operation computes its answer from that stored state, so no input — served or
//!   refused — is answered as an operation this emulator has not implemented.

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::{
    READ_SET_FILE_INDEX, READ_SET_NOT_FOUND_MESSAGE, READ_SET_PART_NOT_FOUND_MESSAGE,
    READ_SET_STATUS_ACTIVE, SEQUENCE_STORE_NOT_FOUND_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_store, create_upload, created_upload_id, emulator_holding_its_engine,
};
use crate::private_workflow_runs::{call, error_code, POLL_INTERVAL, SETTLE_DEADLINE};
use crate::read_set_upload_parts::{complete_upload, get_read_set, parts_list, upload_all};

/// FASTQ records the rows below upload, each distinct from the others so a read serving
/// the wrong part cannot pass for the right one.
const ONE_READ: &[u8] = b"@one\nACGT\n+\nIIII\n";
const TWO_READS: &[u8] = b"@two/a\nACGTAC\n+\nIIIIII\n@two/b\nTTGG\n+\nIIII\n";
const FORWARD: &[u8] = b"@pair/1\nAAAACCCC\n+\nIIIIIIII\n";
const REVERSE: &[u8] = b"@pair/2\nGGGGTTTT\n+\nIIIIIIII\n";
const LONGER: &[u8] = b"@long\nACGTACGTACGTACGTACGTACGTACGTACGT\n+\nIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n";

/// `GET /sequencestore/{store}/readset/{id}/metadata`.
async fn read_set_metadata(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    read_set_id: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/sequencestore/{sequence_store_id}/readset/{read_set_id}/metadata"),
        None,
    )
    .await
}

/// The read set's metadata document once it reports `READ_SET_STATUS_ACTIVE`.
///
/// Polling rather than sleeping a fixed span: the status is owed to the clock, so what is
/// waited on is the condition and not a span of wall clock.
pub(crate) async fn await_active(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    read_set_id: &str,
) -> Value {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = read_set_metadata(router, sequence_store_id, read_set_id).await;
        assert_eq!(
            status, 200,
            "read set {read_set_id}: expected 200 from GetReadSetMetadata, got {body:?}"
        );
        if body.get("status").and_then(Value::as_str) == Some(READ_SET_STATUS_ACTIVE) {
            return body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "read set {read_set_id}: expected status {READ_SET_STATUS_ACTIVE} within \
             {SETTLE_DEADLINE:?}, last read {body:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Form one read set inside `store` out of `parts` — initiate an upload, upload every
/// part, complete it — and answer its id once the read set is active.
pub(crate) async fn form_read_set(
    router: &MultiServiceRouter,
    case: &str,
    store: &str,
    parts: &[(&'static str, i32, Vec<u8>)],
) -> String {
    let (status, body) = create_upload(
        router,
        store,
        &json!({
            "name": case,
            "sourceFileType": "FASTQ",
            "subjectId": "subject-data-read",
            "sampleId": "sample-data-read",
        }),
    )
    .await;
    let upload = created_upload_id(case, status, &body);
    let listed = upload_all(router, case, store, &upload, parts).await;
    let (status, body) = complete_upload(router, store, &upload, &parts_list(&listed)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CompleteMultipartReadSetUpload, got {body:?}"
    );
    let read_set = body
        .get("readSetId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the completion carried no readSetId, got {body:?}"))
        .to_string();
    await_active(router, store, &read_set).await;
    read_set
}

/// Every answer a data read gives is one this emulator computed for the request: never the
/// answer of an operation it has not implemented.
fn assert_answered_from_state(case: &str, status: u16, body: &Value) {
    assert_ne!(
        status, 501,
        "case {case:?}: a data read must be answered from the read set's stored state, \
         got {status} {body:?}"
    );
    assert_ne!(
        error_code(body),
        "NotImplemented",
        "case {case:?}: a data read must be answered from the read set's stored state, \
         got {body:?}"
    );
}

/// A row of the repeated-read table: the parts one read set is formed from, and the
/// (file, part number, bytes) reads that must each answer those bytes.
struct RepeatCase {
    case: &'static str,
    parts: Vec<(&'static str, i32, Vec<u8>)>,
    /// Which file each read names — `None` for a read that names none.
    reads: Vec<(Option<&'static str>, i32, Vec<u8>)>,
}

/// The table: one row per way the parts of a read set can differ — how many parts formed
/// one file, how long those parts are, how many source files the read set holds, and
/// whether the read names the file or leaves it to default.
fn repeat_cases() -> Vec<RepeatCase> {
    vec![
        RepeatCase {
            case: "one part of one source",
            parts: vec![("SOURCE1", 1, ONE_READ.to_vec())],
            reads: vec![
                (Some("SOURCE1"), 1, ONE_READ.to_vec()),
                (None, 1, ONE_READ.to_vec()),
            ],
        },
        RepeatCase {
            case: "three parts of one source, of different lengths",
            parts: vec![
                ("SOURCE1", 1, ONE_READ.to_vec()),
                ("SOURCE1", 2, TWO_READS.to_vec()),
                ("SOURCE1", 3, LONGER.to_vec()),
            ],
            reads: vec![
                (Some("SOURCE1"), 1, ONE_READ.to_vec()),
                (Some("SOURCE1"), 2, TWO_READS.to_vec()),
                (Some("SOURCE1"), 3, LONGER.to_vec()),
                (None, 2, TWO_READS.to_vec()),
            ],
        },
        RepeatCase {
            case: "a paired read set, one part of each source",
            parts: vec![
                ("SOURCE1", 1, FORWARD.to_vec()),
                ("SOURCE2", 1, REVERSE.to_vec()),
            ],
            reads: vec![
                (Some("SOURCE1"), 1, FORWARD.to_vec()),
                (Some("SOURCE2"), 1, REVERSE.to_vec()),
                (None, 1, FORWARD.to_vec()),
            ],
        },
    ]
}

/// How many times each read of the table is repeated: enough that a read which consumed
/// or moved what it reported would answer differently on a later call.
const READS_PER_CASE: usize = 3;

#[tokio::test]
async fn repeated_reads_of_a_read_sets_data_answer_the_same_bytes_and_change_nothing() {
    let (router, _engine) = emulator_holding_its_engine();

    for row in repeat_cases() {
        let case = row.case;
        let store = create_store(&router, case).await;
        let read_set = form_read_set(&router, case, &store, &row.parts).await;
        let before = read_set_metadata(&router, &store, &read_set).await;

        for round in 1..=READS_PER_CASE {
            for (file, part_number, expected) in &row.reads {
                let (status, payload, body) =
                    get_read_set(&router, &store, &read_set, *file, *part_number).await;
                assert_answered_from_state(case, status, &body);
                assert_eq!(
                    status, 200,
                    "case {case:?}: round {round}, expected 200 for part {part_number} of \
                     {file:?}, got {status} {body:?}"
                );
                assert_eq!(
                    &payload, expected,
                    "case {case:?}: round {round}, part {part_number} of {file:?} must answer \
                     the bytes it was ingested with, got {payload:?}"
                );
            }

            // Reads this read set cannot serve are refused, and they too leave it as it
            // was: the parts above still answer on the next round.
            let past = row
                .parts
                .iter()
                .filter(|(source, _, _)| *source == "SOURCE1")
                .count() as i32
                + 1;
            for (refused, file, part_number) in [
                ("a part past the ones that formed the file", None, past),
                (
                    "the index file this service builds none of",
                    Some(READ_SET_FILE_INDEX),
                    1,
                ),
            ] {
                let (status, payload, body) =
                    get_read_set(&router, &store, &read_set, file, part_number).await;
                assert_answered_from_state(refused, status, &body);
                assert_eq!(
                    status, 404,
                    "case {case:?}: round {round}, {refused:?} expected 404, got {status} \
                     {body:?} with {} bytes",
                    payload.len()
                );
                assert_eq!(
                    error_code(&body),
                    "ResourceNotFoundException",
                    "case {case:?}: round {round}, {refused:?} expected \
                     ResourceNotFoundException, got {body:?}"
                );
                assert_eq!(
                    body.get("message").and_then(Value::as_str),
                    Some(READ_SET_PART_NOT_FOUND_MESSAGE),
                    "case {case:?}: round {round}, {refused:?} expected the message this \
                     service words that refusal with, got {body:?}"
                );
            }
        }

        // Nothing those reads did is visible to a later caller: the read set reports the
        // same document it did before any of them.
        let after = read_set_metadata(&router, &store, &read_set).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the read set to report exactly what it did before it \
             was read, got {after:?}"
        );
    }
}

/// A read set to form for the resolution test: which store holds it, and its parts.
struct HeldReadSet {
    case: &'static str,
    parts: Vec<(&'static str, i32, Vec<u8>)>,
}

#[tokio::test]
async fn a_data_read_resolves_the_read_set_and_store_the_request_names() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store holding two read sets").await;
    let elsewhere = create_store(&router, "another store").await;

    // Two read sets of one store and one of another, every one of them holding DIFFERENT
    // bytes under the same part numbers, so a read that resolved the wrong read set — or
    // the right id under the wrong store — cannot answer the right bytes.
    let held = [
        HeldReadSet {
            case: "the first read set of the store",
            parts: vec![
                ("SOURCE1", 1, ONE_READ.to_vec()),
                ("SOURCE1", 2, TWO_READS.to_vec()),
            ],
        },
        HeldReadSet {
            case: "the second read set of the store",
            parts: vec![
                ("SOURCE1", 1, FORWARD.to_vec()),
                ("SOURCE1", 2, REVERSE.to_vec()),
                ("SOURCE2", 1, LONGER.to_vec()),
            ],
        },
    ];

    let mut ids = Vec::new();
    for row in &held {
        ids.push(form_read_set(&router, row.case, &store, &row.parts).await);
    }
    let other_parts = vec![("SOURCE1", 1, LONGER.to_vec())];
    let other = form_read_set(
        &router,
        "the read set of the other store",
        &elsewhere,
        &other_parts,
    )
    .await;

    // Each read set serves its own parts, under the file and part number the request
    // names, out of the store that holds it.
    for (row, id) in held.iter().zip(&ids) {
        for (source, number, expected) in &row.parts {
            let (status, payload, body) =
                get_read_set(&router, &store, id, Some(*source), *number).await;
            assert_answered_from_state(row.case, status, &body);
            assert_eq!(
                status, 200,
                "case {:?}: expected 200 for part {number} of {source}, got {status} {body:?}",
                row.case
            );
            assert_eq!(
                &payload, expected,
                "case {:?}: part {number} of {source} must answer this read set's own bytes, \
                 got {payload:?}",
                row.case
            );
        }
    }
    let (status, payload, body) = get_read_set(&router, &elsewhere, &other, None, 1).await;
    assert_eq!(
        status, 200,
        "the other store's read set: expected 200, got {status} {body:?}"
    );
    assert_eq!(
        payload, LONGER,
        "the other store's read set must answer its own bytes, got {payload:?}"
    );

    // And every way a read can name data no read set of the named store holds is the
    // not-found refusal for what was not there.
    let unheld = "9999999999";
    for (case, sequence_store_id, read_set_id, file, part_number, message) in [
        (
            "the first read set addressed through the other store",
            elsewhere.as_str(),
            ids[0].as_str(),
            None,
            1,
            READ_SET_NOT_FOUND_MESSAGE,
        ),
        (
            "the other store's read set addressed through this one",
            store.as_str(),
            other.as_str(),
            None,
            1,
            READ_SET_NOT_FOUND_MESSAGE,
        ),
        (
            "a read set id no store holds",
            store.as_str(),
            unheld,
            None,
            1,
            READ_SET_NOT_FOUND_MESSAGE,
        ),
        (
            "a sequence store this emulator does not hold",
            unheld,
            ids[0].as_str(),
            None,
            1,
            SEQUENCE_STORE_NOT_FOUND_MESSAGE,
        ),
        (
            "the second source of a read set that holds one source only",
            store.as_str(),
            ids[0].as_str(),
            Some("SOURCE2"),
            1,
            READ_SET_PART_NOT_FOUND_MESSAGE,
        ),
    ] {
        let (status, payload, body) =
            get_read_set(&router, sequence_store_id, read_set_id, file, part_number).await;
        assert_answered_from_state(case, status, &body);
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} {body:?} with {} bytes",
            payload.len()
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(message),
            "case {case:?}: expected the message this service words that refusal with, \
             got {body:?}"
        );
        assert!(
            payload.is_empty() || serde_json::from_slice::<Value>(&payload).is_ok(),
            "case {case:?}: a refusal must carry the error document and no read set data, \
             got {payload:?}"
        );
    }

    // The parts each read set holds are untouched by every refusal above: the second read
    // set of the store still answers its own second source.
    let (status, payload, body) = get_read_set(&router, &store, &ids[1], Some("SOURCE2"), 1).await;
    assert_eq!(status, 200, "expected 200, got {status} {body:?}");
    assert_eq!(
        payload, LONGER,
        "expected the second source's own bytes, got {payload:?}"
    );
}

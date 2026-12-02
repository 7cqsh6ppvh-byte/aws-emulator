// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the status a read set carries from the moment the upload that
//! formed it was completed.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns, the upload helpers are `multipart_read_set_uploads`' and
//! the completion, metadata and data-read helpers are `read_set_upload_parts`'.
//!
//! The rule under test: a resource an operation forms out of content this service already
//! holds is finished when that operation answers, so it is stored in its terminal ready
//! status with no transition owed to the clock — the very next call a caller can make sees
//! it ready and can use it. For a completed multipart read set upload that means
//! `GetReadSetMetadata` reports `ACTIVE` on the first read after the completion, and the
//! read set's data is servable at once rather than behind the modelled conflict.
//!
//! The table spans the ways a completed upload can differ — the source format, the number
//! of source files, the number of parts and their part numbers, the size of the content,
//! and the order the completion lists the parts in — because the rule is about the read set
//! a completion forms, not about one request's shape.

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::READ_SET_STATUS_ACTIVE;
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_store, create_upload, created_upload_id, emulator_holding_its_engine,
};
use crate::private_workflow_runs::error_code;
use crate::read_set_upload_parts::{
    complete_upload, get_read_set, parts_list, read_set_metadata, upload_all,
};

/// One row: an upload formed from these parts, listed in this order.
struct ReadyCase {
    /// How the row is reported in a failure, and the upload's `name`.
    case: &'static str,
    /// The `sourceFileType` the row uploads. Every value of the modelled `FileType` enum
    /// (BAM | CRAM | FASTQ | UBAM) is covered across the rows.
    /// Source: `smithy_query(query="shape",shape="FileType")`.
    source_file_type: &'static str,
    /// The parts uploaded into it: source file, part number, content.
    parts: Vec<(&'static str, i32, Vec<u8>)>,
    /// Whether the completion lists those parts in the reverse of the upload order: the
    /// read set a completion forms does not depend on the order its parts were named in.
    list_reversed: bool,
}

/// The table, varying along the source format, the source count (one file and a paired
/// pair), the part count, the part numbers (including the top of the modelled 1..10000
/// range of `UploadReadSetPartRequest.partNumber`), the content size, and the listing
/// order.
fn ready_cases() -> Vec<ReadyCase> {
    vec![
        ReadyCase {
            case: "one small part from one source",
            source_file_type: "FASTQ",
            parts: vec![("SOURCE1", 1, b"@r1\nACGT\n+\nIIII\n".to_vec())],
            list_reversed: false,
        },
        ReadyCase {
            case: "three parts from one source listed in reverse",
            source_file_type: "UBAM",
            parts: vec![
                ("SOURCE1", 1, vec![b'A'; 64]),
                ("SOURCE1", 2, vec![b'C'; 64]),
                ("SOURCE1", 3, vec![b'G'; 11]),
            ],
            list_reversed: true,
        },
        ReadyCase {
            // A second source file is the other mate of a paired-end read set, which this
            // service admits only for FASTQ.
            case: "a paired-end upload",
            source_file_type: "FASTQ",
            parts: vec![
                ("SOURCE1", 1, vec![0x42; 4096]),
                ("SOURCE2", 1, vec![0x43; 4096]),
            ],
            list_reversed: false,
        },
        ReadyCase {
            case: "the highest part number the model admits",
            source_file_type: "BAM",
            parts: vec![
                ("SOURCE1", 1, vec![b'T'; 10]),
                ("SOURCE1", 10_000, vec![b'G'; 3]),
            ],
            list_reversed: true,
        },
        ReadyCase {
            case: "an aligned source format",
            source_file_type: "CRAM",
            parts: vec![("SOURCE1", 7, vec![b'N'; 1])],
            list_reversed: false,
        },
    ]
}

/// The parts of the read set a row forms, addressed the way a data read addresses them:
/// one entry per source file with the 1-based position that part took in the file, which is
/// its rank in ascending uploaded part-number order, and the bytes it carried.
fn ingested_parts(row: &ReadyCase) -> Vec<(&'static str, i32, Vec<u8>)> {
    let mut ingested = Vec::new();
    for part_source in ["SOURCE1", "SOURCE2"] {
        let mut of_source: Vec<&(&'static str, i32, Vec<u8>)> = row
            .parts
            .iter()
            .filter(|(source, _, _)| *source == part_source)
            .collect();
        of_source.sort_by_key(|(_, number, _)| *number);
        for (position, (_, _, payload)) in of_source.iter().enumerate() {
            ingested.push((part_source, position as i32 + 1, payload.clone()));
        }
    }
    ingested
}

/// Form the read set each row describes and answer the id the completion handed back.
async fn complete_row(router: &MultiServiceRouter, store: &str, row: &ReadyCase) -> String {
    let case = row.case;
    let (status, body) = create_upload(
        router,
        store,
        &json!({
            "name": case,
            "sourceFileType": row.source_file_type,
            "subjectId": format!("subject for {case}"),
            "sampleId": format!("sample for {case}"),
        }),
    )
    .await;
    let upload = created_upload_id(case, status, &body);

    let mut listed = upload_all(router, case, store, &upload, &row.parts).await;
    if row.list_reversed {
        listed.reverse();
    }
    let (status, body) = complete_upload(router, store, &upload, &parts_list(&listed)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CompleteMultipartReadSetUpload, got {body:?}"
    );
    body.get("readSetId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the completion carried no readSetId, got {body:?}"))
        .to_string()
}

#[tokio::test]
async fn a_completed_upload_forms_a_read_set_that_is_active_at_once() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store a completion forms read sets in").await;

    for row in ready_cases() {
        let case = row.case;
        let read_set_id = complete_row(&router, &store, &row).await;

        // The FIRST call after the completion: no poll, no wait. The read set is formed by
        // the time the completion answered, so this read must already report it active.
        let (status, metadata) = read_set_metadata(&router, &store, &read_set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReadSetMetadata, got {metadata:?}"
        );
        assert_eq!(
            metadata.get("status").and_then(Value::as_str),
            Some(READ_SET_STATUS_ACTIVE),
            "case {case:?}: expected status {READ_SET_STATUS_ACTIVE} on the read straight \
             after the completion, got {metadata:?}"
        );
        // Nothing stands in for the status either: a read set that is active carries no
        // message about a status it is not in.
        assert!(
            metadata.get("statusMessage").is_none(),
            "case {case:?}: an active read set carries no statusMessage, got {metadata:?}"
        );
    }
}

#[tokio::test]
async fn a_completed_uploads_data_is_readable_at_once() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store a data read resolves against").await;

    for row in ready_cases() {
        let case = row.case;
        let read_set_id = complete_row(&router, &store, &row).await;

        // The read set being formed is what its data plane waits on, so a read set active
        // from the completion on serves its parts on the next call rather than answering
        // the modelled conflict.
        for (part_source, part_number, payload) in ingested_parts(&row) {
            let (status, served, body) =
                get_read_set(&router, &store, &read_set_id, Some(part_source), part_number).await;
            assert_eq!(
                status,
                200,
                "case {case:?}: expected part {part_number} of {part_source} to be served \
                 straight after the completion, got {status} {body:?} ({})",
                error_code(&body)
            );
            assert_eq!(
                served.as_slice(),
                payload.as_slice(),
                "case {case:?}: expected part {part_number} of {part_source} as uploaded, \
                 got {} bytes",
                served.len()
            );
        }
    }
}

#[tokio::test]
async fn reading_a_completed_uploads_read_set_leaves_its_status_where_it_stands() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store a repeated read resolves against").await;

    for row in ready_cases() {
        let case = row.case;
        let read_set_id = complete_row(&router, &store, &row).await;
        let (_, first) = read_set_metadata(&router, &store, &read_set_id).await;

        // Reads report, they do not move the record: the whole document — status and
        // creation instant included — is the same for every later caller, and a data read
        // taken in between changes nothing either.
        let (part_source, part_number, _) = ingested_parts(&row)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: the row uploads no part"));
        let (status, _, body) =
            get_read_set(&router, &store, &read_set_id, Some(part_source), part_number).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the data read to be served, got {status} {body:?}"
        );
        let (status, again) = read_set_metadata(&router, &store, &read_set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetReadSetMetadata, got {again:?}"
        );
        assert_eq!(
            again, first,
            "case {case:?}: every later read must report the same document, got {again:?}"
        );
    }
}

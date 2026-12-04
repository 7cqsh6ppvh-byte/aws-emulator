// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `AbortMultipartReadSetUpload`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness and the upload helpers are the
//! ones `private_workflow_runs`, `multipart_read_set_uploads` and `read_set_upload_parts`
//! own.
//!
//! The rules under test:
//!
//! * stopping a multipart read set upload SPENDS it: the stored upload and every part it
//!   had collected are gone, so it leaves the in-progress listing (which is what the
//!   operation documents as the way to confirm the stop), forms no read set, and every
//!   later call that resolves it — another abort, a part upload, a part listing, a
//!   completion — is refused as unreachable. The response carries no members;
//! * an upload belongs to the store it was initiated against, so an abort reaches only
//!   that store's uploads and leaves every other upload in progress;
//! * an abort naming a store or an upload this emulator does not hold changes nothing and
//!   is the modelled 404, worded after the resource class the request failed to resolve.

use serde_json::{json, Value};
use service_com_amazonaws_omics_omics::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_store, create_upload, created_upload_id, emulator_holding_its_engine, list_uploads,
    FILE_TYPES, REFERENCE_ARN,
};
use crate::private_workflow_runs::error_code;
use crate::read_set_upload_parts::{
    complete_upload, list_parts, list_read_sets, parts_list, upload_all, upload_part,
};

/// The sentence an upload operation answers for an id this service ISSUED that the request
/// cannot reach, as the literal the emulator is required to report.
const UPLOAD_GONE: &str = "The specified upload does not exist. The upload ID may be invalid, or \
                           the upload may have been aborted or completed.";

/// The sentence those same operations answer for an id this service NEVER issued.
const RESOURCE_GONE: &str = "The specified resource does not exist.";

/// What a sequence store id no store holds is refused with.
const SEQUENCE_STORE_GONE: &str = "The specified sequence store does not exist.";

/// The modelled `ReadSetPartSource` values.
/// Source: `smithy_query(query="shape",shape="ReadSetPartSource")`.
const SOURCE1: &str = "SOURCE1";
const SOURCE2: &str = "SOURCE2";

/// The published bounds of the modelled `SequenceStoreId`/`UploadId` length (10..36),
/// so every id a row presents is one the centralized constraint walk admits and the
/// handler really answers for.
/// Source: the `sequenceStoreId` and `uploadId` members of
/// `AbortMultipartReadSetUploadRequest`.
const ID_WIDTH: (usize, usize) = (10, 36);

/// `DELETE /sequencestore/{store}/upload/{upload}/abort` — the one wire form this
/// operation binds: both members are `@httpLabel`, so the request carries no body.
/// Source: `smithy_query(query="operation",operation="AbortMultipartReadSetUpload")`.
pub(crate) async fn abort_upload(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    upload_id: &str,
) -> (u16, Value) {
    crate::private_workflow_runs::call(
        router,
        "DELETE",
        &format!("/sequencestore/{sequence_store_id}/upload/{upload_id}/abort"),
        None,
    )
    .await
}

/// Whether the service still holds a record for `upload_id` inside `sequence_store_id`.
fn holds_upload(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    sequence_store_id: &str,
    upload_id: &str,
) -> bool {
    let state = service_state(&**engine).expect("the omics service state");
    let registry = state.lock();
    registry
        .multipart_read_set_upload(sequence_store_id, upload_id)
        .is_some()
}

/// Assert an id is one the modelled labels admit, so the row really reaches the handler
/// rather than being refused by the constraint walk.
fn assert_modelled_id(case: &str, id: &str) {
    let (min, max) = ID_WIDTH;
    assert!(
        id.len() >= min && id.len() <= max && id.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: expected a {min}..{max} digit decimal id, got {id:?}"
    );
}

/// Assert one 404: the status, the modelled shape and the fixed sentence verbatim.
fn assert_not_found(case: &str, expected_message: &str, answer: (u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {body:?}"
    );
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some(expected_message),
        "case {case:?}: expected the fixed sentence {expected_message:?}, got {body:?}"
    );
}

/// Assert an abort answered 200 with a response that carries no members.
fn assert_stopped(case: &str, answer: &(u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        *status, 200,
        "case {case:?}: expected 200 from AbortMultipartReadSetUpload, got {body:?}"
    );
    let empty = match body {
        // A modelled response with no members is either an empty body or an empty object,
        // depending on how the codec renders it; neither may carry a member.
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        _ => false,
    };
    assert!(
        empty,
        "case {case:?}: expected a response with no members, got {body:?}"
    );
}

/// `POST /sequencestore/{store}/upload` for one upload of `source_file_type`.
async fn initiate(router: &MultiServiceRouter, store: &str, case: &str, file_type: &str) -> String {
    let (status, body) = create_upload(
        router,
        store,
        &json!({
            "name": case,
            "subjectId": "subject-abort",
            "sampleId": "sample-abort",
            "sourceFileType": file_type,
            "referenceArn": REFERENCE_ARN,
        }),
    )
    .await;
    created_upload_id(case, status, &body)
}

/// The `uploadId` of every upload the listing of `store` reports, in listing order.
async fn in_progress(router: &MultiServiceRouter, case: &str, store: &str) -> Vec<String> {
    let (status, body) = list_uploads(router, store, "", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListMultipartReadSetUploads, got {body:?}"
    );
    body.get("uploads")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an uploads array, got {body:?}"))
        .iter()
        .map(|upload| {
            upload
                .get("uploadId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a listed upload carried no uploadId, got {upload:?}")
                })
                .to_string()
        })
        .collect()
}

/// A row of the abort table: how far the upload had got when it was stopped.
struct AbortCase {
    /// How the row is reported in a failure, and the upload's `name`.
    case: &'static str,
    /// The `sourceFileType` the upload was initiated with.
    file_type: &'static str,
    /// The parts the caller had put into the upload before stopping it.
    parts: Vec<(&'static str, i32, Vec<u8>)>,
}

/// The table: one row per way an upload can differ when it is stopped, so the rule is
/// asserted over the class and not over one upload. The rows vary along the source format,
/// how many parts the upload had collected, which source files those parts belong to, and
/// which part numbers they carry.
fn abort_cases() -> Vec<AbortCase> {
    vec![
        AbortCase {
            case: "an upload nothing was ever put into",
            file_type: FILE_TYPES[0],
            parts: Vec::new(),
        },
        AbortCase {
            case: "an upload holding one first-source part",
            file_type: "FASTQ",
            parts: vec![(SOURCE1, 1, b"@pair/1\nACGT\n+\nIIII\n".to_vec())],
        },
        AbortCase {
            case: "an upload holding several parts of one source",
            file_type: "FASTQ",
            parts: vec![
                (SOURCE1, 1, b"@pair/1\nACGT\n+\nIIII\n".to_vec()),
                (SOURCE1, 2, b"@pair/2\nTGCA\n+\nIIII\n".to_vec()),
                (SOURCE1, 3, b"@pair/3\nGGTT\n+\nIIII\n".to_vec()),
            ],
        },
        AbortCase {
            case: "an upload holding both of a paired-end read set's sources",
            file_type: "FASTQ",
            parts: vec![
                (SOURCE1, 1, b"@pair/1\nACGT\n+\nIIII\n".to_vec()),
                (SOURCE2, 1, b"@pair/1\nTGCA\n+\nIIII\n".to_vec()),
            ],
        },
        AbortCase {
            case: "an upload of an unaligned source format",
            file_type: "UBAM",
            parts: vec![(SOURCE1, 7, b"\x1f\x8b\x08\x00bam-ish".to_vec())],
        },
    ]
}

#[tokio::test]
async fn stopping_an_upload_spends_it_and_the_parts_it_collected() {
    for row in abort_cases() {
        let case = row.case;
        let (router, engine) = emulator_holding_its_engine();
        let store = create_store(&router, case).await;
        // A second upload in the same store: the abort must reach the one it names and
        // nothing else.
        let bystander = initiate(&router, &store, "the bystander upload", FILE_TYPES[0]).await;
        let upload = initiate(&router, &store, case, row.file_type).await;
        let uploaded = upload_all(&router, case, &store, &upload, &row.parts).await;

        assert!(
            holds_upload(&engine, &store, &upload),
            "case {case:?}: the upload must be held before it is stopped"
        );
        let listed = in_progress(&router, case, &store).await;
        assert!(
            listed.contains(&upload),
            "case {case:?}: expected the upload {upload} in progress, got {listed:?}"
        );

        let answer = abort_upload(&router, &store, &upload).await;
        assert_stopped(case, &answer);

        // The record is gone from the service's own state, so nothing reads it.
        assert!(
            !holds_upload(&engine, &store, &upload),
            "case {case:?}: expected the stopped upload {upload} to be gone from the store"
        );

        // Confirming the stop the way the operation documents: the upload has left the
        // in-progress listing, and only the bystander is still in it.
        let listed = in_progress(&router, case, &store).await;
        assert_eq!(
            listed,
            vec![bystander.clone()],
            "case {case:?}: expected only the bystander {bystander} in progress, got {listed:?}"
        );

        // Every later call that resolves the stopped upload is refused as unreachable:
        // the id stays one this service issued, so it is the upload sentence.
        assert_not_found(
            &format!("{case}: a second abort"),
            UPLOAD_GONE,
            abort_upload(&router, &store, &upload).await,
        );
        assert_not_found(
            &format!("{case}: a part uploaded after the stop"),
            UPLOAD_GONE,
            upload_part(&router, &store, &upload, SOURCE1, 1, b"ACGT").await,
        );
        assert_not_found(
            &format!("{case}: a listing of the stopped upload's parts"),
            UPLOAD_GONE,
            list_parts(
                &router,
                &store,
                &upload,
                "",
                &json!({ "partSource": SOURCE1 }),
            )
            .await,
        );
        assert_not_found(
            &format!("{case}: a completion of the stopped upload"),
            UPLOAD_GONE,
            complete_upload(&router, &store, &upload, &parts_list(&uploaded)).await,
        );

        // Stopping an upload forms no read set: the parts it collected are discarded with
        // it rather than ingested.
        let (status, body) = list_read_sets(&router, &store, "", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListReadSets, got {body:?}"
        );
        let read_sets = body
            .get("readSets")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected a readSets array, got {body:?}"));
        assert!(
            read_sets.is_empty(),
            "case {case:?}: a stopped upload must form no read set, got {read_sets:?}"
        );

        // The bystander is untouched: it still serves a listing of its own parts.
        let (status, body) = list_parts(
            &router,
            &store,
            &bystander,
            "",
            &json!({ "partSource": SOURCE1 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the bystander upload must still be reachable, got {body:?}"
        );
    }
}

#[tokio::test]
async fn an_upload_is_stopped_only_in_the_store_it_belongs_to() {
    let case = "two stores keeping their uploads apart";
    let (router, engine) = emulator_holding_its_engine();
    let store = create_store(&router, case).await;
    let other_store = create_store(&router, &format!("{case}, the other store")).await;
    let upload = initiate(&router, &store, case, "FASTQ").await;
    let other_upload = initiate(&router, &other_store, case, "FASTQ").await;

    // The same upload id presented under the store that does not hold it reaches no
    // upload, so nothing is stopped by it.
    assert_not_found(
        &format!("{case}: the id under the wrong store"),
        UPLOAD_GONE,
        abort_upload(&router, &other_store, &upload).await,
    );
    assert!(
        holds_upload(&engine, &store, &upload),
        "case {case:?}: the upload {upload} must survive an abort aimed at another store"
    );

    // Each store's own abort reaches its own upload and leaves the other store's alone.
    assert_stopped(case, &abort_upload(&router, &store, &upload).await);
    let listed = in_progress(&router, case, &other_store).await;
    assert_eq!(
        listed,
        vec![other_upload.clone()],
        "case {case:?}: the other store's upload must stay in progress, got {listed:?}"
    );
    assert_stopped(case, &abort_upload(&router, &other_store, &other_upload).await);
    for (store, expected_empty) in [(&store, &upload), (&other_store, &other_upload)] {
        let listed = in_progress(&router, case, store).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no upload in progress after stopping {expected_empty}, \
             got {listed:?}"
        );
    }
}

#[tokio::test]
async fn an_abort_this_emulator_cannot_place_is_refused() {
    let case = "the unplaceable aborts";
    let (router, engine) = emulator_holding_its_engine();
    let store = create_store(&router, case).await;
    let upload = initiate(&router, &store, case, "FASTQ").await;
    let issued: u64 = upload.parse().expect("the minted upload id is a number");

    // A store this emulator does not hold: the rows differ along the value and the width
    // of the id, both inside the modelled bounds.
    let unheld_stores = [
        ("an id far above every store this service mints", "9999999999".to_string()),
        ("an id below the block this service mints from", "0000000001".to_string()),
        (
            "the top of the modelled width, wider than any store id",
            "9".repeat(ID_WIDTH.1),
        ),
    ];
    for (row, unheld) in &unheld_stores {
        assert_modelled_id(row, unheld);
        assert_not_found(
            &format!("{case}: {row}"),
            SEQUENCE_STORE_GONE,
            abort_upload(&router, unheld, &upload).await,
        );
    }

    // An upload id this service NEVER issued names no upload at all, so the refusal is
    // the generic resource sentence.
    let never_issued = [
        ("an id past the last one issued", (issued + 1).to_string()),
        ("the store's own id, which no upload carries", store.clone()),
        ("an id below the block this service mints from", "0000000001".to_string()),
        (
            "the top of the modelled width, wider than any upload id",
            "9".repeat(ID_WIDTH.1),
        ),
    ];
    for (row, unheld) in &never_issued {
        assert_modelled_id(row, unheld);
        assert_not_found(
            &format!("{case}: {row}"),
            RESOURCE_GONE,
            abort_upload(&router, &store, unheld).await,
        );
    }

    // None of those refusals touched the upload the store does hold.
    assert!(
        holds_upload(&engine, &store, &upload),
        "case {case:?}: the held upload {upload} must survive every refused abort"
    );

    // An upload a completion already spent is an id this service issued that reaches no
    // upload, so the abort is the upload sentence rather than a second stop.
    let uploaded = upload_all(
        &router,
        case,
        &store,
        &upload,
        &[(SOURCE1, 1, b"@pair/1\nACGT\n+\nIIII\n".to_vec())],
    )
    .await;
    let (status, body) = complete_upload(&router, &store, &upload, &parts_list(&uploaded)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the completion must succeed, got {body:?}"
    );
    assert_not_found(
        &format!("{case}: the upload a completion spent"),
        UPLOAD_GONE,
        abort_upload(&router, &store, &upload).await,
    );
}

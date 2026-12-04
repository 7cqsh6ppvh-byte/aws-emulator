// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the rules `CompleteMultipartReadSetUpload` and
//! `UploadReadSetPart` hold a request to, and for the wording of the refusals that carry
//! them.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rules under test:
//!
//! * a refusal whose condition is a property of the request class, not of one request,
//!   carries FIXED text: the parts list that names a part the upload does not hold under
//!   the listed `partSource`/`partNumber` pair or lists a checksum that is not that part's,
//!   the empty parts list, the parts list with no first-source part, the second-source part
//!   of a non-FASTQ upload, and the `uploadId` that reaches no upload each answer one
//!   sentence, with no part number, part source, checksum, upload id or status interpolated
//!   into it;
//! * the first source file is mandatory: a completion listing only second-source parts is
//!   refused and forms no read set, and the same upload completes once a first-source part
//!   is in it;
//! * a second source file is a FASTQ-only concept: a `SOURCE2` part is refused for an
//!   upload of any other source format and nothing is stored for it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_store, create_upload, created_upload_id, emulator_holding_its_engine, list_uploads,
    stored_upload, FILE_TYPES,
};
use crate::private_workflow_runs::error_code;
use crate::read_set_upload_parts::{
    complete_upload, expected_part_checksum, list_parts, list_read_sets, parts_list,
    read_set_metadata, upload_all, upload_part,
};

/// The single sentence a completion answers when a part it lists cannot be resolved — the
/// pair names no part the upload holds, or the listed checksum is not the checksum of the
/// part it holds for that pair (including a checksum a later upload of the same pair
/// superseded).
///
/// The literal the emulator is REQUIRED to report, not the handler's constant: the two
/// conditions answer ONE sentence, and it carries nothing of the request.
const PARTS_NOT_FOUND: &str = "One or more of the specified parts could not be found. The part \
                               might not have been uploaded, or the specified checksum might not \
                               have matched the part's checksum";

/// The sentence a completion with an empty parts list answers, as the same literal.
const PARTS_EMPTY: &str = "The provided parts list is empty.";

/// The sentence a completion whose parts list carries no first-source part answers.
const FIRST_SOURCE_MISSING: &str = "The provided parts list must contains parts for the first \
                                    source.";

/// The sentence `UploadReadSetPart` answers for a second-source part of an upload whose
/// source format has no second source.
const SOURCE2_NEEDS_FASTQ: &str =
    "SOURCE2 part source can only be used for FASTQ multipart read set uploads.";

/// The sentence every upload operation answers when the `uploadId` it was given names an
/// upload this service issued but the request cannot reach — one another store holds, or
/// one whose upload a completion or an abort spent.
///
/// Both sentences are part of it: the second states every way the id can fail to reach an
/// upload.
const UPLOAD_GONE: &str = "The specified upload does not exist. The upload ID may be invalid, or \
                           the upload may have been aborted or completed.";

/// The sentence those same operations answer when the `uploadId` is one this service never
/// issued: it names no upload at all, so the refusal is the generic resource sentence.
const RESOURCE_GONE: &str = "The specified resource does not exist.";

/// Both values of the modelled `ReadSetPartSource` enum.
/// Source: `smithy_query(query="shape",shape="ReadSetPartSource")` -> SOURCE1 | SOURCE2.
const SOURCE1: &str = "SOURCE1";
const SOURCE2: &str = "SOURCE2";

/// The modelled `FileType` a paired-end read set is uploaded under: the one format with a
/// second source file.
/// Source: `smithy_query(query="shape",shape="FileType")` -> FASTQ | BAM | CRAM | UBAM.
const FASTQ: &str = "FASTQ";

/// One FASTQ record of the forward mate, and one of the reverse: a plaintext FASTQ, so the
/// read set the pair forms reports one read per mate.
const FORWARD_READ: &[u8] = b"@pair/1\nACGT\n+\nIIII\n";
const REVERSE_READ: &[u8] = b"@pair/2\nTGCA\n+\nIIII\n";

/// The parts of one source an upload holds, as `ListReadSetUploadParts` reports them:
/// the shared driver, narrowed to the one source this suite asks about.
async fn parts_listed_from(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    upload_id: &str,
    part_source: &str,
) -> (u16, Value) {
    list_parts(
        router,
        sequence_store_id,
        upload_id,
        "",
        &json!({ "partSource": part_source }),
    )
    .await
}

/// Assert one refusal: the status, the modelled error shape, and the message verbatim.
fn assert_refusal(case: &str, expected_status: u16, code: &str, message: &str, answer: (u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        status, expected_status,
        "case {case:?}: expected HTTP {expected_status}, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        code,
        "case {case:?}: expected {code}, got {body:?}"
    );
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some(message),
        "case {case:?}: expected the fixed sentence {message:?}, got {body:?}"
    );
}

/// The ids of the uploads one store reports as in progress.
fn listed_upload_ids(case: &str, status: u16, body: &Value) -> Vec<String> {
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListMultipartReadSetUploads, got {body:?}"
    );
    body.get("uploads")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an uploads array, got {body:?}"))
        .iter()
        .filter_map(|item| item.get("uploadId").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// The read sets one store holds, after asserting the listing succeeded.
fn listed_read_sets(case: &str, status: u16, body: &Value) -> Vec<Value> {
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListReadSets, got {body:?}"
    );
    body.get("readSets")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a readSets array, got {body:?}"))
        .clone()
}

/// A store with one FASTQ upload in it, carrying one part of each source, and the engine
/// behind them.
async fn upload_holding_a_pair(
    name: &str,
) -> (
    MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    String,
    String,
    Vec<(&'static str, i32, String)>,
) {
    let (router, engine) = emulator_holding_its_engine();
    let store = create_store(&router, name).await;
    let (status, body) = create_upload(
        &router,
        &store,
        &json!({
            "name": name,
            "sourceFileType": FASTQ,
            "subjectId": "subject-part-list",
            "sampleId": "sample-part-list",
        }),
    )
    .await;
    let upload = created_upload_id(name, status, &body);
    let listed = upload_all(
        &router,
        name,
        &store,
        &upload,
        &[
            (SOURCE1, 1, FORWARD_READ.to_vec()),
            (SOURCE2, 1, REVERSE_READ.to_vec()),
        ],
    )
    .await;
    (router, engine, store, upload, listed)
}

#[tokio::test]
async fn a_parts_list_this_upload_cannot_resolve_answers_one_fixed_sentence() {
    let (router, engine, store, upload, listed) =
        upload_holding_a_pair("the unresolvable parts list").await;
    let source1 = listed[0].2.clone();
    let source2 = listed[1].2.clone();
    // A checksum of the same form as a real one — the base64 SHA-256 of bytes this upload
    // never received — so the row differs from the stored checksum in its value alone.
    let foreign = expected_part_checksum(b"bytes no part of this upload carries");

    // The rows differ along every way a listed part can fail to resolve: the part number,
    // the part source, the checksum's value, which part's checksum was listed, and how
    // many entries the list carries. Every row carries a first-source part, which is its
    // own rule and its own sentence (asserted in the first-source suite below).
    let rows: Vec<(&str, Value)> = vec![
        (
            "a part number the upload never received",
            parts_list(&[(SOURCE1, 2, source1.clone())]),
        ),
        (
            "a part source that pair was not uploaded under, beside a part that resolves",
            parts_list(&[
                (SOURCE1, 1, source1.clone()),
                (SOURCE2, 2, source2.clone()),
            ]),
        ),
        (
            "the top of the modelled part-number range, which the upload does not hold",
            parts_list(&[(SOURCE1, 10_000, source1.clone())]),
        ),
        (
            "a checksum no part of this upload carries",
            parts_list(&[(SOURCE1, 1, foreign.clone())]),
        ),
        (
            "the checksum of the other source's part",
            parts_list(&[(SOURCE1, 1, source2.clone())]),
        ),
        (
            "every part of the upload, each under the other's checksum",
            parts_list(&[
                (SOURCE1, 1, source2.clone()),
                (SOURCE2, 1, source1.clone()),
            ]),
        ),
    ];

    for (case, parts) in &rows {
        assert_refusal(
            case,
            400,
            "ValidationException",
            PARTS_NOT_FOUND,
            complete_upload(&router, &store, &upload, parts).await,
        );

        // Nothing was spent and nothing was formed: the upload still holds both parts and
        // the store still holds no read set.
        let stored = stored_upload(&engine, &store, &upload);
        assert_eq!(
            stored.parts.len(),
            2,
            "case {case:?}: a refused completion must leave the upload's parts alone, \
             got {stored:?}"
        );
        let (status, body) = list_read_sets(&router, &store, "", None).await;
        let read_sets = listed_read_sets(case, status, &body);
        assert!(
            read_sets.is_empty(),
            "case {case:?}: a refused completion must form no read set, got {read_sets:?}"
        );
    }

    // The same sentence covers a checksum a RE-upload of the same pair superseded: the
    // part the upload holds for that pair is the new one, so the old checksum is no
    // longer the checksum of any part it has.
    let replacement = upload_all(
        &router,
        "a replaced part",
        &store,
        &upload,
        &[(SOURCE1, 1, b"@pair/1\nTTTT\n+\nIIII\n".to_vec())],
    )
    .await;
    assert_ne!(
        replacement[0].2, source1,
        "the replacement part must carry a checksum of its own bytes, got {replacement:?}"
    );
    assert_refusal(
        "the checksum a re-upload of the same pair superseded",
        400,
        "ValidationException",
        PARTS_NOT_FOUND,
        complete_upload(
            &router,
            &store,
            &upload,
            &parts_list(&[(SOURCE1, 1, source1.clone())]),
        )
        .await,
    );

    // The empty list is its own condition, and its own fixed sentence.
    assert_refusal(
        "no part at all",
        400,
        "ValidationException",
        PARTS_EMPTY,
        complete_upload(&router, &store, &upload, &Value::Array(Vec::new())).await,
    );

    // Every refusal above left the upload in progress, so the listing still reports it.
    let (status, body) = list_uploads(&router, &store, "", None).await;
    assert_eq!(
        listed_upload_ids("after the refusals", status, &body),
        vec![upload.clone()],
        "the refused completions must leave the upload in progress, got {body:?}"
    );

    // And the parts the upload does hold still complete it, with the checksum the
    // replacement reported.
    let (status, body) = complete_upload(
        &router,
        &store,
        &upload,
        &parts_list(&[
            (SOURCE1, 1, replacement[0].2.clone()),
            (SOURCE2, 1, source2.clone()),
        ]),
    )
    .await;
    assert_eq!(
        status, 200,
        "the parts the upload holds must complete it, got {body:?}"
    );
}

#[tokio::test]
async fn an_upload_id_that_reaches_no_upload_answers_the_whole_fixed_sentence() {
    let (router, _engine, store, upload, listed) =
        upload_holding_a_pair("the spent upload").await;
    let parts = parts_list(&listed);

    let (status, body) = complete_upload(&router, &store, &upload, &parts).await;
    assert_eq!(status, 200, "the first completion must succeed, got {body:?}");

    // Completing the upload spent it, so every operation that resolves that id now
    // answers the same two-sentence refusal — as does the id of an upload presented under
    // another store. An id this service never issued names no upload at all, so it is
    // refused with the generic resource sentence instead.
    let other_store = create_store(&router, "another store of the spent-upload suite").await;
    let absent = "9999999999";
    let rows: Vec<(&str, &str, (u16, Value))> = vec![
        (
            "a second completion of the same upload",
            UPLOAD_GONE,
            complete_upload(&router, &store, &upload, &parts).await,
        ),
        (
            "a completion of an upload id this service never issued",
            RESOURCE_GONE,
            complete_upload(&router, &store, absent, &parts).await,
        ),
        (
            "a completion of the upload under another store",
            UPLOAD_GONE,
            complete_upload(&router, &other_store, &upload, &parts).await,
        ),
        (
            "a part sent to the completed upload",
            UPLOAD_GONE,
            upload_part(&router, &store, &upload, SOURCE1, 1, FORWARD_READ).await,
        ),
        (
            "a part sent to an upload id this service never issued",
            RESOURCE_GONE,
            upload_part(&router, &store, absent, SOURCE1, 1, FORWARD_READ).await,
        ),
        (
            "a part of the other source sent to the completed upload",
            UPLOAD_GONE,
            upload_part(&router, &store, &upload, SOURCE2, 2, REVERSE_READ).await,
        ),
        (
            "a listing of the completed upload's parts",
            UPLOAD_GONE,
            parts_listed_from(&router, &store, &upload, SOURCE1).await,
        ),
    ];

    for (case, message, answer) in rows {
        assert_refusal(case, 404, "ResourceNotFoundException", message, answer);
    }
}

#[tokio::test]
async fn a_completion_with_no_first_source_part_is_refused_until_one_is_uploaded() {
    let (router, engine) = emulator_holding_its_engine();
    let case = "only the second mate";
    let store = create_store(&router, case).await;
    let (status, body) = create_upload(
        &router,
        &store,
        &json!({
            "name": case,
            "sourceFileType": FASTQ,
            "subjectId": "subject-first-source",
            "sampleId": "sample-first-source",
        }),
    )
    .await;
    let upload = created_upload_id(case, status, &body);

    // The rows differ along how many second-source parts the list carries, which part
    // numbers they are, and whether those parts are ones the upload even holds: the list
    // must name the first source whatever else is in it, so the rule is answered before
    // the listed parts are resolved.
    let reverse = upload_all(
        &router,
        case,
        &store,
        &upload,
        &[
            (SOURCE2, 1, REVERSE_READ.to_vec()),
            (SOURCE2, 4, b"@pair2/2\nGGCC\n+\nIIII\n".to_vec()),
        ],
    )
    .await;
    let rows: Vec<(&str, Value)> = vec![
        ("one second-source part", parts_list(&reverse[..1])),
        (
            "every second-source part the upload holds",
            parts_list(&reverse),
        ),
        (
            "a second-source part the upload does not hold at all",
            parts_list(&[(SOURCE2, 7, reverse[0].2.clone())]),
        ),
    ];

    for (row, parts) in &rows {
        assert_refusal(
            row,
            400,
            "ValidationException",
            FIRST_SOURCE_MISSING,
            complete_upload(&router, &store, &upload, parts).await,
        );

        // The upload is still in progress with its parts, and no read set was formed.
        let (status, body) = list_uploads(&router, &store, "", None).await;
        assert_eq!(
            listed_upload_ids(row, status, &body),
            vec![upload.clone()],
            "case {row:?}: the refused completion must leave the upload in progress, \
             got {body:?}"
        );
        let stored = stored_upload(&engine, &store, &upload);
        assert_eq!(
            stored.parts.len(),
            reverse.len(),
            "case {row:?}: the refused completion must leave the upload's parts alone, \
             got {stored:?}"
        );
        let (status, body) = list_read_sets(&router, &store, "", None).await;
        let read_sets = listed_read_sets(row, status, &body);
        assert!(
            read_sets.is_empty(),
            "case {row:?}: the refused completion must form no read set, got {read_sets:?}"
        );
    }

    // With the first mate uploaded, the same upload completes, and the read set holds the
    // reads of both mates.
    let forward = upload_all(
        &router,
        case,
        &store,
        &upload,
        &[(SOURCE1, 1, FORWARD_READ.to_vec())],
    )
    .await;
    let mut both = forward.clone();
    both.extend(reverse.iter().cloned());
    let (status, body) = complete_upload(&router, &store, &upload, &parts_list(&both)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a list carrying the first source must complete, got {body:?}"
    );
    let read_set = body
        .get("readSetId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the completion carried no readSetId, got {body:?}"))
        .to_string();

    let (status, metadata) = read_set_metadata(&router, &store, &read_set).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetReadSetMetadata, got {metadata:?}"
    );
    // One read per mate, from the records the ingested files hold: three records in all,
    // one forward and two reverse.
    let reads = metadata
        .get("sequenceInformation")
        .and_then(|info| info.get("totalReadCount"))
        .and_then(Value::as_i64);
    assert_eq!(
        reads,
        Some(3),
        "case {case:?}: expected the reads of every ingested file, got {metadata:?}"
    );
    // Both files are reported, so the read set really is the pair.
    for member in ["source1", "source2"] {
        assert!(
            metadata
                .get("files")
                .and_then(|files| files.get(member))
                .is_some(),
            "case {case:?}: expected a {member} file on the read set, got {metadata:?}"
        );
    }
}

#[tokio::test]
async fn a_second_source_part_is_refused_for_every_upload_that_is_not_fastq() {
    let (router, engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the single-file formats").await;

    // Every modelled `FileType`, so the rule is asserted over the whole class rather than
    // over one format: the one with a second source takes the part, the others refuse it.
    for file_type in FILE_TYPES {
        let case = format!("a {file_type} upload");
        let (status, body) = create_upload(
            &router,
            &store,
            &json!({
                "name": case,
                "sourceFileType": file_type,
                "subjectId": "subject-source2",
                "sampleId": "sample-source2",
            }),
        )
        .await;
        let upload = created_upload_id(&case, status, &body);

        // The same bytes are accepted as a first-source part whatever the format: it is
        // the SECOND source that only a FASTQ upload has.
        let (status, body) = upload_part(&router, &store, &upload, SOURCE1, 1, FORWARD_READ).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a first-source part must be accepted, got {body:?}"
        );

        // The rows differ along the part number, so no part number smuggles a second
        // source into a single-file upload.
        for part_number in [1, 2, 10_000] {
            let row = format!("{case}, second-source part {part_number}");
            let answer =
                upload_part(&router, &store, &upload, SOURCE2, part_number, REVERSE_READ).await;
            if *file_type == FASTQ {
                let (status, body) = answer;
                assert_eq!(
                    status, 200,
                    "case {row:?}: a FASTQ upload has a second source, got {body:?}"
                );
                continue;
            }
            assert_refusal(&row, 400, "ValidationException", SOURCE2_NEEDS_FASTQ, answer);
        }

        // Nothing was stored for the refused source: the upload holds only the parts it
        // accepted, on the wire and in the record.
        let (status, body) = parts_listed_from(&router, &store, &upload, SOURCE2).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListReadSetUploadParts, got {body:?}"
        );
        let parts = body
            .get("parts")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected a parts array, got {body:?}"))
            .clone();
        let expected_source2 = if *file_type == FASTQ { 3 } else { 0 };
        assert_eq!(
            parts.len(),
            expected_source2,
            "case {case:?}: expected {expected_source2} second-source parts, got {parts:?}"
        );
        let stored = stored_upload(&engine, &store, &upload);
        let held_source2 = stored.parts_from(SOURCE2).count();
        assert_eq!(
            held_source2, expected_source2,
            "case {case:?}: expected {expected_source2} second-source parts in the record, \
             got {stored:?}"
        );
    }
}

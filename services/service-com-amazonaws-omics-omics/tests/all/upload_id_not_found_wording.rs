// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how an upload operation WORDS the 404 it answers when the
//! modelled `uploadId` it was given reaches no upload it can act on.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rule under test: the refusal is worded after the resource CLASS the request failed
//! to resolve. An id this service has issued does name an upload — one another store
//! holds, or one a completion or an abort has spent — so the refusal is the upload
//! sentence, whose second half states the ways an upload stops being reachable. An id this
//! service never issued names no upload at all, so the refusal is the generic resource
//! sentence. Both are fixed text: neither carries the upload id, the store id, a part
//! number or a part source.
//!
//! The operations the rule covers are every one whose input declares `uploadId`:
//! `CompleteMultipartReadSetUpload`, `UploadReadSetPart`, `ListReadSetUploadParts` and
//! `AbortMultipartReadSetUpload`.
//! Source: `smithy_query(query="operation",operation="CompleteMultipartReadSetUpload,
//! UploadReadSetPart,ListReadSetUploadParts,AbortMultipartReadSetUpload")`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{
    create_store, create_upload, created_upload_id, emulator_holding_its_engine,
};
use crate::abort_multipart_read_set_upload::abort_upload;
use crate::private_workflow_runs::error_code;
use crate::read_set_upload_parts::{complete_upload, list_parts, parts_list, upload_all, upload_part};

/// The sentence an upload operation answers for an id this service ISSUED and the request
/// cannot reach, as the literal the emulator is required to report.
const UPLOAD_GONE: &str = "The specified upload does not exist. The upload ID may be invalid, or \
                           the upload may have been aborted or completed.";

/// The sentence those same operations answer for an id this service NEVER issued, as the
/// literal the emulator is required to report.
const RESOURCE_GONE: &str = "The specified resource does not exist.";

/// The modelled `ReadSetPartSource` values, and the `FileType` with two source files.
/// Source: `smithy_query(query="shape",shape="ReadSetPartSource,FileType")`.
const SOURCE1: &str = "SOURCE1";
const FASTQ: &str = "FASTQ";

/// One plaintext FASTQ record, so a part carries content the service can ingest.
const FORWARD_READ: &[u8] = b"@pair/1\nACGT\n+\nIIII\n";

/// The published width of the modelled `UploadId` (`@length(10..36)`, `^[0-9]+$`), so
/// every id a row presents is one the centralized constraint walk admits and the handler
/// really answers for.
/// Source: the `uploadId` member of `CompleteMultipartReadSetUploadRequest`.
const UPLOAD_ID_WIDTH: (usize, usize) = (10, 36);

/// One operation that resolves an upload id, driven over the wire.
#[derive(Debug, Clone, Copy)]
enum UploadOperation {
    Complete,
    UploadPart,
    ListParts,
    Abort,
}

impl UploadOperation {
    /// Every operation the rule covers, so each row is asserted against all of them.
    const ALL: [Self; 4] = [
        Self::Complete,
        Self::UploadPart,
        Self::ListParts,
        Self::Abort,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Complete => "CompleteMultipartReadSetUpload",
            Self::UploadPart => "UploadReadSetPart",
            Self::ListParts => "ListReadSetUploadParts",
            Self::Abort => "AbortMultipartReadSetUpload",
        }
    }

    /// Send this operation against `sequence_store_id`/`upload_id` and answer its
    /// (status, body).
    async fn send(
        self,
        router: &MultiServiceRouter,
        sequence_store_id: &str,
        upload_id: &str,
        parts: &Value,
    ) -> (u16, Value) {
        match self {
            Self::Complete => complete_upload(router, sequence_store_id, upload_id, parts).await,
            Self::UploadPart => {
                upload_part(
                    router,
                    sequence_store_id,
                    upload_id,
                    SOURCE1,
                    1,
                    FORWARD_READ,
                )
                .await
            }
            Self::ListParts => {
                list_parts(
                    router,
                    sequence_store_id,
                    upload_id,
                    "",
                    &json!({ "partSource": SOURCE1 }),
                )
                .await
            }
            Self::Abort => abort_upload(router, sequence_store_id, upload_id).await,
        }
    }
}

/// Assert one refusal: the status, the modelled error shape, the message verbatim, and
/// that the fixed sentence carries nothing of the request.
fn assert_refusal(
    case: &str,
    expected_message: &str,
    sequence_store_id: &str,
    upload_id: &str,
    answer: (u16, Value),
) {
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
    let message = body.get("message").and_then(Value::as_str);
    assert_eq!(
        message,
        Some(expected_message),
        "case {case:?}: expected the fixed sentence {expected_message:?}, got {body:?}"
    );
    let message = message.unwrap_or_default();
    for value in [upload_id, sequence_store_id, SOURCE1] {
        assert!(
            !message.contains(value),
            "case {case:?}: the fixed sentence must carry nothing of the request, \
             but {message:?} carries {value:?}"
        );
    }
}

/// Assert an id is one the modelled `UploadId` admits, so the row really reaches the
/// handler rather than being refused by the constraint walk.
fn assert_modelled_upload_id(case: &str, upload_id: &str) {
    let (min, max) = UPLOAD_ID_WIDTH;
    assert!(
        upload_id.len() >= min
            && upload_id.len() <= max
            && upload_id.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: expected a {min}..{max} digit decimal uploadId, got {upload_id:?}"
    );
}

/// A store holding one FASTQ upload with one first-source part in it, a second empty
/// store, and the parts list that completes the upload.
async fn store_with_one_upload(
    name: &str,
) -> (MultiServiceRouter, String, String, String, Value) {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, name).await;
    let other_store = create_store(&router, &format!("{name}, the other store")).await;
    let (status, body) = create_upload(
        &router,
        &store,
        &json!({
            "name": name,
            "sourceFileType": FASTQ,
            "subjectId": "subject-upload-id-wording",
            "sampleId": "sample-upload-id-wording",
        }),
    )
    .await;
    let upload = created_upload_id(name, status, &body);
    let listed = upload_all(
        &router,
        name,
        &store,
        &upload,
        &[(SOURCE1, 1, FORWARD_READ.to_vec())],
    )
    .await;
    (router, store, other_store, upload, parts_list(&listed))
}

#[tokio::test]
async fn an_upload_id_this_service_never_issued_answers_the_generic_resource_sentence() {
    let case = "the never-issued upload ids";
    let (router, store, other_store, upload, parts) = store_with_one_upload(case).await;

    // Every row is an id this service has never minted, differing along what makes it one:
    // its value, its width, the resource class it belongs to, and how it is spelled.
    let issued: u64 = upload.parse().expect("the minted upload id is a number");
    let rows: Vec<(String, String)> = vec![
        (
            "an id far above every one this service mints".to_string(),
            "9999999999".to_string(),
        ),
        (
            "the id one past the last one issued".to_string(),
            (issued + 1).to_string(),
        ),
        (
            "the sequence store's own id, which no upload carries".to_string(),
            store.clone(),
        ),
        (
            "an id below the block this service mints from".to_string(),
            "0000000001".to_string(),
        ),
        (
            "the top of the modelled width, wider than any id this service mints".to_string(),
            "9".repeat(UPLOAD_ID_WIDTH.1),
        ),
    ];

    for (row, upload_id) in &rows {
        assert_modelled_upload_id(row, upload_id);
        for operation in UploadOperation::ALL {
            let case = format!("{row} on {}", operation.name());
            assert_refusal(
                &case,
                RESOURCE_GONE,
                &store,
                upload_id,
                operation.send(&router, &store, upload_id, &parts).await,
            );
        }
    }

    // The upload this service DID issue is untouched by those refusals: it still serves a
    // listing of the part it holds, and the other store is still empty of uploads.
    let (status, body) = list_parts(
        &router,
        &store,
        &upload,
        "",
        &json!({ "partSource": SOURCE1 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the issued upload must still be reachable, got {body:?}"
    );
    let parts_held = body
        .get("parts")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        parts_held, 1,
        "case {case:?}: the issued upload must still hold its part, got {body:?}"
    );
    assert_ne!(
        store, other_store,
        "case {case:?}: the suite needs two distinct stores"
    );
}

#[tokio::test]
async fn an_issued_upload_id_the_request_cannot_reach_answers_the_upload_sentence() {
    let case = "the issued but unreachable upload ids";
    let (router, store, other_store, upload, parts) = store_with_one_upload(case).await;

    // Completing the upload spends it: the id stays one this service issued, so every
    // operation that resolves it from here on is refused with the upload sentence.
    let (status, body) = complete_upload(&router, &store, &upload, &parts).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first completion must succeed, got {body:?}"
    );

    // The rows differ along WHY the issued id does not reach an upload — it was spent, it
    // belongs to another store — and along how the same issued id is spelled, which the
    // modelled `^[0-9]+$` admits with leading zeros.
    let rows: Vec<(String, String, String)> = vec![
        (
            "the id of the upload the completion spent".to_string(),
            store.clone(),
            upload.clone(),
        ),
        (
            "that same id spelled with a leading zero".to_string(),
            store.clone(),
            format!("0{upload}"),
        ),
        (
            "the id presented under a store it does not belong to".to_string(),
            other_store.clone(),
            upload.clone(),
        ),
    ];

    for (row, sequence_store_id, upload_id) in &rows {
        assert_modelled_upload_id(row, upload_id);
        for operation in UploadOperation::ALL {
            let case = format!("{row} on {}", operation.name());
            assert_refusal(
                &case,
                UPLOAD_GONE,
                sequence_store_id,
                upload_id,
                operation
                    .send(&router, sequence_store_id, upload_id, &parts)
                    .await,
            );
        }
    }
}

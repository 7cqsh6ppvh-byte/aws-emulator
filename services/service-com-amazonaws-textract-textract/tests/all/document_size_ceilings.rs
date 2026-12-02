// SPDX-License-Identifier: CC0-1.0

//! The SIZE a submitted document may be, end to end over the wire (`awsJson1_1`, `POST /`
//! with `X-Amz-Target: Textract.<Operation>`), on both channels a synchronous operation
//! takes a document on: the request's own inline `Document$Bytes`, and the Amazon S3 object
//! a `Document$S3Object` names, served by the emulator's own Amazon S3 mounted beside
//! textract on one engine.
//!
//! THE RULE UNDER TEST, in two halves — one per channel, because what bounds a document
//! differs with the member that carried it:
//!
//! * INLINE bytes are held to the `@length` the model declares for the member they arrived
//!   in: `Document$Bytes` targets `ImageBlob`, `@length min 1, max 10485760` (smithy_query
//!   shape="Document" / shape="ImageBlob"), which is
//!   `state::MAX_INLINE_DOCUMENT_BYTES`. A document inside it is READ — including one past
//!   the "maximum size of a document that's provided in a blob of bytes is 5 MB" of the
//!   member's own prose, which is documentation beside the constraint rather than the
//!   constraint — and bytes past it violate that constraint, which is refused HTTP 400
//!   `InvalidParameterException` with the one sentence this service states a violated input
//!   constraint with (`state::INVALID_PARAMETERS_MESSAGE`), naming neither the member nor
//!   the value.
//! * An AMAZON S3 OBJECT is held to the ceiling a synchronous operation processes a
//!   document inside — `DocumentTooLargeException`: "The maximum document size for
//!   synchronous operations 10 MB", which is `state::MAX_S3_DOCUMENT_BYTES` — against the
//!   length Amazon S3 DECLARES for the object version the request resolved to. An object
//!   past it is refused HTTP 400 `DocumentTooLargeException` whose `Message` is the sentence
//!   Amazon Textract states that refusal with: the fixed text "S3 object size " and " is
//!   more than the maximum limit ", around the size of the object read and the limit it was
//!   held to.
//!
//! Both halves hold for every synchronous read path, since all three read one document
//! through the one check, and neither refusal quotes the document's bucket, key or bytes
//! back.
//!
//! The tables span what the rule generalises over: the channel, the operation that read the
//! document (`DetectDocumentText`, `AnalyzeDocument`, `AnalyzeExpense`), and the size — at
//! the ceiling, inside it, one byte past it and further past it, so what is asserted is the
//! bound and the template rather than one recorded size. Every document is a page rendered
//! here from known text and padded out to the size under test, so a case that must be served
//! is a round trip through real pixels.

use image::ImageFormat;
use serde_json::{json, Value};

use crate::document_extraction::{blocks_of, error_code, error_message, of_type};
use crate::raster_documents::{encode, render, Paper};
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, s3_document, BUCKET};
use service_com_amazonaws_textract_textract::state;

/// The one line every document here is drawn with, in the public-domain 8x8 face the
/// recogniser holds templates for: what the size cases are about is the SIZE, so the page
/// itself is one the service reads whatever the padding around it.
const LINE: &str = "SIMPARITY LEDGER";

/// A PNG of [`LINE`] padded out to `size` bytes.
///
/// The padding sits past the stream's end marker, so the bytes are a document the decoders
/// read as the drawn page and the only thing the padding changes is how long the document is.
fn document_of(size: usize) -> Vec<u8> {
    let page = encode(&render(&[LINE], Paper::plain()), ImageFormat::Png);
    assert!(
        page.len() <= size,
        "the drawn page ({} bytes) must fit inside the size under test ({size})",
        page.len()
    );
    let mut bytes = page;
    bytes.resize(size, 0);
    bytes
}

/// The request body that submits `document` to `operation`.
fn request_for(operation: &str, document: Value) -> Value {
    match operation {
        "AnalyzeDocument" => json!({ "Document": document, "FeatureTypes": ["TABLES"] }),
        _ => json!({ "Document": document }),
    }
}

/// Every synchronous read path, which share the one document-size check.
const OPERATIONS: &[&str] = &["DetectDocumentText", "AnalyzeDocument", "AnalyzeExpense"];

/// The `DocumentMetadata.Pages` an answer reports.
fn pages_of(body: &Value) -> Option<i64> {
    body.get("DocumentMetadata")
        .and_then(|metadata| metadata.get("Pages"))
        .and_then(Value::as_i64)
}

/// A served answer carries the one page the document holds, and the result the operation
/// that read it reports for a page: the page's own blocks for the two block paths, and one
/// `ExpenseDocuments` entry for the expense analysis, so no served row can pass on the status
/// alone.
fn assert_served(case: &str, operation: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 200,
        "case {case}: a document inside its channel's ceiling must be served, got {status} \
         with {}",
        rendered(body)
    );
    assert_eq!(
        pages_of(body),
        Some(1),
        "case {case}: the served document holds one page, got {}",
        rendered(body)
    );
    if operation == "AnalyzeExpense" {
        let documents = body
            .get("ExpenseDocuments")
            .and_then(Value::as_array)
            .map(Vec::len);
        assert_eq!(
            documents,
            Some(1),
            "case {case}: the served page is one ExpenseDocuments entry, got {}",
            rendered(body)
        );
        return;
    }
    let blocks = blocks_of(body);
    assert!(
        !of_type(&blocks, "PAGE").is_empty(),
        "case {case}: the served document's blocks must hold its PAGE, got {}",
        rendered(body)
    );
}

/// A refusal's code and message, with nothing of the document quoted back.
fn assert_refused(case: &str, status: u16, body: &Value, code: &str, message: &str) {
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} with {}",
        rendered(body)
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case}: expected {code}, got {}",
        rendered(body)
    );
    assert_eq!(
        error_message(body),
        message,
        "case {case}: expected the message {message:?}, got {:?}",
        error_message(body)
    );
    assert!(
        !rendered(body).contains(BUCKET),
        "case {case}: the refusal must quote nothing of the request back, got {}",
        rendered(body)
    );
    assert!(
        body.get("Blocks").is_none() && body.get("ExpenseDocuments").is_none(),
        "case {case}: a refusal must carry no result, got {}",
        rendered(body)
    );
}

/// A body as one short line, for an assertion message: a served answer over a megabyte of
/// padding is still a small JSON document, but an unexpected one must not be printed whole.
fn rendered(body: &Value) -> String {
    let text = body.to_string();
    match text.char_indices().nth(600) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

/// The sentence Amazon Textract states `DocumentTooLargeException` with for an object over
/// the ceiling, built from the size read and the limit applied.
fn too_large_message(size: usize) -> String {
    format!(
        "S3 object size {size} is more than the maximum limit {}",
        state::MAX_S3_DOCUMENT_BYTES
    )
}

#[tokio::test]
async fn an_inline_document_is_read_inside_the_length_its_member_admits() {
    let router = emulator();

    // (case, the size, whether the document must be served)
    let rows: &[(&str, usize, bool)] = &[
        ("well inside the length the member admits", 4096, true),
        (
            // Past the 5 MB the member's prose names and inside the constraint the model
            // states, which is the half of the rule a client submitting a 5-10 MB scan
            // depends on.
            "past the size the member's prose names, inside the length it admits",
            6 * 1024 * 1024,
            true,
        ),
        (
            "at the length the member admits",
            state::MAX_INLINE_DOCUMENT_BYTES,
            true,
        ),
        (
            "one byte past the length the member admits",
            state::MAX_INLINE_DOCUMENT_BYTES + 1,
            false,
        ),
    ];

    for (row, size, served) in rows {
        let document = json!({ "Bytes": aws_smithy_types::base64::encode(document_of(*size)) });
        for operation in OPERATIONS {
            let case = format!("{row} on {operation}");
            let (status, body) = call(&router, operation, &request_for(operation, document.clone()))
                .await;
            if *served {
                assert_served(&case, operation, status, &body);
            } else {
                assert_refused(
                    &case,
                    status,
                    &body,
                    "InvalidParameterException",
                    state::INVALID_PARAMETERS_MESSAGE,
                );
            }
        }
    }
}

#[tokio::test]
async fn an_object_over_the_synchronous_ceiling_is_refused_in_textracts_own_sentence() {
    let router = emulator();
    given_bucket(&router).await;

    // (case, the size, whether the document must be served) — the ceiling itself, one byte
    // past it, and further past it, so what the refusal names is the size of the object that
    // was read rather than one fixed number.
    let rows: &[(&str, usize, bool)] = &[
        ("well inside the ceiling", 4096, true),
        ("at the documented ceiling", state::MAX_S3_DOCUMENT_BYTES, true),
        (
            "one byte over the documented ceiling",
            state::MAX_S3_DOCUMENT_BYTES + 1,
            false,
        ),
        (
            "a kilobyte over the documented ceiling",
            state::MAX_S3_DOCUMENT_BYTES + 1024,
            false,
        ),
    ];

    for (index, (row, size, served)) in rows.iter().enumerate() {
        let key = format!("ceilings/page-{index}.png");
        given_object(&router, &key, &document_of(*size)).await;
        for operation in OPERATIONS {
            let case = format!("{row} on {operation}");
            let (status, body) =
                call(&router, operation, &request_for(operation, s3_document(&key))).await;
            if *served {
                assert_served(&case, operation, status, &body);
            } else {
                assert_refused(
                    &case,
                    status,
                    &body,
                    "DocumentTooLargeException",
                    &too_large_message(*size),
                );
            }
        }
    }
}

/// The two channels are refused differently BECAUSE the two ceilings are different rules:
/// the same count of bytes that violates the inline member's declared length is a size an
/// object is read at, so neither refusal stands in for the other.
#[tokio::test]
async fn each_channel_states_its_own_refusal() {
    let router = emulator();
    given_bucket(&router).await;

    let over_the_inline_length = state::MAX_INLINE_DOCUMENT_BYTES + 1;
    assert!(
        over_the_inline_length <= state::MAX_S3_DOCUMENT_BYTES + 1,
        "the inline length and the object ceiling are the two bounds under test"
    );

    let (status, body) = call(
        &router,
        "AnalyzeExpense",
        &json!({
            "Document": {
                "Bytes": aws_smithy_types::base64::encode(document_of(over_the_inline_length)),
            }
        }),
    )
    .await;
    assert_refused(
        "inline bytes past the length their member admits",
        status,
        &body,
        "InvalidParameterException",
        state::INVALID_PARAMETERS_MESSAGE,
    );

    // The same size, as an object: one byte over the ceiling an object is held to, refused
    // as the document size it is.
    let key = "ceilings/same-size.png";
    given_object(&router, key, &document_of(state::MAX_S3_DOCUMENT_BYTES + 1)).await;
    let (status, body) = call(
        &router,
        "AnalyzeExpense",
        &json!({ "Document": s3_document(key) }),
    )
    .await;
    assert_refused(
        "an object past the ceiling it is held to",
        status,
        &body,
        "DocumentTooLargeException",
        &too_large_message(state::MAX_S3_DOCUMENT_BYTES + 1),
    );
}

// SPDX-License-Identifier: CC0-1.0

//! WHICH DOCUMENTS the accept/refuse decision takes on, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a document whose bytes are in one of the formats Amazon Textract
//! names for a document of an operation — `UnsupportedDocumentException`, "Documents for
//! operations can be in PNG, JPEG, PDF, or TIFF format" — is ANALYZED, whichever channel
//! carried it (inline `Document$Bytes` or an Amazon S3 object, which differ only in the
//! size each is held to), and a page from which nothing could be read is a page with no
//! words rather than a refusal: `AnalyzeExpense` answers such a page with `Pages` 1 and
//! ONE `ExpenseDocument` — `ExpenseIndex` 1, a `PAGE` block spanning the page, an empty
//! `SummaryFields` and one `LineItemGroup` (`LineItemGroupIndex` 1) whose `LineItems` is
//! empty. `UnsupportedDocumentException` stays reserved for bytes no page can be read out
//! of at all.
//!
//! The table spans what the rule generalises over: the FORMAT the bytes declare (every
//! format the service names, raster and PDF alike), the CHANNEL they arrived on, and what
//! the page carries (nothing extractable at all, and — as the control that the empty
//! answer is read and not a constant — a labelled line that IS extracted). The negative
//! rows are bytes in formats Amazon Textract does not name and bytes that declare no
//! format, which stay refused.

use image::ImageFormat;
use serde_json::{json, Value};

use crate::document_extraction::{error_code, error_message};
use crate::pdf_documents::pdf_document;
use crate::raster_documents::{encode, render, Paper};
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, s3_document};

/// The sentence Amazon Textract states `UnsupportedDocumentException` with: fixed text,
/// with no part of it taken from the request.
const UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE: &str = "Request has unsupported document format";

/// A page that carries no ink at all: rows of spaces, so the page has a real extent and
/// the recogniser finds nothing on it.
fn blank_page(format: ImageFormat) -> Vec<u8> {
    encode(
        &render(
            &["                        ", "                        "],
            Paper {
                scale: 3,
                ..Paper::plain()
            },
        ),
        format,
    )
}

/// A page of real ink, in `format`.
fn labelled_page(format: ImageFormat) -> Vec<u8> {
    encode(
        &render(
            &["INVOICE NUMBER: INV-2048"],
            Paper {
                scale: 4,
                ..Paper::plain()
            },
        ),
        format,
    )
}

/// One row of the acceptance table: the bytes, and whether the page they carry has
/// anything to extract.
struct Accepted {
    case: &'static str,
    bytes: Vec<u8>,
    /// Whether a labelled line was written onto the page, so `SummaryFields` must report
    /// it; `false` is a page with nothing extractable.
    extractable: bool,
}

/// Every format the service names, on a page with nothing extractable and (the control) on
/// a page that does carry a labelled line.
fn accepted_documents() -> Vec<Accepted> {
    let mut rows = Vec::new();
    // `ImageFormat` rows: the three raster containers of "PNG, JPEG, PDF, or TIFF".
    for (name, format) in [
        ("a PNG", ImageFormat::Png),
        ("a JPEG", ImageFormat::Jpeg),
        ("a TIFF", ImageFormat::Tiff),
    ] {
        rows.push(Accepted {
            case: name,
            bytes: blank_page(format),
            extractable: false,
        });
        rows.push(Accepted {
            case: name,
            bytes: labelled_page(format),
            extractable: true,
        });
    }
    // The fourth format: a PDF, whose page states its characters rather than drawing them.
    rows.push(Accepted {
        case: "a PDF whose page shows no text",
        bytes: pdf_document(&[&[]]),
        extractable: false,
    });
    rows.push(Accepted {
        case: "a PDF stating a labelled line",
        bytes: pdf_document(&[&["INVOICE NUMBER: INV-2048"]]),
        extractable: true,
    });
    rows
}

/// The two channels a document arrives on, as the `Document` member each needs.
fn channels(key: &str, bytes: &[u8]) -> Vec<(&'static str, Value)> {
    vec![
        (
            "inline Bytes",
            json!({ "Bytes": aws_smithy_types::base64::encode(bytes) }),
        ),
        ("an S3 object", s3_document(key)),
    ]
}

#[tokio::test]
async fn an_expense_analysis_reads_every_accepted_format_on_every_channel() {
    let router = emulator();
    given_bucket(&router).await;

    for (index, row) in accepted_documents().iter().enumerate() {
        let key = format!("expense/document-{index}");
        given_object(&router, &key, &row.bytes).await;

        for (channel, document) in channels(&key, &row.bytes) {
            let case = format!("{} on {channel}", row.case);
            let (status, body) =
                call(&router, "AnalyzeExpense", &json!({ "Document": document })).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a document in a format Amazon Textract names must be \
                 analyzed, got {status} with {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(1),
                "case {case:?}: one page of the document is one page, got {body}"
            );

            let documents = body["ExpenseDocuments"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                documents.len(),
                1,
                "case {case:?}: one page is one expense document, got {body}"
            );
            let expense = &documents[0];
            assert_eq!(
                expense["ExpenseIndex"].as_u64(),
                Some(1),
                "case {case:?}: the first expense document is ExpenseIndex 1, got {expense}"
            );

            // A LineItemGroups entry is always there, LineItemGroupIndex counting from 1,
            // so a caller can read the first group whether or not a table was read.
            let groups = expense["LineItemGroups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !groups.is_empty(),
                "case {case:?}: an expense document carries at least one line item group, \
                 got {expense}"
            );
            assert_eq!(
                groups[0]["LineItemGroupIndex"].as_u64(),
                Some(1),
                "case {case:?}: the first line item group is index 1, got {}",
                groups[0]
            );

            let summary = expense["SummaryFields"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let blocks = expense["Blocks"].as_array().cloned().unwrap_or_default();
            let page_blocks: Vec<&Value> = blocks
                .iter()
                .filter(|block| block["BlockType"].as_str() == Some("PAGE"))
                .collect();
            assert_eq!(
                page_blocks.len(),
                1,
                "case {case:?}: the page the document was read from is one PAGE block, got \
                 {blocks:?}"
            );
            let geometry = &page_blocks[0]["Geometry"]["BoundingBox"];
            assert!(
                geometry["Width"].as_f64().unwrap_or_default() > 0.0
                    && geometry["Height"].as_f64().unwrap_or_default() > 0.0,
                "case {case:?}: the PAGE block must span the page it was detected on, got {}",
                page_blocks[0]
            );

            if row.extractable {
                assert!(
                    !summary.is_empty(),
                    "case {case:?}: a page carrying a labelled line must report it as a \
                     SummaryField, got {expense}"
                );
                continue;
            }
            assert!(
                summary.is_empty(),
                "case {case:?}: a page with nothing extractable reports no SummaryFields, \
                 got {expense}"
            );
            assert_eq!(
                groups.len(),
                1,
                "case {case:?}: a page with no table reports the one empty group, got \
                 {expense}"
            );
            assert_eq!(
                groups[0]["LineItems"].as_array().map(Vec::len),
                Some(0),
                "case {case:?}: a page with no line item reports an empty LineItems, got {}",
                groups[0]
            );
        }
    }
}

/// RULE, the other side: `UnsupportedDocumentException` is reserved for bytes no page can
/// be read out of — a format Amazon Textract does not name, bytes that declare no format,
/// and an accepted format whose stream is cut — on either channel and with the one
/// sentence the service states that refusal with.
#[tokio::test]
async fn bytes_no_page_can_be_read_out_of_stay_refused_on_every_channel() {
    let router = emulator();
    given_bucket(&router).await;

    let png = blank_page(ImageFormat::Png);
    let refused: Vec<(&str, Vec<u8>)> = vec![
        // A real raster format, and not one the operations name.
        (
            "a GIF",
            b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\
              !\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\
              \x02\x02D\x01\x00;"
                .to_vec(),
        ),
        // Characters are not one of the document formats the operations name.
        (
            "a text document",
            b"Invoice Number: INV-2048\nTotal Due: 17.25\n".to_vec(),
        ),
        ("bytes that declare no format", vec![0x00, 0x01, 0xFF, 0x7F]),
        ("a PNG truncated mid-stream", png[..64].to_vec()),
        (
            "bytes that only open like a PDF",
            b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n%%EOF\n".to_vec(),
        ),
    ];

    for (index, (name, bytes)) in refused.iter().enumerate() {
        let key = format!("refused/document-{index}");
        given_object(&router, &key, bytes).await;
        for (channel, document) in channels(&key, bytes) {
            let case = format!("{name} on {channel}");
            let (status, body) =
                call(&router, "AnalyzeExpense", &json!({ "Document": document })).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a document no page can be read out of must be refused, got \
                 {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnsupportedDocumentException",
                "case {case:?}: expected UnsupportedDocumentException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
                "case {case:?}: expected the message \
                 {UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE:?}, got {:?}",
                error_message(&body)
            );
            assert!(
                body.get("ExpenseDocuments").is_none() && body.get("DocumentMetadata").is_none(),
                "case {case:?}: a refusal carries no result, got {body}"
            );
        }
    }
}

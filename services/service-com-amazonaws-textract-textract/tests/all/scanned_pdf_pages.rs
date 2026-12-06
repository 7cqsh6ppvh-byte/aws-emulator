// SPDX-License-Identifier: CC0-1.0

//! WHEN the page count of a scanned PDF decides the answer, and what the verdict does NOT
//! depend on, driven end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: how many pages a document holds is a fact the document itself states —
//! a PDF states it in its page tree — so the page ceiling of the operation reading it is
//! settled from that count BEFORE any page's content is decoded or recognised. Two things
//! follow, and they are what these rows add to `crate::scanned_page_counts` (which spans the
//! page counts, the operations and the channels) and to `crate::pdf_drawn_pages` (which spans
//! what one page's picture is made of):
//!
//! * the refusal is the page count's whatever the pages THEMSELVES would have earned: a
//!   document of two pages whose pictures are over the ceiling this service recognises a page
//!   of pixels inside is refused for its page count when the operation reads one page, and for
//!   those pictures only when every page is read — the same bytes, two verdicts, each from the
//!   fact its own path reached first;
//! * and it does not depend on HOW a page states its pixels, so every form a PDF states a
//!   picture with earns the same sentence.
//!
//! Every document here is WRITTEN with `crate::pdf_drawn_pages`' own writer around pages
//! RENDERED from known text, so each assertion is a round trip through a real PDF rather than
//! a comparison against a recorded answer.

use image::GrayImage;
use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::ops::types::Document;
use service_com_amazonaws_textract_textract::state::{self, Reads, Unreadable};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{error_code, error_message};
use crate::pdf_drawn_pages::{drawn_document, Pixels};
use crate::raster_documents::{render, Paper};
use crate::s3_sourced_documents::{call, emulator};

/// Both synchronous reads that answer with `Blocks`, which share the one page ceiling.
const OPERATIONS: &[&str] = &["DetectDocumentText", "AnalyzeDocument"];

/// A tight page showing `lines`, for the rows whose subject is the page COUNT rather than the
/// size of a page.
fn page_of(lines: &[&str]) -> GrayImage {
    render(lines, Paper::plain())
}

/// A blank square page whose pixels are OVER the ceiling this service recognises one page of
/// pixels inside, taken from the service's own constants: inside the per-side ceiling, so what
/// a read of it is refused for is the pixel count.
fn page_over_the_raster_ceiling() -> GrayImage {
    let side = (state::ocr::MAX_RASTER_PIXELS as f64).sqrt().ceil() as u32 + 1;
    assert!(
        side <= state::ocr::MAX_RASTER_SIDE
            && u64::from(side) * u64::from(side) > state::ocr::MAX_RASTER_PIXELS,
        "the page must be over the pixel ceiling and inside the per-side one, got {side}"
    );
    GrayImage::from_pixel(side, side, image::Luma([u8::MAX]))
}

/// A `Document` carrying `bytes` inline.
fn inline(bytes: &[u8]) -> Value {
    json!({ "Bytes": aws_smithy_types::base64::encode(bytes) })
}

/// Read `bytes` through the synchronous `operation`.
async fn read_inline(router: &MultiServiceRouter, operation: &str, bytes: &[u8]) -> (u16, Value) {
    let request = match operation {
        "AnalyzeDocument" => json!({ "Document": inline(bytes), "FeatureTypes": ["TABLES"] }),
        _ => json!({ "Document": inline(bytes) }),
    };
    call(router, operation, &request).await
}

/// The reference the state layer identifies a document carried inline by.
fn reference_of(bytes: &[u8]) -> state::DocumentRef {
    state::reference_for_document(&Document {
        bytes: Some(bytes.to_vec()),
        s3_object: None,
    })
    .expect("inline bytes are a document source")
}

/// RULE: the page count is settled before the pages are looked at, so the SAME document is
/// refused for its page count where the operation reads one page and for what its pictures are
/// only where every page is read.
#[tokio::test]
async fn the_page_count_decides_before_the_pages_pixels_are_looked_at() {
    let page = page_over_the_raster_ceiling();
    let document = drawn_document(&[&page, &page], Pixels::DeflatedSamples, &[]);
    let reference = reference_of(&document);

    let one_page = state::read_content(&reference, Some(&document), Reads::OnePage)
        .expect_err("a document of two pages is no synchronous read");
    assert!(
        matches!(one_page, Unreadable::UnsupportedFormat),
        "case an operation that reads one page: the page count decides before the pages are \
         looked at, got {one_page:?}"
    );

    let every_page = state::read_content(&reference, Some(&document), Reads::EveryPage)
        .expect_err("the document's pictures are over the raster ceiling");
    assert!(
        matches!(every_page, Unreadable::TooLarge(_)),
        "case an operation that reads every page: the same document is refused for its own \
         pictures, got {every_page:?}"
    );

    // And over the wire, where the page count's refusal is the modelled one — not the
    // document-size error the pictures would have earned.
    let router = emulator();
    for operation in OPERATIONS {
        let (status, body) = read_inline(&router, operation, &document).await;
        assert_eq!(
            status, 400,
            "case {operation}: a document of two pages is no synchronous read, got {status} \
             with {body}"
        );
        assert_eq!(
            error_code(&body),
            "UnsupportedDocumentException",
            "case {operation}: expected UnsupportedDocumentException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            state::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
            "case {operation}: expected the one sentence that refusal is stated with, got {body}"
        );
    }
}

/// RULE: the verdict is the page count's, so it does not depend on how the pages state their
/// pixels — every form a PDF states a picture with earns the same sentence.
#[tokio::test]
async fn the_refusal_does_not_depend_on_how_the_pages_state_their_pixels() {
    let router = emulator();
    let first = page_of(&["SIMPARITY LEDGER"]);
    let second = page_of(&["RECEIPT 3307"]);

    // Every form `crate::pdf_drawn_pages` states a picture with, including the codec this
    // emulator decodes nothing of: what the pages show decides nothing here.
    let rows: &[(&str, Pixels)] = &[
        ("samples with no filter at all", Pixels::BareSamples),
        ("samples behind the deflate filter", Pixels::DeflatedSamples),
        ("colour samples", Pixels::DeflatedColour),
        ("the ink of four plates", Pixels::DeflatedInkPlates),
        ("the JPEG codec", Pixels::Jpeg),
        ("a codec nothing here decodes", Pixels::Undecoded),
    ];

    for (row, pixels) in rows {
        let document = drawn_document(&[&first, &second], *pixels, &[]);
        for operation in OPERATIONS {
            let case = format!("{row} on {operation}");
            let (status, body) = read_inline(&router, operation, &document).await;
            assert_eq!(
                status, 400,
                "case {case}: a document of two pages is no synchronous read, got {status} \
                 with {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnsupportedDocumentException",
                "case {case}: expected UnsupportedDocumentException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                state::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
                "case {case}: expected the one sentence that refusal is stated with, got {body}"
            );
        }
    }
}

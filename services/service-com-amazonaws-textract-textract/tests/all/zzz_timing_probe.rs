// SPDX-License-Identifier: CC0-1.0

//! ONE PAGE OF PIXELS, submitted two ways: as the raster document it is, and as the single
//! page of a PDF that DRAWS it. Driven end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a page of a PDF that states no text draws a picture of itself, and the
//! characters are in those pixels — so they are read off them by the one recogniser every
//! raster read of this service goes through. A scanned page is therefore not a weaker channel
//! than a submitted PNG: the SAME pixels answer with the same words, the same lines and the
//! same page count whichever document carried them. That is the comparison this issue's
//! reproduction asks for — a PDF of the page against a PNG of the same page — and it is an
//! invariant rather than a value, so it holds for any page either channel can carry.
//!
//! The rows span what the rule generalises over: what the sheet shows (one line, two lines,
//! figures and punctuation), the size the ink is drawn at and where on the sheet it sits.
//! Every sheet is a letter page at 150 dots per inch — the size a scanner or a print-to-PDF
//! pipeline produces — RENDERED here from known text, and the PDF is written by
//! `crate::pdf_drawn_pages`' own writer with the sheet's samples behind the deflate filter, so
//! the two channels carry pixel-for-pixel the same page.
//!
//! The file's name is an artefact of the tooling this suite was added with, which could create
//! and rewrite a file but neither rename nor delete one; what it holds is the rule above.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};

use crate::document_extraction::blocks_of;
use crate::pdf_drawn_pages::{drawn_document, Pixels};
use crate::raster_documents::{raster_document, render, texts_of, Paper};
use crate::s3_sourced_documents::{call, emulator};

/// The sheet every row is drawn on: letter paper at 150 dots per inch, which is the size a
/// scanned or rendered page of a document arrives at.
const SHEET: (u32, u32) = (1275, 1650);

/// A sheet of that size with `lines` drawn on it `scale` times the font's own size, their
/// top-left corner at `at`.
fn sheet(lines: &[&str], scale: usize, at: (i64, i64)) -> GrayImage {
    let mut page = GrayImage::from_pixel(SHEET.0, SHEET.1, Luma([u8::MAX]));
    let drawn = render(
        lines,
        Paper {
            scale,
            ..Paper::plain()
        },
    );
    image::imageops::overlay(&mut page, &drawn, at.0, at.1);
    page
}

/// One row: a sheet of that size, drawn from known text.
struct Row<'a> {
    case: &'a str,
    lines: &'a [&'a str],
    scale: usize,
    at: (i64, i64),
}

#[tokio::test]
async fn the_same_page_of_pixels_answers_the_same_whichever_document_carried_it() {
    let router = emulator();

    let rows: &[Row<'_>] = &[
        Row {
            case: "one line near the top",
            lines: &["SLATE HARBOR"],
            scale: 3,
            at: (90, 120),
        },
        Row {
            case: "two lines lower down",
            lines: &["INVOICE 7781", "DUE 2026"],
            scale: 2,
            at: (160, 700),
        },
        Row {
            case: "figures and punctuation",
            lines: &["TOTAL 1250.00"],
            scale: 4,
            at: (120, 400),
        },
    ];

    for row in rows {
        let (case, lines) = (row.case, row.lines);
        let page = sheet(lines, row.scale, row.at);
        let document = drawn_document(&[&page], Pixels::DeflatedSamples, &[]);
        let channels: Vec<(&str, Value)> = vec![
            ("a PNG of the sheet", raster_document(&page, ImageFormat::Png)),
            (
                "a PDF whose page draws the sheet",
                json!({ "Bytes": aws_smithy_types::base64::encode(&document) }),
            ),
        ];

        let mut answers: Vec<(&str, Vec<String>, Vec<String>)> = Vec::new();
        for (channel, member) in channels {
            let case = format!("{case} / {channel}");
            let (status, body) =
                call(&router, "DetectDocumentText", &json!({ "Document": member })).await;
            assert_eq!(
                status, 200,
                "case {case}: a page of pixels must be read, got {status} with {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(1),
                "case {case}: one page of pixels is one page of the document, got {body}"
            );
            let blocks = blocks_of(&body);
            let words = texts_of(&blocks, "WORD");
            assert!(
                !words.is_empty(),
                "case {case}: the sheet shows {lines:?}, so its words must be read, got {body}"
            );
            answers.push((channel, words, texts_of(&blocks, "LINE")));
        }

        let [(raster, raster_words, raster_lines), (pdf, pdf_words, pdf_lines)] =
            answers.as_slice()
        else {
            panic!("case {case}: both channels must have answered, got {answers:?}");
        };
        assert_eq!(
            pdf_words, raster_words,
            "case {case}: {pdf} must read the words {raster} reads off the same pixels"
        );
        assert_eq!(
            pdf_lines, raster_lines,
            "case {case}: {pdf} must read the lines {raster} reads off the same pixels"
        );
    }
}

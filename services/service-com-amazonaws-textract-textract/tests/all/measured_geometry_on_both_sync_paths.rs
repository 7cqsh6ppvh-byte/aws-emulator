// SPDX-License-Identifier: CC0-1.0

//! What the TWO synchronous read paths answer ONE submitted raster with: geometry and
//! confidence measured on that raster, and the same measurements on either path.
//!
//! RULE under test, over a table of rasters rather than one recorded page: every `Geometry`
//! and every `Confidence` a block carries is a measurement of the part of the submitted
//! document that block was read from. `Geometry$BoundingBox` is "an axis-aligned coarse
//! representation of the location of the recognized item on the document page", with
//! Left/Top/Width/Height "as a ratio of overall document page width/height";
//! `Block$Confidence` is "the confidence score that Amazon Textract has in the accuracy of
//! the recognized text and the accuracy of the geometry points around the recognized text";
//! and a `PAGE` block "contains a list of the LINE Block objects that are detected on a
//! document page", so its own box is the page those blocks were detected on. Three
//! consequences are pinned here together, because the service has ONE document model under
//! both synchronous operations:
//!
//! * `DetectDocumentText` and `AnalyzeDocument` report the SAME `LINE` and `WORD` blocks and
//!   the same `PAGE` geometry for one document — neither path lays a document out its own
//!   way, and neither answers out of the other's reading, since each call here goes to an
//!   emulator of its own, which makes the agreement a measurement taken twice off the same
//!   bytes rather than one reading reported twice;
//! * every `LINE`/`WORD` box lies in the cells the ink was DRAWN in and covers them, so it is
//!   not the character grid an unmeasured document is laid out on
//!   ([`state::PAGE_MARGIN`]/[`state::CHAR_WIDTH`]), whose cells every page drawn here sets
//!   its words far wider than;
//! * every block of either answer lies inside the page it was detected on.
//!
//! The rows differ along what the rule generalises over: the size the ink is drawn at, how far
//! it sits from the page's corner, how many lines and words it holds, the polarity of the ink,
//! the coding the raster arrived in, and the `FeatureTypes` the analysis path is asked for.
//!
//! `crate::block_geometry` pins the measurement itself over the detection path row by row and
//! owns the drawn-cell arithmetic this suite reads its pages through,
//! `crate::photographed_page_extent` owns the rule that the `PAGE` box is the page detected on
//! the raster (the whole of it, or the sheet a page covers inside a frame), and
//! `crate::block_outlines` owns the polygon invariant asserted here through its own helper.
//! What is pinned here is the one document read BOTH ways: the pair of answers a client gets
//! when it detects the text on a page and then analyses the same page.

use image::ImageFormat;
use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::state;

use crate::block_geometry::{bbox_of, children, drawn, sample_lines, word_columns};
use crate::block_outlines::assert_inscribed;
use crate::document_extraction::{
    assert_block_graph, block_id, block_text, block_type, blocks_of, call, harness, of_type,
};
use crate::raster_documents::{raster_document, render, Paper};

/// One row of the table: the raster that is submitted, and the `FeatureTypes` the analysis
/// path is asked for over it.
struct Case {
    name: &'static str,
    lines: Vec<&'static str>,
    paper: Paper,
    format: ImageFormat,
    /// `FeatureTypes` of the `AnalyzeDocument` call, which that operation requires.
    features: Vec<&'static str>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "a page rendered at twice the font's size, analysed for forms and tables",
            lines: sample_lines(),
            paper: Paper {
                scale: 2,
                margin: 6,
                ..Paper::plain()
            },
            format: ImageFormat::Png,
            features: vec!["FORMS", "TABLES"],
        },
        Case {
            name: "a page drawn larger, whose ink sits far from its corner",
            lines: sample_lines(),
            paper: Paper {
                scale: 4,
                margin: 20,
                ..Paper::plain()
            },
            format: ImageFormat::Png,
            features: vec!["FORMS"],
        },
        Case {
            name: "six short lines in a lossy coding",
            lines: vec!["One", "Two", "Three", "Four", "Five", "Six"],
            paper: Paper {
                scale: 3,
                margin: 10,
                ..Paper::plain()
            },
            format: ImageFormat::Jpeg,
            features: vec!["TABLES"],
        },
        Case {
            name: "one line of light ink on a dark page",
            lines: vec!["SOLO 1250.00"],
            paper: Paper {
                scale: 4,
                margin: 9,
                background: 12,
                ink: 243,
                ..Paper::plain()
            },
            format: ImageFormat::Png,
            features: vec!["FORMS"],
        },
    ]
}

/// The whole of what was submitted: a page rendered AS a page is the page detected on it, so
/// this is what its `PAGE` block reports. A page covering part of a larger raster is
/// `crate::photographed_page_extent`'s rule.
const WHOLE_RASTER: crate::block_geometry::Rect = crate::block_geometry::Rect {
    left: 0.0,
    top: 0.0,
    width: 1.0,
    height: 1.0,
};

/// The blocks one read path answers this row's raster with, read through an emulator of its
/// own so nothing of the other path's reading is reused.
async fn answer(case: &Case, document: &Value, operation: &str) -> Vec<Value> {
    let request = if operation == "AnalyzeDocument" {
        json!({ "Document": document, "FeatureTypes": case.features })
    } else {
        json!({ "Document": document })
    };
    let router = harness();
    let (status, body) = call(&router, operation, &request).await;
    assert_eq!(
        status, 200,
        "case {:?}: {operation} over a readable raster must answer 200, got {status} with \
         {body}",
        case.name
    );
    let blocks = blocks_of(&body);
    assert_block_graph(case.name, &body, &blocks, None);
    blocks
}

/// The `LINE` and `WORD` blocks of an answer, in the order they were answered.
fn text_blocks(blocks: &[Value]) -> Vec<&Value> {
    blocks
        .iter()
        .filter(|block| matches!(block_type(block), "LINE" | "WORD"))
        .collect()
}

/// The one `PAGE` block of an answer over one raster.
fn page_block<'a>(case: &str, blocks: &'a [Value]) -> &'a Value {
    let pages = of_type(blocks, "PAGE");
    assert_eq!(
        pages.len(),
        1,
        "case {case:?}: one submitted raster is one PAGE block, got {} of them in {blocks:?}",
        pages.len()
    );
    pages[0]
}

#[tokio::test]
async fn both_synchronous_paths_report_the_geometry_measured_on_one_raster() {
    for case in cases() {
        let page = render(&case.lines, case.paper);
        let (width, height) = (page.width(), page.height());
        let document = raster_document(&page, case.format);
        // Two pixels of slack per font pixel: a lossy coding and a binarisation both decide
        // an edge pixel, and the assertion is about WHERE the ink is, not about which of its
        // edge pixels was called ink.
        let tol = 2.0 * case.paper.scale as f64 / f64::from(width.min(height));

        let detected = answer(&case, &document, "DetectDocumentText").await;
        let analysed = answer(&case, &document, "AnalyzeDocument").await;

        // One document, two read paths: the LINE and WORD blocks are the same blocks, down to
        // the last bit of every coordinate and every score. Each path read the bytes through
        // an emulator of its own, so this says the values were measured on those bytes both
        // times as well as that neither path has a layout of its own.
        assert_eq!(
            text_blocks(&detected),
            text_blocks(&analysed),
            "case {:?}: both synchronous read paths describe one document, so they report one \
             set of LINE and WORD blocks",
            case.name
        );
        let detected_page = page_block(case.name, &detected);
        assert_eq!(
            detected_page.get("Geometry"),
            page_block(case.name, &analysed).get("Geometry"),
            "case {:?}: the page both paths detected is one page, so they report one PAGE \
             geometry",
            case.name
        );

        // Each block's score is a measurement over the ink it was read from, so it is a
        // percentage inside `Percent`'s `0..=100` range and above zero — zero is what a page
        // nothing was recognised on would report.
        for block in text_blocks(&detected) {
            let confidence = block.get("Confidence").and_then(Value::as_f64);
            let confidence = confidence.unwrap_or_else(|| {
                panic!(
                    "case {:?}: {} block {} must report the confidence it was read with, got \
                     {block}",
                    case.name,
                    block_type(block),
                    block_id(block)
                )
            });
            assert!(
                confidence > 0.0 && confidence <= 100.0,
                "case {:?}: {} block {} reports the score measured over its own ink, which is \
                 a percentage above zero, got {confidence}",
                case.name,
                block_type(block),
                block_id(block)
            );
        }

        // This row rendered its page AS a page, so the page detected on the raster is the
        // whole of it, and every block read off it lies inside that page and outlines its own
        // marks inside its own box.
        let page_box = bbox_of(case.name, detected_page);
        assert!(
            (page_box.left - WHOLE_RASTER.left).abs() < 1e-6
                && (page_box.top - WHOLE_RASTER.top).abs() < 1e-6
                && (page_box.width - WHOLE_RASTER.width).abs() < 1e-6
                && (page_box.height - WHOLE_RASTER.height).abs() < 1e-6,
            "case {:?}: a page rendered as a page is detected over the whole of what was \
             submitted {WHOLE_RASTER:?}, got {page_box:?}",
            case.name
        );
        for block in detected.iter().chain(analysed.iter()) {
            let bbox = bbox_of(case.name, block);
            assert!(
                bbox.within(&page_box, 2.0 * tol),
                "case {:?}: {} block {} at {bbox:?} was detected on the page {page_box:?}, so \
                 it lies inside it",
                case.name,
                block_type(block),
                block_id(block)
            );
            assert_inscribed(case.name, block);
        }

        let lines = of_type(&detected, "LINE");
        assert_eq!(
            lines.len(),
            case.lines.len(),
            "case {:?}: one LINE per line of ink drawn, got {:?}",
            case.name,
            lines.iter().map(|line| block_text(line)).collect::<Vec<_>>()
        );

        for (row, line) in lines.iter().enumerate() {
            let line_box = bbox_of(case.name, line);
            let words = children(&detected, line);
            let drawn_words = word_columns(case.lines[row]);
            assert_eq!(
                words
                    .iter()
                    .map(|word| block_text(word).to_string())
                    .collect::<Vec<String>>(),
                drawn_words
                    .iter()
                    .map(|(_, _, text)| text.clone())
                    .collect::<Vec<String>>(),
                "case {:?}: LINE {row} reports the words that were drawn on it",
                case.name
            );

            let mut reached = line_box.left - tol;
            for (word, (first, last, text)) in words.iter().zip(drawn_words.iter()) {
                let word_box = bbox_of(case.name, word);
                // WHERE this word's own ink was put: the cells the renderer drew its
                // characters in. Only a measurement of those pixels lands inside them.
                let cells = drawn(case.paper, width, height, row, *first, *last);
                assert!(
                    word_box.within(&cells, 2.0 * tol),
                    "case {:?}: WORD {text:?} was drawn at {cells:?}, so its box is measured \
                     there, got {word_box:?}",
                    case.name
                );
                assert!(
                    word_box.width >= 0.3 * cells.width,
                    "case {:?}: WORD {text:?} covers the ink it was read from (drawn \
                     {cells:?}), got {word_box:?}",
                    case.name
                );
                assert!(
                    word_box.left >= reached,
                    "case {:?}: the words of a line are reported in reading order and do not \
                     share a box, got {word_box:?} after {reached}",
                    case.name
                );
                reached = word_box.right() - tol;

                // ... and it is not the cell the character grid would lay this word out in.
                // That grid is `state::PAGE_MARGIN` plus `state::CHAR_WIDTH` per character
                // column, which every page drawn here sets its words far wider than, so a
                // grid box served as the answer shows in the width alone.
                let grid_width = text.chars().count() as f64 * f64::from(state::CHAR_WIDTH);
                assert!(
                    (word_box.width - grid_width).abs() > 0.02,
                    "case {:?}: WORD {text:?} reports the extent of its own ink, not the \
                     character-grid cell of {} columns from {} ({grid_width} wide), got \
                     {word_box:?}",
                    case.name,
                    text.chars().count(),
                    state::PAGE_MARGIN
                );
            }
        }
    }
}

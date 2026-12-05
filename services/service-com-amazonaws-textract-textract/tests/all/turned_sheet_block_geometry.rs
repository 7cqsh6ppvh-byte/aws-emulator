// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the three MEASUREMENTS a block's `Geometry` is made of, taken
//! together on the page that needs all three at once: a page whose characters are drawn at a
//! quarter turn, standing on a sheet that covers part of the submitted raster.
//!
//! The rule, over a table of pages rather than one recorded document:
//!
//! * `Geometry$BoundingBox` is "an axis-aligned coarse representation of the location of the
//!   recognized item on the document page", with the upper-left corner of the image as the
//!   origin and Left/Top/Width/Height as ratios of the page's own width and height, so every
//!   block reports where its OWN item sits on the submitted raster — and a `PAGE` block,
//!   which "contains a list of child `Block` objects that are detected on a document page",
//!   reports the page those children were detected on: the sheet they stand on, never the
//!   extent of one of them and never a stock rectangle repeated across blocks.
//! * `Geometry$Polygon` is, "within the bounding box, a fine-grained polygon around the
//!   recognized item", so its four points are that item's own extreme marks — the topmost,
//!   the rightmost, the bottommost and the leftmost — and the list runs clockwise from the
//!   corner the item's characters were READ from. A page read at a quarter turn therefore
//!   starts its traversal at the corner that turn started at, which is what makes the
//!   polygon a traversal of the item at the orientation the page was read at rather than a
//!   restatement of the box's corners in a fixed order.
//! * `Geometry$RotationAngle` "provides a numerical value corresponding to the rotation of
//!   the WORD block. Possible values are 0, 90, 180, and 270", so it is the measured quarter
//!   turn of the page the words were read off.
//! * `Block$Confidence` targets `Percent` (`@range 0..100`) and is "the confidence score
//!   that Amazon Textract has in the accuracy of the recognized text and the accuracy of the
//!   geometry points around the recognized text", so it is a score measured over the
//!   characters that block was read from — the same bytes measure the same score, whichever
//!   emulator reads them.
//!
//! Each suite elsewhere pins one of these over pages drawn flat (`crate::block_geometry` the
//! boxes, `crate::block_outlines` the polygons of an upright and an upside-down page,
//! `crate::page_block_extent` and `crate::photographed_page_extent` the `PAGE` extent,
//! `crate::page_turns_of_a_pixel_face` the turn). What is pinned HERE is the composite none
//! of them covers: the page is read at a turn AND stands on a measured sheet, so the box, the
//! polygon's starting corner (for every one of the four turns, the two quarter turns
//! included) and the angle all have to agree about one page at once.
//!
//! The rows differ along what the rule generalises over: the quarter turn the page's
//! characters are drawn at, whether the sheet covers part of the raster or the whole of it,
//! the coding the raster arrives in, and the read path it is read through. Every page is
//! DRAWN here, on a sheet this suite places itself, so what is asserted is where the ink and
//! the sheet were really put — never a recorded answer.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};

use crate::block_geometry::{bbox_of, polygon_of, Rect};
use crate::document_extraction::{
    assert_block_graph, block_id, block_type, blocks_of, call, harness, of_type,
};
use crate::page_block_extent::turned;
use crate::raster_documents::{raster_document, render, texts_of, Paper};

/// The lines every row draws on its sheet: a heading of capitals, a labelled figure and a
/// total, so a page carries several lines and a line several words of different lengths.
const LINES: &[&str] = &[
    "SIMPARITY LEDGER",
    "Account Number: 48213",
    "Total Due 1250.00",
];

/// The sheet a row draws, in pixels. Square, so the drawn text fits on it at any of its
/// quarter turns and the sheet a row expects back is the same rectangle for every turn.
const SHEET: (u32, u32) = (400, 400);

/// The raster a framed row submits, in pixels: larger than the sheet on every side, so there
/// is ground around the sheet for the page's own extent to be measured against.
const RASTER: (u32, u32) = (520, 520);

/// Where the sheet's top-left corner sits on that raster.
const AT: (u32, u32) = (56, 64);

/// Where the drawn text's top-left corner sits on the sheet, leaving the page's own margins
/// around it.
const TEXT_AT: (u32, u32) = (16, 20);

/// The tone of the ground around the sheet: lighter than the sheet, which carries the page's
/// dark ink.
const GROUND: u8 = 250;

/// The whole of what was submitted, which is the page of a row that frames its sheet with
/// nothing.
const WHOLE_RASTER: Rect = Rect {
    left: 0.0,
    top: 0.0,
    width: 1.0,
    height: 1.0,
};

/// A sheet of its own tone, carrying dark text, so the ground around it stands clear of the
/// sheet while the page's INK is still the one thing on the raster that is ink.
fn sheet_paper() -> Paper {
    Paper {
        background: 200,
        ink: 0,
        ..Paper::plain()
    }
}

/// One row of the table.
struct Case {
    name: &'static str,
    /// Clockwise quarter turns the page's characters are drawn at.
    turns: u8,
    /// Whether the sheet stands on a larger ground: `false` submits the sheet itself, whose
    /// border is the page's own margins, so the page covers the whole raster.
    framed: bool,
    format: ImageFormat,
    operation: &'static str,
    /// The `FeatureTypes` of an `AnalyzeDocument` row; empty for text detection.
    features: Vec<&'static str>,
    /// How far a reported edge may sit from the drawn one, in pixels of the submitted raster:
    /// one for a row whose pixels arrive as they were drawn, a few for one coded lossily,
    /// whose edges arrive with the ringing such a coding leaves around them.
    tolerance: f64,
}

impl Case {
    /// A sheet standing on a ground, read through `DetectDocumentText`.
    fn framed(name: &'static str, turns: u8) -> Self {
        Self {
            name,
            turns,
            framed: true,
            format: ImageFormat::Png,
            operation: "DetectDocumentText",
            features: Vec::new(),
            tolerance: 1.0,
        }
    }
}

fn cases() -> Vec<Case> {
    vec![
        // The four quarter turns a page can be drawn at, each on a sheet inside a ground:
        // the turn decides the corner every polygon starts at and the angle every WORD
        // reports, while the sheet decides the page they are all measured against.
        Case::framed("a page drawn upright on a sheet inside a ground", 0),
        Case::framed("a page drawn a quarter turn clockwise on that sheet", 1),
        Case::framed("a page drawn upside down on that sheet", 2),
        Case::framed("a page drawn three quarters of a turn clockwise on that sheet", 3),
        // The same turned page coded lossily, which moves every tone of it about and leaves
        // ringing along the sheet's own edge.
        Case {
            format: ImageFormat::Jpeg,
            tolerance: 4.0,
            ..Case::framed("an upside-down page on that sheet in a lossy coding", 2)
        },
        // The analysis path assembles its own answer around the same blocks.
        Case {
            operation: "AnalyzeDocument",
            features: vec!["FORMS"],
            ..Case::framed("the analysis path over a quarter-turned page on that sheet", 1)
        },
        // CONTROL: the sheet itself is what is submitted, so what lies around the marks is
        // the page's OWN ground and the page covers the whole raster. The turn conventions
        // hold there just the same.
        Case {
            framed: false,
            ..Case::framed("a quarter-turned page submitted inside no frame", 1)
        },
    ]
}

/// The sheet a row draws: its own ground, carrying this row's text drawn at its turn.
fn sheet_of(turns: u8) -> GrayImage {
    let paper = sheet_paper();
    let drawn = turned(&render(LINES, paper), turns);
    let mut sheet = GrayImage::from_pixel(SHEET.0, SHEET.1, Luma([paper.background]));
    for y in 0..drawn.height() {
        for x in 0..drawn.width() {
            let (column, row) = (TEXT_AT.0 + x, TEXT_AT.1 + y);
            if column < SHEET.0 && row < SHEET.1 {
                sheet.put_pixel(column, row, *drawn.get_pixel(x, y));
            }
        }
    }
    sheet
}

/// The raster a row submits: its sheet, on the ground it lies on.
fn raster_of(case: &Case) -> GrayImage {
    let sheet = sheet_of(case.turns);
    if !case.framed {
        return sheet;
    }
    let mut raster = GrayImage::from_pixel(RASTER.0, RASTER.1, Luma([GROUND]));
    for y in 0..sheet.height() {
        for x in 0..sheet.width() {
            let (column, row) = (AT.0 + x, AT.1 + y);
            if column < RASTER.0 && row < RASTER.1 {
                raster.put_pixel(column, row, *sheet.get_pixel(x, y));
            }
        }
    }
    raster
}

/// The page this row drew, as the page-relative fractions `BoundingBox` is expressed in:
/// this suite's own record of where it put the sheet.
fn drawn_page(case: &Case) -> Rect {
    if !case.framed {
        return WHOLE_RASTER;
    }
    Rect {
        left: f64::from(AT.0) / f64::from(RASTER.0),
        top: f64::from(AT.1) / f64::from(RASTER.1),
        width: f64::from(SHEET.0) / f64::from(RASTER.0),
        height: f64::from(SHEET.1) / f64::from(RASTER.1),
    }
}

fn rotation_of(block: &Value) -> Option<f64> {
    block
        .get("Geometry")
        .and_then(|geometry| geometry.get("RotationAngle"))
        .and_then(Value::as_f64)
}

fn confidence_of(block: &Value) -> Option<f64> {
    block.get("Confidence").and_then(Value::as_f64)
}

/// The box enclosing every one of `blocks`, or `None` when there are none.
fn union_of(case: &str, blocks: &[&Value]) -> Option<Rect> {
    let boxes: Vec<Rect> = blocks.iter().map(|block| bbox_of(case, block)).collect();
    let (first, rest) = boxes.split_first()?;
    let mut union = *first;
    for rect in rest {
        let right = union.right().max(rect.right());
        let bottom = union.bottom().max(rect.bottom());
        union.left = union.left.min(rect.left);
        union.top = union.top.min(rect.top);
        union.width = right - union.left;
        union.height = bottom - union.top;
    }
    Some(union)
}

/// Every point of this block's polygon touches the edge of its own box that the traversal
/// order puts it on, for a page whose characters were read at `turns` quarter turns.
///
/// The polygon's points are the item's extreme marks — the topmost, the rightmost, the
/// bottommost and the leftmost, in that clockwise order — started at the corner the
/// characters were read from. So the i-th point of a page read at `turns` is the
/// `(i + turns)`-th of them, and it lies on the edge that mark is extreme against. That is
/// the one statement that distinguishes a traversal taken at the page's own read orientation
/// from a list of corners in a fixed order, and it holds for a quarter turn as much as for a
/// half one.
fn assert_read_from_corner(case: &str, block: &Value, turns: u8) {
    let rect = bbox_of(case, block);
    let polygon = polygon_of(case, block);
    assert_eq!(
        polygon.len(),
        4,
        "case {case:?}: {} block {} must outline its item with four points, got {polygon:?}",
        block_type(block),
        block_id(block)
    );
    for (index, point) in polygon.iter().enumerate() {
        let (edge, expected, reported) = match (index + usize::from(turns)) % 4 {
            0 => ("Top", rect.top, point.1),
            1 => ("Right", rect.right(), point.0),
            2 => ("Bottom", rect.bottom(), point.1),
            _ => ("Left", rect.left, point.0),
        };
        assert!(
            (expected - reported).abs() < 1e-6,
            "case {case:?}: {} block {} was read at {}°, so point {index} of its Polygon is \
             the mark on the {edge} edge of its own BoundingBox ({expected}), got {reported} \
             in {polygon:?} around {rect:?}",
            block_type(block),
            block_id(block),
            f64::from(u16::from(turns % 4)) * 90.0
        );
    }
}

/// The blocks one row's raster comes back with, over a fresh emulator.
async fn blocks_of_case(case: &Case) -> Vec<Value> {
    let router = harness();
    let document = raster_document(&raster_of(case), case.format);
    let request = if case.features.is_empty() {
        json!({ "Document": document })
    } else {
        json!({ "Document": document, "FeatureTypes": case.features })
    };
    let (status, body) = call(&router, case.operation, &request).await;
    assert_eq!(
        status, 200,
        "case {:?}: a readable page must answer 200, got {status} with {body}",
        case.name
    );
    let blocks = blocks_of(&body);
    assert_block_graph(case.name, &body, &blocks, None);
    blocks
}

#[tokio::test]
async fn blocks_of_a_turned_page_report_the_sheet_the_ink_and_the_turn_measured_on_it() {
    for case in cases() {
        let blocks = blocks_of_case(&case).await;

        // The page was read at the turn its characters were drawn at: its words come back as
        // the words that were drawn, and every WORD reports that turn as its RotationAngle.
        assert_eq!(
            texts_of(&blocks, "LINE"),
            LINES.iter().map(ToString::to_string).collect::<Vec<String>>(),
            "case {:?}: the LINE blocks must report the lines the page was drawn from",
            case.name
        );
        let drawn_turn = f64::from(u16::from(case.turns % 4)) * 90.0;
        let words = of_type(&blocks, "WORD");
        assert!(
            !words.is_empty(),
            "case {:?}: a page of ink is read as the words drawn on it, got {blocks:?}",
            case.name
        );
        for word in &words {
            assert_eq!(
                rotation_of(word),
                Some(drawn_turn),
                "case {:?}: the turn a page's characters are drawn at is the RotationAngle \
                 of every WORD, got {:?} on {:?}",
                case.name,
                rotation_of(word),
                word.get("Text")
            );
        }

        // The PAGE block reports the page this row drew: the sheet where it put it, measured
        // off the submitted pixels.
        let pages = of_type(&blocks, "PAGE");
        assert_eq!(
            pages.len(),
            1,
            "case {:?}: one submitted raster is one PAGE block, got {pages:?}",
            case.name
        );
        let page_box = bbox_of(case.name, pages[0]);
        let drawn = drawn_page(&case);
        let tol = case.tolerance / f64::from(RASTER.0.min(RASTER.1));
        assert!(
            (page_box.left - drawn.left).abs() <= tol
                && (page_box.top - drawn.top).abs() <= tol
                && (page_box.width - drawn.width).abs() <= 2.0 * tol
                && (page_box.height - drawn.height).abs() <= 2.0 * tol,
            "case {:?}: the PAGE box is the page this row drew {drawn:?}, got {page_box:?}",
            case.name
        );

        // Every other block sits on that page, and the page is larger than the extent of its
        // own children: a PAGE reports the page its children were detected on, so it can
        // never be the box around one of them or around all of them.
        for block in &blocks {
            if block_type(block) == "PAGE" {
                continue;
            }
            let block_box = bbox_of(case.name, block);
            assert!(
                block_box.left >= page_box.left - tol
                    && block_box.top >= page_box.top - tol
                    && block_box.right() <= page_box.right() + tol
                    && block_box.bottom() <= page_box.bottom() + tol,
                "case {:?}: {} block {} at {block_box:?} was detected on the page \
                 {page_box:?}, so it must sit on it",
                case.name,
                block_type(block),
                block_id(block)
            );
        }
        let lines = of_type(&blocks, "LINE");
        let ink = union_of(case.name, &lines)
            .unwrap_or_else(|| panic!("case {:?}: the page carries lines of ink", case.name));
        assert!(
            ink.width < page_box.width - 0.02 && ink.height < page_box.height - 0.02,
            "case {:?}: the ink of the page spans {ink:?}, which the PAGE box {page_box:?} \
             must be larger than: a PAGE reports the page, not the extent of its children",
            case.name
        );

        // Every block's polygon is the traversal of its own item at the orientation the page
        // was read at.
        for block in &blocks {
            assert_read_from_corner(case.name, block, case.turns);
        }

        // No two of the page's PAGE/LINE/WORD blocks report one rectangle: each is measured
        // over its own ink (and the PAGE over the sheet that ink stands on), so a rectangle
        // repeated across unrelated blocks would be a layout rather than a measurement.
        // Lines of several words are drawn above exactly so that no LINE spans the ink of a
        // single WORD.
        let measured: Vec<&Value> = blocks
            .iter()
            .filter(|block| matches!(block_type(block), "PAGE" | "LINE" | "WORD"))
            .collect();
        for (first, one) in measured.iter().enumerate() {
            for other in measured.iter().skip(first + 1) {
                let (here, there) = (bbox_of(case.name, one), bbox_of(case.name, other));
                assert!(
                    here != there,
                    "case {:?}: {} block {} and {} block {} report one rectangle {here:?}, \
                     so it was not measured over either item's own marks",
                    case.name,
                    block_type(one),
                    block_id(one),
                    block_type(other),
                    block_id(other)
                );
            }
        }

        // Every block read off characters reports the score measured over them, inside
        // `Percent`'s range and above nothing: a page whose words came back was recognised.
        for block in lines.iter().chain(words.iter()) {
            let confidence = confidence_of(block).unwrap_or_else(|| {
                panic!(
                    "case {:?}: {} block {} must report the confidence it was read with",
                    case.name,
                    block_type(block),
                    block_id(block)
                )
            });
            assert!(
                confidence > 0.0 && confidence <= 100.0,
                "case {:?}: {} block {} reports a measured score in 0..100, got {confidence}",
                case.name,
                block_type(block),
                block_id(block)
            );
        }
    }
}

/// The same bytes, read twice by two emulators of their own, report the same blocks: every
/// box, every polygon point and every confidence of a turned page on a measured sheet is a
/// measurement of the submitted pixels, so neither reading can differ from the other.
#[tokio::test]
async fn two_readings_of_one_turned_page_report_the_same_geometry_and_confidence() {
    let case = Case::framed("an upside-down page on a sheet inside a ground", 2);
    let mut answers: Vec<Vec<Value>> = Vec::new();
    for _ in 0..2 {
        answers.push(blocks_of_case(&case).await);
    }
    assert!(
        answers[0].len() > 1,
        "case {:?}: the sheet carries text, so it is read into more than a PAGE block, got \
         {:?}",
        case.name,
        answers[0]
    );
    assert_eq!(
        answers[0], answers[1],
        "case {:?}: two readings of one raster report the same blocks, got {:?} and {:?}",
        case.name, answers[0], answers[1]
    );
}

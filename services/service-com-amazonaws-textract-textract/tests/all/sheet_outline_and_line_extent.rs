// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the rule that a block's `Geometry` is the FINEST measurement taken
//! of that block's own item — for the two blocks whose item is not a word of ink: the `PAGE`,
//! and a word of a line the recogniser measured but did not separate the way the line's text
//! lays it out.
//!
//! `Geometry$BoundingBox` is "an axis-aligned COARSE representation of the location of the
//! recognized item on the document page" and `Geometry$Polygon` is, "within the bounding box,
//! a FINE-GRAINED polygon around the recognized item", so the two describe the SAME item at
//! two grains: the box bounds it and the polygon follows its own shape. A `PAGE` block's item
//! is the page — "the bounding box around the detected page" — which for a raster is the
//! sheet its marks stand on, so a sheet photographed out of square with the frame around it
//! reports the quadrilateral it covers, inscribed in the box around it, rather than restating
//! that box's four corners; a sheet square with the frame reports those corners, which are
//! its own. The rows of the first table differ along what that rule generalises over: how far
//! and which way the sheet is turned, the polarity of the sheet against the ground around it,
//! the coding the raster arrived in, the read path, and — as the control — a raster that is
//! all page, whose corners are the raster's own.
//!
//! The second table is the same rule one level down. A `WORD`'s item is its own ink; where
//! the recogniser measured the line but separated it into words the line's text does not lay
//! out, no measurement of that word's own ink exists, and the finest measurement there IS of
//! it is the extent of the LINE it stands in — so the line reports what was measured for it
//! (its extent and its score) and the word is placed inside that extent by its own
//! characters, never on a character grid that describes no page. A page nothing was measured
//! on at all is the one case that grid answers, which is the table's control.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::ops::types::Block;
use service_com_amazonaws_textract_textract::state;

use crate::block_geometry::{bbox_of, polygon_of, Rect};
use crate::block_outlines::assert_inscribed;
use crate::document_extraction::{blocks_of, call, harness, of_type};
use crate::raster_documents::{raster_document, render, Paper};

/// The raster every row of the first table submits, in pixels.
const RASTER: (u32, u32) = (440, 320);

/// The sheet every such row lays on it, in pixels, before it is turned.
const SHEET: (f64, f64) = (340.0, 220.0);

/// The point of the raster the sheet is centred on and turned about, in pixels.
const CENTRE: (f64, f64) = (220.0, 160.0);

/// The four corners of a sheet, in pixels, clockwise from its top-left one.
type Quad = [(f64, f64); 4];

/// The sheet turned `degrees` clockwise about [`CENTRE`]: a sheet photographed or scanned out
/// of square with the frame around it.
fn turned(degrees: f64) -> Quad {
    let (half_width, half_height) = (SHEET.0 / 2.0, SHEET.1 / 2.0);
    let radians = degrees.to_radians();
    let (sin, cos) = (radians.sin(), radians.cos());
    [
        (-half_width, -half_height),
        (half_width, -half_height),
        (half_width, half_height),
        (-half_width, half_height),
    ]
    .map(|(dx, dy)| (CENTRE.0 + dx * cos - dy * sin, CENTRE.1 + dx * sin + dy * cos))
}

/// One row of the first table: the raster that is submitted, and what its `PAGE` must report.
struct Case {
    name: &'static str,
    /// Where the sheet lies, or `None` for a raster that is all page.
    sheet: Option<Quad>,
    /// The tone of the sheet, of the ink drawn on it, and of the ground around it.
    tones: (u8, u8, u8),
    /// The lines drawn on the sheet, so the page is really read off it.
    lines: Vec<&'static str>,
    format: ImageFormat,
    operation: &'static str,
    /// The `FeatureTypes` of an `AnalyzeDocument` row; empty for text detection.
    features: Vec<&'static str>,
    /// How far a reported corner may sit from the drawn one, in pixels of the raster: a
    /// pixel or two for a row whose pixels arrive as they were drawn, and more for one coded
    /// lossily, which moves every tone of the sheet's edge about.
    tolerance: f64,
    /// Whether the outline must be FINER than the box around it, which a sheet lying out of
    /// square with the raster is and a sheet square with it is not.
    skewed: bool,
}

impl Case {
    /// A sheet on a ground of its own, read through `DetectDocumentText`.
    fn framed(name: &'static str, degrees: f64) -> Self {
        Self {
            name,
            sheet: Some(turned(degrees)),
            // A ground near enough the sheet's own tone to carry no ink of its own, so what
            // it changes is where the page was detected and nothing else.
            tones: (255, 0, 240),
            lines: vec!["SIMPARITY", "TOTAL 1250.00"],
            format: ImageFormat::Png,
            operation: "DetectDocumentText",
            features: Vec::new(),
            tolerance: 2.0,
            skewed: degrees != 0.0,
        }
    }
}

fn cases() -> Vec<Case> {
    vec![
        // The crux of the rule: a sheet turned clockwise inside its frame. Each corner of
        // the sheet is a corner of the page, and none of them is a corner of the box.
        Case::framed("a sheet turned clockwise inside its frame", 6.0),
        // The same sheet turned the other way, which starts the list at another corner: the
        // outline follows the sheet rather than a fixed order of corners.
        Case::framed("a sheet turned anticlockwise inside its frame", -5.0),
        // A smaller turn: the outline is a measurement, so it follows however far the sheet
        // was turned rather than snapping to one skew.
        Case::framed("a sheet barely out of square with its frame", 2.0),
        // A sheet square with its frame: its own corners ARE the box's, so that is what it
        // reports — the rule is not "never the box's corners".
        Case::framed("a sheet square with its frame", 0.0),
        // The same turned sheet coded lossily, which moves every tone of it about and leaves
        // ringing along the sheet's own edge.
        Case {
            format: ImageFormat::Jpeg,
            tolerance: 5.0,
            ..Case::framed("a turned sheet submitted in a lossy coding", 6.0)
        },
        // Polarity: a dark sheet carrying light ink, on a ground of its own near enough the
        // sheet's tone to carry no ink either, so the rule does not depend on which of the
        // sheet and the ground around it is the lighter tone.
        Case {
            tones: (20, 240, 45),
            ..Case::framed("a dark turned sheet in light ink", 6.0)
        },
        // A turned sheet carrying no marks at all: the page is the sheet it was detected on,
        // whether or not anything was read off it.
        Case {
            lines: Vec::new(),
            ..Case::framed("a turned sheet carrying no marks", 6.0)
        },
        // The analysis path, which assembles its own answer around the same blocks.
        Case {
            operation: "AnalyzeDocument",
            features: vec!["FORMS", "TABLES"],
            ..Case::framed("the analysis path over a turned sheet", 6.0)
        },
        // CONTROL: no frame at all. The raster is all page, so the page's corners are the
        // raster's own four — which are the corners of the box around it.
        Case {
            sheet: None,
            tones: (255, 0, 255),
            skewed: false,
            ..Case::framed("a raster that is all page", 0.0)
        },
    ]
}

/// Whether `(x, y)` lies on the sheet `quad`, whose corners run clockwise.
fn inside(quad: &Quad, x: f64, y: f64) -> bool {
    (0..4).all(|corner| {
        let (ax, ay) = quad[corner];
        let (bx, by) = quad[(corner + 1) % 4];
        (bx - ax) * (y - ay) - (by - ay) * (x - ax) >= 0.0
    })
}

/// The sheet a row's PAGE must be measured over: the one it drew, or the whole raster for a
/// row that drew no frame around its page.
fn drawn_sheet(case: &Case) -> Quad {
    case.sheet.unwrap_or([
        (0.0, 0.0),
        (f64::from(RASTER.0), 0.0),
        (f64::from(RASTER.0), f64::from(RASTER.1)),
        (0.0, f64::from(RASTER.1)),
    ])
}

/// The raster one row submits: its sheet on the ground around it, with its lines drawn on
/// the sheet.
fn raster_of(case: &Case) -> GrayImage {
    let (sheet_tone, ink, ground) = case.tones;
    let mut raster = GrayImage::from_pixel(RASTER.0, RASTER.1, Luma([ground]));
    for y in 0..RASTER.1 {
        for x in 0..RASTER.0 {
            let on_sheet = case
                .sheet
                .is_none_or(|quad| inside(&quad, f64::from(x) + 0.5, f64::from(y) + 0.5));
            if on_sheet {
                raster.put_pixel(x, y, Luma([sheet_tone]));
            }
        }
    }
    if !case.lines.is_empty() {
        let drawn = render(
            &case.lines,
            Paper {
                background: sheet_tone,
                ink,
                ..Paper::plain()
            },
        );
        // Centred on the sheet, so the ink stands well inside it however far it is turned.
        let at = (
            (CENTRE.0 - f64::from(drawn.width()) / 2.0).round().max(0.0) as u32,
            (CENTRE.1 - f64::from(drawn.height()) / 2.0).round().max(0.0) as u32,
        );
        for y in 0..drawn.height() {
            for x in 0..drawn.width() {
                let level = drawn.get_pixel(x, y).0[0];
                let (column, row) = (at.0 + x, at.1 + y);
                if level != sheet_tone && column < RASTER.0 && row < RASTER.1 {
                    raster.put_pixel(column, row, Luma([level]));
                }
            }
        }
    }
    raster
}

/// Which edge of the sheet one point of its outline is the extreme of, and which coordinate
/// of the point that edge fixes.
#[derive(Debug, Clone, Copy)]
struct Extreme {
    what: &'static str,
    /// Whether the edge fixes the point's Y (a topmost or bottommost point) or its X.
    vertical: bool,
    /// The pixel of the raster that edge lies at.
    at: f64,
}

/// What each point of the sheet `quad`'s outline must be, in the order it is listed for a
/// page read as it was submitted: the topmost point of the sheet, then its rightmost, its
/// bottommost and its leftmost.
///
/// Each point is a point OF THE SHEET, so the outline is stated as the edge each one reaches
/// rather than as a corner of the drawn quadrilateral: the topmost row of a sheet lying out
/// of square is a short run along one of its edges, and the point reported is a point of that
/// run.
fn expected_outline(quad: &Quad) -> Vec<Extreme> {
    let fold = |pick: fn(f64, f64) -> f64, of: fn(&(f64, f64)) -> f64, start: f64| {
        quad.iter().map(of).fold(start, pick)
    };
    vec![
        Extreme {
            what: "topmost",
            vertical: true,
            at: fold(f64::min, |point| point.1, f64::MAX),
        },
        Extreme {
            what: "rightmost",
            vertical: false,
            at: fold(f64::max, |point| point.0, f64::MIN),
        },
        Extreme {
            what: "bottommost",
            vertical: true,
            at: fold(f64::max, |point| point.1, f64::MIN),
        },
        Extreme {
            what: "leftmost",
            vertical: false,
            at: fold(f64::min, |point| point.0, f64::MAX),
        },
    ]
}

/// Whether `point`, in pixels, lies on the sheet `quad` — or at most `slack` pixels outside
/// it, which is what the edge of a coded raster and the corner of the extreme pixel itself
/// leave.
fn on_sheet(quad: &Quad, (x, y): (f64, f64), slack: f64) -> bool {
    (0..4).all(|corner| {
        let (ax, ay) = quad[corner];
        let (bx, by) = quad[(corner + 1) % 4];
        let cross = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
        let length = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt().max(1.0);
        cross / length >= -slack
    })
}

/// The box around the sheet `quad`, in the same fractions.
fn expected_box(quad: &Quad) -> Rect {
    let left = quad.iter().map(|point| point.0).fold(f64::MAX, f64::min);
    let right = quad.iter().map(|point| point.0).fold(f64::MIN, f64::max);
    let top = quad.iter().map(|point| point.1).fold(f64::MAX, f64::min);
    let bottom = quad.iter().map(|point| point.1).fold(f64::MIN, f64::max);
    Rect {
        left: left / f64::from(RASTER.0),
        top: top / f64::from(RASTER.1),
        width: (right - left) / f64::from(RASTER.0),
        height: (bottom - top) / f64::from(RASTER.1),
    }
}

/// The angle the page's characters were read at, which its `WORD` blocks report: the angle
/// the outline of every item on the page is listed from.
fn read_angle(blocks: &[Value]) -> f64 {
    of_type(blocks, "WORD")
        .first()
        .and_then(|word| {
            word.get("Geometry")
                .and_then(|geometry| geometry.get("RotationAngle"))
                .and_then(Value::as_f64)
        })
        .unwrap_or(0.0)
}

/// Whether `point` is one of the corners of `rect`, within `tolerance` of it.
fn is_box_corner(point: (f64, f64), rect: &Rect, tolerance: (f64, f64)) -> bool {
    ((point.0 - rect.left).abs() <= tolerance.0 || (point.0 - rect.right()).abs() <= tolerance.0)
        && ((point.1 - rect.top).abs() <= tolerance.1
            || (point.1 - rect.bottom()).abs() <= tolerance.1)
}

#[tokio::test]
async fn a_page_block_outlines_the_sheet_it_was_measured_on() {
    for case in cases() {
        let router = harness();
        let document = raster_document(&raster_of(&case), case.format);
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
        let pages = of_type(&blocks, "PAGE");
        assert_eq!(
            pages.len(),
            1,
            "case {:?}: one submitted raster is one PAGE block, got {} of them in {blocks:?}",
            case.name,
            pages.len()
        );
        if !case.lines.is_empty() {
            assert!(
                !of_type(&blocks, "LINE").is_empty(),
                "case {:?}: the sheet carries lines of ink, so the page is read into LINE \
                 blocks, got {blocks:?}",
                case.name
            );
        }

        let quad = drawn_sheet(&case);
        let tolerance = (
            case.tolerance / f64::from(RASTER.0),
            case.tolerance / f64::from(RASTER.1),
        );
        // The box around the sheet this row drew, which the outline below is inscribed in.
        let page_box = bbox_of(case.name, pages[0]);
        let expected = expected_box(&quad);
        assert!(
            (page_box.left - expected.left).abs() <= tolerance.0
                && (page_box.top - expected.top).abs() <= tolerance.1
                && (page_box.width - expected.width).abs() <= 2.0 * tolerance.0
                && (page_box.height - expected.height).abs() <= 2.0 * tolerance.1,
            "case {:?}: the PAGE box is the box around the sheet this row drew {expected:?}, \
             got {page_box:?}",
            case.name
        );
        assert_inscribed(case.name, pages[0]);

        // The rule: the four points are points OF THE SHEET, each reaching one of its
        // extremes, listed from the corner its characters were read from.
        let reported = polygon_of(case.name, pages[0]);
        assert_eq!(
            reported.len(),
            4,
            "case {:?}: a PAGE outlines its page with four points, got {reported:?}",
            case.name
        );
        let mut wanted = expected_outline(&quad);
        let turns = ((read_angle(&blocks) / 90.0).round() as usize) % 4;
        wanted.rotate_left(turns);
        for (index, (point, want)) in reported.iter().zip(&wanted).enumerate() {
            let at = (
                point.0 * f64::from(RASTER.0),
                point.1 * f64::from(RASTER.1),
            );
            assert!(
                on_sheet(&quad, at, case.tolerance),
                "case {:?}: point {index} of the PAGE outline is a point of the sheet this \
                 row drew {quad:?}, got {at:?} in {reported:?}",
                case.name
            );
            let reached = if want.vertical { at.1 } else { at.0 };
            assert!(
                (reached - want.at).abs() <= case.tolerance,
                "case {:?}: point {index} of the PAGE outline is the {} point of that sheet, \
                 which lies at {} of the raster, got {reached} ({at:?} in {reported:?})",
                case.name,
                want.what,
                want.at
            );
        }

        // And the grain: a sheet out of square with the raster outlines a quadrilateral the
        // box around it does not already state, while one square with it outlines the box's
        // own corners, because those are the sheet's.
        let on_the_box = reported
            .iter()
            .all(|point| is_box_corner(*point, &page_box, tolerance));
        assert_eq!(
            !on_the_box,
            case.skewed,
            "case {:?}: a sheet out of square with the raster outlines its own corners and a \
             sheet square with it the box's, got {reported:?} for the box {page_box:?}",
            case.name
        );
    }
}

/// Where the line of the second table was MEASURED, as the recogniser measured it: a place
/// no character grid puts a line, so a block reporting it was answered from the measurement.
const LINE_EXTENT: state::ocr::Rect = state::ocr::Rect {
    left: 0.52,
    top: 0.30,
    width: 0.40,
    height: 0.06,
};

/// Where the PAGE of that page was detected.
const PAGE_EXTENT: state::ocr::Rect = state::ocr::Rect {
    left: 0.04,
    top: 0.05,
    width: 0.92,
    height: 0.9,
};

/// The score measured over that line's own characters.
const LINE_SCORE: f32 = 88.5;

/// The score measured over the whole page, which is the one a block reports when nothing
/// finer was measured for it at all.
const PAGE_SCORE: f32 = 41.25;

/// What the recogniser measured for the one line of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Measured {
    /// The page was read, and the line's ink was separated into this many words, spread
    /// across [`LINE_EXTENT`].
    Words(usize),
    /// Nothing was measured: no raster was read at all.
    Nothing,
}

/// One row of the second table: the text of the page, and what was measured for it.
struct Line {
    name: &'static str,
    text: &'static str,
    measured: Measured,
    /// The angle the page's characters were read at.
    rotation: f32,
}

fn lines() -> Vec<Line> {
    vec![
        // The crux: the line's text lays out three words and the recogniser separated its
        // ink into one, so no word of it carries a measurement of its own.
        Line {
            name: "three words laid out, one measured",
            text: "TOTAL DUE 1250.00\n",
            measured: Measured::Words(1),
            rotation: 0.0,
        },
        // The other way round, and a page read upside down, which changes the corner each
        // outline is listed from and nothing about the extent.
        Line {
            name: "three words laid out, five measured, read upside down",
            text: "TOTAL DUE 1250.00\n",
            measured: Measured::Words(5),
            rotation: 180.0,
        },
        // A line of one word the recogniser separated into two.
        Line {
            name: "one word laid out, two measured",
            text: "1250.00\n",
            measured: Measured::Words(2),
            rotation: 0.0,
        },
        // CONTROL: the words line up one for one, so every word reports the ink it was read
        // from.
        Line {
            name: "three words laid out, three measured",
            text: "TOTAL DUE 1250.00\n",
            measured: Measured::Words(3),
            rotation: 0.0,
        },
        // CONTROL: nothing was measured on this page at all — its characters were stated by
        // the document rather than drawn on it — so the character grid is what is left.
        Line {
            name: "nothing measured on the page at all",
            text: "TOTAL DUE 1250.00\n",
            measured: Measured::Nothing,
            rotation: 0.0,
        },
    ]
}

/// The `count` words the recogniser measured over [`LINE_EXTENT`], side by side.
fn measured_words(count: usize) -> Vec<state::ocr::MeasuredWord> {
    let step = LINE_EXTENT.width / count.max(1) as f32;
    (0..count)
        .map(|index| state::ocr::MeasuredWord {
            marks: state::ocr::Marks::of_rect(state::ocr::Rect {
                left: LINE_EXTENT.left + step * index as f32,
                top: LINE_EXTENT.top,
                width: step,
                height: LINE_EXTENT.height,
            }),
            confidence: LINE_SCORE,
        })
        .collect()
}

/// The document one row of the second table reads.
fn content(row: &Line) -> state::DocumentContent {
    state::DocumentContent {
        pages: vec![row.text.to_string()],
        confidence: PAGE_SCORE,
        measured: match row.measured {
            Measured::Nothing => Vec::new(),
            Measured::Words(count) => vec![state::MeasuredPage {
                lines: vec![state::ocr::MeasuredLine {
                    confidence: LINE_SCORE,
                    words: measured_words(count),
                }],
                rotation: row.rotation,
                page: state::ocr::Marks::of_rect(PAGE_EXTENT),
            }],
        },
    }
}

/// `block`'s box, as the fractions the test states its expectations in.
fn box_of(case: &str, block: &Block) -> Rect {
    let bbox = block
        .geometry
        .as_ref()
        .and_then(|geometry| geometry.bounding_box.as_ref())
        .unwrap_or_else(|| panic!("case {case:?}: a read block must carry a BoundingBox"));
    Rect {
        left: f64::from(bbox.left),
        top: f64::from(bbox.top),
        width: f64::from(bbox.width),
        height: f64::from(bbox.height),
    }
}

fn as_rect(rect: &state::ocr::Rect) -> Rect {
    Rect {
        left: f64::from(rect.left),
        top: f64::from(rect.top),
        width: f64::from(rect.width),
        height: f64::from(rect.height),
    }
}

/// RULE: every block reports the finest measurement taken of its own item — so a word of a
/// line the recogniser measured but did not separate into the words the line's text lays out
/// is reported inside the extent measured for that LINE, with that line's own score, and the
/// character grid answers only for a page nothing was measured on at all.
///
/// Driven through `state::blocks`, the one block builder every read path of this service
/// answers from, with the measurement set by the test.
#[test]
fn a_word_with_no_measurement_of_its_own_is_placed_inside_its_measured_line() {
    for row in lines() {
        let case = row.name;
        let blocks = state::blocks(
            "a-document-key",
            &content(&row),
            state::FeatureSet {
                forms: true,
                tables: true,
            },
        );
        let of = |kind: &str| -> Vec<&Block> {
            blocks
                .iter()
                .filter(|block| block.block_type.as_deref() == Some(kind))
                .collect()
        };
        let line_blocks = of("LINE");
        assert_eq!(
            line_blocks.len(),
            1,
            "case {case:?}: the page holds one line of text, so one LINE block, got {}",
            line_blocks.len()
        );
        let line_box = box_of(case, line_blocks[0]);
        let words = of("WORD");
        assert_eq!(
            words.len(),
            row.text.split_whitespace().count(),
            "case {case:?}: one WORD block per word the line's text lays out, got {}",
            words.len()
        );

        let measured = row.measured != Measured::Nothing;
        if measured {
            // The LINE reports the extent measured for its own ink, whichever way its words
            // were separated, and the score measured over it rather than the page's.
            let expected = as_rect(&LINE_EXTENT);
            assert!(
                (line_box.left - expected.left).abs() < 1e-6
                    && (line_box.top - expected.top).abs() < 1e-6
                    && (line_box.width - expected.width).abs() < 1e-6
                    && (line_box.height - expected.height).abs() < 1e-6,
                "case {case:?}: the LINE reports the extent measured for it {expected:?}, got \
                 {line_box:?}"
            );
            let page_box = box_of(case, of("PAGE")[0]);
            let expected_page = as_rect(&PAGE_EXTENT);
            assert!(
                (page_box.left - expected_page.left).abs() < 1e-6
                    && (page_box.width - expected_page.width).abs() < 1e-6,
                "case {case:?}: the PAGE reports the page measured on the raster \
                 {expected_page:?}, got {page_box:?}"
            );
        } else {
            // Nothing was measured: the line falls on the character grid, which starts a
            // page's lines inside its own margin and never where this row's measurement is.
            assert!(
                line_box.left >= f64::from(state::PAGE_MARGIN) - 1e-6
                    && line_box.left < f64::from(LINE_EXTENT.left),
                "case {case:?}: a line nothing was measured for falls on the character grid \
                 inside the page's margin, got {line_box:?}"
            );
        }

        let mut reached = line_box.left;
        for (index, word) in words.iter().enumerate() {
            let word_box = box_of(case, word);
            assert!(
                word_box.left >= line_box.left - 1e-6
                    && word_box.top >= line_box.top - 1e-6
                    && word_box.right() <= line_box.right() + 1e-6
                    && word_box.bottom() <= line_box.bottom() + 1e-6,
                "case {case:?}: word {index} sits inside the line it stands in {line_box:?}, \
                 got {word_box:?}"
            );
            assert!(
                word_box.left >= reached - 1e-6,
                "case {case:?}: the words of a line are reported in reading order and do not \
                 overlap, got {word_box:?} after {reached}"
            );
            reached = word_box.right();
            let confidence = word
                .confidence
                .unwrap_or_else(|| panic!("case {case:?}: a WORD must carry a Confidence"));
            let expected = if measured { LINE_SCORE } else { PAGE_SCORE };
            assert!(
                (confidence - expected).abs() < 1e-3,
                "case {case:?}: word {index} reports the score measured over the ink it was \
                 read from ({expected}), got {confidence}"
            );
        }

        let confidence = line_blocks[0]
            .confidence
            .unwrap_or_else(|| panic!("case {case:?}: a LINE must carry a Confidence"));
        let expected = if measured { LINE_SCORE } else { PAGE_SCORE };
        assert!(
            (confidence - expected).abs() < 1e-3,
            "case {case:?}: the LINE reports the score measured over it ({expected}), got \
             {confidence}"
        );

        // The words of a line that WAS separated word for word report their own ink, which is
        // what makes the placement above a fallback rather than the answer.
        if row.measured == Measured::Words(row.text.split_whitespace().count()) {
            let own = measured_words(row.text.split_whitespace().count());
            for (index, (word, measured)) in words.iter().zip(&own).enumerate() {
                let word_box = box_of(case, word);
                let expected = as_rect(&measured.marks.rect);
                assert!(
                    (word_box.left - expected.left).abs() < 1e-6
                        && (word_box.width - expected.width).abs() < 1e-6,
                    "case {case:?}: word {index} was measured at {expected:?}, so that is what \
                     it reports, got {word_box:?}"
                );
            }
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the PAGE a raster that was PHOTOGRAPHED or SCANNED carries: the
//! sheet the page's marks stand on, measured off pixels that no renderer laid down flat.
//!
//! `Block$BoundingBox` is "the bounding box around the detected page, text, …", with
//! Left/Top "as a ratio of overall document page width/height", and a `PAGE` block "contains
//! a list of child `Block` objects that are detected on a document page". So a `PAGE` block
//! reports WHERE the one page of the submitted raster was detected: the sheet its marks stand
//! on, which is the whole raster for a page rendered or scanned as a page and the part of it
//! the sheet covers for a page sitting inside a larger frame. `crate::page_block_extent`
//! pins that rule over pages drawn flat; what is pinned here is that it is a MEASUREMENT of
//! the submitted pixels rather than a test a clean raster passes and a photographed one
//! fails: the whole raster is the answer only where the border really is the page's own
//! ground, never because the ground around the sheet was not flat enough to measure.
//!
//! The rows of the table differ along what the rule generalises over: how the ground around
//! the sheet varies (lit evenly, lit unevenly across the raster, lit across it by more than
//! the page's own ink stands from its ground, carrying specks of another tone), whether the
//! sheet lies square with the raster, whether it carries marks at all,
//! the polarity of the sheet against that ground, the coding the raster arrived in (lossless
//! and lossy), whether the sheet is bounded on every side, and the read path it is read
//! through. Three rows are CONTROLS, where the measurement says the page covers the whole
//! raster: a page whose OWN ground is what varies — evenly lit or not — and a sheet running
//! off the raster's corner, whose boundary is not measured at all.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};

use crate::block_geometry::{bbox_of, Rect};
use crate::document_extraction::{blocks_of, call, harness, of_type};
use crate::raster_documents::{raster_document, render, Paper};

/// The sheet a row draws, in pixels: big enough to carry three lines of text at the size
/// `Paper::plain` renders them, and smaller than the raster it is placed on, so there is
/// ground around it to measure.
const SHEET: (u32, u32) = (400, 240);

/// The raster every row draws, in pixels.
const RASTER: (u32, u32) = (520, 380);

/// Where a sheet's top-left corner sits on that raster, in pixels.
const AT: (u32, u32) = (56, 64);

/// The lines a row draws: a heading, a labelled field and a total.
fn drawn_lines() -> Vec<&'static str> {
    vec!["SIMPARITY LEDGER", "Account Number: 48213", "Total Due 1250.00"]
}

/// A sheet of its own tone, carrying dark text: a grey sheet rather than a white one, so the
/// ground around it can stand clear of the sheet's own tone while the page's INK is still the
/// one thing on the raster that is ink at all.
fn sheet_paper() -> Paper {
    Paper {
        background: 200,
        ink: 0,
        ..Paper::plain()
    }
}

/// What the PAGE box of a row must report.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Expect {
    /// The sheet this row drew, measured where it drew it.
    Sheet,
    /// The whole of what was submitted, because the border around the marks is the page's
    /// own ground or the sheet's boundary was never measured.
    WholeRaster,
}

/// One row of the table: the raster that is submitted and what its PAGE must report.
struct Case {
    name: &'static str,
    /// The lines drawn on the page; empty for a page carrying no marks.
    lines: Vec<&'static str>,
    /// How those lines are drawn.
    paper: Paper,
    /// Whether a SHEET of the page's own ground is laid on the raster at all: `false` draws
    /// the marks straight onto the ground, which is a page photographed inside no frame.
    sheet: bool,
    /// The tone of the ground at the raster's left edge and at its right edge: the two are
    /// equal for a ground lit evenly and differ for one lit from the side.
    ground: (u8, u8),
    /// Specks of another tone scattered over that ground: their tone, and one speck every
    /// `n`-th pixel of the raster.
    specks: Option<(u8, u32)>,
    /// How far the sheet's bottom row is shifted right of its top row, in pixels: a sheet
    /// photographed out of square with the frame around it.
    shear: u32,
    /// Where the sheet's top-left corner sits.
    at: (u32, u32),
    format: ImageFormat,
    operation: &'static str,
    /// The `FeatureTypes` of an `AnalyzeDocument` row; empty for text detection.
    features: Vec<&'static str>,
    /// How far a reported edge may sit from the drawn one, in pixels of the submitted
    /// raster: one pixel for a row whose pixels arrive as they were drawn, and a few for one
    /// coded lossily, whose edges arrive with the ringing such a coding leaves around them.
    tolerance: f64,
    expect: Expect,
}

impl Case {
    /// A sheet standing on a ground of one even tone, read through `DetectDocumentText`.
    fn framed(name: &'static str) -> Self {
        Self {
            name,
            lines: drawn_lines(),
            paper: sheet_paper(),
            sheet: true,
            ground: (250, 250),
            specks: None,
            shear: 0,
            at: AT,
            format: ImageFormat::Png,
            operation: "DetectDocumentText",
            features: Vec::new(),
            tolerance: 1.0,
            expect: Expect::Sheet,
        }
    }
}

fn cases() -> Vec<Case> {
    vec![
        // The crux of the rule: the ground around the sheet is lit from the side, so it
        // carries a different level at one edge of the raster than at the other. It is one
        // ground either way, and the sheet standing on it is the page.
        Case {
            ground: (240, 255),
            ..Case::framed("a sheet on a ground lit unevenly across the raster")
        },
        // The same sheet on a ground of one tone: the reading does not depend on the ground
        // varying, either.
        Case::framed("a sheet on a ground of one even tone"),
        // The crux again, at the spread a PHOTOGRAPH really carries: the ground runs from one
        // level to another across the raster by more than a page's ink stands from its own
        // ground, which is what a sheet lit from one side or lying across a shadow stands on.
        // It is one ground all the same, and the sheet standing clear of it is the page — the
        // margin that reads it as one tone is measured off its own pixels rather than capped,
        // and what bounds that margin is the control row below, where taking a band that wide
        // in leaves the page's own ground behind.
        Case {
            paper: Paper {
                background: 60,
                ink: 255,
                ..Paper::plain()
            },
            ground: (190, 250),
            ..Case::framed("a dark sheet on a light ground lit across the raster")
        },
        // A ground carrying specks of another tone — dust, a dead pixel, the grain of a
        // photograph. Each speck stands clear of the ground's own tone, so none of them
        // carries it, and a page is detected over the sheet all the same.
        Case {
            specks: Some((225, 149)),
            ..Case::framed("a sheet on a ground carrying specks of another tone")
        },
        // A sheet lying out of square with the raster: its rows are shifted across as it
        // goes down, so the ground reaches into the corners of the box around it.
        Case {
            shear: 24,
            ..Case::framed("a sheet lying out of square with the raster")
        },
        // The same page coded lossily, which moves every tone of it about and leaves
        // ringing along the sheet's own edge.
        Case {
            format: ImageFormat::Jpeg,
            tolerance: 4.0,
            ..Case::framed("a sheet submitted in a lossy coding")
        },
        // Polarity: a sheet darker than this test's others, standing on a ground darker
        // still and carrying light ink, so the rule does not depend on which of the sheet
        // and the ground is the lighter tone or on the page's ink being the darker one.
        Case {
            paper: Paper {
                background: 60,
                ink: 255,
                ..Paper::plain()
            },
            ground: (0, 15),
            ..Case::framed("a dark sheet on a dark ground lit unevenly, in light ink")
        },
        // A sheet carrying no marks at all: the page is the sheet it was detected on,
        // whether or not anything was read off it.
        Case {
            lines: Vec::new(),
            ..Case::framed("a sheet carrying no marks")
        },
        // The analysis path assembles its own response around the same blocks.
        Case {
            operation: "AnalyzeDocument",
            features: vec!["FORMS", "TABLES"],
            ground: (240, 255),
            ..Case::framed("the analysis path over a sheet on a ground lit unevenly")
        },
        // CONTROL: no sheet at all. What varies across the raster is the PAGE's own ground,
        // with its marks standing on it, so the page covers the whole raster — the box
        // around its ink is the extent of its children, not of the page.
        Case {
            sheet: false,
            ground: (200, 215),
            at: (40, 40),
            expect: Expect::WholeRaster,
            ..Case::framed("a page whose own ground is lit unevenly, inside no frame")
        },
        // CONTROL: the same, with the ground running across the raster as widely as the
        // framed row above. A margin wide enough to read that ground as one tone takes the
        // page's own margins in as far as its marks, and what that leaves is that same
        // ground — so no page is reported inside the raster, and the whole of what was
        // examined for one is the answer.
        Case {
            sheet: false,
            paper: Paper::plain(),
            ground: (190, 250),
            at: (40, 40),
            expect: Expect::WholeRaster,
            ..Case::framed("a page whose own ground is lit across the raster, inside no frame")
        },
        // CONTROL: the sheet runs off the raster's top-left corner, so part of the border is
        // sheet and part of it is the ground beside it. Where the sheet ends is then not
        // measured at all, and the whole of what was examined for a page is reported.
        Case {
            at: (0, 0),
            expect: Expect::WholeRaster,
            ..Case::framed("a sheet running off the raster's own corner")
        },
    ]
}

/// The tone of the ground at column `x`: `ground.0` at the raster's left edge and `ground.1`
/// at its right one, so a ground lit from the side is drawn as the ramp it is.
fn ground_at(case: &Case, x: u32) -> u8 {
    let (low, high) = case.ground;
    let span = f32::from(RASTER.0.max(2) as u16 - 1);
    let level = f32::from(low) + (f32::from(high) - f32::from(low)) * (x as f32 / span);
    level.round().clamp(0.0, 255.0) as u8
}

/// Whether a speck is drawn at `(x, y)`: a scatter spread over the raster rather than a
/// block of them, taken from the pixel's own coordinates so a row draws the same raster
/// every time it runs.
fn speck_at(case: &Case, x: u32, y: u32) -> bool {
    case.specks
        .is_some_and(|(_, every)| (x * 7 + y * 13).is_multiple_of(every))
}

/// The raster one row submits: what it drew, on the ground it drew around it.
fn raster_of(case: &Case) -> GrayImage {
    let drawn = if case.lines.is_empty() {
        GrayImage::from_pixel(1, 1, Luma([case.paper.background]))
    } else {
        render(&case.lines, case.paper)
    };
    let mut raster = GrayImage::from_pixel(RASTER.0, RASTER.1, Luma([0]));
    for y in 0..RASTER.1 {
        for x in 0..RASTER.0 {
            let level = if speck_at(case, x, y) {
                case.specks.map_or(0, |(tone, _)| tone)
            } else {
                ground_at(case, x)
            };
            raster.put_pixel(x, y, Luma([level]));
        }
    }
    if case.sheet {
        // The sheet, with the drawn lines on it: its own ground covers the raster's wherever
        // it lies, which is what makes it a sheet rather than marks on that ground.
        let (width, height) = (SHEET.0.max(drawn.width()), SHEET.1.max(drawn.height()));
        for y in 0..height {
            let row = case.at.1 + y;
            let shift = case.shear * y / height;
            for x in 0..width {
                let column = case.at.0 + x + shift;
                if column >= RASTER.0 || row >= RASTER.1 {
                    continue;
                }
                let level = if x < drawn.width() && y < drawn.height() {
                    drawn.get_pixel(x, y).0[0]
                } else {
                    case.paper.background
                };
                raster.put_pixel(column, row, Luma([level]));
            }
        }
    } else {
        // The marks alone, standing on the ground the raster already carries: the page's own
        // ground IS that ground, so nothing frames it.
        for y in 0..drawn.height() {
            for x in 0..drawn.width() {
                let level = drawn.get_pixel(x, y).0[0];
                let (column, row) = (case.at.0 + x, case.at.1 + y);
                if level != case.paper.background && column < RASTER.0 && row < RASTER.1 {
                    raster.put_pixel(column, row, Luma([level]));
                }
            }
        }
    }
    raster
}

/// The box the sheet this row drew covers on the raster, as the page-relative fractions
/// `BoundingBox` is expressed in: the test's own record of where it put that sheet, clipped
/// to the raster it placed it on.
fn drawn_sheet(case: &Case) -> Rect {
    let left = case.at.0.min(RASTER.0 - 1);
    let top = case.at.1.min(RASTER.1 - 1);
    let right = (case.at.0 + SHEET.0 + case.shear).min(RASTER.0);
    let bottom = (case.at.1 + SHEET.1).min(RASTER.1);
    Rect {
        left: f64::from(left) / f64::from(RASTER.0),
        top: f64::from(top) / f64::from(RASTER.1),
        width: f64::from(right - left) / f64::from(RASTER.0),
        height: f64::from(bottom - top) / f64::from(RASTER.1),
    }
}

/// The whole of what was submitted.
const WHOLE_RASTER: Rect = Rect {
    left: 0.0,
    top: 0.0,
    width: 1.0,
    height: 1.0,
};

fn assert_same_extent(case: &str, what: &str, reported: &Rect, expected: &Rect, tol: f64) {
    assert!(
        (reported.left - expected.left).abs() <= tol
            && (reported.top - expected.top).abs() <= tol
            && (reported.width - expected.width).abs() <= 2.0 * tol
            && (reported.height - expected.height).abs() <= 2.0 * tol,
        "case {case:?}: the PAGE box is {what} {expected:?}, got {reported:?}"
    );
}

/// The one PAGE block of the answer this row's raster comes back with.
async fn page_block_of(case: &Case) -> Value {
    let router = harness();
    let raster = raster_of(case);
    let document = raster_document(&raster, case.format);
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
    pages[0].clone()
}

#[tokio::test]
async fn a_page_block_reports_the_sheet_measured_on_a_raster_that_was_photographed() {
    // Every row's PAGE box, to state at the end what no single row can.
    let mut reported: Vec<(&str, Expect, Rect)> = Vec::new();
    for case in cases() {
        let page = page_block_of(&case).await;
        let page_box = bbox_of(case.name, &page);
        let tol = case.tolerance / f64::from(RASTER.0.min(RASTER.1));
        let (what, expected) = match case.expect {
            Expect::Sheet => ("the sheet this row drew", drawn_sheet(&case)),
            Expect::WholeRaster => ("the whole of what was submitted", WHOLE_RASTER),
        };
        assert_same_extent(case.name, what, &page_box, &expected, tol);
        reported.push((case.name, case.expect, page_box));
    }

    // Across the rows: a row that drew a sheet inside a ground reports part of the raster
    // and a control row the whole of it, so no row passed by reporting what was examined.
    for (case, expect, page_box) in &reported {
        let whole = page_box.width > 0.99 && page_box.height > 0.99;
        assert_eq!(
            whole,
            *expect == Expect::WholeRaster,
            "case {case:?}: a sheet inside a ground is detected over the sheet and a page \
             inside no frame over the whole raster, got {page_box:?}"
        );
    }
}

/// The same pixels read twice report the same page: the geometry and the confidence of every
/// block are MEASUREMENTS of the submitted raster, so two readings of one raster — each by an
/// emulator of its own, so neither answers out of the other's stored text — agree to the last
/// bit.
#[tokio::test]
async fn two_readings_of_one_raster_report_the_same_blocks() {
    let case = Case {
        ground: (240, 255),
        ..Case::framed("a sheet on a ground lit unevenly")
    };
    let document = raster_document(&raster_of(&case), case.format);
    let request = json!({ "Document": document });

    let mut answers: Vec<Vec<Value>> = Vec::new();
    for _ in 0..2 {
        let router = harness();
        let (status, body) = call(&router, "DetectDocumentText", &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: a readable page must answer 200, got {status} with {body}",
            case.name
        );
        answers.push(blocks_of(&body));
    }

    assert!(
        answers[0].len() > 1,
        "case {:?}: the raster carries text, so it is read into more than a PAGE block, got \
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

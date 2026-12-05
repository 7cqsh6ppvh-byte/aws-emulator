// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of WHAT a `PAGE` block's `Geometry` describes: the PAGE the blocks
//! under it were detected ON, measured off the submitted pixels.
//!
//! `BoundingBox` is "the bounding box around the detected page, text, key-value pair, table,
//! table cell, or selection element on a document page", with Left/Top "as a ratio of
//! overall document page width/height", and a `PAGE` block "contains a list of child `Block`
//! objects that are detected on a document page". So a `PAGE` block reports the extent every
//! one of those children was detected IN — the sheet the page's marks stand on. One raster
//! submitted to Textract is one page, so a page rendered or scanned as a page is detected
//! over the whole raster, while a page sitting inside a larger frame is detected over the
//! part of the raster the sheet covers, and the frame around it is no part of any page. The
//! box around the page's INK is neither: it is the extent of the page's CHILDREN, so a page
//! carrying one line would report that line's own rectangle as the page's, and a `PAGE`
//! cannot have the extent of a block it nests.
//!
//! Both halves are asserted here off the very pixels each row submitted: the PAGE box
//! against the sheet this test drew (which several rows place inside a frame, so the box is
//! a measurement that moves with the sheet and is not one constant), and the blocks beneath
//! it against the ink this test drew (which moves independently of the sheet).
//!
//! The rows of the table differ along what the rule generalises over: whether the raster
//! carries a frame around the page at all and how big and what tone that frame is, how much
//! of the page the ink covers (a word in a corner of a mostly blank page, lines filling the
//! page, a page with no ink at all), WHERE on the page the ink sits, the page's proportions,
//! the polarity of the ink, whether the page carries ink that is no character at all (a
//! rule), the quarter turn the page is submitted at, the read path it is read through
//! (`DetectDocumentText` and `AnalyzeDocument` with each feature set), and whether the
//! page's text carries measured geometry at all.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::state;

use crate::block_geometry::{bbox_of, polygon_of, Rect};
use crate::block_outlines::assert_inscribed;
use crate::document_extraction::{
    assert_block_graph, block_id, block_type, blocks_of, call, harness, of_type,
};
use crate::raster_documents::{raster_document, render, Paper};

/// One row of the table: the page that is submitted, and how it is read.
struct Case {
    name: &'static str,
    lines: Vec<&'static str>,
    paper: Paper,
    /// The size of the raster the drawn ink is placed on, in pixels, when it is to be
    /// bigger than the ink: `None` leaves the drawn page as it is.
    page: Option<(u32, u32)>,
    /// Where the drawn ink is placed on that raster, as a fraction of the room left over,
    /// so `(0.0, 0.0)` is its top-left corner and `(1.0, 1.0)` its bottom-right one.
    at: (f32, f32),
    /// The tone of the FRAME the page sits in, for a row that submits a page inside one:
    /// the sheet is drawn `sheet` pixels smaller than the raster on each side and the room
    /// around it carries this tone, which is the ground of no page.
    ///
    /// The tone is near enough the page's own ground to carry no ink of its own (it is
    /// below the recogniser's ink floor), so what the frame changes is where the PAGE was
    /// detected and nothing else.
    frame: Option<(u8, u32)>,
    /// Clockwise quarter turns applied to the raster before it is submitted.
    turns: u8,
    operation: &'static str,
    /// The `FeatureTypes` of an `AnalyzeDocument` row; empty for text detection.
    features: Vec<&'static str>,
}

impl Case {
    /// A row read through `DetectDocumentText`, which is the plain text-detection path.
    fn detected(name: &'static str, lines: Vec<&'static str>) -> Self {
        Self {
            name,
            lines,
            paper: Paper::plain(),
            page: None,
            at: (0.0, 0.0),
            frame: None,
            turns: 0,
            operation: "DetectDocumentText",
            features: Vec::new(),
        }
    }
}

/// The lines a row that needs no text of its own is drawn from: a heading, a labelled
/// field and a total, so the analysis rows have a key/value pair to derive.
fn sample_lines() -> Vec<&'static str> {
    vec!["SIMPARITY LEDGER", "Account Number: 48213", "Total Due 1250.00"]
}

fn cases() -> Vec<Case> {
    vec![
        // The crux of the rule: one word on a page many times its size. The ink covers a
        // few per cent of the page, and the PAGE block reports the page it sits on.
        Case {
            page: Some((320, 240)),
            ..Case::detected("one word in the top-left corner of a large page", vec!["LEDGER"])
        },
        // The same ink, moved. The blocks read off it move with it; the page did not move.
        Case {
            page: Some((320, 240)),
            at: (1.0, 1.0),
            ..Case::detected("the same word in the bottom-right corner", vec!["LEDGER"])
        },
        Case {
            page: Some((320, 240)),
            at: (0.5, 0.5),
            ..Case::detected("the same word in the middle of the page", vec!["LEDGER"])
        },
        // The other half of the rule: the SAME page inside a frame. The sheet covers part
        // of the raster, so the PAGE is detected over that part — which is what makes the
        // box a measurement rather than the raster by construction.
        Case {
            page: Some((320, 240)),
            at: (0.5, 0.5),
            frame: Some((240, 24)),
            ..Case::detected("a page inside a frame", vec!["LEDGER"])
        },
        // A wider frame of the same tone: a different sheet, a different PAGE box.
        Case {
            page: Some((320, 240)),
            at: (0.5, 0.5),
            frame: Some((240, 48)),
            ..Case::detected("the same page inside a wider frame", vec!["LEDGER"])
        },
        // A frame on the other side of the page's own ground: a light frame around a dark
        // page, so the rule does not depend on the frame being the darker tone.
        Case {
            paper: Paper {
                background: 20,
                ink: 240,
                ..Paper::plain()
            },
            page: Some((400, 300)),
            at: (0.5, 0.5),
            frame: Some((70, 30)),
            ..Case::detected("a dark page inside a light frame", sample_lines())
        },
        // A framed page submitted turned: the sheet is measured in the frame the raster
        // was submitted in.
        Case {
            page: Some((400, 300)),
            at: (0.5, 0.5),
            frame: Some((240, 20)),
            turns: 1,
            ..Case::detected("a framed page submitted a quarter turn clockwise", sample_lines())
        },
        // Ink over nearly the whole raster, with no frame: the page is the raster.
        Case::detected("lines filling the page", sample_lines()),
        // A page with no ink at all: one PAGE block, and the whole of what was submitted
        // was examined for a page.
        Case {
            page: Some((160, 120)),
            ..Case::detected("a page carrying no ink at all", Vec::new())
        },
        // Proportions: the box's members are ratios of the raster's own width and height,
        // so the same ink on a wide raster and on a tall one is measured against each.
        Case {
            page: Some((480, 120)),
            at: (0.5, 0.5),
            ..Case::detected("a page far wider than it is tall", vec!["LEDGER"])
        },
        Case {
            page: Some((160, 640)),
            at: (0.5, 0.5),
            ..Case::detected("a page far taller than it is wide", vec!["LEDGER"])
        },
        // Light text on a dark ground: the ink is the lighter class, and it is the ink
        // that is measured.
        Case {
            paper: Paper {
                background: 20,
                ink: 240,
                ..Paper::plain()
            },
            page: Some((400, 300)),
            at: (0.25, 0.75),
            ..Case::detected("light ink on a dark ground", sample_lines())
        },
        // A rule drawn across the page is page structure, no line of text.
        Case {
            paper: Paper {
                rule: true,
                ..Paper::plain()
            },
            ..Case::detected("a page carrying a rule", sample_lines())
        },
        // The quarter turns: the page is measured in the frame it was submitted in, and
        // its outline starts at the corner the characters were read from.
        Case {
            turns: 1,
            page: Some((400, 300)),
            at: (0.2, 0.8),
            ..Case::detected("a page submitted a quarter turn clockwise", sample_lines())
        },
        Case {
            turns: 2,
            ..Case::detected("a page submitted a half turn", sample_lines())
        },
        Case {
            turns: 3,
            page: Some((400, 300)),
            ..Case::detected("a page submitted three quarters of a turn", sample_lines())
        },
        // The analysis path, which assembles its own response around the same blocks, with
        // each feature set it derives blocks for.
        Case {
            operation: "AnalyzeDocument",
            features: vec!["FORMS"],
            page: Some((400, 300)),
            at: (0.9, 0.1),
            ..Case::detected("the analysis path over a labelled page", sample_lines())
        },
        Case {
            operation: "AnalyzeDocument",
            features: vec!["TABLES"],
            ..Case::detected(
                "the analysis path over a page carrying a table",
                vec!["Item      Price", "Pen       2.50", "Pad       11.75"],
            )
        },
        Case {
            operation: "AnalyzeDocument",
            features: vec!["FORMS", "TABLES"],
            page: Some((420, 320)),
            at: (0.1, 0.9),
            frame: Some((240, 16)),
            ..Case::detected("the analysis path over both feature sets, framed", sample_lines())
        },
    ]
}

/// `drawn` placed on a `width` x `height` raster whose ground is `background`, at `at` of
/// the room left over — so a raster much larger than its ink can be drawn with that ink
/// anywhere on it.
fn on_page(drawn: &GrayImage, (width, height): (u32, u32), background: u8, at: (f32, f32)) -> GrayImage {
    let mut page = GrayImage::from_pixel(width.max(drawn.width()), height.max(drawn.height()), Luma([background]));
    let room = |page: u32, ink: u32, at: f32| -> u32 {
        let left = page.saturating_sub(ink);
        (left as f32 * at.clamp(0.0, 1.0)).round() as u32
    };
    let (dx, dy) = (
        room(page.width(), drawn.width(), at.0),
        room(page.height(), drawn.height(), at.1),
    );
    for y in 0..drawn.height() {
        for x in 0..drawn.width() {
            page.put_pixel(x + dx, y + dy, *drawn.get_pixel(x, y));
        }
    }
    page
}

/// `page` with a frame of `tone`, `width` pixels wide, painted around it: the sheet is then
/// what the frame leaves, which is how a page photographed or scanned inside a larger frame
/// reaches the service.
fn framed(page: &GrayImage, tone: u8, width: u32) -> GrayImage {
    let mut framed = page.clone();
    for y in 0..framed.height() {
        for x in 0..framed.width() {
            let edge = x < width
                || y < width
                || x + width >= framed.width()
                || y + width >= framed.height();
            if edge {
                framed.put_pixel(x, y, Luma([tone]));
            }
        }
    }
    framed
}

/// `page` after `turns` clockwise quarter turns, which is how the same sheet reaches the
/// service when it was fed in turned.
///
/// `pub(crate)`: `crate::page_turns_of_a_pixel_face` submits its pages at each of their
/// quarter turns through this same helper rather than growing one of its own.
pub(crate) fn turned(page: &GrayImage, turns: u8) -> GrayImage {
    match turns % 4 {
        1 => image::imageops::rotate90(page),
        2 => image::imageops::rotate180(page),
        3 => image::imageops::rotate270(page),
        _ => page.clone(),
    }
}

/// The raster one row submits.
fn page_of(case: &Case) -> GrayImage {
    let drawn = if case.lines.is_empty() {
        GrayImage::from_pixel(1, 1, Luma([case.paper.background]))
    } else {
        render(&case.lines, case.paper)
    };
    let placed = match case.page {
        Some(size) => on_page(&drawn, size, case.paper.background, case.at),
        None => drawn,
    };
    let framed = match case.frame {
        Some((tone, width)) => framed(&placed, tone, width),
        None => placed,
    };
    turned(&framed, case.turns)
}

/// The four corners of `rect`, clockwise from its top-left one, as the page-relative points
/// `Polygon` is expressed in.
fn corners_of(rect: &Rect) -> Vec<(f64, f64)> {
    vec![
        (rect.left, rect.top),
        (rect.right(), rect.top),
        (rect.right(), rect.bottom()),
        (rect.left, rect.bottom()),
    ]
}

/// The whole raster, as a page-relative rectangle.
const WHOLE_PAGE: Rect = Rect {
    left: 0.0,
    top: 0.0,
    width: 1.0,
    height: 1.0,
};

/// This test's OWN measurement of what it drew: the extent of the pixels of `page` that
/// `part_of` accepts, as the page-relative fractions `BoundingBox` is expressed in, or
/// `None` when it accepts none of them.
fn extent_of(page: &GrayImage, part_of: impl Fn(u8) -> bool) -> Option<Rect> {
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..page.height() {
        for x in 0..page.width() {
            if !part_of(page.get_pixel(x, y).0[0]) {
                continue;
            }
            bounds = Some(match bounds {
                None => (x, x, y, y),
                Some((x0, x1, y0, y1)) => (x0.min(x), x1.max(x), y0.min(y), y1.max(y)),
            });
        }
    }
    let (x0, x1, y0, y1) = bounds?;
    let (width, height) = (f64::from(page.width()), f64::from(page.height()));
    Some(Rect {
        left: f64::from(x0) / width,
        top: f64::from(y0) / height,
        width: f64::from(x1 + 1 - x0) / width,
        height: f64::from(y1 + 1 - y0) / height,
    })
}

/// The SHEET this row drew, measured by this test off the raster it submitted: what the
/// frame does not cover, or the whole raster for a row that drew no frame.
fn drawn_sheet(page: &GrayImage, case: &Case) -> Rect {
    match case.frame {
        Some((tone, _)) => extent_of(page, |level| level != tone).unwrap_or(WHOLE_PAGE),
        None => WHOLE_PAGE,
    }
}

/// The INK this row drew, measured off the raster it submitted: every pixel that is neither
/// the page's own ground nor the frame's tone.
fn drawn_ink(page: &GrayImage, case: &Case) -> Option<Rect> {
    let frame = case.frame.map(|(tone, _)| tone);
    extent_of(page, |level| {
        level != case.paper.background && Some(level) != frame
    })
}

/// How far a reported edge may sit from the drawn one: one pixel of the submitted raster,
/// since the recogniser reads the ink through a floor of its own and an edge pixel of a
/// stroke can fall either side of it.
fn tolerance(page: &GrayImage) -> f64 {
    1.0 / f64::from(page.width().min(page.height()).max(1))
}

/// The box enclosing every one of `boxes`, or `None` when there are none.
fn union_of(boxes: &[Rect]) -> Option<Rect> {
    let mut held: Option<Rect> = None;
    for rect in boxes {
        held = Some(match held {
            None => *rect,
            Some(held) => {
                let left = held.left.min(rect.left);
                let top = held.top.min(rect.top);
                Rect {
                    left,
                    top,
                    width: held.right().max(rect.right()) - left,
                    height: held.bottom().max(rect.bottom()) - top,
                }
            }
        });
    }
    held
}

fn assert_same_extent(case: &str, what: &str, reported: &Rect, expected: &Rect, tol: f64) {
    assert!(
        (reported.left - expected.left).abs() <= tol
            && (reported.top - expected.top).abs() <= tol
            && (reported.width - expected.width).abs() <= 2.0 * tol
            && (reported.height - expected.height).abs() <= 2.0 * tol,
        "case {case:?}: the PAGE block's BoundingBox must be {what} {expected:?}, got \
         {reported:?}"
    );
}

/// The points two lists hold are the same points, to the last place a `Polygon`'s own
/// single-precision coordinates carry: an edge of a box is `left + width` there, so the
/// same edge arrives a few bits from the sum this test takes of it.
fn assert_same_points(case: &str, what: &str, reported: &[(f64, f64)], expected: &[(f64, f64)]) {
    assert_eq!(
        reported.len(),
        expected.len(),
        "case {case:?}: {what} is {} points, got {reported:?}",
        expected.len()
    );
    for (index, (point, want)) in reported.iter().zip(expected).enumerate() {
        assert!(
            (point.0 - want.0).abs() <= 1e-6 && (point.1 - want.1).abs() <= 1e-6,
            "case {case:?}: {what} is {expected:?}, got {reported:?}, differing at point \
             {index}"
        );
    }
}

/// The `Geometry$RotationAngle` of the first `WORD` of an answer, or `0.0` for a page that
/// was read into no words at all.
fn rotation_of(blocks: &[Value]) -> f64 {
    of_type(blocks, "WORD")
        .first()
        .and_then(|word| {
            word.get("Geometry")
                .and_then(|geometry| geometry.get("RotationAngle"))
                .and_then(Value::as_f64)
        })
        .unwrap_or(0.0)
}

#[tokio::test]
async fn a_page_block_reports_the_page_measured_on_the_submitted_raster() {
    let router = harness();

    // Every row's PAGE box and the ink measured under it, to state at the end what no row
    // can state on its own: the PAGE box is a measurement of the sheet, so it differs
    // between rasters that carry different sheets and does NOT follow the ink about.
    let mut reported_pages: Vec<(&str, Rect)> = Vec::new();
    let mut reported_ink: Vec<(&str, Option<Rect>)> = Vec::new();

    for case in cases() {
        let page = page_of(&case);
        let document = raster_document(&page, ImageFormat::Png);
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

        let pages = of_type(&blocks, "PAGE");
        assert_eq!(
            pages.len(),
            1,
            "case {:?}: one submitted raster is one PAGE block, got {} of them",
            case.name,
            pages.len()
        );
        // The rule: the PAGE block reports the sheet the page's marks stand on, measured
        // here off the pixels this row submitted.
        let page_box = bbox_of(case.name, pages[0]);
        let tol = tolerance(&page);
        let sheet = drawn_sheet(&page, &case);
        assert_same_extent(
            case.name,
            "the sheet the page was drawn on",
            &page_box,
            &sheet,
            tol,
        );
        reported_pages.push((case.name, page_box));

        // The polygon outlines the same page: that rectangle's own four corners, listed
        // from the corner the characters were read from, each touching an edge of the box
        // (`assert_inscribed`).
        assert_inscribed(case.name, pages[0]);
        let reported = polygon_of(case.name, pages[0]);
        assert_eq!(
            reported.len(),
            4,
            "case {:?}: a PAGE outlines the page with four points, got {reported:?}",
            case.name
        );
        let ordered = |points: &mut Vec<(f64, f64)>| {
            points.sort_by(|left, right| left.partial_cmp(right).expect("a point is finite"));
        };
        let mut corners = reported.clone();
        let mut expected = corners_of(&page_box);
        ordered(&mut corners);
        ordered(&mut expected);
        assert_same_points(
            case.name,
            &format!("the four corners of the PAGE's own box {page_box:?}"),
            &corners,
            &expected,
        );
        // Which corner the list starts at: a page read as it was submitted is outlined
        // from the corner nearest its top-left one, and a page read upside down from the
        // corner furthest from it.
        let rotation = rotation_of(&blocks);
        let diagonal = |point: &(f64, f64)| point.0 + point.1;
        let nearest = reported.iter().map(diagonal).fold(f64::MAX, f64::min);
        let furthest = reported.iter().map(diagonal).fold(f64::MIN, f64::max);
        match rotation as i64 {
            0 => assert!(
                (diagonal(&reported[0]) - nearest).abs() < 1e-6,
                "case {:?}: a page read as it was submitted is outlined from the corner \
                 nearest its top-left one, got {reported:?}",
                case.name
            ),
            180 => assert!(
                (diagonal(&reported[0]) - furthest).abs() < 1e-6,
                "case {:?}: a page read upside down is outlined from the corner furthest \
                 from its top-left one, got {reported:?}",
                case.name
            ),
            _ => {}
        }

        // Every block read off the page sits inside the page it was detected on, which the
        // extent of a block's own children could not guarantee.
        let mut read_boxes: Vec<Rect> = Vec::new();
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
                "case {:?}: {} block {} at {block_box:?} must sit inside its PAGE \
                 {page_box:?}",
                case.name,
                block_type(block),
                block_id(block)
            );
            read_boxes.push(block_box);
        }

        // And the blocks beneath the PAGE are the ink's own measurements: what they span is
        // the ink this row drew, never the page. A raster with no ink on it is read into no
        // blocks, so there is nothing to have measured on it.
        let ink = drawn_ink(&page, &case);
        let spanned = union_of(&read_boxes);
        match (&ink, &spanned) {
            (Some(ink), Some(spanned)) => {
                assert!(
                    spanned.left >= ink.left - tol
                        && spanned.top >= ink.top - tol
                        && spanned.right() <= ink.right() + tol
                        && spanned.bottom() <= ink.bottom() + tol,
                    "case {:?}: the blocks read off the page span the ink drawn on it \
                     {ink:?}, got {spanned:?}",
                    case.name
                );
            }
            (None, spanned) => assert!(
                spanned.is_none(),
                "case {:?}: a raster carrying no ink is read into no blocks, got {spanned:?}",
                case.name
            ),
            (Some(ink), None) => panic!(
                "case {:?}: a raster carrying ink {ink:?} must be read into blocks",
                case.name
            ),
        }
        reported_ink.push((case.name, spanned));
    }

    let page_of_case = |name: &str| -> Rect {
        reported_pages
            .iter()
            .find(|(case, _)| *case == name)
            .map(|(_, page)| *page)
            .unwrap_or_else(|| panic!("the table must carry the row {name:?}"))
    };

    // The rows really did differ, which a box fixed by construction could not show:
    //
    // * the same page inside two frames of different widths is detected over two
    //   different sheets, and neither is the whole raster;
    let narrow = page_of_case("a page inside a frame");
    let wide = page_of_case("the same page inside a wider frame");
    for (case, framed) in [("a page inside a frame", narrow), ("the same page inside a wider frame", wide)] {
        assert!(
            framed.width < 0.95 && framed.height < 0.95,
            "case {case:?}: a page inside a frame is detected over the sheet, not the whole \
             raster, got {framed:?}"
        );
    }
    assert!(
        (narrow.width - wide.width).abs() > 1e-3 && (narrow.height - wide.height).abs() > 1e-3,
        "the two framed rows draw different sheets, so their PAGE boxes must differ: \
         {narrow:?} against {wide:?}"
    );
    // * the SAME ink on a raster with no frame is detected over the whole raster, so the
    //   box followed the sheet and not the ink;
    let unframed = page_of_case("the same word in the middle of the page");
    assert_same_extent(
        "the same word in the middle of the page",
        "the whole raster, which is the sheet it was drawn on",
        &unframed,
        &WHOLE_PAGE,
        1e-6,
    );
    // * and the three rows that draw the same word in three places of the same raster
    //   report one PAGE box and three different spans of blocks, because the ink moved and
    //   the page did not.
    let moved: Vec<(&str, Rect)> = reported_ink
        .iter()
        .filter(|(case, _)| case.contains("corner") || case.contains("middle"))
        .filter_map(|(case, spanned)| spanned.map(|spanned| (*case, spanned)))
        .collect();
    assert!(
        moved.len() >= 2,
        "the table must submit the same ink in more than one place, got {moved:?}"
    );
    for pair in moved.windows(2) {
        assert!(
            (pair[0].1.left - pair[1].1.left).abs() > 1e-3
                || (pair[0].1.top - pair[1].1.top).abs() > 1e-3,
            "the ink moved between {:?} and {:?}, so the blocks read off it must differ: \
             {:?} against {:?}",
            pair[0].0,
            pair[1].0,
            pair[0].1,
            pair[1].1
        );
        assert!(
            (page_of_case(pair[0].0).left - page_of_case(pair[1].0).left).abs() < 1e-6
                && (page_of_case(pair[0].0).top - page_of_case(pair[1].0).top).abs() < 1e-6,
            "the ink moved between {:?} and {:?} but the sheet did not, so their PAGE boxes \
             must agree: {:?} against {:?}",
            pair[0].0,
            pair[1].0,
            page_of_case(pair[0].0),
            page_of_case(pair[1].0)
        );
    }
    for (case, spanned) in &moved {
        assert!(
            spanned.width < 0.9 && spanned.height < 0.9,
            "case {case:?}: one word on a raster many times its size must be read into \
             blocks covering part of it, got {spanned:?}"
        );
    }
}

/// RULE: the `PAGE` block reports the page the measurement establishes, block for block —
/// driven through `state::blocks`, the one block builder every read path of this service
/// answers from, with the measured page set by the test. A document whose text carries no
/// measurement at all (nothing was rasterised) was laid out on the whole of a page, and
/// reports that.
#[test]
fn a_page_block_reports_the_measured_page_of_each_page_of_a_document() {
    // (case, the measured page of every page of the document, as the recogniser measured it)
    let measured: Vec<(&str, Option<state::ocr::Rect>)> = vec![
        ("no measurement at all", None),
        (
            "a sheet detected over the whole raster",
            Some(state::ocr::Rect::whole_page()),
        ),
        (
            "a sheet detected inside a frame",
            Some(state::ocr::Rect {
                left: 0.125,
                top: 0.25,
                width: 0.5,
                height: 0.625,
            }),
        ),
        (
            "a sheet detected in a corner of the raster",
            Some(state::ocr::Rect {
                left: 0.0,
                top: 0.0,
                width: 0.75,
                height: 0.5,
            }),
        ),
    ];
    // (case, the document's pages)
    let documents: Vec<(&str, Vec<String>)> = vec![
        ("one short line", vec!["LEDGER\n".to_string()]),
        (
            "a labelled line and a table row",
            vec!["Account Number: 48213\nItem\tPrice\nPen\t2.50\n".to_string()],
        ),
        (
            "two pages of different lengths",
            vec![
                "SIMPARITY LEDGER\n".to_string(),
                "Total Due 1250.00\nAccount Number: 48213\n".to_string(),
            ],
        ),
        ("a page with no text on it at all", vec![String::new()]),
    ];

    for (sheet_case, sheet) in &measured {
        for (document_case, pages) in &documents {
            let case = format!("{sheet_case} / {document_case}");
            let page_count = pages.len();
            let content = state::DocumentContent {
                pages: pages.clone(),
                confidence: 90.0,
                measured: match sheet {
                    None => Vec::new(),
                    Some(sheet) => (0..page_count)
                        .map(|_| state::MeasuredPage {
                            // A sheet whose extent is the whole of what was measured of
                            // it, which is what a sheet square with the raster measures as.
                            page: state::ocr::Marks::of_rect(sheet.clone()),
                            ..state::MeasuredPage::default()
                        })
                        .collect(),
                },
            };
            let blocks = state::blocks(
                "a-document-key",
                &content,
                state::FeatureSet {
                    forms: true,
                    tables: true,
                },
            );
            let page_blocks: Vec<_> = blocks
                .iter()
                .filter(|block| block.block_type.as_deref() == Some("PAGE"))
                .collect();
            assert_eq!(
                page_blocks.len(),
                page_count,
                "case {case:?}: one PAGE block per page of the document, got {}",
                page_blocks.len()
            );
            // The page every PAGE block must report: the one that was measured, and the
            // whole of the page a document with no measurement was laid out on.
            let expected = sheet.clone().unwrap_or_else(state::ocr::Rect::whole_page);
            let expected = Rect {
                left: f64::from(expected.left),
                top: f64::from(expected.top),
                width: f64::from(expected.width),
                height: f64::from(expected.height),
            };
            for page_block in page_blocks {
                let page_number = page_block.page.unwrap_or_default();
                let geometry = page_block
                    .geometry
                    .as_ref()
                    .unwrap_or_else(|| panic!("case {case:?}: a PAGE must carry a Geometry"));
                let bbox = geometry
                    .bounding_box
                    .as_ref()
                    .unwrap_or_else(|| panic!("case {case:?}: a PAGE must carry a BoundingBox"));
                let reported = Rect {
                    left: f64::from(bbox.left),
                    top: f64::from(bbox.top),
                    width: f64::from(bbox.width),
                    height: f64::from(bbox.height),
                };
                assert_same_extent(
                    &format!("{case} (page {page_number})"),
                    "the page that was measured for it",
                    &reported,
                    &expected,
                    1e-6,
                );
                let polygon = geometry
                    .polygon
                    .as_ref()
                    .unwrap_or_else(|| panic!("case {case:?}: a PAGE must carry a Polygon"));
                let points: Vec<(f64, f64)> = polygon
                    .iter()
                    .map(|point| (f64::from(point.x), f64::from(point.y)))
                    .collect();
                assert_same_points(
                    &case,
                    "the corners of the PAGE's own box, clockwise from the one its text was \
                     read from",
                    &points,
                    &corners_of(&expected),
                );
            }
        }
    }
}

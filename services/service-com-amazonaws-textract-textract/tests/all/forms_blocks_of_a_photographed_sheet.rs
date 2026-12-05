// SPDX-License-Identifier: CC0-1.0

//! `AnalyzeDocument`'s analysis-only block set over a page that was PHOTOGRAPHED: a sheet
//! standing on a ground inside the submitted raster, read off its own pixels.
//!
//! RULE under test, over a table of pages rather than one recorded page: every value an
//! analysis answers with is MEASURED on the submitted raster or ENUMERATED from what was
//! detected on it. So, for a page whose marks stand on a sheet inside the raster:
//!
//! * the `PAGE` block reports the sheet — `Block$BoundingBox` is "the bounding box around
//!   the detected page, text, …", with Left/Top "as a ratio of overall document page
//!   width/height" — and never the whole canvas it was found on;
//! * every other block of the answer lies inside that detected page, and each `LINE`'s
//!   extent is the extent of the ink that line was read from: the `LINE` boxes together
//!   cover exactly the ink the page carries, in the place on the raster where it was drawn,
//!   which no layout computed from the text alone can do;
//! * `Geometry$Polygon` is "within the bounding box, a fine-grained polygon around the
//!   recognized item", so each block's polygon lies inside that block's own box;
//! * the blocks the requested `FeatureTypes` add are enumerated from the structure
//!   detected on the page: `Block$BlockType` states `KEY_VALUE_SET` as storing "the KEY and
//!   VALUE Block objects for linked text that's detected on a document page. Use the
//!   EntityType field to determine if a KEY_VALUE_SET object is a KEY Block object or a
//!   VALUE Block object", and `Block$Relationships` is "a list of relationship objects that
//!   describe how blocks are related to each other" — so a labelled line of the page
//!   answers with one `KEY` carrying `VALUE` to its `VALUE` block and `CHILD` to the words
//!   that name the field, and the `VALUE` carrying `CHILD` to the words that carry it,
//!   between them spanning exactly that line's own words; a page with no labelled line
//!   answers with no `KEY_VALUE_SET` at all, and a page with no tab-separated row with no
//!   `TABLE`, however the request's `FeatureTypes` read;
//! * `Block$TextType` is "the kind of text that Amazon Textract has detected" and
//!   `Geometry$RotationAngle` "provides a numerical value corresponding to the rotation of
//!   the WORD block", so a page read along its own rows reports `PRINTED` and 0 on every
//!   `WORD`.
//!
//! The rows differ along what the rule generalises over: where the sheet sits on the raster,
//! whether it lies square with it or out of square, whether the ground around it is lit
//! evenly or across the raster, the type size the page is set at, the coding it arrived in,
//! how many labelled lines it carries and how many words each half of one is, the requested
//! `FeatureTypes`, and — as the CONTROL — a page submitted as the raster itself, where the
//! detected page is the whole of it.
//!
//! `crate::feature_blocks_of_spread_ink` pins the same derivation over pages a renderer laid
//! down FLAT, and `crate::photographed_page_extent` pins the `PAGE` extent of a photographed
//! sheet on the text-detection path. What is pinned here is the two together: the analysis of
//! a page that was photographed, where the detected page is part of the raster and every
//! block of the answer has to be measured inside it.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};

use crate::block_geometry::{bbox_of, polygon_of, Rect};
use crate::document_extraction::{
    assert_block_graph, block_id, block_type, blocks_of, call, child_ids, harness, of_type,
    related_ids,
};
use crate::raster_documents::{raster_document, Paper};
use crate::typefaces::outline_page;

/// How far a pixel's level must stand from the sheet's own ground to be a pixel of the
/// page's INK, in grey levels: half the separation between this test's ink and its ground,
/// so a stroke's anti-aliased edge counts as the ink it is part of.
const INK_CONTRAST: u8 = 100;

/// A sheet of its own tone carrying dark ink.
///
/// The ground a row draws AROUND the sheet stands clear of this tone, which is what makes
/// the sheet a sheet rather than the whole raster; the page's ink is darker than both.
fn sheet_paper() -> Paper {
    Paper {
        background: 200,
        ink: 0,
        ..Paper::plain()
    }
}

/// One row of the table: the page that is drawn, where it is placed, and what the analysis
/// of it must report.
struct Case {
    name: &'static str,
    /// The lines the page is set with.
    lines: &'static [&'static str],
    /// The size, in pixels, the outline face is rasterised at.
    size: f32,
    /// Where the sheet's top-left corner sits on the raster, which is the ground the row
    /// leaves above and to the left of the sheet.
    at: (u32, u32),
    /// How much ground the row leaves below and to the right of the sheet, in pixels: with
    /// [`Case::at`] it is the frame the sheet was photographed inside, and the raster is the
    /// sheet and that frame around it.
    frame: u32,
    /// How far the sheet's bottom row is shifted right of its top row, in pixels: a sheet
    /// photographed out of square with the frame around it.
    shear: u32,
    /// The ground's level at the raster's left edge and at its right edge: the two are
    /// equal for a ground lit evenly and differ for one lit from the side.
    ground: (u8, u8),
    format: ImageFormat,
    /// The `FeatureTypes` the row requests.
    features: &'static [&'static str],
    /// How many of the page's lines LABEL a value, which is how many `KEY`/`VALUE` pairs
    /// the page's own structure holds.
    fields: usize,
    /// Whether a sheet is placed on a ground at all: `false` submits the drawn page itself,
    /// so the detected page is the whole of the raster.
    sheet: bool,
    /// How far a reported edge may sit from the drawn one, in pixels of the submitted
    /// raster: a page whose pixels arrive as they were drawn is held to a couple, and one
    /// coded lossily to the ringing such a coding leaves along an edge.
    tolerance: f64,
}

impl Case {
    /// A sheet set at a middling size, square with the raster, on a ground of one tone,
    /// analysed for its form data.
    fn placed(name: &'static str) -> Self {
        Self {
            name,
            lines: ONE_FIELD,
            size: 22.0,
            at: (48, 56),
            frame: 48,
            shear: 0,
            ground: (250, 250),
            format: ImageFormat::Png,
            features: &["FORMS"],
            fields: 1,
            sheet: true,
            tolerance: 3.0,
        }
    }
}

/// One labelled line: a label of two words and a value of one.
const ONE_FIELD: &[&str] = &["Account Number: 48213"];

/// Two labelled lines, the second carrying a value of two words.
const TWO_FIELDS: &[&str] = &["Invoice Number: 7781", "Customer Name: Acme Corp"];

/// A page that labels NOTHING: a heading naming no field and carrying no figure, so the
/// page's own structure holds no key and no value for an analysis to report.
const NO_FIELD: &[&str] = &["SIMPARITY LEDGER"];

/// The extent of the pixels a row marked, as it accumulates them.
#[derive(Debug, Default)]
struct Extent {
    bounds: Option<(u32, u32, u32, u32)>,
}

impl Extent {
    fn mark(&mut self, x: u32, y: u32) {
        self.bounds = Some(match self.bounds {
            None => (x, y, x, y),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        });
    }

    /// Those pixels as the page-relative fractions `BoundingBox` is expressed in, on a
    /// raster `width` by `height` pixels.
    ///
    /// A pixel covers the cell `x..x+1` by `y..y+1`, which is the cell the service's own
    /// measurements are taken over, so the two are the same number.
    fn rect(&self, width: u32, height: u32) -> Rect {
        let (x0, y0, x1, y1) = self.bounds.expect("the row marked some pixels");
        Rect {
            left: f64::from(x0) / f64::from(width),
            top: f64::from(y0) / f64::from(height),
            width: f64::from(x1 + 1 - x0) / f64::from(width),
            height: f64::from(y1 + 1 - y0) / f64::from(height),
        }
    }
}

/// The raster one row submits, with the two extents the test knows of it: where it placed
/// the SHEET and where the page's own INK fell.
struct Photographed {
    raster: GrayImage,
    /// The sheet the row drew, as the detected page must report it.
    page: Rect,
    /// The ink the page carries, as the `LINE` blocks together must cover it.
    ink: Rect,
}

/// The tone of the ground at column `x` of a raster `width` pixels across: `ground.0` at
/// its left edge and `ground.1` at its right one, so a ground lit from the side is drawn as
/// the ramp it is.
fn ground_at(case: &Case, x: u32, width: u32) -> u8 {
    let (low, high) = case.ground;
    let span = f32::from(width.max(2) as u16 - 1);
    let level = f32::from(low) + (f32::from(high) - f32::from(low)) * (x as f32 / span);
    level.round().clamp(0.0, 255.0) as u8
}

/// Draw `case`'s page and place it where the row puts it, inside the frame it leaves.
fn photographed(case: &Case) -> Photographed {
    let page = outline_page(case.lines, ttf_noto_sans::REGULAR, case.size, sheet_paper());
    let mut ink = Extent::default();
    if !case.sheet {
        // The page as it was drawn IS what is submitted, so the page covers the whole
        // raster and only its ink is inside it.
        for y in 0..page.height() {
            for x in 0..page.width() {
                if page.get_pixel(x, y).0[0].abs_diff(sheet_paper().background) >= INK_CONTRAST {
                    ink.mark(x, y);
                }
            }
        }
        let (width, height) = (page.width(), page.height());
        return Photographed {
            raster: page,
            page: Rect {
                left: 0.0,
                top: 0.0,
                width: 1.0,
                height: 1.0,
            },
            ink: ink.rect(width, height),
        };
    }

    // The raster is the sheet and the frame this row leaves around it.
    let (width, height) = (
        case.at.0 + page.width() + case.shear + case.frame,
        case.at.1 + page.height() + case.frame,
    );
    let mut raster = GrayImage::from_pixel(width, height, Luma([0]));
    for y in 0..height {
        for x in 0..width {
            raster.put_pixel(x, y, Luma([ground_at(case, x, width)]));
        }
    }
    let mut sheet = Extent::default();
    for y in 0..page.height() {
        // The sheet's rows are shifted across as it goes down, so a row's shear is its own.
        let shift = case.shear * y / page.height().max(1);
        for x in 0..page.width() {
            let level = page.get_pixel(x, y).0[0];
            let (column, row) = (case.at.0 + x + shift, case.at.1 + y);
            raster.put_pixel(column, row, Luma([level]));
            sheet.mark(column, row);
            if level.abs_diff(sheet_paper().background) >= INK_CONTRAST {
                ink.mark(column, row);
            }
        }
    }
    Photographed {
        page: sheet.rect(width, height),
        ink: ink.rect(width, height),
        raster,
    }
}

/// The words `lines` are SET with, line by line.
fn words_set(lines: &[&str]) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|line| line.split_whitespace().map(ToString::to_string).collect())
        .collect()
}

/// The `EntityTypes` a block reports, in the order it reports them.
fn entity_types(block: &Value) -> Vec<String> {
    block
        .get("EntityTypes")
        .and_then(Value::as_array)
        .map(|types| {
            types
                .iter()
                .map(|entity| entity.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The KINDS of relationship a block carries, in the order it carries them.
fn relationship_types(block: &Value) -> Vec<String> {
    block
        .get("Relationships")
        .and_then(Value::as_array)
        .map(|relationships| {
            relationships
                .iter()
                .map(|relationship| {
                    relationship
                        .get("Type")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The box enclosing every one of `boxes`.
fn union(boxes: &[Rect]) -> Rect {
    let left = boxes.iter().map(|rect| rect.left).fold(f64::MAX, f64::min);
    let top = boxes.iter().map(|rect| rect.top).fold(f64::MAX, f64::min);
    let right = boxes.iter().map(Rect::right).fold(f64::MIN, f64::max);
    let bottom = boxes.iter().map(Rect::bottom).fold(f64::MIN, f64::max);
    Rect {
        left,
        top,
        width: right - left,
        height: bottom - top,
    }
}

/// Whether `inner` lies inside `outer`, with `tol` of slack on every side.
fn within(inner: &Rect, outer: &Rect, tol: f64) -> bool {
    inner.left >= outer.left - tol
        && inner.top >= outer.top - tol
        && inner.right() <= outer.right() + tol
        && inner.bottom() <= outer.bottom() + tol
}

/// Assert `reported` is the same rectangle as `expected`, within `tol` on each edge.
fn assert_same_rect(case: &str, what: &str, reported: &Rect, expected: &Rect, tol: f64) {
    assert!(
        (reported.left - expected.left).abs() <= tol
            && (reported.top - expected.top).abs() <= tol
            && (reported.right() - expected.right()).abs() <= tol
            && (reported.bottom() - expected.bottom()).abs() <= tol,
        "case {case:?}: {what} is {expected:?}, got {reported:?}"
    );
}

/// Read one row's raster through `AnalyzeDocument` with the features it asks for.
async fn analysed(case: &Case) -> (Photographed, Value, Vec<Value>) {
    let router = harness();
    let drawn = photographed(case);
    let (status, body) = call(
        &router,
        "AnalyzeDocument",
        &json!({
            "Document": raster_document(&drawn.raster, case.format),
            "FeatureTypes": case.features,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: a page in a format Textract reads must be read, got {status} with {body}",
        case.name
    );
    let blocks = blocks_of(&body);
    (drawn, body, blocks)
}

/// Assert the whole rule over one row.
async fn assert_analysis_measures_the_detected_page(case: &Case) {
    let (drawn, body, blocks) = analysed(case).await;
    let name = case.name;
    assert_block_graph(name, &body, &blocks, None);
    let set = words_set(case.lines);
    // How far a reported edge may sit from the drawn one, as the page-relative fraction the
    // boxes are expressed in.
    let tol = case.tolerance / f64::from(drawn.raster.width().min(drawn.raster.height()));

    // WHICH blocks the page answers with, and in what order: the PAGE, then each line of ink
    // with the words it was read as, then the KEY and the VALUE of each labelled line. A
    // reading that runs two words into one, or that invents a feature block, shifts this.
    let mut expected: Vec<String> = vec!["PAGE".to_string()];
    for line in &set {
        expected.push("LINE".to_string());
        expected.extend(line.iter().map(|_| "WORD".to_string()));
    }
    expected.extend((0..case.fields).flat_map(|_| {
        ["KEY_VALUE_SET".to_string(), "KEY_VALUE_SET".to_string()]
    }));
    let kinds: Vec<String> = blocks
        .iter()
        .map(|block| block_type(block).to_string())
        .collect();
    assert_eq!(
        kinds, expected,
        "case {name:?}: the page sets {set:?} and labels {} of its lines, so its blocks are \
         the PAGE, each line with its own words, and the KEY and VALUE of each field, in \
         that order",
        case.fields
    );
    // A page carrying no tab-separated row holds no table, whatever the request asked for.
    assert!(
        of_type(&blocks, "TABLE").is_empty() && of_type(&blocks, "CELL").is_empty(),
        "case {name:?}: the page sets no row of columns, so no TABLE or CELL block is \
         detected on it, got {kinds:?}"
    );

    // The PAGE is the sheet the marks stand on, measured where this row drew it.
    let page = of_type(&blocks, "PAGE");
    let page_box = bbox_of(name, page[0]);
    assert_same_rect(name, "the detected page", &page_box, &drawn.page, tol);

    // Every block of the answer is measured INSIDE that detected page, and each block's
    // polygon inside its own box.
    for block in &blocks {
        let block_box = bbox_of(name, block);
        assert!(
            within(&block_box, &page_box, tol),
            "case {name:?}: the {} block {} is detected on the page {page_box:?}, so its box \
             lies inside it, got {block_box:?}",
            block_type(block),
            block_id(block)
        );
        let polygon = polygon_of(name, block);
        assert_eq!(
            polygon.len(),
            4,
            "case {name:?}: the {} block {} outlines the marks it was measured over, got \
             {polygon:?}",
            block_type(block),
            block_id(block)
        );
        for (x, y) in &polygon {
            assert!(
                *x >= block_box.left - tol
                    && *x <= block_box.right() + tol
                    && *y >= block_box.top - tol
                    && *y <= block_box.bottom() + tol,
                "case {name:?}: the polygon of the {} block {} lies within its own box \
                 {block_box:?}, got the point ({x}, {y})",
                block_type(block),
                block_id(block)
            );
        }
        if let Some(confidence) = block.get("Confidence").and_then(Value::as_f64) {
            assert!(
                confidence > 0.0 && confidence <= 100.0,
                "case {name:?}: the {} block reports the score its own characters were \
                 recognised with, got {confidence}",
                block_type(block)
            );
        }
    }

    // The LINE blocks together cover exactly the ink the page carries, where it was drawn:
    // their extents are MEASUREMENTS of those pixels, which no layout derived from the text
    // alone places on the raster.
    let lines = of_type(&blocks, "LINE");
    let line_boxes: Vec<Rect> = lines.iter().map(|line| bbox_of(name, line)).collect();
    assert_same_rect(
        name,
        "the ink the page carries, covered by its LINE blocks",
        &union(&line_boxes),
        &drawn.ink,
        tol,
    );

    // Each WORD is measured inside the LINE that parents it.
    for (index, line) in lines.iter().enumerate() {
        let line_box = line_boxes[index];
        for id in child_ids(line) {
            let word = blocks
                .iter()
                .find(|block| block_id(block) == id)
                .unwrap_or_else(|| panic!("case {name:?}: the word {id} of a LINE is in the answer"));
            let word_box = bbox_of(name, word);
            assert!(
                within(&word_box, &line_box, tol),
                "case {name:?}: the word {:?} is part of the line {:?}, so its box lies \
                 inside the line's {line_box:?}, got {word_box:?}",
                word.get("Text"),
                line.get("Text")
            );
        }
    }

    // Every WORD was read off printed characters, along the page's own rows.
    for word in of_type(&blocks, "WORD") {
        assert_eq!(
            word.get("TextType").and_then(Value::as_str),
            Some("PRINTED"),
            "case {name:?}: a word read off printed characters reports TextType PRINTED, got \
             {word}"
        );
        assert_eq!(
            word.get("Geometry")
                .and_then(|geometry| geometry.get("RotationAngle"))
                .and_then(Value::as_f64),
            Some(0.0),
            "case {name:?}: a page set upright is read upright, so its WORD blocks report \
             RotationAngle 0, got {word}"
        );
    }

    // The feature blocks, enumerated from the labelled lines detected on the page: a KEY
    // links one VALUE and parents the words naming the field, the VALUE parents the words
    // carrying it, and between them they span exactly their line's own words.
    let sets = of_type(&blocks, "KEY_VALUE_SET");
    assert_eq!(
        sets.len(),
        case.fields * 2,
        "case {name:?}: the page labels {} of its lines, so the analysis reports that many \
         KEY and VALUE blocks, got {:?}",
        case.fields,
        sets.iter().map(|set| entity_types(set)).collect::<Vec<_>>()
    );
    let keys: Vec<&&Value> = sets
        .iter()
        .filter(|set| entity_types(set) == vec!["KEY".to_string()])
        .collect();
    assert_eq!(
        keys.len(),
        case.fields,
        "case {name:?}: one half of each pair is the KEY, got {:?}",
        sets.iter().map(|set| entity_types(set)).collect::<Vec<_>>()
    );
    for (index, key) in keys.iter().enumerate() {
        assert_eq!(
            relationship_types(key),
            vec!["VALUE".to_string(), "CHILD".to_string()],
            "case {name:?}: the KEY of field {index} links the VALUE it labels and parents \
             the words that name it, got {key}"
        );
        let linked = related_ids(key, "VALUE");
        assert_eq!(
            linked.len(),
            1,
            "case {name:?}: the KEY of field {index} links exactly one VALUE, got {linked:?}"
        );
        let value = blocks
            .iter()
            .find(|block| block_id(block) == linked[0])
            .unwrap_or_else(|| panic!("case {name:?}: the VALUE a KEY links is in the answer"));
        assert_eq!(
            entity_types(value),
            vec!["VALUE".to_string()],
            "case {name:?}: the half a KEY links is the VALUE, got {value}"
        );
        assert_eq!(
            relationship_types(value),
            vec!["CHILD".to_string()],
            "case {name:?}: a VALUE parents the words it was read from and links nothing \
             else, got {value}"
        );
        let spanned: Vec<String> = child_ids(key).into_iter().chain(child_ids(value)).collect();
        let own = child_ids(lines[index]);
        assert_eq!(
            spanned, own,
            "case {name:?}: the KEY and the VALUE of field {index} together span exactly the \
             words of their line, in reading order"
        );
    }

    // The PAGE parents what was detected on it: the lines of ink and the feature blocks read
    // off them.
    let detected: Vec<String> = lines
        .iter()
        .chain(sets.iter())
        .map(|block| block_id(block).to_string())
        .collect();
    assert_eq!(
        child_ids(page[0]),
        detected,
        "case {name:?}: the PAGE parents every top-level block detected on it"
    );
}

/// The crux of the rule: a labelled line on a sheet inside the raster, with the ground
/// around it lit across the frame, read for its form data.
///
/// The second row is the sheet a photograph frames NARROWLY — a frame a pixel or two wide
/// against the raster's hundreds — which is what a page photographed to fill the frame
/// comes back as, and the third one a sheet lying out of square inside a wide frame.
#[tokio::test]
async fn an_analysis_of_a_photographed_sheet_measures_the_detected_page() {
    for case in [
        Case {
            ground: (240, 255),
            ..Case::placed("a labelled line on a sheet, on a ground lit unevenly")
        },
        Case {
            at: (6, 5),
            frame: 6,
            ..Case::placed("a sheet inside a frame a few pixels wide")
        },
        Case {
            at: (120, 24),
            frame: 40,
            shear: 18,
            ..Case::placed("a sheet lying out of square, placed elsewhere on the raster")
        },
    ] {
        assert_analysis_measures_the_detected_page(&case).await;
    }
}

/// The same where the page is set at another size, arrives in a lossy coding, or carries
/// two labelled lines whose halves are several words.
#[tokio::test]
async fn an_analysis_of_a_photographed_sheet_holds_at_other_sizes_and_codings() {
    for case in [
        Case {
            lines: TWO_FIELDS,
            size: 18.0,
            fields: 2,
            features: &["FORMS", "TABLES"],
            ..Case::placed("two labelled lines, analysed for forms and tables")
        },
        Case {
            size: 30.0,
            format: ImageFormat::Jpeg,
            tolerance: 6.0,
            ..Case::placed("a labelled line set large, submitted in a lossy coding")
        },
    ] {
        assert_analysis_measures_the_detected_page(&case).await;
    }
}

/// The controls: a page that labels nothing reports no feature block however the request
/// reads, and a page submitted as the raster itself reports the whole of it as the detected
/// page.
#[tokio::test]
async fn an_analysis_reports_only_what_the_page_holds() {
    for case in [
        Case {
            lines: NO_FIELD,
            fields: 0,
            features: &["FORMS", "TABLES"],
            ..Case::placed("a page that labels nothing, analysed for forms and tables")
        },
        Case {
            sheet: false,
            ..Case::placed("a page submitted as the raster itself")
        },
    ] {
        assert_analysis_measures_the_detected_page(&case).await;
    }
}

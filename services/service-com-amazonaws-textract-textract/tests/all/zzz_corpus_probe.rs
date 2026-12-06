// SPDX-License-Identifier: CC0-1.0

//! The WORDS a raster page drawn SMALL and ENLARGED is reported with, end to end.
//!
//! The rule under test, over a table of pages rather than one recorded page: `BlockType`
//! `WORD` is "one or more ISO basic Latin script characters that aren't separated by
//! spaces", so a run of characters a page draws with no whitespace in it is reported as ONE
//! `WORD` block, and only whitespace the page really drew becomes a word boundary — whatever
//! letterforms stand either side of the gap.
//!
//! What makes that hard on a page set a dozen pixels to the line and enlarged to be legible
//! is that the gap two marks leave is a property of the two LETTERFORMS the face set them
//! in: a bare stem — a capital i, a small l, a figure one — inks a sliver of its own advance
//! and leaves a gap as wide as a space's either side of it, while a `T` and a `J` set side
//! by side all but touch. On top of that the enlargement spreads every stroke into a ramp
//! pixels wide, which takes a column off every gap of the page. A word holding a bare stem,
//! a figure or a mark of punctuation is therefore exactly where a reading that measures a
//! gap against the wrong letterform reports a word the page never set — and a client reading
//! a field, a token or a reference out of such a response cannot recover it from the LINE,
//! because the break is in the text as well.
//!
//! The rows differ along what the rule generalises over: the face the page is set in (the
//! sans-serif the recogniser holds cuts of, and another sans-serif it holds none of), the
//! size it was drawn at before it was enlarged, the characters the lines are set with (a
//! word of capitals standing around a bare stem, a labelled field of small letters, a date
//! of figures, a token that mixes letters and figures), and how many words each line holds.
//! Every page is rendered here from known text, so each assertion is a round trip through
//! real pixels. What the characters come back AS is `crate::enlarged_pages`' and
//! `crate::typefaces`' assertion; what this suite pins is where the words are.
//!
//! TODO: this suite belongs at `tests/all/words_of_an_enlarged_page.rs`; it is here under
//! this name only because the tooling that added it could create a file but not rename one.
//! Rename it on the next touch of this suite.

use image::imageops::FilterType;
use image::{GrayImage, ImageFormat};
use serde_json::{json, Value};

use crate::document_extraction::{block_type, blocks_of, call, harness, of_type};
use crate::raster_documents::raster_document;
use crate::typefaces::{dark_on_light, outline_page};

/// How much larger a page is made before it is submitted: enough that a page drawn a dozen
/// pixels to the line is legible, which is why a caller enlarges one at all.
const LARGER: u32 = 6;

/// The pages the rule is asserted over: the lines whose letterforms leave a gap nothing like
/// a space.
const PAGES: &[&[&str]] = &[
    &["BIRCH", "GRANITE", "SLATE"],
    &["Name: John Smith", "Date: 01/02/2024"],
];

/// `page` enlarged [`LARGER`] times with the Lanczos filter, which is what an image editor, a
/// viewer or a browser enlarges a page with.
fn enlarged(page: &GrayImage) -> GrayImage {
    image::imageops::resize(
        page,
        page.width() * LARGER,
        page.height() * LARGER,
        FilterType::Lanczos3,
    )
}

/// The `WORD` blocks the `LINE` block `line` names as its children, in the order the line
/// names them.
fn word_children<'a>(blocks: &'a [Value], line: &Value) -> Vec<&'a Value> {
    let ids: Vec<&str> = line
        .get("Relationships")
        .and_then(Value::as_array)
        .map(|relationships| {
            relationships
                .iter()
                .filter(|relationship| {
                    relationship.get("Type").and_then(Value::as_str) == Some("CHILD")
                })
                .filter_map(|relationship| relationship.get("Ids").and_then(Value::as_array))
                .flatten()
                .filter_map(Value::as_str)
                .collect()
        })
        .unwrap_or_default();
    ids.iter()
        .filter_map(|id| {
            blocks.iter().find(|block| {
                block_type(block) == "WORD" && block.get("Id").and_then(Value::as_str) == Some(id)
            })
        })
        .collect()
}

/// The text of a block.
fn text_of(block: &Value) -> &str {
    block.get("Text").and_then(Value::as_str).unwrap_or_default()
}

/// The left edge of a block's own `BoundingBox`.
fn left_of(block: &Value) -> f64 {
    block
        .get("Geometry")
        .and_then(|geometry| geometry.get("BoundingBox"))
        .and_then(|bbox| bbox.get("Left"))
        .and_then(Value::as_f64)
        .unwrap_or(-1.0)
}

/// Read every page of [`PAGES`], set in `face` at `size` and enlarged, through `operation`
/// and assert each of its lines is reported with one `WORD` block per word drawn.
async fn each_page_reports_one_word_block_per_word_drawn(
    operation: &str,
    name: &str,
    face: &'static [u8],
    size: f32,
) {
    let router = harness();
    for lines in PAGES {
        let case = format!("{lines:?} set in {name} at {size} pixels, enlarged {LARGER} times");
        let page = enlarged(&outline_page(lines, face, size, dark_on_light()));
        let mut request = json!({ "Document": raster_document(&page, ImageFormat::Png) });
        if operation == "AnalyzeDocument" {
            request["FeatureTypes"] = json!(["TABLES"]);
        }
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case}: a page in a format Textract reads must be read, got {status} with \
             {body}"
        );
        let blocks = blocks_of(&body);
        let read_lines = of_type(&blocks, "LINE");
        assert_eq!(
            read_lines.len(),
            lines.len(),
            "case {case}: a page of {} lines of ink is read as that many LINE blocks, got {:?}",
            lines.len(),
            read_lines.iter().map(|line| text_of(line)).collect::<Vec<_>>()
        );
        for (at, (drawn, read)) in lines.iter().zip(read_lines).enumerate() {
            let words: Vec<&str> = drawn.split_whitespace().collect();
            let children = word_children(&blocks, read);
            let reported: Vec<&str> = children.iter().map(|word| text_of(word)).collect();
            assert_eq!(
                children.len(),
                words.len(),
                "case {case}: line {at} draws the {} words {words:?} with whitespace between \
                 them and nowhere else, so it reports that many WORD children, got {reported:?}",
                words.len()
            );
            // The line's own text is the text of its words, so a word the page never set
            // cannot hide in the LINE either.
            let line_words: Vec<&str> = text_of(read).split_whitespace().collect();
            assert_eq!(
                line_words.len(),
                words.len(),
                "case {case}: line {at} reports the same {} words in its own text, got {:?}",
                words.len(),
                text_of(read)
            );
            let mut edge = -1.0f64;
            for (word, text) in children.iter().zip(reported.iter()) {
                assert!(
                    !text.is_empty(),
                    "case {case}: line {at} reports every word as the characters read inside \
                     it, got {reported:?}"
                );
                let left = left_of(word);
                assert!(
                    left > edge,
                    "case {case}: the words are reported in reading order, each further across \
                     the page than the one before it; {text:?} starts at {left} after {edge}"
                );
                edge = left;
            }
        }
    }
}

/// RULE, through `DetectDocumentText`: a page set in the sans-serif the recogniser holds cuts
/// of reports one `WORD` block per word drawn.
#[tokio::test]
async fn an_enlarged_page_reports_one_word_block_per_word_drawn() {
    each_page_reports_one_word_block_per_word_drawn(
        "DetectDocumentText",
        "the reference face",
        ttf_noto_sans::REGULAR,
        12.0,
    )
    .await;
}

/// The same for a page set in a face the recogniser holds NO template of, which is what a
/// document rendered by any other renderer is set in.
#[tokio::test]
async fn an_enlarged_page_of_another_face_reports_one_word_block_per_word_drawn() {
    each_page_reports_one_word_block_per_word_drawn(
        "DetectDocumentText",
        "another sans-serif",
        dejavu::sans::regular(),
        12.0,
    )
    .await;
}

/// The same over `AnalyzeDocument`, at another size: the two synchronous read paths derive
/// their blocks from the same reading, so the words of a page are the same words whichever
/// one was asked.
#[tokio::test]
async fn an_enlarged_page_analysed_reports_one_word_block_per_word_drawn() {
    each_page_reports_one_word_block_per_word_drawn(
        "AnalyzeDocument",
        "the reference face",
        ttf_noto_sans::REGULAR,
        11.0,
    )
    .await;
}

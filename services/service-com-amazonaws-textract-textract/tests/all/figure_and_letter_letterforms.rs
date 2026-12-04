// SPDX-License-Identifier: CC0-1.0

//! Telling a FIGURE from the LETTER a face cuts from the same letterform, and a flat side from
//! a bowl: what a `LINE` and a `WORD` report for the characters a page really drew.
//!
//! The rule under test, over a table of pages rather than one recorded page: `Block$Text` is
//! "the word or line of text that's recognized by Amazon Textract", so every character reported
//! is the character drawn. A sans-serif face cuts some of its figures and its letters from one
//! letterform — the ring of its `0` against the ring of its `O`, the spine of its `5` against
//! the spine of its `S` — and what separates those two is the WIDTH that face sets each at, not
//! the class of the characters standing beside them: a word that mixes letters and figures is an
//! identifier, a plate or a part number, and the figure inside it is still a figure. Only where
//! the word is a NUMBER — figures and the marks a number is written with — is an undecided mark
//! read as the figure, because every character of a number is a figure. The pairs that differ by
//! a stroke rather than by a width — the stem of a `B` against the bowl of an `8`, the flat side
//! of a `D` against the bowl of an `O` — are separated by where each side of the ink runs.
//!
//! The rows differ along what the rule generalises over: which pair of one letterform the page
//! draws, whether the pair's figure stands among LETTERS, inside a NUMBER or inside a TOKEN that
//! mixes the two classes, whether the page draws the letter of the pair instead, and the size
//! the page is set at. A number written with the marks numbers carry — the point of an amount,
//! the solidus of a date — is `crate::receipt_lines_read_as_drawn`'s, and a page drawn small and
//! enlarged to be legible is `crate::enlarged_pages`'.
//!
//! Every page is rendered here from known text, so each assertion is a round trip through real
//! pixels.

use image::ImageFormat;
use serde_json::{json, Value};

use crate::document_extraction::{blocks_of, call, harness};
use crate::raster_documents::{raster_document, texts_of};
use crate::typefaces::{dark_on_light, outline_page};

/// The figure/letter pairs a sans-serif face cuts from ONE letterform, so that what tells them
/// apart is a width rather than a stroke.
///
/// Source: the glyph pairs this crate's own token alphabets leave out as the ones no reader
/// tells apart at a legible size (`crate::enlarged_pages::ALPHABET` drops `0`/`O` and `1`/`I`),
/// together with the remaining figures a grotesque draws on a letter's own letterform. The bare
/// stems (`1`, `I`, `l`) are a different rule's — which of them a stem is, is read off the word
/// it stands in — and are covered by `crate::typefaces`.
const PAIRS: &[(char, char)] = &[('0', 'O'), ('5', 'S'), ('8', 'B'), ('6', 'G'), ('2', 'Z')];

/// The lines whose letterforms differ by a STROKE and not by a width: a stem against a bowl,
/// drawn inside words of letters alone, where nothing but the ink says which is which.
const FLAT_SIDES: &[&str] = &["GOOD BOB", "ODD PODS", "DRAB BORE"];

/// The TOKENS that mix the two classes: the one kind of word that can say nothing about its own
/// characters, since it is neither a number nor a word of letters. Each sets letters and figures
/// of one letterform side by side.
const TOKENS: &[&str] = &["K8M5P6T2", "B5G8Z2SK"];

/// The sizes, in pixels, the outline face is rasterised at for each row.
const SIZES: &[f32] = &[18.0, 24.0];

/// The characters of `text`, with the whitespace left out: WHERE a line is broken into words is
/// the separation rule's (`crate::word_breaks`), not this one's.
fn characters(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// Read `lines` through `DetectDocumentText`, drawn with the proportional outline face at `size`
/// pixels, and assert they come back as the characters they were drawn with.
async fn read_as_drawn(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    lines: &[&str],
    size: f32,
) {
    let page = outline_page(lines, ttf_noto_sans::REGULAR, size, dark_on_light());
    let (status, body) = call(
        router,
        "DetectDocumentText",
        &json!({ "Document": raster_document(&page, ImageFormat::Png) }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a page in a format Textract reads must be read, got {status} with {body}"
    );
    let blocks = blocks_of(&body);
    let read = texts_of(&blocks, "LINE");
    assert_eq!(
        read.len(),
        lines.len(),
        "case {case:?}: a page of {} lines of ink is read as that many LINE blocks, got {read:?}",
        lines.len()
    );
    for (drawn, read) in lines.iter().zip(&read) {
        assert_eq!(
            characters(read),
            characters(drawn),
            "case {case:?}: the line drawn {drawn:?} must be read as the characters it draws, got \
             {read:?}"
        );
    }
    // The text of a LINE is the text of its own WORDS, so a reading cannot be right as a line and
    // wrong as a word: every character a LINE reports is reported by one of its words.
    assert_eq!(
        characters(&read.join("")),
        characters(&texts_of(&blocks, "WORD").join("")),
        "case {case:?}: the characters of the LINE blocks must be the characters of their WORD \
         blocks, got {read:?}"
    );
}

/// RULE: a figure standing among LETTERS is reported as that figure, the letter of the same
/// letterform is reported as that letter, and a figure inside a NUMBER is reported as a figure.
#[tokio::test]
async fn a_figure_and_the_letter_of_its_letterform_are_read_as_drawn() {
    let router = harness();
    for (figure, letter) in PAIRS {
        // The figure among letters (a run no dictionary holds, so nothing but the ink and the
        // widths name it), the same figure inside a number, and the LETTER of the pair standing
        // in the figure's own place.
        let token = format!("AX{figure}MK");
        let number = format!("4{figure}21");
        let word = format!("AX{letter}MK");
        let lines = vec![token.as_str(), number.as_str(), word.as_str()];
        for size in SIZES {
            let case = format!("the pair {figure:?}/{letter:?} at {size} pixels");
            read_as_drawn(&router, &case, &lines, *size).await;
        }
    }
}

/// RULE: a TOKEN that mixes letters and figures is reported character for character — the class
/// of the characters beside a mark says nothing about which class that mark belongs to.
#[tokio::test]
async fn a_token_mixing_letters_and_figures_is_read_as_drawn() {
    let router = harness();
    for token in TOKENS {
        let label = format!("SIM2REAL     {token}");
        let lines = vec![label.as_str(), "TEXTRACT     CHECK"];
        for size in SIZES {
            let case = format!("the token {token:?} at {size} pixels");
            read_as_drawn(&router, &case, &lines, *size).await;
        }
    }
}

/// RULE: two letterforms that differ by a STROKE rather than by a width — the stem of a `B`, a
/// `D` or a `P` against the bowl of an `8`, an `O` or a `G` — are reported as the characters
/// drawn, with no help from the class of anything beside them.
#[tokio::test]
async fn a_flat_side_and_a_bowl_are_read_as_drawn() {
    let router = harness();
    for size in SIZES {
        let case = format!("flat sides at {size} pixels");
        read_as_drawn(&router, &case, FLAT_SIDES, *size).await;
    }
}

/// RULE: every character reported carries the `Confidence` the recogniser measured it with, so a
/// reading that named the right characters still says how well the ink agreed with them.
#[tokio::test]
async fn every_word_read_reports_the_confidence_it_was_read_with() {
    let router = harness();
    let lines = vec!["AX8MK", "4021"];
    let page = outline_page(&lines, ttf_noto_sans::REGULAR, 18.0, dark_on_light());
    let (status, body) = call(
        &router,
        "DetectDocumentText",
        &json!({ "Document": raster_document(&page, ImageFormat::Png) }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a legible page must be read, got {status} with {body}"
    );
    let blocks = blocks_of(&body);
    let words: Vec<&Value> = blocks
        .iter()
        .filter(|block| block.get("BlockType").and_then(Value::as_str) == Some("WORD"))
        .collect();
    assert!(
        !words.is_empty(),
        "the page sets words, so it must report WORD blocks, got {:?}",
        texts_of(&blocks, "LINE")
    );
    for word in words {
        let text = word.get("Text").and_then(Value::as_str).unwrap_or_default();
        let confidence = word.get("Confidence").and_then(Value::as_f64);
        assert!(
            confidence.is_some_and(|score| score > 0.0 && score <= 100.0),
            "the WORD {text:?} must report a confidence inside (0, 100], got {confidence:?}"
        );
    }
}

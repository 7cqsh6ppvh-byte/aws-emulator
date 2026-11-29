// SPDX-License-Identifier: CC0-1.0

//! Reading a page whose letters' INK RUNS TOGETHER: a document rendered small and scaled up,
//! where every stroke spreads a halo into the letter beside it.
//!
//! THE RULE UNDER TEST, over a table of pages rather than one recorded page: the characters a
//! raster operation reports are the characters the page was DRAWN with, whatever ran its
//! letters' ink together. A page rendered at a dozen pixels to the line and scaled up with a
//! smooth filter — which is how a document is prepared for an API that reads pixels — carries
//! no gap between most of its letters at all: the halo of each stroke reaches into the next
//! letter's columns, so a run of inked columns holds two, three or more characters, and the
//! places where those characters DIVIDE carry more ink than the counters of the letters
//! themselves. What follows from the rule, and is what these rows pin:
//!
//! * a run of ink is read apart wherever its pieces account for the run's ink better than the
//!   whole of it did, so the characters of a word whose letters touch are the characters drawn
//!   rather than whatever one mark their joined ink is shaped like;
//! * no piece of such a run is reported as a mark of PUNCTUATION a bracket, a brace or a
//!   currency sign — what a vertical cut through a round letter leaves is an arc, and an arc
//!   the height of a line is shaped exactly like a bracket, so a page of letters that reports
//!   one is a page read apart in the wrong columns;
//! * a mark that is nothing but a BARE STEM is the character the word it stands in makes it —
//!   a face that draws its capital i and its small l as the same bar says nothing about which
//!   of them a stem is, and the word does: the stem that begins a word of small letters is the
//!   capital that begins it;
//! * a mark some cut of some other face in the bank fits by a hair is read in the face the
//!   LINE was read from, since a page's text is set in one face.
//!
//! The rows differ along what the rule generalises over: the size the text is rendered at
//! before it is scaled, how far it is scaled up, the letterforms the lines set (round letters
//! set against each other, a stem that begins a word, a letter with a descender, figures and
//! punctuation), and how many words a line holds. Every page is rendered here from known text
//! and scaled with the `image` crate's own Lanczos filter, so the assertion is a ROUND TRIP
//! through real pixels rather than a comparison against a recorded answer.

use std::io::Cursor;

use image::{imageops::FilterType, GrayImage, ImageFormat};
use serde_json::json;

use crate::document_extraction::{blocks_of, call, harness};
use crate::raster_documents::texts_of;
use crate::typefaces::{dark_on_light, outline_page};

/// How a page is drawn: the lines, the pixel size the outline face is rasterised at, and how
/// many times the page is then scaled up.
#[derive(Debug, Clone, Copy)]
struct Page<'a> {
    lines: &'a [&'a str],
    size: f32,
    scaled: u32,
}

/// Draw `page` and scale it up with the Lanczos filter, which is what spreads each stroke's
/// halo into the columns of the letter beside it.
fn drawn(page: Page<'_>) -> GrayImage {
    let small = outline_page(page.lines, ttf_noto_sans::REGULAR, page.size, dark_on_light());
    image::imageops::resize(
        &small,
        small.width() * page.scaled,
        small.height() * page.scaled,
        FilterType::Lanczos3,
    )
}

/// The characters of `text`, with the whitespace left out: where a line divides its words is
/// `crate::word_breaks`' rule, and these rows are about which characters are read.
fn characters(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// The lines the service read off `page`, in reading order.
async fn read(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    page: Page<'_>,
) -> Vec<String> {
    let image = drawn(page);
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a grey page encodes as a PNG");
    let document = json!({ "Bytes": aws_smithy_types::base64::encode(bytes.into_inner()) });
    let (status, body) = call(router, "DetectDocumentText", &json!({ "Document": document })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a page of ink must be read, got {status} with {body}"
    );
    texts_of(&blocks_of(&body), "LINE")
}

/// Every character of every line is the character drawn, on a page whose letters' ink runs
/// together.
#[tokio::test]
async fn a_page_whose_letters_touch_reads_as_the_characters_drawn() {
    let router = harness();
    let cases: Vec<(&str, Page<'_>)> = vec![
        (
            "round letters set against each other, scaled six times",
            Page {
                lines: &["C4 ROUNDED COLUMNS"],
                size: 9.0,
                scaled: 6,
            },
        ),
        (
            "the same letterforms rendered larger and scaled less",
            Page {
                lines: &["C4 ROUNDED COLUMNS"],
                size: 12.0,
                scaled: 4,
            },
        ),
        (
            "a stem that begins a word of small letters, and a descender",
            Page {
                lines: &["Item Price"],
                size: 12.0,
                scaled: 6,
            },
        ),
        (
            "the same line scaled four times rather than six",
            Page {
                lines: &["Item Price"],
                size: 12.0,
                scaled: 4,
            },
        ),
        (
            "capitals, small letters and punctuation on one page",
            Page {
                lines: &["Name: Test User"],
                size: 12.0,
                scaled: 6,
            },
        ),
    ];
    for (case, page) in cases {
        let read = read(&router, case, page).await;
        assert_eq!(
            read.len(),
            page.lines.len(),
            "case {case:?}: a page of {} lines of ink is read as that many LINE blocks, got \
             {read:?}",
            page.lines.len()
        );
        for (drawn, read) in page.lines.iter().zip(&read) {
            assert_eq!(
                characters(read),
                characters(drawn),
                "case {case:?}: the characters read must be the characters drawn, got {read:?} \
                 against {drawn:?}"
            );
        }
    }
}

/// No page of LETTERS reports a mark of punctuation: the pieces a cut through a round letter
/// leaves are shaped like brackets and braces, so a bracket on such a page is a run of ink
/// read apart in the wrong columns.
#[tokio::test]
async fn a_page_of_letters_reports_no_bracket_brace_or_sign() {
    let router = harness();
    // The marks a vertical cut through a letter leaves behind: the arcs of a round letter are
    // brackets and parentheses, the halves of a `B` or an `S` are braces and currency signs,
    // and the stem of a `D` with its bowl cut off is a bracket.
    const NOT_DRAWN: &[char] = &['[', ']', '(', ')', '{', '}', '$', '%', '|', '/', '\\', '<', '>'];
    let cases: Vec<(&str, Page<'_>)> = vec![
        (
            "a word of round letters alone",
            Page {
                lines: &["OBSCURED DOCUMENT"],
                size: 9.0,
                scaled: 6,
            },
        ),
        (
            "bowls and stems set side by side",
            Page {
                lines: &["BOLD CRANE"],
                size: 12.0,
                scaled: 6,
            },
        ),
        (
            "the same letters rendered larger",
            Page {
                lines: &["OBSCURED DOCUMENT"],
                size: 13.0,
                scaled: 4,
            },
        ),
    ];
    for (case, page) in cases {
        let read = read(&router, case, page).await;
        let joined = read.join(" ");
        assert!(
            !joined.chars().any(|ch| NOT_DRAWN.contains(&ch)),
            "case {case:?}: a page drawn with letters alone can report no mark of punctuation, \
             got {read:?}"
        );
        for (drawn, read) in page.lines.iter().zip(&read) {
            assert_eq!(
                characters(read),
                characters(drawn),
                "case {case:?}: the characters read must be the characters drawn, got {read:?} \
                 against {drawn:?}"
            );
        }
    }
}

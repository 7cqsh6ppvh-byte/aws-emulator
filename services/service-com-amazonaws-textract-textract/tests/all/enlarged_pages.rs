// SPDX-License-Identifier: CC0-1.0

//! Reading a page whose ink was drawn SMALL and ENLARGED before it was submitted.
//!
//! The rule under test, over a table of pages rather than one recorded page: `Block$Text` is
//! "the word or line of text that's recognized by Amazon Textract", so for ANY ASCII drawn on
//! a page at a legible size every `LINE` and `WORD` Text spells exactly the characters drawn
//! — including a page a caller enlarged to make it legible, which is how a screen capture, a
//! thumbnail or a low-resolution scan reaches this service.
//!
//! Enlarging a page changes nothing about the characters on it and everything about the ink
//! that carries them. A glyph drawn a handful of pixels tall and then resampled several times
//! larger reaches the reader as SOFT ink: every stroke is a ramp pixels wide rather than an
//! edge, the counters of a `B` and an `8` are a smudge, the thin ones lose most of their ink
//! to the floor that tells ink from ground, and neighbouring letters' halos touch where the
//! page set them a pixel apart. What a reading must not do is let any of that stand in for
//! the character the stroke draws: the ink is lighter than the same letter drawn crisply, so
//! the letter with a stroke MISSING — a `D` for a `B`, an `F` for an `E`, a bracket for a `J`
//! — is the character whose own ink that much ink is, and the halo joins two letters into one
//! run that is shaped like a third. A page like that comes back with a structurally perfect
//! block graph whose text is partly invented, which is a silent corruption rather than a
//! refusal, so every row here asserts the reading CHARACTER FOR CHARACTER.
//!
//! The rows differ along what the rule generalises over: the size the page was drawn at
//! before it was enlarged, how many times larger it was made, the filter that enlarged it,
//! the family the page is set in (a proportional outline face and an X11 fixed pixel face),
//! the polarity of its ink, and the format it is submitted in. The text drawn is a label and
//! a TOKEN of capitals and figures — a run no dictionary holds, so every character of it is
//! read from the ink alone — and the tokens below are the blocks of an alphabet that leaves
//! the OCR-ambiguous glyphs out, so each is covered.
//!
//! Every page is rendered here from known text, so each assertion is a round trip through
//! real pixels.

use embedded_graphics::mono_font::{ascii, MonoFont};
use image::imageops::FilterType;
use image::{GrayImage, ImageFormat};
use serde_json::{json, Value};

use crate::document_extraction::{assert_block_graph, blocks_of, call, harness, of_type};
use crate::raster_documents::{raster_document, texts_of, Paper};
use crate::typefaces::{dark_on_light, outline_page, pixel_page};

/// The alphabet the tokens are drawn from: capitals and figures with the glyph pairs no
/// reader tells apart at a legible size left out (`0`/`O`, `1`/`I`, `Q`).
const ALPHABET: &str = "23456789ABCDEFGHJKLMNPRSTUVWXYZ";

/// The second line every page carries: two plain words, so a page is more than one line and
/// the reading has words either side of its token.
const PLAIN: &str = "TEXTRACT     CHECK";

/// How much of the page's own ink a word of its text must be read with for the assertions
/// below to say anything: a page whose text came back at all.
const MIN_WORDS: usize = 4;

/// A token of `ALPHABET`, `TOKEN` characters long, starting at `from`: the blocks of the
/// alphabet taken in turn, so every character of it is drawn by some row.
fn token(from: usize) -> String {
    let held: Vec<char> = ALPHABET.chars().collect();
    (0..TOKEN)
        .map(|at| held[(from + at) % held.len()])
        .collect()
}

/// How many characters a token is set from: a reference of the length a document sets one at.
const TOKEN: usize = 8;

/// A page of light ink on a dark ground, which Textract reads just as well.
const fn light_on_dark() -> Paper {
    Paper {
        background: 16,
        ink: 240,
        ..Paper::plain()
    }
}

/// `page` enlarged `by` times with `filter`, which is what a caller does to a page whose text
/// is too small to read before submitting it.
fn enlarged(page: &GrayImage, by: u32, filter: FilterType) -> GrayImage {
    image::imageops::resize(page, page.width() * by, page.height() * by, filter)
}

/// What a row of the table draws: the family, and the size or the face it is drawn at.
enum Face {
    /// The proportional outline face, rasterised at this many pixels.
    Outline(f32),
    /// One of the X11 fixed pixel faces, at its own raster.
    Pixel(&'static MonoFont<'static>),
}

/// One page of the table.
struct Page {
    case: &'static str,
    /// The token the first line sets after its label.
    token: String,
    face: Face,
    paper: Paper,
    /// How many times larger the page is made before it is submitted.
    by: u32,
    filter: FilterType,
    format: ImageFormat,
}

/// The characters of `text`, with the spaces left out: where a line is broken into words is
/// the word-separation rule's (`crate::word_breaks`), not this one's.
fn characters(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// The pages the rule is asserted over.
fn pages() -> Vec<Page> {
    vec![
        Page {
            case: "a proportional face drawn at ten pixels, six times larger",
            token: token(0),
            face: Face::Outline(10.0),
            paper: dark_on_light(),
            by: 6,
            filter: FilterType::Lanczos3,
            format: ImageFormat::Png,
        },
        Page {
            case: "the same face a size up, light ink on a dark ground",
            token: token(8),
            face: Face::Outline(12.0),
            paper: light_on_dark(),
            by: 6,
            filter: FilterType::Lanczos3,
            format: ImageFormat::Png,
        },
        Page {
            case: "a page enlarged four times and submitted as a JPEG",
            token: token(16),
            face: Face::Outline(13.0),
            paper: dark_on_light(),
            by: 4,
            filter: FilterType::Lanczos3,
            format: ImageFormat::Jpeg,
        },
        Page {
            case: "a page enlarged eight times by a Catmull-Rom filter",
            token: token(23),
            face: Face::Outline(12.0),
            paper: dark_on_light(),
            by: 8,
            filter: FilterType::CatmullRom,
            format: ImageFormat::Png,
        },
        Page {
            case: "a page set in a pixel face, enlarged five times",
            token: token(4),
            face: Face::Pixel(&ascii::FONT_7X13),
            paper: dark_on_light(),
            by: 5,
            filter: FilterType::Lanczos3,
            format: ImageFormat::Png,
        },
        Page {
            case: "a pixel face enlarged by nearest neighbour, which leaves no soft ink",
            token: token(12),
            face: Face::Pixel(&ascii::FONT_6X10),
            paper: dark_on_light(),
            by: 6,
            filter: FilterType::Nearest,
            format: ImageFormat::Png,
        },
    ]
}

/// RULE: the `LINE` and `WORD` text of an ENLARGED page is the characters that page was drawn
/// with, whatever size it was drawn at and however much larger it was made.
#[tokio::test]
async fn an_enlarged_page_is_read_as_the_characters_drawn() {
    let router = harness();
    for page in pages() {
        let label = format!("SIM2REAL     {}", page.token);
        let lines = vec![label.as_str(), PLAIN];
        let drawn = match page.face {
            Face::Outline(size) => {
                outline_page(&lines, ttf_noto_sans::REGULAR, size, page.paper)
            }
            Face::Pixel(font) => pixel_page(&lines, font, page.paper),
        };
        let submitted = enlarged(&drawn, page.by, page.filter);
        let (status, body) = call(
            &router,
            "DetectDocumentText",
            &json!({ "Document": raster_document(&submitted, page.format) }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: a page in a format Textract reads must be read, got {status} with \
             {body}",
            page.case
        );
        let blocks = blocks_of(&body);
        assert_block_graph(page.case, &body, &blocks, None);
        let read = texts_of(&blocks, "LINE");
        assert_eq!(
            read.len(),
            lines.len(),
            "case {:?}: a page of {} lines of ink is read as that many LINE blocks, got \
             {read:?}",
            page.case,
            lines.len()
        );
        for (at, (read, drawn)) in read.iter().zip(lines.iter()).enumerate() {
            assert_eq!(
                characters(read),
                characters(drawn),
                "case {:?}: line {at} was drawn {drawn:?}, got {read:?}",
                page.case
            );
        }
        // The WORDS the lines fall into are the words drawn, each spelled as it was drawn:
        // the text of a line is the text of its own words, so a reading cannot be right as a
        // line and wrong as a word — and a word broken in two where the page left no space
        // reports a word the page never set, however right its characters are.
        let words = of_type(&blocks, "WORD");
        assert!(
            words.len() >= MIN_WORDS,
            "case {:?}: the page sets {MIN_WORDS} words, so it must report at least that \
             many WORD blocks, got {:?}",
            page.case,
            texts_of(&blocks, "WORD")
        );
        let drawn_words: Vec<String> = lines
            .iter()
            .flat_map(|line| line.split_whitespace())
            .map(str::to_string)
            .collect();
        assert_eq!(
            texts_of(&blocks, "WORD"),
            drawn_words,
            "case {:?}: the WORD blocks must be the words drawn, in reading order",
            page.case
        );
        // And what every one of them reports about itself: the measures the blocks of a read
        // page carry, which a reading that named the right characters still has to fill in.
        for word in &words {
            let text = word.get("Text").and_then(Value::as_str).unwrap_or_default();
            let confidence = word.get("Confidence").and_then(Value::as_f64);
            assert!(
                confidence.is_some_and(|score| score > 0.0 && score <= 100.0),
                "case {:?}: the WORD {text:?} must report a confidence inside [0, 100], got \
                 {confidence:?}",
                page.case
            );
            let geometry = word
                .get("Geometry")
                .and_then(|geometry| geometry.get("BoundingBox"))
                .cloned()
                .unwrap_or(Value::Null);
            let at = |member: &str| geometry.get(member).and_then(Value::as_f64);
            for member in ["Left", "Top"] {
                let found = at(member);
                assert!(
                    found.is_some_and(|value| (0.0..=1.0).contains(&value)),
                    "case {:?}: the WORD {text:?} must report {member} inside [0, 1], got \
                     {found:?}",
                    page.case
                );
            }
            for member in ["Width", "Height"] {
                let found = at(member);
                assert!(
                    found.is_some_and(|value| value > 0.0 && value <= 1.0),
                    "case {:?}: the WORD {text:?} must report a positive {member} of at most \
                     1, got {found:?}",
                    page.case
                );
            }
        }
        let version = body
            .get("DetectDocumentTextModelVersion")
            .and_then(Value::as_str);
        assert!(
            version.is_some_and(|version| !version.is_empty()),
            "case {:?}: the response must name the model version it was read with, got \
             {version:?}",
            page.case
        );
    }
}

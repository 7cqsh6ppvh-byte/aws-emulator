// SPDX-License-Identifier: CC0-1.0

//! PDF pages that DRAW their characters as a picture — a scanned page — read end to end over
//! the wire (`awsJson1_1`, `POST /` with `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a PDF is one of the formats Amazon Textract processes
//! (`UnsupportedDocumentException`: "Documents for operations can be in PNG, JPEG, PDF, or
//! TIFF format"), and a page of one carries its characters in one of two ways. A page that
//! SETS text states those characters in its content stream, which `crate::pdf_documents`
//! asserts. A SCANNED page states no text at all: it draws a picture of the page, and the
//! characters are in those pixels — so they are RECOGNISED off them, exactly as the
//! characters of a PNG or a JPEG submitted on its own are, and the page reports the words
//! that were drawn on it with the geometry and the confidence its ink was measured with.
//! A page that draws a picture whose pixels this emulator cannot establish is a page with no
//! words rather than a page of invented ones, and `DocumentMetadata$Pages` counts it all the
//! same.
//!
//! The tables span what the rule generalises over: HOW the picture states its pixels (samples
//! with no filter, samples behind the deflate filter the parser inflates, the JPEG codec, and
//! a codec nothing here decodes), its colour space (grey and colour), what the page draws
//! (one line, several lines), and how many pages the document holds — including the page that
//! both states text and draws a picture, whose characters the document itself states.
//!
//! Every document here is WRITTEN in the test with the `pdf-writer` crate around a page
//! RENDERED from known text, so each assertion is a round trip through a real PDF and real
//! pixels rather than a comparison against a recorded answer.

use image::{GrayImage, ImageFormat};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{blocks_of, call, error_code, error_message, harness, of_type};
use crate::raster_documents::{encode, render, texts_of, Paper};
use service_com_amazonaws_textract_textract::state;

/// The ISO 216 A4 page box in PDF points (1/72 inch), which every page here is drawn in.
const A4: [f32; 4] = [0.0, 0.0, 595.28, 841.89];

/// The name every page here gives the picture it draws.
const PICTURE: Name<'static> = Name(b"Im1");

/// The sentence Amazon Textract states `UnsupportedDocumentException` with.
const UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE: &str = "Request has unsupported document format";

/// How a page's picture states its pixels.
///
/// `pub(crate)`: `crate::scanned_page_counts` and `crate::scanned_pdf_pages` write their own
/// documents of drawn pages with the same writer, so one renderer of a scanned PDF serves
/// every suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pixels {
    /// The samples themselves, with no filter at all.
    BareSamples,
    /// The samples behind the deflate filter, which is how a PDF states a compressed stream.
    DeflatedSamples,
    /// Colour samples behind that same filter, so the picture is read through its colour
    /// space rather than as grey.
    DeflatedColour,
    /// CMYK samples behind that same filter: the INK each plate lays down, which is the
    /// opposite convention from a light value, so a page of them is read subtractively.
    DeflatedInkPlates,
    /// The JPEG codec (`/DCTDecode`), which is a raster document in its own right.
    Jpeg,
    /// A codec nothing in this emulator decodes (`/JPXDecode`), so the picture's pixels are
    /// never established.
    Undecoded,
}

/// The page `drawn`, as the picture bytes, the stream filter and the colour space a PDF
/// states them with.
fn picture_of(drawn: &GrayImage, pixels: Pixels) -> (Vec<u8>, Option<Filter>, Space) {
    match pixels {
        Pixels::BareSamples => (drawn.as_raw().clone(), None, Space::Grey),
        Pixels::DeflatedSamples => (
            deflated(drawn.as_raw()),
            Some(Filter::FlateDecode),
            Space::Grey,
        ),
        Pixels::DeflatedColour => {
            // The same page as colour samples: every pixel's grey level on all three
            // channels, which is the same ink read through `DeviceRGB`.
            let colour: Vec<u8> = drawn
                .as_raw()
                .iter()
                .flat_map(|level| [*level, *level, *level])
                .collect();
            (deflated(&colour), Some(Filter::FlateDecode), Space::Colour)
        }
        Pixels::DeflatedInkPlates => {
            // The same page as the ink four plates lay down: no black plate at all, and as
            // much of each colour plate as the pixel is DARK, which is what `DeviceCMYK`
            // states. A white pixel therefore carries no ink in any plate.
            let plates: Vec<u8> = drawn
                .as_raw()
                .iter()
                .flat_map(|level| [u8::MAX - *level, u8::MAX - *level, u8::MAX - *level, 0])
                .collect();
            (
                deflated(&plates),
                Some(Filter::FlateDecode),
                Space::InkPlates,
            )
        }
        Pixels::Jpeg => (
            encode(drawn, ImageFormat::Jpeg),
            Some(Filter::DctDecode),
            Space::Grey,
        ),
        Pixels::Undecoded => (
            encode(drawn, ImageFormat::Jpeg),
            Some(Filter::JpxDecode),
            Space::Grey,
        ),
    }
}

/// The colour space a row's picture declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Space {
    Grey,
    Colour,
    InkPlates,
}

/// `bytes` as the deflate stream a PDF states a compressed stream with.
fn deflated(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder =
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("the samples compress");
    encoder.finish().expect("the deflate stream finishes")
}

/// A PDF document whose pages each DRAW `page` as a picture, stated the way `pixels` says,
/// with no text set on them at all.
///
/// `stated` is the lines the page SETS beside that picture, for the row that asserts a page
/// carrying both.
///
/// `pub(crate)`: see [`Pixels`].
pub(crate) fn drawn_document(
    pages: &[&GrayImage],
    pixels: Pixels,
    stated: &[&str],
) -> Vec<u8> {
    /// Point size of any text set beside the picture, and its line spacing.
    const FONT_SIZE: f32 = 12.0;

    let catalog_id = Ref::new(1);
    let page_tree_id = Ref::new(2);
    let font_id = Ref::new(3);
    let font_name = Name(b"F1");

    let mut pdf = Pdf::new();
    pdf.catalog(catalog_id).pages(page_tree_id);
    // Three object ids per page: the page, its content stream and its picture, after the
    // three above.
    let ids = |index: usize, offset: i32| -> Ref {
        Ref::new(4 + 3 * i32::try_from(index).expect("a small page count") + offset)
    };
    let page_ids: Vec<Ref> = (0..pages.len()).map(|index| ids(index, 0)).collect();
    pdf.pages(page_tree_id)
        .kids(page_ids.iter().copied())
        .count(i32::try_from(pages.len()).expect("a small page count"));
    for (index, drawn) in pages.iter().enumerate() {
        let (page_id, content_id, picture_id) = (ids(index, 0), ids(index, 1), ids(index, 2));
        let (bytes, filter, space) = picture_of(drawn, pixels);

        let mut content = Content::new();
        // The picture covers the page: the page's own box scales it, which is how a scan of
        // a page is drawn.
        content.save_state();
        content.transform([A4[2], 0.0, 0.0, A4[3], 0.0, 0.0]);
        content.x_object(PICTURE);
        content.restore_state();
        if !stated.is_empty() {
            content.begin_text();
            content.set_font(font_name, FONT_SIZE);
            content.set_leading(FONT_SIZE + 4.0);
            content.next_line(56.0, 785.0);
            for line in stated {
                content.show(Str(line.as_bytes()));
                content.next_line(0.0, -(FONT_SIZE + 4.0));
            }
            content.end_text();
        }
        let content = content.finish();

        let mut page = pdf.page(page_id);
        page.parent(page_tree_id);
        page.media_box(Rect::new(A4[0], A4[1], A4[2], A4[3]));
        page.contents(content_id);
        let mut resources = page.resources();
        resources.x_objects().pair(PICTURE, picture_id);
        resources.fonts().pair(font_name, font_id);
        resources.finish();
        page.finish();
        pdf.stream(content_id, &content);

        let mut picture = pdf.image_xobject(picture_id, &bytes);
        picture.width(i32::try_from(drawn.width()).expect("a page of ordinary size"));
        picture.height(i32::try_from(drawn.height()).expect("a page of ordinary size"));
        picture.bits_per_component(8);
        match space {
            Space::Grey => {
                picture.color_space().device_gray();
            }
            Space::Colour => {
                picture.color_space().device_rgb();
            }
            Space::InkPlates => {
                picture.color_space().device_cmyk();
            }
        }
        if let Some(filter) = filter {
            picture.filter(filter);
        }
        picture.finish();
    }
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));
    pdf.finish()
}

/// A `Document` carrying `bytes` inline.
///
/// `pub(crate)`: `crate::identity_field_confidence` submits the same inline document, so the
/// shape of one lives here once.
pub(crate) fn pdf_document(bytes: &[u8]) -> Value {
    json!({ "Bytes": aws_smithy_types::base64::encode(bytes) })
}

/// The page every row draws: the lines rendered in the public-domain 8x8 face the recogniser
/// holds templates for, so what a row asserts is the READ and not the face.
fn drawn_page(lines: &[&str]) -> GrayImage {
    render(lines, Paper::plain())
}

/// The words `lines` set, in reading order.
fn drawn_words(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .map(ToString::to_string)
        .collect()
}

/// Read a document through `operation` and hand back its answer.
async fn read(router: &MultiServiceRouter, operation: &str, bytes: &[u8]) -> (u16, Value) {
    let request = match operation {
        "AnalyzeDocument" => {
            json!({ "Document": pdf_document(bytes), "FeatureTypes": ["TABLES"] })
        }
        _ => json!({ "Document": pdf_document(bytes) }),
    };
    call(router, operation, &request).await
}

#[tokio::test]
async fn a_page_that_draws_its_characters_is_read_off_the_pixels_it_drew() {
    let router = harness();

    // (case, how the picture states its pixels, the lines the page draws)
    let rows: &[(&str, Pixels, &[&str])] = &[
        (
            "samples with no filter at all",
            Pixels::BareSamples,
            &["SIMPARITY LEDGER"],
        ),
        (
            "samples behind the deflate filter",
            Pixels::DeflatedSamples,
            &["RECEIPT 3307"],
        ),
        (
            "colour samples behind the deflate filter",
            Pixels::DeflatedColour,
            &["TOTAL 42.00"],
        ),
        (
            "the ink of four plates behind the deflate filter",
            Pixels::DeflatedInkPlates,
            &["ACCOUNT 48213"],
        ),
        (
            "the JPEG codec",
            Pixels::Jpeg,
            &["INVOICE 7781", "DUE 2026"],
        ),
    ];

    for (case, pixels, lines) in rows {
        let document = drawn_document(&[&drawn_page(lines)], *pixels, &[]);
        for operation in ["DetectDocumentText", "AnalyzeDocument"] {
            let case = format!("{case} on {operation}");
            let (status, body) = read(&router, operation, &document).await;
            assert_eq!(
                status, 200,
                "case {case}: a page drawn as a picture must be read, got {status} with {body}"
            );
            assert_eq!(
                body.get("DocumentMetadata")
                    .and_then(|metadata| metadata.get("Pages"))
                    .and_then(Value::as_i64),
                Some(1),
                "case {case}: the document holds one page, got {body}"
            );
            let blocks = blocks_of(&body);
            assert_eq!(
                texts_of(&blocks, "WORD"),
                drawn_words(lines),
                "case {case}: the WORD blocks must spell the words the page drew"
            );
            assert_eq!(
                texts_of(&blocks, "LINE").len(),
                lines.len(),
                "case {case}: the page's lines of ink are its LINE blocks, got {:?}",
                texts_of(&blocks, "LINE")
            );
            // The characters were RECOGNISED off pixels, so every block that reports a
            // confidence reports the score its own ink was measured with, inside `Percent`'s
            // range — never a page template's.
            for block in &blocks {
                let Some(confidence) = block.get("Confidence").and_then(Value::as_f64) else {
                    continue;
                };
                assert!(
                    confidence > 0.0 && confidence <= 100.0,
                    "case {case}: a recognised block reports the confidence it was \
                     recognised with, got {confidence} on {block}"
                );
            }
        }
    }
}

/// A page that STATES its characters carries them itself, so the document's own text is the
/// page's text whatever it also draws: the characters a PDF states are read exactly as
/// written, and nothing is recognised in their place.
#[tokio::test]
async fn a_page_that_states_its_characters_is_read_from_the_text_it_states() {
    let router = harness();
    let stated = ["ACCOUNT 48213"];
    let document = drawn_document(&[&drawn_page(&["SIMPARITY LEDGER"])], Pixels::Jpeg, &stated);

    let (status, body) = read(&router, "DetectDocumentText", &document).await;
    assert_eq!(
        status, 200,
        "a page that states text must be read, got {status} with {body}"
    );
    let blocks = blocks_of(&body);
    assert_eq!(
        texts_of(&blocks, "WORD"),
        drawn_words(&stated),
        "the words of a page that states text are the words it states"
    );
    for block in &blocks {
        let Some(confidence) = block.get("Confidence").and_then(Value::as_f64) else {
            continue;
        };
        assert_eq!(
            confidence,
            f64::from(state::pdf::STATED_TEXT_CONFIDENCE),
            "a block of stated characters reports the confidence of text read exactly as \
             written, got {confidence} on {block}"
        );
    }
}

/// A page whose only picture is in a codec nothing here decodes establishes no pixels, so it
/// is a page with NO words — counted as a page of the document all the same, and never
/// answered with words nothing read.
#[tokio::test]
async fn a_page_whose_picture_cannot_be_decoded_is_a_page_with_no_words() {
    let router = harness();
    let document = drawn_document(&[&drawn_page(&["SIMPARITY LEDGER"])], Pixels::Undecoded, &[]);

    let (status, body) = read(&router, "DetectDocumentText", &document).await;
    assert_eq!(
        status, 200,
        "a page that draws a picture is a page, got {status} with {body}"
    );
    assert_eq!(
        body.get("DocumentMetadata")
            .and_then(|metadata| metadata.get("Pages"))
            .and_then(Value::as_i64),
        Some(1),
        "the page is counted as a page of the document, got {body}"
    );
    let blocks = blocks_of(&body);
    assert!(
        of_type(&blocks, "WORD").is_empty() && of_type(&blocks, "LINE").is_empty(),
        "a page nothing could be read off must report no words, got {body}"
    );
}

/// A document of SEVERAL drawn pages is read page by page: each page's own picture is where
/// its own words come from, and a synchronous operation — whose documented ceiling is one
/// page — refuses the document with the one sentence Amazon Textract states for a document it
/// does not process.
#[tokio::test]
async fn a_document_of_several_drawn_pages_is_read_page_by_page() {
    let first = drawn_page(&["SIMPARITY LEDGER"]);
    let second = drawn_page(&["RECEIPT 3307"]);
    let document = drawn_document(&[&first, &second], Pixels::DeflatedSamples, &[]);

    // The read itself, through the one decode every read path of this service reaches: both
    // pages are read, each off its own picture.
    let reference = state::reference_for_document(
        &service_com_amazonaws_textract_textract::ops::types::Document {
            bytes: Some(document.clone()),
            s3_object: None,
        },
    )
    .expect("inline bytes are a document source");
    let content = state::read_content(&reference, Some(&document), state::Reads::EveryPage)
        .expect("the document is read");
    assert_eq!(
        content.pages,
        vec!["SIMPARITY LEDGER".to_string(), "RECEIPT 3307".to_string()],
        "each page's words come from the picture that page draws, got {:?}",
        content.pages
    );

    // And a synchronous operation reads ONE page, so this document is refused there.
    let router = harness();
    for operation in ["DetectDocumentText", "AnalyzeDocument"] {
        let (status, body) = read(&router, operation, &document).await;
        assert_eq!(
            status, 400,
            "case {operation}: a document of several pages is not a synchronous read, got \
             {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "UnsupportedDocumentException",
            "case {operation}: expected UnsupportedDocumentException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
            "case {operation}: expected the one sentence that refusal is stated with, got {body}"
        );
    }
}

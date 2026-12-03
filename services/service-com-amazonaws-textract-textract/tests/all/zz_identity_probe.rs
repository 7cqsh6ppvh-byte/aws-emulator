// SPDX-License-Identifier: CC0-1.0

//! One identity card, set in the TYPEFACES an identity document is really set in, read for
//! its normalized fields.
//!
//! `AnalyzeID` reads the fields of a card off the card's own text, so the rule under test —
//! over a table of pages rather than one recorded page — is that the normalized field a
//! labelled line is read as follows the LABEL, not the face that drew it: the same card set
//! in a pixel face of a scanned document and in a proportional outline face answers with the
//! same fields carrying the same values.
//!
//! The rows differ along what the rule generalises over: the family (a bitmap pixel face, a
//! proportional outline face), the raster or pixel size it is cut at, and whether the card
//! spells its labels out or prints the abbreviations a licence prints.
//!
//! The file's name is an artefact of the tooling this suite was added with, which could
//! create and rewrite a file but neither rename nor delete one; what it holds is the
//! typeface-independence above.

use embedded_graphics::mono_font::{ascii, MonoFont};
use serde_json::{json, Value};

use crate::document_extraction::{call, harness};
use crate::raster_documents::raster_document;
use crate::typefaces::{dark_on_light, outline_page, pixel_page};

/// A card that spells its labels out, and the fields it shows.
const SPELLED_OUT: &[&str] = &[
    "IDENTIFICATION CARD",
    "DOCUMENT NUMBER: X1234567",
    "FIRST NAME: JANE",
    "LAST NAME: DOE",
    "DATE OF BIRTH: 03/17/1986",
];

/// The same card, with the labels a licence of the United States prints instead.
const ABBREVIATED: &[&str] = &[
    "DRIVER LICENSE",
    "DL X1234567",
    "FN JANE",
    "LN DOE",
    "DOB 03/17/1986",
];

/// The fields both cards above show, in the order the normalized catalog reports them.
const SHOWN: &[(&str, &str)] = &[
    ("FIRST_NAME", "JANE"),
    ("LAST_NAME", "DOE"),
    ("DOCUMENT_NUMBER", "X1234567"),
    ("DATE_OF_BIRTH", "03/17/1986"),
];

/// The fields of the answer's first identity document that carry a value.
fn shown_fields(body: &Value) -> Vec<(String, String)> {
    body.get("IdentityDocuments")
        .and_then(Value::as_array)
        .and_then(|documents| documents.first())
        .and_then(|document| document.get("IdentityDocumentFields"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|field| {
            let kind = field
                .get("Type")
                .and_then(|kind| kind.get("Text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let value = field
                .get("ValueDetection")
                .and_then(|value| value.get("Text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            (!value.is_empty()).then_some((kind, value))
        })
        .collect()
}

/// What every row of the table asserts: the card's own fields, read off the page the row
/// drew.
async fn assert_card_reads(case: &str, page: &image::GrayImage) {
    let router = harness();
    let (status, body) = call(
        &router,
        "AnalyzeID",
        &json!({ "DocumentPages": [raster_document(page, image::ImageFormat::Png)] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the card must be analyzed, got {body}"
    );
    let read = shown_fields(&body);
    let wanted: Vec<(String, String)> = SHOWN
        .iter()
        .map(|(kind, value)| ((*kind).to_string(), (*value).to_string()))
        .collect();
    assert_eq!(
        read, wanted,
        "case {case:?}: expected the card to show {wanted:?}, got {read:?}"
    );
}

/// RULE: a card set in a PIXEL face — what a scanned or screen-rendered card carries — is
/// read for the same fields, at every raster those faces are cut at.
#[tokio::test]
async fn a_card_set_in_a_pixel_face_reads_its_fields() {
    // (case, the face, the card)
    let rows: &[(&str, &MonoFont<'static>, &[&str])] = &[
        ("6x10, spelled out", &ascii::FONT_6X10, SPELLED_OUT),
        ("9x15, spelled out", &ascii::FONT_9X15, SPELLED_OUT),
        ("9x15, abbreviated", &ascii::FONT_9X15, ABBREVIATED),
        ("10x20, abbreviated", &ascii::FONT_10X20, ABBREVIATED),
    ];
    for (case, face, card) in rows {
        assert_card_reads(case, &pixel_page(card, face, dark_on_light())).await;
    }
}

/// RULE: the same card set in a PROPORTIONAL OUTLINE face, where every letter takes the
/// width of its own ink, is read for the same fields.
#[tokio::test]
async fn a_card_set_in_an_outline_face_reads_its_fields() {
    // (case, the size the outline is rasterised at, the card)
    let rows: &[(&str, f32, &[&str])] = &[
        ("20 pixels, spelled out", 20.0, SPELLED_OUT),
        ("24 pixels, abbreviated", 24.0, ABBREVIATED),
    ];
    for (case, size, card) in rows {
        let page = outline_page(card, ttf_noto_sans::REGULAR, *size, dark_on_light());
        assert_card_reads(case, &page).await;
    }
}

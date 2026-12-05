// SPDX-License-Identifier: CC0-1.0

//! The CONFIDENCE an `AnalyzeID` value detection states, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: Textract.AnalyzeID`).
//!
//! THE RULE UNDER TEST: `AnalyzeIDDetections$Confidence` is "[t]he confidence score of the
//! detected text", targeting `Percent` — a float whose `@range` is `min 0, max 100`
//! (`smithy_query(query="shape", shape="AnalyzeIDDetections,Percent",
//! model_path="services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json")`).
//! So the value detection of EVERY field of EVERY identity document states a score inside
//! that range: the score the field's own characters were read with, and the range's FLOOR
//! for a field whose text was not read at all — never an absent member. The `Type` half of
//! a field names a normalized field the document did not have to spell, so it states no
//! score.
//!
//! The table spans what the rule generalises over: how many fields a page labels (none, one,
//! several), what their values carry (letters, figures, a date), how many pages the request
//! submits, and which form the page arrives in (a raster the characters are read off, and a
//! PDF whose text is drawn on it).

use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::state;

use crate::document_extraction::{call, harness, text_document};
use crate::pdf_drawn_pages::pdf_document as inline_document;
use crate::pdf_documents::pdf_document as pdf_bytes;

/// The modelled bounds of `Percent`: `@range {min: 0, max: 100}`.
const PERCENT_RANGE: std::ops::RangeInclusive<f64> = 0.0..=100.0;

/// One page of a request, as `DocumentPages` carries it.
#[derive(Clone, Copy, Debug)]
enum PageForm {
    /// The characters are drawn as PIXELS and read back off them.
    Raster,
    /// The characters are drawn on a PDF page and read out of its content stream.
    Pdf,
}

/// The request page for `text` in `form`.
fn page_of(form: PageForm, text: &str) -> Value {
    match form {
        PageForm::Raster => text_document(text),
        PageForm::Pdf => {
            let lines: Vec<&str> = text.lines().collect();
            inline_document(&pdf_bytes(&[&lines[..]]))
        }
    }
}

/// Every `(Type, ValueDetection)` pair of one identity document, in the order it reports
/// them.
fn fields_of(document: &Value) -> Vec<(Value, Value)> {
    document
        .get("IdentityDocumentFields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|field| {
            (
                field.get("Type").cloned().unwrap_or(Value::Null),
                field.get("ValueDetection").cloned().unwrap_or(Value::Null),
            )
        })
        .collect()
}

/// The whole rule, asserted over every field of every identity document of one answer.
fn assert_every_detection_is_scored(case: &str, body: &Value) {
    let documents = body
        .get("IdentityDocuments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        !documents.is_empty(),
        "case {case:?}: a read page is an identity document, got {body}"
    );
    for (index, document) in documents.iter().enumerate() {
        let fields = fields_of(document);
        assert_eq!(
            fields.len(),
            state::identity::NORMALIZED_IDENTITY_FIELDS.len(),
            "case {case:?}: document {index} must report the whole normalized catalog, got \
             {document}"
        );
        for (kind, value) in &fields {
            let name = kind
                .get("Text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert!(
                kind.get("Confidence").is_none(),
                "case {case:?}: field {name:?} names a normalized type that was not read off \
                 the page, so it states no score, got {kind}"
            );
            let Some(confidence) = value.get("Confidence").and_then(Value::as_f64) else {
                panic!(
                    "case {case:?}: field {name:?} must state the confidence of its detected \
                     text, got {value}"
                );
            };
            assert!(
                PERCENT_RANGE.contains(&confidence),
                "case {case:?}: field {name:?} must state a score inside Percent's \
                 {PERCENT_RANGE:?}, got {confidence}"
            );
            let text = value.get("Text").and_then(Value::as_str).unwrap_or_default();
            if text.is_empty() {
                assert_eq!(
                    confidence,
                    f64::from(state::identity::NO_DETECTION_CONFIDENCE),
                    "case {case:?}: field {name:?} read no text, so it states the floor of \
                     Percent's range, got {confidence}"
                );
            } else {
                assert!(
                    confidence > f64::from(state::identity::NO_DETECTION_CONFIDENCE),
                    "case {case:?}: field {name:?} read {text:?}, so it states the score those \
                     characters were read with, got {confidence}"
                );
            }
        }
    }
}

/// RULE: every value detection of every identity document states a `Confidence` inside
/// `Percent`'s modelled range, whatever the page said — the score the field's characters were
/// read with, and the floor of the range for a field that read nothing.
#[tokio::test]
async fn every_identity_field_value_states_its_confidence() {
    let router = harness();

    // (case, the pages submitted, the form each page arrives in)
    let rows: &[(&str, &[&str], PageForm)] = &[
        (
            // The whole catalog unread: every value detection still states the floor.
            "a page that labels nothing",
            &["SPECIMEN"],
            PageForm::Raster,
        ),
        (
            "one labelled field of letters",
            &["LAST NAME: DOE"],
            PageForm::Raster,
        ),
        (
            "one labelled field of figures",
            &["DOCUMENT NUMBER: X1234567"],
            PageForm::Raster,
        ),
        (
            "several labelled fields, one of them a date",
            &["FIRST NAME: JANE\nLAST NAME: DOE\nDATE OF BIRTH: 03/17/1986"],
            PageForm::Raster,
        ),
        (
            // Two identity documents in one answer, as a multi-page request asks for.
            "two pages, each labelling its own fields",
            &["FIRST NAME: ROSA\nDL A7788", "COUNTY: KING"],
            PageForm::Raster,
        ),
        (
            // The same rule on the other read path: text drawn on a PDF page.
            "a labelled PDF page",
            &["DOCUMENT NUMBER: X1234567"],
            PageForm::Pdf,
        ),
        (
            "a PDF page that labels nothing",
            &["SPECIMEN"],
            PageForm::Pdf,
        ),
    ];

    for (case, pages, form) in rows {
        let documents: Vec<Value> = pages.iter().map(|text| page_of(*form, text)).collect();
        let (status, body) = call(&router, "AnalyzeID", &json!({ "DocumentPages": documents })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the pages must be analyzed, got {status} {body}"
        );
        assert_eq!(
            body.get("IdentityDocuments")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(pages.len()),
            "case {case:?}: one submitted page is one identity document, got {body}"
        );
        assert_every_detection_is_scored(case, &body);
    }
}

/// RULE: the score a field states is the score of ITS OWN characters, so two fields read off
/// the same page need not state the same number, and a field that read nothing states the
/// floor while a field beside it that read text states more than the floor.
#[tokio::test]
async fn an_unread_field_states_the_floor_beside_a_read_one() {
    let router = harness();

    let (status, body) = call(
        &router,
        "AnalyzeID",
        &json!({
            "DocumentPages": [text_document("FIRST NAME: JANE\nCOUNTY: KING")]
        }),
    )
    .await;
    assert_eq!(status, 200, "the page must be analyzed, got {status} {body}");
    assert_every_detection_is_scored("a page labelling two of the catalog's fields", &body);

    let documents = body
        .get("IdentityDocuments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let fields = fields_of(&documents[0]);
    let scored: Vec<(String, f64)> = fields
        .iter()
        .map(|(kind, value)| {
            (
                kind.get("Text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                value
                    .get("Confidence")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::NAN),
            )
        })
        .collect();
    for read in ["FIRST_NAME", "COUNTY"] {
        let score = scored
            .iter()
            .find(|(name, _)| name == read)
            .map(|(_, score)| *score)
            .unwrap_or_else(|| panic!("the catalog reports {read:?}, got {body}"));
        assert!(
            score > f64::from(state::identity::NO_DETECTION_CONFIDENCE)
                && PERCENT_RANGE.contains(&score),
            "case {read:?}: a field the page labelled states the score its characters were \
             read with, got {score}"
        );
    }
    // Every other field of the catalog read nothing off this page, so each states the floor.
    for (name, score) in &scored {
        if name == "FIRST_NAME" || name == "COUNTY" {
            continue;
        }
        assert_eq!(
            *score,
            f64::from(state::identity::NO_DETECTION_CONFIDENCE),
            "case {name:?}: a field this page shows nothing for states the floor of Percent's \
             range, got {score}"
        );
    }
}

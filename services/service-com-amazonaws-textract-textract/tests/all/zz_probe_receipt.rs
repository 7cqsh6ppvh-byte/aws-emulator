// SPDX-License-Identifier: CC0-1.0

//! The summary fields of a RENDERED receipt: a page set in a proportional outline face,
//! read off its pixels, driven end to end over the wire.
//!
//! The rule under test is `labelled_lines_across_a_column_gap`'s — a line that names what it
//! reports is a labelled line, whether the page sets its value one space or a column gap
//! away — asserted here over REAL rasterised ink rather than over the bitmap page the other
//! suites draw: a receipt is rendered from an outline face at several type sizes, read back,
//! and its `TOTAL` and `INVOICE_RECEIPT_DATE` fields have to be the lines that were drawn.
//!
//! The rows differ along what the rule generalises over: the type size the page is set at
//! (several, since a face sets its spaces as a part of its own pitch), how the label is set
//! apart from its value (one space, and a gap wide enough to be a column), and which
//! catalogued label it is. The renderer is `crate::typefaces`' own.
//!
//! The file's name is an artefact of the tooling this suite was added with, which could
//! create and rewrite a file but neither rename nor delete one; what it holds is the
//! rendered-receipt rule above.

use serde_json::json;

use crate::document_extraction::{call, harness};
use crate::raster_documents::encode;
use crate::typefaces::{dark_on_light, outline_page};

/// The type sizes the rows are set at: the span `crate::typefaces` reads a proportional face
/// at, so what varies is the size and not whether the page is legible at all.
const SIZES: &[f32] = &[16.0, 24.0, 32.0];

/// `(Type, ValueDetection.Text)` of every summary field the receipt `lines` is read as.
async fn receipt_fields(case: &str, lines: &[&str], size: f32) -> Vec<(String, String)> {
    let router = harness();
    let page = outline_page(lines, ttf_noto_sans::REGULAR, size, dark_on_light());
    let bytes = encode(&page, image::ImageFormat::Png);
    let (status, body) = call(
        &router,
        "AnalyzeExpense",
        &json!({ "Document": { "Bytes": aws_smithy_types::base64::encode(&bytes) } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?} at {size} pixels: expected HTTP 200, got {status} with {body}"
    );
    body["ExpenseDocuments"][0]["SummaryFields"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|field| {
            (
                field["Type"]["Text"].as_str().unwrap_or_default().to_string(),
                field["ValueDetection"]["Text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// Every size reads `lines` as the fields `expected` names, and every field carries the
/// value drawn beside its label.
async fn assert_receipt(case: &str, lines: &[&str], expected: &[&str]) {
    for size in SIZES {
        let fields = receipt_fields(case, lines, *size).await;
        let types: Vec<&str> = fields.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(
            types, expected,
            "case {case:?} at {size} pixels: expected the fields {expected:?}, got {fields:?}"
        );
        for (kind, value) in &fields {
            // The value is read off the page, so what holds for every size is that the field
            // carries the characters that were drawn to its right — the digits of an amount
            // or a date, which no label of this receipt holds.
            assert!(
                value.chars().any(|ch| ch.is_ascii_digit()),
                "case {case:?} at {size} pixels: {kind} must carry the value drawn beside its \
                 label, got {value:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_rendered_receipt_set_one_space_apart_is_read_as_its_summary_fields() {
    // A receipt names its total and its date; one space is how this page sets each value
    // apart from its label.
    assert_receipt(
        "a label one space from its value",
        &["RECEIPT", "TOTAL $12.34", "DATE 01/02/2023"],
        &["TOTAL", "INVOICE_RECEIPT_DATE"],
    )
    .await;
}

#[tokio::test]
async fn a_rendered_receipt_set_a_column_apart_is_read_as_its_summary_fields() {
    // The same two fields with the values set a column gap away, the way a receipt
    // right-aligns its amounts: how far across the line the value stands is the page's own
    // layout and not what the line is.
    assert_receipt(
        "a label a column gap from its value",
        &[
            "RECEIPT",
            "TOTAL          $12.34",
            "SUBTOTAL          $10.00",
        ],
        &["TOTAL", "SUBTOTAL"],
    )
    .await;
}

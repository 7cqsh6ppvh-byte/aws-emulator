// SPDX-License-Identifier: CC0-1.0

//! A LABEL set a column gap apart from the value it labels, driven end to end over the wire.
//!
//! RULE under test: what makes a line labelled is that it NAMES what it reports; how wide a
//! gap the page leaves after that name is how the page sets the line out, not what the line
//! is. So a line whose label stands a COLUMN gap away from its value — the way a receipt
//! right-aligns its amounts — is read as the labelled line it is, by every path that reads
//! one: `AnalyzeExpense` reports it as a `SummaryField` under the normalized `Type` its
//! label names, and `AnalyzeDocument`'s `FORMS` reports the same two halves as a KEY and a
//! VALUE. A line whose first cell names NO label is a data row, so a run of those stays the
//! table it is and reports no summary field.
//!
//! The rows differ along what the rule generalises over: how the label is set apart (one
//! space, a column gap, a colon, a colon and a column gap), which catalogued label it is
//! (`state::summary_field_type`'s own entries — a total, a date, a tax, a vendor), how many
//! such lines stand together (one, two, four — a run that the two-column table rule would
//! otherwise swallow), and the contrast: a two-column table of data rows, which reports no
//! summary field at all.

use serde_json::json;
use service_com_amazonaws_textract_textract::state;

use crate::document_extraction::{
    block_text, blocks_of, call, child_ids, find, harness, of_type, text_document,
};

/// `(Type, LabelDetection.Text, ValueDetection.Text)` of every summary field of the first
/// expense document, in reported order.
async fn summary_fields(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    text: &str,
) -> Vec<(String, String, String)> {
    let (status, body) = call(
        router,
        "AnalyzeExpense",
        &json!({ "Document": text_document(text) }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body["ExpenseDocuments"][0]["SummaryFields"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|field| {
            (
                field["Type"]["Text"].as_str().unwrap_or_default().to_string(),
                field["LabelDetection"]["Text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                field["ValueDetection"]["Text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_label_a_column_gap_from_its_value_is_still_a_labelled_line() {
    let router = harness();

    // (case, the document's text, the summary fields it must report). A `\t` is drawn as the
    // wide gap that makes its neighbours two COLUMNS rather than two words
    // (`document_extraction::drawn_lines`), so each row below really is read off a page that
    // sets its label and its value a column apart.
    type Row = (&'static str, &'static str, Vec<(&'static str, &'static str, &'static str)>);
    let rows: Vec<Row> = vec![
        (
            "one space, the control",
            "Total 12.34\nDate 2026-10-21",
            vec![
                ("TOTAL", "Total", "12.34"),
                ("INVOICE_RECEIPT_DATE", "Date", "2026-10-21"),
            ],
        ),
        (
            "a column gap, two lines together",
            "Total\t12.34\nDate\t2026-10-21",
            vec![
                ("TOTAL", "Total", "12.34"),
                ("INVOICE_RECEIPT_DATE", "Date", "2026-10-21"),
            ],
        ),
        (
            "a column gap, one line alone",
            "Total\t12.34",
            vec![("TOTAL", "Total", "12.34")],
        ),
        (
            // Four labelled lines in a row: a run the two-column table rule would otherwise
            // read as a table of four rows.
            "a column gap, four lines together",
            "Vendor\tAcme Supplies\nSales Tax\t2.50\nSub Total\t40.00\nTotal\t42.50",
            vec![
                ("VENDOR_NAME", "Vendor", "Acme Supplies"),
                ("TAX", "Sales Tax", "2.50"),
                ("SUBTOTAL", "Sub Total", "40.00"),
                ("TOTAL", "Total", "42.50"),
            ],
        ),
        (
            "a colon and a column gap",
            "Total:\t12.34\nServer:\tAlex",
            vec![
                // The label is the text before the colon the page punctuates it with.
                ("TOTAL", "Total", "12.34"),
                // A label the catalogue holds nothing for is still a label: the colon says
                // so, and the field it reports is `OTHER`.
                ("OTHER", "Server", "Alex"),
            ],
        ),
        (
            // The contrast: no first cell names a label, so the run is the table it is.
            "a table of data rows",
            "Widget Mk2\t10.00\nGizmo Mk1\t3.50",
            vec![],
        ),
        (
            // A table of data rows BESIDE labelled lines: each line is read on its own.
            "a table and labelled lines together",
            "Widget Mk2\t10.00\nGizmo Mk1\t3.50\nTotal\t13.50",
            vec![("TOTAL", "Total", "13.50")],
        ),
    ];

    for (case, text, expected) in rows {
        let reported = summary_fields(&router, case, text).await;
        let expected: Vec<(String, String, String)> = expected
            .iter()
            .map(|(kind, label, value)| {
                ((*kind).to_string(), (*label).to_string(), (*value).to_string())
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the summary fields {expected:?}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn every_catalogued_label_is_read_across_a_column_gap() {
    let router = harness();

    // The catalogue is the service's own (`state::summary_field_type`), so the rule is
    // asserted over entries this issue never cited as well: each label is set a column gap
    // from its value, two lines at a time, so the table rule would otherwise swallow both.
    let labels = [
        ("Amount Due", "AMOUNT_DUE"),
        ("Delivery Date", "DELIVERY_DATE"),
        ("Discount", "DISCOUNT"),
        ("Due Date", "DUE_DATE"),
        ("Gratuity", "GRATUITY"),
        ("Invoice Number", "INVOICE_RECEIPT_ID"),
        ("Merchant", "VENDOR_NAME"),
        ("Order Date", "ORDER_DATE"),
        ("Service Charge", "SERVICE_CHARGE"),
        ("Store", "VENDOR_NAME"),
    ];

    for pair in labels.chunks(2) {
        let text = pair
            .iter()
            .map(|(label, _)| format!("{label}\t7.00"))
            .collect::<Vec<String>>()
            .join("\n");
        let case = format!("{:?} across a column gap", pair);
        let reported = summary_fields(&router, &case, &text).await;
        let expected: Vec<(String, String, String)> = pair
            .iter()
            .map(|(label, kind)| {
                // The catalogue's own answer for the label, so the row cannot disagree with
                // the service's vocabulary.
                assert_eq!(
                    state::summary_field_type(label),
                    *kind,
                    "case {case:?}: the catalogue must type {label:?} as {kind}"
                );
                ((*kind).to_string(), (*label).to_string(), "7.00".to_string())
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the summary fields {expected:?}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn the_forms_path_reads_the_same_labelled_lines() {
    let router = harness();

    // The split is read by ONE reader, so the `FORMS` KEY/VALUE pairs are the same labelled
    // lines the summary fields are: a label a column gap from its value is a KEY, and a data
    // row is not.
    let text = "Total\t12.34\nDate\t2026-10-21\nWidget Mk2\t10.00\nGizmo Mk1\t3.50";
    let (status, body) = call(
        &router,
        "AnalyzeDocument",
        &json!({ "Document": text_document(text), "FeatureTypes": ["FORMS"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"FORMS\": expected HTTP 200, got {status} with {body}"
    );
    let blocks = blocks_of(&body);
    let key_texts: Vec<String> = of_type(&blocks, "KEY_VALUE_SET")
        .into_iter()
        .filter(|block| {
            block["EntityTypes"]
                .as_array()
                .is_some_and(|types| types.iter().any(|kind| kind.as_str() == Some("KEY")))
        })
        .map(|key| {
            // A KEY's text is its words', which the block graph relates to it.
            child_ids(key)
                .iter()
                .map(|id| find(&blocks, id).map(block_text).unwrap_or_default().to_string())
                .collect::<Vec<String>>()
                .join(" ")
        })
        .collect();
    assert_eq!(
        key_texts,
        vec!["Total".to_string(), "Date".to_string()],
        "case \"FORMS\": expected the labelled lines to be the KEYs, got {key_texts:?}"
    );
}

/// The reads above report what the page holds and nothing else: a document answers the same
/// fields twice over, because they are derived from the stored text.
#[tokio::test]
async fn the_same_document_reports_the_same_fields_twice() {
    let router = harness();
    let text = "Total\t12.34\nDate\t2026-10-21";
    let first: Vec<(String, String, String)> = summary_fields(&router, "first read", text).await;
    let second: Vec<(String, String, String)> = summary_fields(&router, "second read", text).await;
    assert_eq!(
        first, second,
        "a repeated read must report the same summary fields, got {first:?} then {second:?}"
    );
    assert!(
        !first.is_empty(),
        "the document must report its labelled lines, got {first:?}"
    );
}

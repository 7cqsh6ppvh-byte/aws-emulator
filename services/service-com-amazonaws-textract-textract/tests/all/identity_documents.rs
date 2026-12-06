// SPDX-License-Identifier: CC0-1.0

//! `AnalyzeID`, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.AnalyzeID`).
//!
//! THE RULE UNDER TEST: `AnalyzeID` "[a]nalyzes identity documents for relevant information.
//! This information is extracted and returned as IdentityDocumentFields, which records both
//! the normalized field and value of the extracted text. Unlike other Amazon Textract
//! operations, AnalyzeID doesn't return any Geometry data." So, for every page of
//! `DocumentPages`:
//!
//! * each labelled line of the text really read off the page is reported as one
//!   `IdentityDocumentField`, under the NORMALIZED field its label names, carrying that
//!   line's value as `ValueDetection.Text` — and a line whose label names no normalized
//!   field is reported as no field at all, since nothing outside the catalog is invented;
//! * a date field's value also carries the date it states as a `NormalizedValue` of
//!   `ValueType` `DATE`, and a value stating no date carries none;
//! * every field's `ValueDetection` states the `Confidence` its text was read with, and the
//!   floor of `Percent`'s range where the page shows nothing for that field (the score
//!   itself is `crate::identity_field_confidence`'s own rule);
//! * `DocumentIndex` is the page's place in `DocumentPages`, counting from 1, and
//!   `DocumentMetadata.Pages` is how many pages were submitted;
//! * `Blocks` is "[i]ndividual word recognition, as returned by document detection" — the
//!   very blocks `DetectDocumentText` reports for the same page;
//! * a page whose text cannot be read is REFUSED with the modelled error for why, and a
//!   document holding a page larger than the published page extent
//!   (`state::pdf::MAX_PAGE_SIDE_POINTS`) is a document this service does not process.
//!
//! The tables span what the rule generalises over: how a label is spelled, which normalized
//! field it names, what the value carries (a name, a number, a date in several forms, text
//! stating no date), how many pages are submitted, and every reason a page cannot be read.

use serde_json::{json, Value};
use service_com_amazonaws_textract_textract::state;

use crate::document_extraction::{
    block_type, blocks_of, call, error_code, error_message, harness, text_document,
};
use crate::pdf_documents::pdf_document_with_page_box;

/// The sentence Amazon Textract states `UnsupportedDocumentException` with: fixed text, with
/// no part of it taken from the request.
const UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE: &str = "Request has unsupported document format";

/// The `IdentityDocuments` of an answer.
fn identity_documents(body: &Value) -> Vec<Value> {
    body.get("IdentityDocuments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `(Type.Text, ValueDetection.Text, ValueDetection.NormalizedValue.Value)` of every field
/// of one identity document, in the order it reports them.
fn fields_of(document: &Value) -> Vec<(String, String, Option<String>)> {
    document
        .get("IdentityDocumentFields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|field| {
            (
                text_at(field, &["Type", "Text"]),
                text_at(field, &["ValueDetection", "Text"]),
                field
                    .get("ValueDetection")
                    .and_then(|value| value.get("NormalizedValue"))
                    .and_then(|normalized| normalized.get("Value"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
            )
        })
        .collect()
}

/// The fields of one identity document that carry a value, as
/// `(Type.Text, ValueDetection.Text, ValueDetection.NormalizedValue.Value)`.
fn shown_fields_of(document: &Value) -> Vec<(String, String, Option<String>)> {
    fields_of(document)
        .into_iter()
        .filter(|(_, value, _)| !value.is_empty())
        .collect()
}

/// Every invariant the WHOLE catalog of an identity document holds, whatever the page said:
/// each normalized field is reported exactly once, in the catalog's own order, and every
/// field's value detection states the confidence its text was read with — the floor of the
/// modelled range for a field the page shows nothing for.
fn assert_whole_catalog(case: &str, document: &Value) {
    let read = fields_of(document);
    let reported: Vec<String> = read.iter().map(|(kind, _, _)| kind.clone()).collect();
    let catalog: Vec<String> = state::identity::NORMALIZED_IDENTITY_FIELDS
        .iter()
        .map(|kind| (*kind).to_string())
        .collect();
    assert_eq!(
        reported, catalog,
        "case {case:?}: every normalized field must be reported once, in order, got \
         {reported:?}"
    );
    let fields = document
        .get("IdentityDocumentFields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for field in &fields {
        let value = field
            .get("ValueDetection")
            .unwrap_or_else(|| panic!("case {case:?}: a field carries its value, got {field}"));
        let detected = !text_at(field, &["ValueDetection", "Text"]).is_empty();
        let confidence = value.get("Confidence").and_then(Value::as_f64);
        let Some(confidence) = confidence else {
            panic!("case {case:?}: every value detection must report its confidence, got {field}");
        };
        assert!(
            (0.0..=100.0).contains(&confidence),
            "case {case:?}: a value detection's confidence must lie inside Percent's 0..=100, \
             got {confidence}"
        );
        if detected {
            assert!(
                confidence > 0.0,
                "case {case:?}: a detected value reports the confidence it was read with, \
                 got {confidence}"
            );
        } else {
            assert_eq!(
                confidence,
                f64::from(state::identity::NO_DETECTION_CONFIDENCE),
                "case {case:?}: a field the page shows nothing for reports the floor of the \
                 confidence range, got {confidence}"
            );
        }
    }
}

fn text_at(owner: &Value, path: &[&str]) -> String {
    let mut cursor = owner;
    for step in path {
        match cursor.get(step) {
            Some(next) => cursor = next,
            None => return String::new(),
        }
    }
    cursor.as_str().unwrap_or_default().to_string()
}

fn pages_of(body: &Value) -> u64 {
    body.get("DocumentMetadata")
        .and_then(|metadata| metadata.get("Pages"))
        .and_then(Value::as_u64)
        .unwrap_or_default()
}

/// One row of the label table: the case, the line drawn on the page, and the field that
/// line is read as — the normalized type, the value, and the date it normalizes to.
type LabelCase = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str, Option<&'static str>)>,
);

/// One row of the page table: the case, the pages submitted, and per page the
/// `(Type, ValueDetection.Text)` pairs that page must show.
type PageCase = (
    &'static str,
    &'static [&'static str],
    &'static [&'static [(&'static str, &'static str)]],
);

/// RULE: the whole normalized catalog is reported for every page, and the value of each
/// field is what the page says for it: a labelled line whose label names that field, read
/// off the page's own text — with the date it states as a `NormalizedValue` where the field
/// is a date field, and with nothing at all where the page shows nothing.
#[tokio::test]
async fn analyze_id_reports_the_normalized_field_each_label_names() {
    let router = harness();

    // (case, the line drawn on the page, the field that line is read as)
    let rows: &[LabelCase] = &[
        (
            "a first name",
            "FIRST NAME: JANE",
            Some(("FIRST_NAME", "JANE", None)),
        ),
        (
            // The same normalized field under another spelling of its label.
            "a given name",
            "GIVEN NAMES: JANE",
            Some(("FIRST_NAME", "JANE", None)),
        ),
        (
            "a last name",
            "LAST NAME: DOE",
            Some(("LAST_NAME", "DOE", None)),
        ),
        (
            "a surname",
            "SURNAME: DOE",
            Some(("LAST_NAME", "DOE", None)),
        ),
        (
            // The abbreviation an identity card prints the field under, with no punctuation
            // and a value of letters: the label NAMES the field, which is what labels it.
            "a card's own abbreviation",
            "LN CARDHOLDER",
            Some(("LAST_NAME", "CARDHOLDER", None)),
        ),
        (
            "a document number",
            "DOCUMENT NUMBER: X1234567",
            Some(("DOCUMENT_NUMBER", "X1234567", None)),
        ),
        (
            "a licence number",
            "LICENSE NUMBER: D0987654",
            Some(("DOCUMENT_NUMBER", "D0987654", None)),
        ),
        (
            // A catalog entry no recorded case cited, read like any other.
            "a county",
            "COUNTY: KING",
            Some(("COUNTY", "KING", None)),
        ),
        (
            "a date of birth, month first",
            "DATE OF BIRTH: 03/17/1986",
            Some(("DATE_OF_BIRTH", "03/17/1986", Some("1986-03-17T00:00:00"))),
        ),
        (
            "an expiry, year first",
            "EXPIRATION DATE: 2031-01-05",
            Some((
                "EXPIRATION_DATE",
                "2031-01-05",
                Some("2031-01-05T00:00:00"),
            )),
        ),
        (
            "a date field stating no date",
            "DATE OF ISSUE: SEE REVERSE",
            Some(("DATE_OF_ISSUE", "SEE REVERSE", None)),
        ),
        (
            // A labelled line outside the catalog: the catalog is still reported, and no
            // field of it carries a value, since the page shows none of them.
            "a label outside the catalog",
            "VENDOR NAME: ACME",
            None,
        ),
        (
            // A page that says nothing at all: the catalog, every value empty.
            "a page that labels nothing",
            "SPECIMEN",
            None,
        ),
    ];

    for (case, line, expected) in rows {
        let (status, body) = call(
            &router,
            "AnalyzeID",
            &json!({ "DocumentPages": [text_document(line)] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an identity page must be analyzed, got {body}"
        );
        let documents = identity_documents(&body);
        assert_eq!(
            documents.len(),
            1,
            "case {case:?}: one submitted page is one identity document, got {body}"
        );
        assert_whole_catalog(case, &documents[0]);
        let read = shown_fields_of(&documents[0]);
        let wanted: Vec<(String, String, Option<String>)> = expected
            .map(|(kind, value, normalized)| {
                vec![(
                    kind.to_string(),
                    value.to_string(),
                    normalized.map(ToString::to_string),
                )]
            })
            .unwrap_or_default();
        assert_eq!(
            read, wanted,
            "case {case:?}: expected the page to show {wanted:?}, got {read:?}"
        );
        assert_eq!(
            body.get("AnalyzeIDModelVersion").and_then(Value::as_str),
            Some(state::identity::ANALYZE_ID_MODEL_VERSION),
            "case {case:?}: the answer must name the model that read the document, got {body}"
        );
        assert_eq!(
            pages_of(&body),
            1,
            "case {case:?}: one submitted page is one page of input, got {body}"
        );
    }
}

/// RULE: `DocumentIndex` is the page's place in `DocumentPages`, counting from 1, and
/// `DocumentMetadata.Pages` is how many pages the request submitted — so a two-page identity
/// document answers with both pages' own fields.
#[tokio::test]
async fn every_submitted_page_answers_in_its_own_place() {
    let router = harness();

    // (case, the pages submitted, per page the fields each must report)
    let rows: &[PageCase] = &[
        (
            "one page",
            &["FIRST NAME: JANE\nLAST NAME: DOE"],
            &[&[("FIRST_NAME", "JANE"), ("LAST_NAME", "DOE")]],
        ),
        (
            "the front and the back of one card",
            &[
                "FIRST NAME: ROSA\nDOCUMENT NUMBER: A7788",
                "ADDRESS: 14 MAIN ST\nCOUNTY: KING",
            ],
            &[
                &[("FIRST_NAME", "ROSA"), ("DOCUMENT_NUMBER", "A7788")],
                &[("ADDRESS", "14 MAIN ST"), ("COUNTY", "KING")],
            ],
        ),
    ];

    for (case, pages, expected) in rows {
        let documents: Vec<Value> = pages.iter().map(|text| text_document(text)).collect();
        let (status, body) = call(
            &router,
            "AnalyzeID",
            &json!({ "DocumentPages": documents }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the pages must be analyzed, got {body}"
        );
        assert_eq!(
            pages_of(&body),
            pages.len() as u64,
            "case {case:?}: every submitted page is a page of input, got {body}"
        );
        let answered = identity_documents(&body);
        assert_eq!(
            answered.len(),
            pages.len(),
            "case {case:?}: one identity document per submitted page, got {body}"
        );
        for (index, (document, wanted)) in answered.iter().zip(expected.iter()).enumerate() {
            assert_eq!(
                document.get("DocumentIndex").and_then(Value::as_u64),
                Some(index as u64 + 1),
                "case {case:?}: page {} must report its own place, got {document}",
                index + 1
            );
            assert_whole_catalog(case, document);
            let read: Vec<(String, String)> = shown_fields_of(document)
                .into_iter()
                .map(|(kind, value, _)| (kind, value))
                .collect();
            let wanted: Vec<(String, String)> = wanted
                .iter()
                .map(|(kind, value)| (kind.to_string(), value.to_string()))
                .collect();
            assert_eq!(
                read, wanted,
                "case {case:?}: page {} must report {wanted:?}, got {read:?}",
                index + 1
            );
        }
    }
}

/// RULE: `IdentityDocument$Blocks` is "[i]ndividual word recognition, as returned by
/// document detection", so the blocks of an identity document are exactly the blocks
/// `DetectDocumentText` reports for that same page — one document is read one way.
#[tokio::test]
async fn an_identity_documents_blocks_are_the_blocks_text_detection_reports() {
    let router = harness();

    for (case, text) in [
        ("one labelled line", "DOCUMENT NUMBER: X1234567"),
        (
            "a card of several lines",
            "IDENTIFICATION CARD\nFIRST NAME: JANE\nLAST NAME: DOE\nDATE OF BIRTH: 03/17/1986",
        ),
        ("a page that labels nothing", "SPECIMEN"),
    ] {
        let page = text_document(text);
        let (status, analyzed) = call(
            &router,
            "AnalyzeID",
            &json!({ "DocumentPages": [page.clone()] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the page must be analyzed, got {analyzed}"
        );
        let (status, detected) =
            call(&router, "DetectDocumentText", &json!({ "Document": page })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the page must be read by text detection too, got {detected}"
        );
        let documents = identity_documents(&analyzed);
        let blocks = documents
            .first()
            .map(blocks_of)
            .unwrap_or_default();
        assert_eq!(
            blocks,
            blocks_of(&detected),
            "case {case:?}: the identity document's blocks must be the blocks text detection \
             reports, got {blocks:?}"
        );
        // Every block carries where on the page it was read — `AnalyzeID` returns no
        // Geometry of its own (its `AnalyzeIDDetections` has no member for one), while the
        // `Blocks` it reports are the text-detection blocks, which do carry theirs…
        for block in &blocks {
            assert!(
                block.get("Geometry").is_some(),
                "case {case:?}: a block of the page carries where it was read, got {block}"
            );
        }
        // …and the page's own blocks are there at all.
        assert!(
            blocks.iter().any(|block| block_type(block) == "PAGE"),
            "case {case:?}: the blocks of a read page include its PAGE, got {blocks:?}"
        );
    }
}

/// RULE: a page whose text cannot be read is refused with the modelled error for WHY, and
/// never answered with an identity document holding nothing.
#[tokio::test]
async fn a_page_that_cannot_be_read_is_refused_with_the_reason() {
    let router = harness();

    let unreadable = json!({
        "Bytes": aws_smithy_types::base64::encode(b"not a document at all")
    });
    let over_the_inline_ceiling = json!({
        "Bytes": aws_smithy_types::base64::encode(vec![b'a'; state::MAX_INLINE_DOCUMENT_BYTES + 1])
    });

    // (case, the page submitted, the error code, the message)
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a page naming no source",
            json!({}),
            "InvalidParameterException",
            "Requested document should either contain bytes or s3 object.".to_string(),
        ),
        (
            "a page naming both sources",
            json!({
                "Bytes": aws_smithy_types::base64::encode(b"both"),
                "S3Object": { "Bucket": "identity-pages", "Name": "card.png" },
            }),
            "InvalidParameterException",
            "Requested document should either contain bytes or s3 object.".to_string(),
        ),
        (
            "bytes in no format this service reads",
            unreadable,
            "UnsupportedDocumentException",
            UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE.to_string(),
        ),
        (
            "an object no bucket of this emulator holds",
            json!({ "S3Object": { "Bucket": "identity-pages", "Name": "card.png" } }),
            "InvalidS3ObjectException",
            "Unable to get object metadata from S3. Check object key, region and/or access \
             permissions."
                .to_string(),
        ),
        (
            // Bytes longer than the `@length` the member that carried them declares violate
            // that constraint, so they are refused as the input they are rather than as a
            // document too large to process.
            "inline bytes over the length their member declares",
            over_the_inline_ceiling,
            "InvalidParameterException",
            "Request has invalid parameters".to_string(),
        ),
        (
            // One entry of `DocumentPages` is ONE page of an identity document.
            "a document of two pages",
            json!({
                "Bytes": aws_smithy_types::base64::encode(
                    crate::pdf_documents::pdf_document(&[&["FIRST NAME: JANE"], &["COUNTY: KING"]])
                )
            }),
            "UnsupportedDocumentException",
            UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE.to_string(),
        ),
    ];

    for (case, page, code, message) in rows {
        let (status, body) = call(
            &router,
            "AnalyzeID",
            &json!({ "DocumentPages": [page] }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the page must be refused, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected {code}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            message,
            "case {case:?}: expected the refusal to read {message:?}, got {body}"
        );
        assert!(
            identity_documents(&body).is_empty(),
            "case {case:?}: a refused page answers with no identity document, got {body}"
        );
    }
}

/// One row of the phrase table: the case, the line drawn on the page, the identity field
/// that line shows, and whether the expense path reads it as a summary field.
type PhraseCase = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
    bool,
);

/// RULE: a line is labelled when it NAMES the thing it reports — a name of one of this
/// service's own catalogues of document labels — and a line that opens with such a name but
/// RUNS ON into a phrase reports no field at all. The rule is the shared reader's, so it
/// holds on every path that reads a labelled line: `AnalyzeID`'s normalized fields and
/// `AnalyzeExpense`'s summary fields alike.
#[tokio::test]
async fn a_line_that_runs_on_into_a_phrase_labels_nothing() {
    let router = harness();

    // (case, the line drawn on the page, the identity field it shows, whether the expense
    // path reads it as a summary field)
    let rows: &[PhraseCase] = &[
        (
            // The name of a field, then a value: labelled on both paths.
            "a field name and its value",
            "STATE WA",
            Some(("STATE_IN_ADDRESS", "WA")),
            true,
        ),
        (
            // The same opening word, carried on into a phrase about a state.
            "a field name running on into a phrase",
            "STATE OF CALIFORNIA",
            None,
            false,
        ),
        (
            "another field name running on into a phrase",
            "CLASS A WIDGETS",
            None,
            false,
        ),
        (
            // A value of figures is still labelled, as it always was.
            "a field name and a value of figures",
            "TOTAL 12.34",
            None,
            true,
        ),
    ];

    for (case, line, identity_field, expense_field) in rows {
        let page = text_document(line);
        let (status, analyzed) = call(
            &router,
            "AnalyzeID",
            &json!({ "DocumentPages": [page.clone()] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the page must be analyzed, got {analyzed}"
        );
        let documents = identity_documents(&analyzed);
        let read: Vec<(String, String)> = documents
            .first()
            .map(|document| {
                shown_fields_of(document)
                    .into_iter()
                    .map(|(kind, value, _)| (kind, value))
                    .collect()
            })
            .unwrap_or_default();
        let wanted: Vec<(String, String)> = identity_field
            .map(|(kind, value)| vec![(kind.to_string(), value.to_string())])
            .unwrap_or_default();
        assert_eq!(
            read, wanted,
            "case {case:?}: expected the identity fields {wanted:?}, got {read:?}"
        );

        let (status, expensed) =
            call(&router, "AnalyzeExpense", &json!({ "Document": page })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the page must be read by the expense path too, got {expensed}"
        );
        let summary_fields = expensed
            .get("ExpenseDocuments")
            .and_then(Value::as_array)
            .and_then(|documents| documents.first())
            .and_then(|document| document.get("SummaryFields"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            !summary_fields.is_empty(),
            *expense_field,
            "case {case:?}: expected the expense path to read {} summary field, got \
             {summary_fields:?}",
            if *expense_field { "one" } else { "no" }
        );
    }
}

/// RULE: an Amazon S3 object over the published ceiling for a document
/// (`state::MAX_S3_DOCUMENT_BYTES`) is refused as too large, with the sentence Amazon
/// Textract states that refusal by: its fixed text around the SIZE of the object and the
/// ceiling that size passed. An object inside the ceiling is read.
///
/// Asserted through `state::read_content`, the one decode every read path of this service
/// reaches, so the wording is the wording every operation answers — the identity pages of
/// `AnalyzeID` among them. The rows walk the published bound: inside it, exactly on it, one
/// byte past it and far past it.
#[test]
fn an_object_over_the_published_ceiling_names_its_size_and_the_limit() {
    use service_com_amazonaws_textract_textract::ops::types::{Document, S3Object};

    let reference = state::reference_for_document(&Document {
        bytes: None,
        s3_object: Some(S3Object {
            bucket: Some("identity-pages".to_string()),
            name: Some("card.png".to_string()),
            version: None,
        }),
    })
    .expect("an S3 object is a document source");

    // (case, the size of the object, whether it must be read)
    let rows: &[(&str, usize, bool)] = &[
        ("well inside the ceiling", 4096, true),
        ("exactly at the ceiling", state::MAX_S3_DOCUMENT_BYTES, true),
        (
            "one byte over the ceiling",
            state::MAX_S3_DOCUMENT_BYTES + 1,
            false,
        ),
        (
            "far over the ceiling",
            state::MAX_S3_DOCUMENT_BYTES * 2,
            false,
        ),
    ];

    for (case, size, must_be_read) in rows {
        // A page of real pixels padded out to the size under test: what decides the outcome
        // is the SIZE, so the bytes are a document the service would otherwise read (a PNG;
        // the padding sits past the stream's end marker).
        let page = crate::raster_documents::encode(
            &crate::raster_documents::render(
                &["DOCUMENT NUMBER: X1234567"],
                crate::raster_documents::Paper::plain(),
            ),
            image::ImageFormat::Png,
        );
        assert!(
            page.len() <= *size,
            "case {case:?}: the drawn page must fit inside the size under test"
        );
        let mut bytes = page;
        bytes.resize(*size, 0);
        let read = state::read_content(&reference, Some(&bytes), state::Reads::EveryPage);
        match (must_be_read, &read) {
            (true, Ok(content)) => assert_eq!(
                content.page_count(),
                1,
                "case {case:?}: an object inside the ceiling is read as one page, got {:?}",
                content.page_count()
            ),
            (false, Err(state::Unreadable::TooLarge(message))) => assert_eq!(
                message.as_str(),
                format!(
                    "S3 object size {size} is more than the maximum limit {}",
                    state::MAX_S3_DOCUMENT_BYTES
                ),
                "case {case:?}: expected the refusal to name the size and the limit, got \
                 {message:?}"
            ),
            (_, answered) => panic!(
                "case {case:?}: expected the object to be {}, got {answered:?}",
                if *must_be_read {
                    "read"
                } else {
                    "refused as too large"
                }
            ),
        }
    }
}

/// RULE: a document is held to the published PAGE EXTENT — at most
/// `state::pdf::MAX_PAGE_SIDE_POINTS` points on a side, the unit a PDF states its own page
/// box in — on either side and whichever side carries it; a document holding a larger page
/// is one this service does not process, and one inside the extent is read.
///
/// The rows walk the published bound: well inside it, exactly on it, one point past it on
/// each side, and far past it — and the extent is read off the page box whether the page
/// states it or INHERITS it from the page tree above it.
#[tokio::test]
async fn a_page_over_the_published_extent_is_not_processed() {
    let router = harness();
    let limit = state::pdf::MAX_PAGE_SIDE_POINTS as f32;

    // (case, the page box in points, whether the document must be read)
    let rows: &[(&str, [f32; 4], bool)] = &[
        ("an ISO A4 page", [0.0, 0.0, 595.28, 841.89], true),
        ("a page exactly at the extent", [0.0, 0.0, limit, limit], true),
        (
            "a page one point wider than the extent",
            [0.0, 0.0, limit + 1.0, limit],
            false,
        ),
        (
            "a page one point taller than the extent",
            [0.0, 0.0, limit, limit + 1.0],
            false,
        ),
        (
            "a page far past the extent",
            [0.0, 0.0, limit * 4.0, limit * 4.0],
            false,
        ),
        (
            // The same extent, stated as a box that does not start at the origin.
            "a page offset from the origin, inside the extent",
            [100.0, 100.0, 100.0 + limit, 100.0 + limit],
            true,
        ),
        (
            "a page offset from the origin, past the extent",
            [100.0, 100.0, 101.0 + limit, 100.0 + limit],
            false,
        ),
    ];

    for (case, page_box, must_be_read) in rows {
        let document = pdf_document_with_page_box(&[&["DOCUMENT NUMBER: X1234567"]], *page_box);
        let (status, body) = call(
            &router,
            "AnalyzeID",
            &json!({
                "DocumentPages": [
                    { "Bytes": aws_smithy_types::base64::encode(document) }
                ]
            }),
        )
        .await;
        if *must_be_read {
            assert_eq!(
                status, 200,
                "case {case:?}: a page inside the published extent must be read, got {body}"
            );
            assert_eq!(
                pages_of(&body),
                1,
                "case {case:?}: the document holds one page, got {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: a page past the published extent must be refused, got {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnsupportedDocumentException",
                "case {case:?}: expected the refusal of a document this service does not \
                 process, got {body}"
            );
            assert_eq!(
                error_message(&body),
                UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
                "case {case:?}: expected the one sentence that refusal is stated with, got {body}"
            );
        }
    }
}

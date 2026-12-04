// SPDX-License-Identifier: CC0-1.0

//! Reading the LABEL/VALUE lines of a receipt off a page drawn SMALL and ENLARGED, over the
//! service's own wire.
//!
//! The rule under test, over a table of pages rather than one recorded page: `Block$Text` is
//! "the word or line of text that's recognized by Amazon Textract", so for any ASCII a
//! legible page draws, every `LINE` and `WORD` block an expense document reports spells
//! exactly the characters drawn — no character invented, none dropped — and the words are the
//! words the page sets.
//!
//! What a RECEIPT asks of that rule, which `crate::enlarged_pages` does not, is the two
//! classes of character a receipt's label/value lines are set with and a page enlarged to be
//! legible loses first:
//!
//! * the PUNCTUATION a page sets inside a word — the point of an amount, the solidus of a
//!   date, a currency sign — set tight against the figures beside it, so enlarging spreads
//!   the two into one run of ink and the mark the page drew is reported as part of the figure,
//!   or not at all;
//! * the FIGURES a face cuts from the same letterforms as its round capitals — a nought
//!   against a capital o, a five against a capital s — which that same spread leaves agreeing
//!   with either.
//!
//! Both come back as a 200 whose strings the document does not carry, which is a silent
//! corruption rather than a refusal: a client reading a receipt matches its labels, parses its
//! dates and its amounts and tokenises its lines on text the page never had. So every row here
//! asserts the reading CHARACTER FOR CHARACTER, as the lines drawn and as the words set.
//!
//! The rows differ along what the rule generalises over: the characters drawn (a total, a
//! subtotal, a date, a tax, an order number, several amounts), the size the page was drawn at
//! before it was enlarged, and how far the value stands from its label. Every page is rendered
//! here from known text, so each assertion is a round trip through real pixels.

use image::imageops::FilterType;
use image::{GrayImage, ImageFormat};
use serde_json::{json, Value};

use crate::document_extraction::{assert_block_graph, blocks_of, call, harness};
use crate::raster_documents::{raster_document, texts_of};
use crate::typefaces::{dark_on_light, outline_page};

/// How many times larger each page is made before it is submitted: enough that a page drawn a
/// dozen pixels to the line is legible, which is why a caller enlarges one at all.
const LARGER: u32 = 6;

/// One page of the table: the lines it draws and the size it draws them at.
struct Receipt {
    case: &'static str,
    lines: &'static [&'static str],
    size: f32,
}

/// The pages the rule is asserted over.
fn receipts() -> Vec<Receipt> {
    vec![
        Receipt {
            case: "a total and a date, each one space from its label",
            lines: &["RECEIPT", "TOTAL $12.34", "DATE 01/02/2023"],
            size: 12.0,
        },
        Receipt {
            case: "a subtotal and a date whose figures carry noughts",
            lines: &["SUBTOTAL $9.00", "DATE 11/30/2026"],
            size: 12.0,
        },
        Receipt {
            case: "amounts and a reference set a column apart",
            lines: &["INVOICE 7/8", "TAX          $1.50", "CASH          $25.00"],
            size: 16.0,
        },
        Receipt {
            case: "an order number and an amount at a larger size",
            lines: &["ORDER NO 4821", "TOTAL DUE $6.70"],
            size: 24.0,
        },
    ]
}

/// `page` enlarged [`LARGER`] times, which is what a caller does to a page whose text is too
/// small to read before submitting it. Lanczos resampling, the filter an image editor, a
/// viewer or a browser enlarges a page with.
fn enlarged(page: &GrayImage) -> GrayImage {
    image::imageops::resize(
        page,
        page.width() * LARGER,
        page.height() * LARGER,
        FilterType::Lanczos3,
    )
}

/// The `LINE` texts of `blocks`, and its `WORD` texts, in reading order.
///
/// A line's own text carries WHERE the page set its words as well as which they are: one space
/// between two words the page sets a space apart, and a tab where it sets a column gap. What
/// this rule is about is the characters and the words, so a run of either is taken as one
/// separator on both sides of the comparison — the gaps themselves are
/// `crate::labelled_lines_across_a_column_gap`'s and `crate::word_breaks`' rule.
fn read_as(blocks: &[Value]) -> (Vec<String>, Vec<String>) {
    let lines = texts_of(blocks, "LINE")
        .iter()
        .map(|line| separated(line))
        .collect();
    (lines, texts_of(blocks, "WORD"))
}

/// `text` with every run of whitespace taken as one space.
fn separated(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// RULE: the `LINE` and `WORD` text of an expense document is the characters the page was
/// drawn with — punctuation inside a word and figures cut from a letter's own letterform
/// included.
#[tokio::test]
async fn a_receipt_is_read_as_the_characters_drawn() {
    let router = harness();
    for receipt in receipts() {
        let drawn = outline_page(
            receipt.lines,
            ttf_noto_sans::REGULAR,
            receipt.size,
            dark_on_light(),
        );
        let (status, body) = call(
            &router,
            "AnalyzeExpense",
            &json!({ "Document": raster_document(&enlarged(&drawn), ImageFormat::Png) }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: a legible page in a format Textract reads must be read, got {status} \
             with {body}",
            receipt.case
        );
        let documents = body
            .get("ExpenseDocuments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            documents.len(),
            1,
            "case {:?}: a one-page document is one ExpenseDocument, got {body}",
            receipt.case
        );
        let blocks = blocks_of(&documents[0]);
        assert_block_graph(receipt.case, &body, &blocks, None);
        let (lines, words) = read_as(&blocks);
        assert_eq!(
            lines,
            receipt
                .lines
                .iter()
                .map(|line| separated(line))
                .collect::<Vec<_>>(),
            "case {:?} at {} pixels, enlarged {LARGER} times: the LINE blocks must spell the \
             lines drawn, got {lines:?}",
            receipt.case,
            receipt.size
        );
        assert_eq!(
            words,
            receipt
                .lines
                .iter()
                .flat_map(|line| line.split_whitespace())
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            "case {:?} at {} pixels: the WORD blocks must be the words the page sets, got \
             {words:?}",
            receipt.case,
            receipt.size
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! PDF DOCUMENTS, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.<Operation>`), submitted both as inline `Document$Bytes` and as
//! the Amazon S3 object an asynchronous `DocumentLocation` names.
//!
//! THE RULE UNDER TEST: a PDF is one of the document formats Amazon Textract processes
//! (`UnsupportedDocumentException`: "Documents for operations can be in PNG, JPEG, PDF, or
//! TIFF format"; `DetectDocumentText`: "[t]he input document must be in one of the
//! following image formats: JPEG, PNG, PDF, or TIFF"), whichever channel carries it: inline
//! `Document$Bytes` and an Amazon S3 object carry the same formats and differ only in the
//! SIZE each is held to. A page of a PDF that SETS text carries its own
//! characters: so the text of each such page is READ out of the document — not recognised
//! off pixels, which the page draws none of (a page that draws its characters instead is
//! `crate::scanned_pdf_pages`' rule) — and `DocumentMetadata$Pages` is the number of pages
//! the document really holds. An asynchronous job over a readable PDF therefore settles
//! `SUCCEEDED` and reports that document's `PAGE`/`LINE`/`WORD` blocks, while a synchronous
//! operation, whose documented ceiling is one page, refuses a document of more pages with
//! `UnsupportedDocumentException`. A PDF nothing can be read out of — bytes that only open
//! like one — gets that same
//! refusal, since the service draws no distinction between a format it does not process and
//! a document it cannot read.
//!
//! The tables span what the rule generalises over: how many pages the document holds (one,
//! two, three), what the pages carry (one line, several lines, a page that shows no text at
//! all), the channel the document arrived on (an Amazon S3 object, inline bytes), the
//! operation that read it (every synchronous path, and both asynchronous starts with the
//! read that answers for them), and the documents nothing can be parsed out of.
//!
//! Every document here is WRITTEN in the test with the `pdf-writer` crate from known lines,
//! so each assertion is a round trip through a real PDF rather than a comparison against a
//! recorded answer. Every wait is a poll for the CONDITION — a job that has left
//! `IN_PROGRESS` — under a generous deadline, never a wait on how fast the host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{assert_block_graph, blocks_of, error_code, error_message, of_type};
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, s3_document, BUCKET};

/// The sentence Amazon Textract states `UnsupportedDocumentException` with: fixed text, with
/// no part of it taken from the request.
const UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE: &str = "Request has unsupported document format";

/// The one `Confidence` every block of a document whose characters were READ rather than
/// recognised reports — `state::pdf::STATED_TEXT_CONFIDENCE`, taken from the service itself
/// rather than restated here.
const STATED_TEXT_CONFIDENCE: f32 =
    service_com_amazonaws_textract_textract::state::pdf::STATED_TEXT_CONFIDENCE;

/// How long a job is polled for before giving up. GENEROUS: what is asserted is that the job
/// leaves `IN_PROGRESS` at all, not how quickly it does.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A PDF document of `pages`, each page showing its own lines in the Base-14 Helvetica face
/// every PDF reader carries (nothing is embedded, so the document stands alone).
///
/// Written by the `pdf-writer` crate, so what a read path parses is a document a PDF parser
/// opens rather than bytes shaped like one.
///
/// `pub(crate)`: `crate::completion_notifications` stages the same documents to assert the
/// completion status a job over one publishes.
pub(crate) fn pdf_document(pages: &[&[&str]]) -> Vec<u8> {
    /// The ISO 216 A4 page box in PDF points (1/72 inch).
    const A4: [f32; 4] = [0.0, 0.0, 595.28, 841.89];

    pdf_document_with_page_box(pages, A4)
}

/// The same document, with each page's `/MediaBox` set to `page_box` — `[llx lly urx ury]`
/// in PDF points (1/72 inch).
///
/// `pub(crate)`: `crate::identity_documents` writes pages of a chosen EXTENT with it, to
/// assert the published page extent a document is held to.
pub(crate) fn pdf_document_with_page_box(pages: &[&[&str]], page_box: [f32; 4]) -> Vec<u8> {
    use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};

    /// Point size of the body text, and the baseline-to-baseline distance with it.
    const FONT_SIZE: f32 = 12.0;
    /// See [`FONT_SIZE`].
    const LEADING: f32 = 16.0;
    /// Blank points between the text and the left and top edges of the page box.
    const MARGIN: f32 = 56.0;

    let catalog_id = Ref::new(1);
    let page_tree_id = Ref::new(2);
    let font_id = Ref::new(3);
    let font_name = Name(b"F1");

    let mut pdf = Pdf::new();
    pdf.catalog(catalog_id).pages(page_tree_id);
    // Two object ids per page: the page and its content stream, after the three above.
    let page_ids: Vec<Ref> = (0..pages.len())
        .map(|index| Ref::new(4 + 2 * i32::try_from(index).expect("a small page count")))
        .collect();
    let content_ids: Vec<Ref> = (0..pages.len())
        .map(|index| Ref::new(5 + 2 * i32::try_from(index).expect("a small page count")))
        .collect();
    pdf.pages(page_tree_id)
        .kids(page_ids.iter().copied())
        .count(i32::try_from(pages.len()).expect("a small page count"));
    for ((lines, page_id), content_id) in pages.iter().zip(&page_ids).zip(&content_ids) {
        let mut content = Content::new();
        content.begin_text();
        content.set_font(font_name, FONT_SIZE);
        content.set_leading(LEADING);
        // The first baseline sits a margin below the TOP of the page box — the same margin
        // as the left one — so the text is on the page however large that box is.
        content.next_line(MARGIN, page_box[3] - MARGIN);
        for line in lines.iter() {
            content.show(Str(line.as_bytes()));
            content.next_line(0.0, -LEADING);
        }
        content.end_text();
        let content = content.finish();

        let mut page = pdf.page(*page_id);
        page.parent(page_tree_id);
        page.media_box(Rect::new(
            page_box[0],
            page_box[1],
            page_box[2],
            page_box[3],
        ));
        page.contents(*content_id);
        page.resources().fonts().pair(font_name, font_id);
        page.finish();
        pdf.stream(*content_id, &content);
    }
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));
    pdf.finish()
}

/// The words `blocks` read, in the order they were read, over the whole answer.
///
/// A PDF states no lines and no words — it places glyphs — so what the document SAYS is its
/// words in reading order, which is what a round trip over a written document asserts.
fn read_words(blocks: &[Value]) -> Vec<String> {
    of_type(blocks, "WORD")
        .iter()
        .filter_map(|block| block.get("Text").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect()
}

/// The words `blocks` read on page `page`, in the order they were read.
fn read_words_on(blocks: &[Value], page: u64) -> Vec<String> {
    of_type(blocks, "WORD")
        .iter()
        .filter(|block| block.get("Page").and_then(Value::as_u64) == Some(page))
        .filter_map(|block| block.get("Text").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect()
}

/// The words `pages` were written from, in page order.
fn written_words(pages: &[&[&str]]) -> Vec<String> {
    pages
        .iter()
        .flat_map(|lines| written_words_on(lines))
        .collect()
}

/// The words one written page carries, in reading order.
fn written_words_on(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .map(ToString::to_string)
        .collect()
}

/// One row of the single-page table: a document of one page, and the lines it was written
/// from.
struct OnePage {
    case: &'static str,
    key: &'static str,
    lines: &'static [&'static str],
}

/// The single-page documents every synchronous row reads. The rows differ along what the
/// page carries: one line, several lines, a line of figures, and a page that shows no text
/// at all.
const ONE_PAGE_DOCUMENTS: &[OnePage] = &[
    OnePage {
        case: "a page of one line",
        key: "pdf/receipt.pdf",
        lines: &["RECEIPT 3307"],
    },
    OnePage {
        case: "a page of several lines",
        key: "pdf/ledger.pdf",
        lines: &["SIMPARITY LEDGER", "Account Number 48213", "Total due 1250.00"],
    },
    OnePage {
        case: "a page whose lines are set under a nested prefix",
        key: "pdf/2026/march/invoice.pdf",
        lines: &["INVOICE 7781", "Due Date 2026-11-01"],
    },
    OnePage {
        case: "a page that shows no text at all",
        key: "pdf/blank.pdf",
        lines: &[],
    },
];

/// The synchronous paths a document is submitted through, with the request each needs.
fn synchronous_requests(document: &Value) -> Vec<(&'static str, Value)> {
    vec![
        (
            "DetectDocumentText",
            json!({ "Document": document.clone() }),
        ),
        (
            "AnalyzeDocument",
            json!({ "Document": document.clone(), "FeatureTypes": ["FORMS"] }),
        ),
        ("AnalyzeExpense", json!({ "Document": document.clone() })),
    ]
}

/// RULE: a single-page PDF an Amazon S3 object holds is read by every synchronous path, and
/// answers with the text the document itself states on one page.
#[tokio::test]
async fn every_synchronous_path_reads_a_single_page_pdf_an_object_holds() {
    let router = emulator();
    given_bucket(&router).await;

    for row in ONE_PAGE_DOCUMENTS {
        let bytes = pdf_document(&[row.lines]);
        given_object(&router, row.key, &bytes).await;
        let expected = written_words_on(row.lines);

        for (operation, request) in synchronous_requests(&s3_document(row.key)) {
            let case = format!("{} / {operation}", row.case);
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a single-page PDF must be read, got {status} with {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(1),
                "case {case:?}: one page of a PDF is one page, got {body}"
            );
            if operation == "AnalyzeExpense" {
                // The expense analysis answers with `ExpenseDocuments` rather than
                // blocks; what it shares with the rows above is the page count.
                continue;
            }
            let blocks = blocks_of(&body);
            assert_block_graph(&case, &body, &blocks, Some(STATED_TEXT_CONFIDENCE));
            let words = read_words(&blocks);
            assert_eq!(
                words, expected,
                "case {case:?}: expected the words {expected:?} the document states, got \
                 {words:?}"
            );
            let lines = of_type(&blocks, "LINE");
            assert_eq!(
                lines.is_empty(),
                row.lines.is_empty(),
                "case {case:?}: a page that shows text must be read into LINE blocks and one \
                 that shows none into none, got {} for {} written lines",
                lines.len(),
                row.lines.len()
            );
            for line in &lines {
                let text = line.get("Text").and_then(Value::as_str).unwrap_or_default();
                assert!(
                    !text.trim().is_empty(),
                    "case {case:?}: every LINE block must carry the text it was read from, \
                     got {line}"
                );
            }
        }
    }
}

/// RULE, on the inline channel: the formats the two channels carry are the same, so a
/// single-page PDF submitted as `Document$Bytes` is read by every synchronous path and
/// answers with the very text the same document answers with out of an Amazon S3 object.
#[tokio::test]
async fn every_synchronous_path_reads_a_single_page_pdf_submitted_inline() {
    let router = emulator();

    for row in ONE_PAGE_DOCUMENTS {
        let bytes = pdf_document(&[row.lines]);
        let document = json!({ "Bytes": aws_smithy_types::base64::encode(&bytes) });
        let expected = written_words_on(row.lines);

        for (operation, request) in synchronous_requests(&document) {
            let case = format!("{} as inline Bytes / {operation}", row.case);
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a single-page PDF must be read on this channel too, got \
                 {status} with {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(1),
                "case {case:?}: one page of a PDF is one page, got {body}"
            );
            if operation == "AnalyzeExpense" {
                // The expense analysis answers with `ExpenseDocuments` rather than
                // blocks; what it shares with the rows above is the page count.
                continue;
            }
            let blocks = blocks_of(&body);
            assert_block_graph(&case, &body, &blocks, Some(STATED_TEXT_CONFIDENCE));
            let words = read_words(&blocks);
            assert_eq!(
                words, expected,
                "case {case:?}: expected the words {expected:?} the document states, got \
                 {words:?}"
            );
        }
    }
}

/// RULE, where the inline channel meets the synchronous page ceiling: a document of more
/// than the one page a synchronous operation processes is refused
/// `UnsupportedDocumentException` whichever channel carried it.
#[tokio::test]
async fn a_synchronous_path_refuses_a_multi_page_pdf_submitted_inline() {
    let router = emulator();

    for row in MANY_PAGE_DOCUMENTS {
        let bytes = pdf_document(row.pages);
        let document = json!({ "Bytes": aws_smithy_types::base64::encode(&bytes) });
        for (operation, request) in synchronous_requests(&document) {
            let case = format!("{} as inline Bytes / {operation}", row.case);
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a multi-page document must be refused by a synchronous \
                 operation, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnsupportedDocumentException",
                "case {case:?}: expected UnsupportedDocumentException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
                "case {case:?}: expected the message {UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE:?}, \
                 got {:?}",
                error_message(&body)
            );
            assert!(
                body.get("Blocks").is_none() && body.get("ExpenseDocuments").is_none(),
                "case {case:?}: a refusal must carry no result, got {body}"
            );
        }
    }
}

/// One row of the multi-page table: the pages of a document the synchronous paths refuse and
/// an asynchronous job reads.
struct ManyPages {
    case: &'static str,
    key: &'static str,
    pages: &'static [&'static [&'static str]],
}

/// The multi-page documents below. The rows differ along the page count and along what each
/// page carries, the page that shows nothing included.
const MANY_PAGE_DOCUMENTS: &[ManyPages] = &[
    ManyPages {
        case: "two pages of one line each",
        key: "pdf/statement.pdf",
        pages: &[&["Opening balance 40 USD"], &["Closing balance 95 USD"]],
    },
    ManyPages {
        case: "three pages, one of them showing no text",
        key: "pdf/report.pdf",
        pages: &[
            &["REPORT 9042", "Prepared for Pelagic Shipping"],
            &[],
            &["Total paid 310.75"],
        ],
    },
];

/// RULE, on the synchronous side of the page ceiling: a document of more than the one page a
/// synchronous operation processes is refused `UnsupportedDocumentException`, with the one
/// sentence the service states that refusal with and no result beside it.
#[tokio::test]
async fn a_synchronous_path_refuses_a_pdf_of_more_than_one_page() {
    let router = emulator();
    given_bucket(&router).await;

    for row in MANY_PAGE_DOCUMENTS {
        let bytes = pdf_document(row.pages);
        given_object(&router, row.key, &bytes).await;

        for (operation, request) in synchronous_requests(&s3_document(row.key)) {
            let case = format!("{} / {operation}", row.case);
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a multi-page document must be refused by a synchronous \
                 operation, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "UnsupportedDocumentException",
                "case {case:?}: expected UnsupportedDocumentException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
                "case {case:?}: expected the message {UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE:?}, \
                 got {:?}",
                error_message(&body)
            );
            assert!(
                body.get("Blocks").is_none() && body.get("ExpenseDocuments").is_none(),
                "case {case:?}: a refusal must carry no result, got {body}"
            );
        }
    }
}

/// One asynchronous family: the start that creates the job, the members it needs, and the
/// read that answers for it.
struct Family {
    start: &'static str,
    extra: Value,
    read: &'static str,
}

/// Both asynchronous families that read a document.
fn families() -> Vec<Family> {
    vec![
        Family {
            start: "StartDocumentTextDetection",
            extra: json!({}),
            read: "GetDocumentTextDetection",
        },
        Family {
            start: "StartDocumentAnalysis",
            extra: json!({ "FeatureTypes": ["FORMS", "TABLES"] }),
            read: "GetDocumentAnalysis",
        },
    ]
}

/// The job `job_id` once it has left `IN_PROGRESS`, read through `read`.
///
/// Waits for the CONDITION — a terminal `JobStatus` — looking again until it holds or the
/// generous [`TERMINAL_DEADLINE`] passes.
async fn settled(router: &MultiServiceRouter, case: &str, read: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, body) = call(router, read, &json!({ "JobId": job_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {read} must answer for job {job_id:?}, got {status} with {body}"
        );
        if body["JobStatus"].as_str() != Some("IN_PROGRESS") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: job {job_id:?} never left IN_PROGRESS"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE, on the asynchronous side: a job over a readable PDF of any page count settles
/// `SUCCEEDED` and reports the document's own pages — each page's words under its own `Page`
/// number — rather than failing for a format the service processes.
#[tokio::test]
async fn an_asynchronous_job_reads_every_page_of_a_pdf() {
    let router = emulator();
    given_bucket(&router).await;

    // Single-page documents read asynchronously too, so the rows span both halves of the
    // page ceiling: what differs between them is the page count, not the path.
    let documents: Vec<(&str, &str, Vec<&[&str]>)> = ONE_PAGE_DOCUMENTS
        .iter()
        .map(|row| (row.case, row.key, vec![row.lines]))
        .chain(
            MANY_PAGE_DOCUMENTS
                .iter()
                .map(|row| (row.case, row.key, row.pages.to_vec())),
        )
        .collect();

    for (name, key, pages) in documents {
        let bytes = pdf_document(&pages);
        given_object(&router, key, &bytes).await;

        for family in families() {
            let case = format!("{name} / {}", family.start);
            let mut request = json!({
                "DocumentLocation": { "S3Object": { "Bucket": BUCKET, "Name": key } }
            });
            if let Some(extra) = family.extra.as_object() {
                for (member, value) in extra {
                    request[member] = value.clone();
                }
            }
            let (status, started) = call(&router, family.start, &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a start over a readable PDF must be accepted, got {status} with \
                 {started}"
            );
            let job_id = started["JobId"].as_str().unwrap_or_default().to_string();
            assert!(
                !job_id.is_empty(),
                "case {case:?}: an accepted start must answer with a JobId, got {started}"
            );

            let body = settled(&router, &case, family.read, &job_id).await;
            assert_eq!(
                body["JobStatus"].as_str(),
                Some("SUCCEEDED"),
                "case {case:?}: a job over a readable PDF must settle SUCCEEDED, got {body}"
            );
            assert!(
                body.get("StatusMessage").is_none(),
                "case {case:?}: a job that succeeded says nothing about why it failed, got {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(pages.len() as u64),
                "case {case:?}: expected the document's own {} pages, got {body}",
                pages.len()
            );

            let blocks = blocks_of(&body);
            assert_block_graph(&case, &body, &blocks, Some(STATED_TEXT_CONFIDENCE));
            let words = read_words(&blocks);
            let expected: Vec<String> = pages
                .iter()
                .flat_map(|lines| written_words_on(lines))
                .collect();
            assert_eq!(
                words, expected,
                "case {case:?}: expected the words {expected:?} the document states, got {words:?}"
            );
            // Each page's words belong to THAT page: a word is reported under the number of
            // the page it was read from.
            for (index, lines) in pages.iter().enumerate() {
                let page = index as u64 + 1;
                let on_page = read_words_on(&blocks, page);
                let written = written_words_on(lines);
                assert_eq!(
                    on_page, written,
                    "case {case:?}: page {page} states {written:?}, got {on_page:?}"
                );
            }
        }
    }
}

/// The documents nothing can be parsed out of: bytes that open with the PDF file header and
/// carry no document a parser can walk. Each is refused like any other document the service
/// cannot read a page out of.
fn unparsable_documents() -> Vec<(&'static str, Vec<u8>)> {
    let mut truncated = pdf_document(&[&["TRUNCATED 1"]]);
    truncated.truncate(truncated.len() / 2);
    vec![
        ("a file header and nothing else", b"%PDF-1.7\n".to_vec()),
        (
            "a header, one object and no cross-reference table",
            b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n%%EOF\n".to_vec(),
        ),
        ("a document cut in half", truncated),
        (
            "a header followed by characters",
            b"%PDF-1.4\nInvoice Number: INV-2048\nTotal Due: 17.25\n".to_vec(),
        ),
    ]
}

/// RULE: a document whose bytes open like a PDF and hold no page a parser can read is
/// refused `UnsupportedDocumentException` synchronously, and is taken on and then fails
/// asynchronously — the same two answers any other unreadable document gets.
#[tokio::test]
async fn a_pdf_no_page_can_be_parsed_out_of_is_refused() {
    let router = emulator();
    given_bucket(&router).await;

    for (index, (name, bytes)) in unparsable_documents().iter().enumerate() {
        let key = format!("pdf/unparsable-{index}");
        given_object(&router, &key, bytes).await;

        let case = format!("{name} / DetectDocumentText");
        let (status, body) = call(
            &router,
            "DetectDocumentText",
            &json!({ "Document": s3_document(&key) }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a document no page can be read out of must be refused, got {status} \
             with {body}"
        );
        assert_eq!(
            error_code(&body),
            "UnsupportedDocumentException",
            "case {case:?}: expected UnsupportedDocumentException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
            "case {case:?}: expected the message {UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE:?}, got {:?}",
            error_message(&body)
        );

        let case = format!("{name} / StartDocumentTextDetection");
        let (status, started) = call(
            &router,
            "StartDocumentTextDetection",
            &json!({ "DocumentLocation": { "S3Object": { "Bucket": BUCKET, "Name": key } } }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a start over an object the store holds is accepted, got {status} with \
             {started}"
        );
        let job_id = started["JobId"].as_str().unwrap_or_default().to_string();
        let body = settled(&router, &case, "GetDocumentTextDetection", &job_id).await;
        assert_eq!(
            body["JobStatus"].as_str(),
            Some("FAILED"),
            "case {case:?}: a job over a document nothing can be read out of must fail, got {body}"
        );
        assert_eq!(
            body["StatusMessage"].as_str(),
            Some(UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE),
            "case {case:?}: a failed job must say why, got {body}"
        );
    }
}

/// RULE, over the document identity every read path shares: one PDF object answers the same
/// text however often it is read and whichever path reads it, so repeated reads agree on its
/// words and its page count.
#[tokio::test]
async fn one_pdf_answers_the_same_text_on_every_read() {
    let router = emulator();
    given_bucket(&router).await;

    let pages: Vec<&[&str]> = vec![&["INVOICE 7781", "Due Date 2026-11-01"]];
    let bytes = pdf_document(&pages);
    let key = "pdf/repeated.pdf";
    given_object(&router, key, &bytes).await;
    let expected = written_words(&pages);

    // The same object, read again and again, through each synchronous path that answers with
    // blocks: a document's text is a fact about the document, not about the read.
    let submissions: Vec<(&str, &str, Value)> = vec![
        (
            "the first read",
            "DetectDocumentText",
            json!({ "Document": s3_document(key) }),
        ),
        (
            "the same object through the analysis",
            "AnalyzeDocument",
            json!({ "Document": s3_document(key), "FeatureTypes": ["FORMS"] }),
        ),
        (
            "the same object again",
            "DetectDocumentText",
            json!({ "Document": s3_document(key) }),
        ),
    ];

    for (case, operation, request) in submissions {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the document must be read, got {status} with {body}"
        );
        let words = read_words(&blocks_of(&body));
        assert_eq!(
            words, expected,
            "case {case:?}: every read of one document answers its own words {expected:?}, got \
             {words:?}"
        );
        assert_eq!(
            body["DocumentMetadata"]["Pages"].as_u64(),
            Some(1),
            "case {case:?}: every read of one document reports its own page count, got {body}"
        );
    }
}

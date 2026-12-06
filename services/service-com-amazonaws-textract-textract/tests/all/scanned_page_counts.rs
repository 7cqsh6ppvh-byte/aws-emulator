// SPDX-License-Identifier: CC0-1.0

//! How many pages a document a SYNCHRONOUS operation is handed may hold, where every page is
//! a SCAN — a picture of a page, whose characters have to be recognised off its pixels —
//! driven end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a synchronous operation processes ONE page of a document, so a
//! document of more pages is refused HTTP 400 `UnsupportedDocumentException` carrying the one
//! sentence Amazon Textract states for a document it does not process — wholly fixed text,
//! naming no page count, no size and no duration — and the asynchronous `Start*` path reads
//! every page of that same document. The verdict is the PAGE COUNT's: the document's own page
//! tree says how many pages it holds, which is a fact about the document, so the answer is the
//! same sentence for every page count past the ceiling and does not depend on what reading
//! those pages would have cost. That is what these rows add to `crate::pdf_documents`, whose
//! multi-page documents STATE their text and are parsed in a fraction of the time: here every
//! page is a full sheet of pixels that a recognition per page would have to walk, so a verdict
//! reached only once the pages had been read would depend on how fast the host ran.
//!
//! The rows span what the rule generalises over: how many pages the document holds (one, two,
//! three, four), which synchronous operation read it (`DetectDocumentText`, `AnalyzeDocument`,
//! `AnalyzeExpense`, `AnalyzeID` — which takes its pages as `DocumentPages`), which channel it
//! arrived on (inline `Document$Bytes`, an Amazon S3
//! object) and, on the asynchronous side, the same document read through a `Start*`/`Get*`
//! family. Every document is WRITTEN here with the `pdf-writer` crate around pages RENDERED
//! from known text onto a sheet of the size a scan arrives at, so each assertion is a round
//! trip through a real PDF and real pixels.

use std::time::{Duration, Instant};

use image::{GrayImage, Luma};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{blocks_of, error_code, error_message};
use crate::pdf_drawn_pages::{drawn_document, Pixels};
use crate::raster_documents::{render, texts_of, Paper};
use crate::s3_sourced_documents::{
    call, emulator, given_bucket, given_object, s3_document, BUCKET,
};
use service_com_amazonaws_textract_textract::state;

/// The sheet every page here is drawn on: letter paper at 150 dots per inch, which is the
/// size a scanned or rendered page of a document arrives at. Large enough that reading one
/// page is real work — the recognition walks the sheet — which is the point of these rows.
const SHEET: (u32, u32) = (1275, 1650);

/// How far down and across the sheet a page's caption is drawn.
const CAPTION_AT: (i64, i64) = (90, 120);

/// The captions the pages of a document are drawn with, one per page: distinct words, so each
/// page's text identifies the page it came from.
const CAPTIONS: &[&str] = &["SLATE", "GRANITE", "BASALT", "QUARTZ"];

/// How long a job is waited on for a terminal `JobStatus`: generous, since what is waited for
/// is the CONDITION and not a span of time. A job's own transition is due in
/// `state::JOB_COMPLETION_DELAY`.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the wait for that condition sleeps between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A scanned page: a sheet of the size a scan arrives at, with `caption` drawn on it.
fn scanned_page(caption: &str) -> GrayImage {
    let mut sheet = GrayImage::from_pixel(SHEET.0, SHEET.1, Luma([255]));
    let drawn = render(
        &[caption],
        Paper {
            scale: 4,
            ..Paper::plain()
        },
    );
    image::imageops::overlay(&mut sheet, &drawn, CAPTION_AT.0, CAPTION_AT.1);
    sheet
}

/// A PDF of `pages` scanned pages, each drawing its own caption and stating no text at all.
fn scanned_document(pages: usize) -> Vec<u8> {
    let drawn: Vec<GrayImage> = CAPTIONS
        .iter()
        .take(pages)
        .map(|caption| scanned_page(caption))
        .collect();
    assert_eq!(
        drawn.len(),
        pages,
        "the suite draws a caption for each of its page counts"
    );
    let borrowed: Vec<&GrayImage> = drawn.iter().collect();
    drawn_document(&borrowed, Pixels::DeflatedSamples, &[])
}

/// Every synchronous read path, which share the one page ceiling.
const OPERATIONS: &[&str] = &[
    "DetectDocumentText",
    "AnalyzeDocument",
    "AnalyzeExpense",
    "AnalyzeID",
];

/// The request body that submits `document` to `operation`.
///
/// `AnalyzeID` takes its documents as `DocumentPages`, one entry per page of an identity
/// document, rather than as the single `Document` the other three take; each entry is read
/// through the same synchronous path, so the page ceiling holds for it the same way.
fn request_for(operation: &str, document: Value) -> Value {
    match operation {
        "AnalyzeDocument" => json!({ "Document": document, "FeatureTypes": ["TABLES"] }),
        "AnalyzeID" => json!({ "DocumentPages": [document] }),
        _ => json!({ "Document": document }),
    }
}

/// The `DocumentMetadata.Pages` an answer reports.
fn pages_of(body: &Value) -> Option<i64> {
    body.get("DocumentMetadata")
        .and_then(|metadata| metadata.get("Pages"))
        .and_then(Value::as_i64)
}

/// A refusal of a document of more pages than a synchronous operation reads: the modelled
/// error class, and the one sentence that class is stated with — fixed text with nothing of
/// the document in it.
fn assert_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case}: a document of several pages is no synchronous read, got {status} with \
         {body}"
    );
    assert_eq!(
        error_code(body),
        "UnsupportedDocumentException",
        "case {case}: expected UnsupportedDocumentException, got {body}"
    );
    assert_eq!(
        error_message(body),
        state::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
        "case {case}: expected the sentence {:?}, got {:?}",
        state::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE,
        error_message(body)
    );
    // The sentence is wholly fixed text: a page count, a byte size or a duration would show
    // up as a figure in it, and a reason of this emulator's own as its name.
    let message = error_message(body);
    assert!(
        !message.chars().any(char::is_numeric) && !message.to_lowercase().contains("emulator"),
        "case {case}: the refusal must carry no page count, size, duration or reason of this \
         emulator's own, got {message:?}"
    );
    assert!(
        body.get("Blocks").is_none()
            && body.get("ExpenseDocuments").is_none()
            && body.get("IdentityDocuments").is_none(),
        "case {case}: a refusal must carry no result, got {body}"
    );
}

/// RULE: one scanned page is READ by every synchronous path, and the same page tree with more
/// pages in it is refused with the one sentence — the same sentence for two pages, three and
/// four, on both channels a document arrives on.
#[tokio::test]
async fn a_synchronous_read_takes_one_scanned_page_and_refuses_more() {
    let router = emulator();
    given_bucket(&router).await;

    // (case, how many pages the document holds, whether a synchronous path reads it)
    let rows: &[(&str, usize, bool)] = &[
        ("a document of one scanned page", 1, true),
        ("a document of two scanned pages", 2, false),
        ("a document of three scanned pages", 3, false),
        ("a document of four scanned pages", 4, false),
    ];

    for (row, pages, served) in rows {
        let document = scanned_document(*pages);
        let key = format!("scans/pages-{pages}.pdf");
        given_object(&router, &key, &document).await;
        let channels: Vec<(&str, Value)> = vec![
            (
                "inline Bytes",
                json!({ "Bytes": aws_smithy_types::base64::encode(&document) }),
            ),
            ("an S3 object", s3_document(&key)),
        ];

        for (channel, member) in channels {
            for operation in OPERATIONS {
                let case = format!("{row} on {channel} / {operation}");
                let (status, body) =
                    call(&router, operation, &request_for(operation, member.clone())).await;
                if !*served {
                    assert_refused(&case, status, &body);
                    continue;
                }
                assert_eq!(
                    status, 200,
                    "case {case}: one scanned page must be read, got {status} with {body}"
                );
                assert_eq!(
                    pages_of(&body),
                    Some(1),
                    "case {case}: the document holds one page, got {body}"
                );
                if *operation == "AnalyzeExpense" || *operation == "AnalyzeID" {
                    continue;
                }
                let words = texts_of(&blocks_of(&body), "WORD");
                assert!(
                    words.iter().any(|word| word == CAPTIONS[0]),
                    "case {case}: the words read must be the word the page drew ({:?}), got \
                     {words:?}",
                    CAPTIONS[0]
                );
            }
        }
    }
}

/// One asynchronous family: the start that creates the job, the members it needs, and the read
/// that answers for it.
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
            extra: json!({ "FeatureTypes": ["TABLES"] }),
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
            "case {case}: {read} must answer for job {job_id:?}, got {status} with {body}"
        );
        if body["JobStatus"].as_str() != Some("IN_PROGRESS") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: job {job_id:?} never left IN_PROGRESS"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE, the other half: the very document a synchronous operation refuses is read page by
/// page asynchronously — `SUCCEEDED`, the document's own page count, and each page's caption
/// among the words reported under that page's own `Block$Page`.
#[tokio::test]
async fn an_asynchronous_job_reads_every_scanned_page_of_the_same_document() {
    let router = emulator();
    given_bucket(&router).await;

    const PAGES: usize = 2;
    let document = scanned_document(PAGES);
    let key = "scans/asynchronous.pdf";
    given_object(&router, key, &document).await;

    for family in families() {
        let case = format!("a document of {PAGES} scanned pages / {}", family.start);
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
            "case {case}: a start over a scanned PDF must be accepted, got {status} with \
             {started}"
        );
        let job_id = started["JobId"].as_str().unwrap_or_default().to_string();
        assert!(
            !job_id.is_empty(),
            "case {case}: the start must issue a JobId, got {started}"
        );

        let answer = settled(&router, &case, family.read, &job_id).await;
        assert_eq!(
            answer["JobStatus"].as_str(),
            Some("SUCCEEDED"),
            "case {case}: a document of several scanned pages must be read asynchronously, got \
             {answer}"
        );
        assert_eq!(
            pages_of(&answer),
            Some(PAGES as i64),
            "case {case}: every page of the document is a page of it, got {answer}"
        );
        let blocks = blocks_of(&answer);
        for (index, caption) in CAPTIONS.iter().take(PAGES).enumerate() {
            let page = i64::try_from(index + 1).expect("a small page count");
            let words: Vec<String> = blocks
                .iter()
                .filter(|block| {
                    block.get("BlockType").and_then(Value::as_str) == Some("WORD")
                        && block.get("Page").and_then(Value::as_i64) == Some(page)
                })
                .filter_map(|block| block.get("Text").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect();
            assert!(
                words.iter().any(|word| word == caption),
                "case {case}: page {page} drew {caption:?}, so its own words must hold it, got \
                 {words:?}"
            );
        }
    }
}

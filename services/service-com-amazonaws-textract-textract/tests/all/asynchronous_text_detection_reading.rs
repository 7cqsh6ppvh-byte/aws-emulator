// SPDX-License-Identifier: CC0-1.0

//! What an ASYNCHRONOUS text-detection job reports for the page it was pointed at: the
//! characters that page DRAWS, and the word breaks its gaps set.
//!
//! THE RULE UNDER TEST: once a text-detection job reaches `SUCCEEDED`, the `LINE` and
//! `WORD` blocks it reports carry exactly the characters drawn on the page the
//! `DocumentLocation` names — no lookalike character standing in for a drawn glyph — and
//! every run of whitespace between two drawn words is a WORD BOUNDARY: one `WORD` block
//! per word drawn, with the `LINE` text keeping the space between them. The asynchronous
//! result is the same reading of the same pixels the synchronous `DetectDocumentText`
//! path makes of them, so the same bytes answer with the same text whichever path read
//! them, and whether the whole block list arrives in one page or is collected over
//! `NextToken`.
//!
//! The rows differ along what the rule generalises over: the face the page is set in (the
//! monospaced bitmap face whose own strokes the recogniser holds templates of, and a
//! proportional outline face rasterised at sizes it holds none at), the size the text is
//! drawn at, the polarity of its ink, the raster format the stored object holds, the
//! letterforms standing either side of each space (a bowl against a stem, a round letter
//! against a straight-sided one, a letter against a figure), and how many words and lines
//! each page sets. Every page is rendered here from known text and stored as a real
//! object of the emulator's own Amazon S3, so each assertion is a ROUND TRIP through real
//! object bytes and real pixels rather than a comparison against a recorded answer.

use std::time::{Duration, Instant};

use image::{GrayImage, ImageFormat};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::document_extraction::{assert_block_graph, blocks_of, collapse};
use crate::raster_documents::{encode, render, texts_of, Paper};
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, BUCKET};
use crate::typefaces::{dark_on_light, outline_page};

/// How long a job is waited on for a terminal `JobStatus`: generous, because what is
/// waited for is the CONDITION and not a span of time. A job's own transition falls due in
/// `state::JOB_COMPLETION_DELAY`.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the wait for that condition sleeps between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How many blocks a paged collection asks for at a time: small enough that a page of one
/// line of words is spread over several responses, so the text is assembled the way a
/// client that follows `NextToken` assembles it.
const PAGE_SIZE: u32 = 4;

/// One page the rule is asserted over: the object it is stored as, the lines it draws, the
/// raster format it is encoded in, and its pixels.
struct Drawn {
    case: &'static str,
    key: &'static str,
    lines: &'static [&'static str],
    format: ImageFormat,
    page: GrayImage,
}

/// The lines a page drawn from `lines` must be read back as.
///
/// A raster carries no characters, only ink: what separates two words on a page is a GAP,
/// reported as the one separator the recogniser measured there. So what is compared is the
/// words of a line and the single separator between them, not the exact whitespace the page
/// was drawn from — which is what `collapse` normalises away on both sides of the
/// comparison.
fn drawn_lines(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| collapse(line)).collect()
}

/// The words `lines` draws, in reading order.
fn drawn_words(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .map(ToString::to_string)
        .collect()
}

/// The LINE texts of `blocks`, collapsed the way [`drawn_lines`] collapses what was drawn.
fn read_lines(blocks: &[Value]) -> Vec<String> {
    texts_of(blocks, "LINE")
        .iter()
        .map(|line| collapse(line))
        .collect()
}

/// Start a text-detection job over the stored object `key` and hand back its `JobId`.
async fn started(router: &MultiServiceRouter, case: &str, key: &str) -> String {
    let request = json!({ "DocumentLocation": { "S3Object": { "Bucket": BUCKET, "Name": key } } });
    let (status, body) = call(router, "StartDocumentTextDetection", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a start over a readable object must be accepted, got {status} with \
         {body}"
    );
    let job_id = body["JobId"].as_str().unwrap_or_default().to_string();
    assert!(
        !job_id.is_empty(),
        "case {case:?}: the start must issue a JobId, got {body}"
    );
    job_id
}

/// The job `job_id`'s answer once it has left `IN_PROGRESS`.
///
/// Waits for the CONDITION — a terminal `JobStatus` — looking again until it holds or the
/// generous [`TERMINAL_DEADLINE`] passes, so nothing here depends on how fast the host runs.
async fn settled(router: &MultiServiceRouter, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, body) = call(
            router,
            "GetDocumentTextDetection",
            &json!({ "JobId": job_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job {job_id:?} must be readable, got {status} with {body}"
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

/// Every block of the settled job `job_id`, collected the way a client collects them:
/// asking for `max_results` at a time where a row asks for paging, and following
/// `NextToken` until the result is exhausted.
async fn blocks_of_job(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
    max_results: Option<u32>,
) -> Vec<Value> {
    let mut collected: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let mut request = json!({ "JobId": job_id });
        if let Some(max_results) = max_results {
            request["MaxResults"] = json!(max_results);
        }
        if let Some(token) = &next {
            request["NextToken"] = json!(token);
        }
        let (status, body) = call(router, "GetDocumentTextDetection", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: every page of the result must be readable, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: every page of a succeeded job reports that status, got {body}"
        );
        let page = blocks_of(&body);
        if let Some(max_results) = max_results {
            assert!(
                page.len() <= max_results as usize,
                "case {case:?}: a page must hold at most the {max_results} blocks asked for, \
                 got {}",
                page.len()
            );
        }
        collected.extend(page);
        next = body["NextToken"].as_str().map(ToString::to_string);
        if next.is_none() {
            assert_block_graph(case, &body, &collected, None);
            return collected;
        }
    }
}

/// Read every page of `pages` through a text-detection job and assert its blocks report the
/// characters that page was drawn with, one `WORD` block per word drawn.
///
/// `max_results` is what a row asks the result for at a time: `None` takes the whole block
/// list in one answer, `Some(n)` collects it over `NextToken`.
async fn each_page_reads_as_drawn(pages: Vec<Drawn>, max_results: Option<u32>) {
    let router = emulator();
    given_bucket(&router).await;

    for Drawn {
        case,
        key,
        lines,
        format,
        page,
    } in pages
    {
        given_object(&router, key, &encode(&page, format)).await;
        let job_id = started(&router, case, key).await;
        let answer = settled(&router, case, &job_id).await;
        assert_eq!(
            answer["JobStatus"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: a job over a legible page must reach SUCCEEDED, got {answer}"
        );
        assert!(
            answer.get("StatusMessage").is_none(),
            "case {case:?}: a job that succeeded states no failure reason, got {answer}"
        );
        assert!(
            answer.get("Warnings").is_none(),
            "case {case:?}: a page read whole warns of nothing, got {answer}"
        );

        let blocks = blocks_of_job(&router, case, &job_id, max_results).await;
        assert_eq!(
            read_lines(&blocks),
            drawn_lines(lines),
            "case {case:?}: the LINE blocks must report the characters the page was drawn \
             with, got {:?}",
            texts_of(&blocks, "LINE")
        );
        assert_eq!(
            texts_of(&blocks, "WORD"),
            drawn_words(lines),
            "case {case:?}: each word drawn is one WORD block of the characters drawn in it"
        );
    }
}

/// The pages set in the monospaced BITMAP face, whose own strokes the recogniser holds
/// templates of, so a round trip through them is asserted character for character.
///
/// The rows differ along the size the text is drawn at, the polarity of its ink, the format
/// the object holds and what the lines set: a line of four words whose spaces stand between
/// a bowl and a stem and between two round letters, a page of two lines of three words
/// each, and a labelled field beside a word of round letters.
fn bitmap_pages() -> Vec<Drawn> {
    vec![
        Drawn {
            case: "the bitmap face at twice its own size, as a PNG",
            key: "async/asynchronous-line.png",
            lines: &["ASYNC TEXTRACT JOB LINE"],
            format: ImageFormat::Png,
            page: render(
                &["ASYNC TEXTRACT JOB LINE"],
                Paper {
                    scale: 2,
                    ..Paper::plain()
                },
            ),
        },
        Drawn {
            case: "the bitmap face drawn large, as a JPEG whose coding is lossy",
            key: "async/timbers.jpg",
            lines: &["CEDAR MAPLE OAK", "DOB 2026 LOG"],
            format: ImageFormat::Jpeg,
            page: render(
                &["CEDAR MAPLE OAK", "DOB 2026 LOG"],
                Paper {
                    scale: 6,
                    ..Paper::plain()
                },
            ),
        },
        Drawn {
            case: "the bitmap face in light ink on a dark page, as a TIFF",
            key: "async/nested/prefix/ledger.tiff",
            lines: &["ODD DOOR BOLD", "Account Number: 48213"],
            format: ImageFormat::Tiff,
            page: render(
                &["ODD DOOR BOLD", "Account Number: 48213"],
                Paper {
                    scale: 3,
                    background: 12,
                    ink: 243,
                    ..Paper::plain()
                },
            ),
        },
    ]
}

/// The pages set in a PROPORTIONAL outline face, where every letter takes the width of its
/// own ink rather than one cell, so the gap a space leaves is a property of the two
/// letterforms across it. Rasterised at sizes the recogniser holds no template at.
fn outline_pages() -> Vec<Drawn> {
    vec![
        Drawn {
            case: "a proportional face at 22 pixels",
            key: "async/proportional-line.png",
            lines: &["ASYNC TEXTRACT JOB LINE"],
            format: ImageFormat::Png,
            page: outline_page(
                &["ASYNC TEXTRACT JOB LINE"],
                ttf_noto_sans::REGULAR,
                22.0,
                dark_on_light(),
            ),
        },
        Drawn {
            case: "a proportional face at 30 pixels",
            key: "async/proportional-timbers.png",
            lines: &["CEDAR MAPLE OAK", "DOB 2026 LOG"],
            format: ImageFormat::Png,
            page: outline_page(
                &["CEDAR MAPLE OAK", "DOB 2026 LOG"],
                ttf_noto_sans::REGULAR,
                30.0,
                dark_on_light(),
            ),
        },
    ]
}

/// RULE, over the bitmap family: an asynchronous text-detection job reports the characters
/// the page it was pointed at was drawn with, and one `WORD` block per word drawn.
#[tokio::test]
async fn an_asynchronous_job_reports_the_characters_a_bitmap_page_draws() {
    each_page_reads_as_drawn(bitmap_pages(), None).await;
}

/// The same over the PROPORTIONAL family, whose spaces are no cell wide: the words a page
/// sets are the words reported, with the characters drawn inside them.
#[tokio::test]
async fn an_asynchronous_job_reports_the_characters_a_proportional_page_draws() {
    each_page_reads_as_drawn(outline_pages(), None).await;
}

/// The same when the block list is COLLECTED over `NextToken` rather than taken whole: the
/// text a client assembles from the pages of the result is the text the page draws, so no
/// word is lost or fused at a page boundary.
#[tokio::test]
async fn a_result_collected_over_next_token_reports_the_same_characters() {
    each_page_reads_as_drawn(bitmap_pages().into_iter().take(1).collect(), Some(PAGE_SIZE)).await;
}

/// RULE, the other half: the asynchronous result is the SYNCHRONOUS reading of the same
/// pixels — the lines and words `DetectDocumentText` reports for the very bytes the object
/// holds are the lines and words the job reports for it.
#[tokio::test]
async fn an_asynchronous_job_reads_the_page_the_synchronous_path_reads() {
    let router = emulator();
    given_bucket(&router).await;

    let lines = ["ASYNC TEXTRACT JOB LINE", "ODD BOOK LOG"];
    let page = render(
        &lines,
        Paper {
            scale: 3,
            ..Paper::plain()
        },
    );
    let bytes = encode(&page, ImageFormat::Png);
    let key = "async/both-paths.png";
    given_object(&router, key, &bytes).await;
    let case = "one page read both ways";

    let job_id = started(&router, case, key).await;
    let answer = settled(&router, case, &job_id).await;
    assert_eq!(
        answer["JobStatus"].as_str(),
        Some("SUCCEEDED"),
        "case {case:?}: a job over a legible page must reach SUCCEEDED, got {answer}"
    );
    let asynchronous = blocks_of_job(&router, case, &job_id, Some(PAGE_SIZE)).await;

    let (status, synchronous_body) = call(
        &router,
        "DetectDocumentText",
        &json!({ "Document": { "Bytes": aws_smithy_types::base64::encode(&bytes) } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the same bytes must be read synchronously too, got {status} with \
         {synchronous_body}"
    );
    let synchronous = blocks_of(&synchronous_body);

    assert_eq!(
        read_lines(&asynchronous),
        drawn_lines(&lines),
        "case {case:?}: the job must report the characters the page was drawn with, got {:?}",
        texts_of(&asynchronous, "LINE")
    );
    assert_eq!(
        texts_of(&asynchronous, "LINE"),
        texts_of(&synchronous, "LINE"),
        "case {case:?}: both paths read one page, so they report one set of lines"
    );
    assert_eq!(
        texts_of(&asynchronous, "WORD"),
        texts_of(&synchronous, "WORD"),
        "case {case:?}: both paths read one page, so they report one set of words"
    );
    assert_eq!(
        answer["DetectDocumentTextModelVersion"].as_str(),
        synchronous_body["DetectDocumentTextModelVersion"].as_str(),
        "case {case:?}: one reading of one page reports one model version, got {answer} \
         against {synchronous_body}"
    );
}

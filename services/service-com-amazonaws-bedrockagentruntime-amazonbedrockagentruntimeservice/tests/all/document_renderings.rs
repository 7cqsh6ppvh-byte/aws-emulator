// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH RENDERING of an ingested document `GetDocumentContent`
//! answers.
//!
//! THE RULE UNDER TEST: `outputFormat` selects the rendering of a document that exists, and
//! every value the modelled `DocumentOutputFormat` declares is served — `RAW` the document
//! as it was ingested, under its own media type, and `EXTRACTED` the parsed text of the
//! document, reported under `application/json` as the model states for that format
//! (`smithy_query(query="shape",shape="GetDocumentContentResponse")`). Each answer reports
//! the byte count of the content its own `presignedUrl` serves, and following that URL
//! yields exactly that content. The only refusal the pair earns is the one the model
//! documents for it: a rendering other than `RAW` beside a `mediaId`.
//!
//! The rows span what the rule generalises over: both renderings, every way a document's
//! bytes reach a knowledge base (inline text, inline bytes, an object of the store), the
//! media type the content carries, text whose byte count is not its character count, and
//! bytes that are not text at all.
//!
//! The harness is the content-read one beside this suite (`tests/all/document_content.rs`,
//! over the build-time plane, S3 and S3 Vectors) rather than a second copy of it.

use serde_json::{json, Value};

use service_com_amazonaws_bedrockagentruntime_amazonbedrockagentruntimeservice::state::document_content::EXTRACTED_TEXT_MAX_BYTES;

use crate::agent_memory::{Emulator, ACCOUNT_KEY};
use crate::document_content::{inline_byte_document, inline_text_document, s3_document};

/// The `mimeType` the model states for the extracted rendering: "For EXTRACTED format, this
/// is always application/json".
const EXTRACTED_MEDIA_TYPE: &str = "application/json";

/// The values the modelled `DocumentOutputFormat` declares
/// (`smithy_query(query="shape",shape="DocumentOutputFormat")` -> RAW, EXTRACTED).
const OUTPUT_FORMAT_RAW: &str = "RAW";
const OUTPUT_FORMAT_EXTRACTED: &str = "EXTRACTED";

/// A `mediaId` of the modelled class (`@length 36..36`, `@pattern
/// ^[a-zA-Z0-9][a-zA-Z0-9-]{35}$`), for the one refusal the pair of members earns.
const MEDIA_ID: &str = "7b1f2c3d-4e5a-4b6c-8d9e-0f1a2b3c4d5e";

/// One ingested document, and what each rendering of it has to report.
struct Row {
    case: &'static str,
    document_id: &'static str,
    /// The document as `IngestKnowledgeBaseDocuments` takes it in, or `None` for one whose
    /// bytes live in the object store (written by [`object_rows`] instead).
    ingested: Option<Value>,
    /// The object the document is read from, as `(key, content type)`, for an S3 document.
    object: Option<(&'static str, Option<&'static str>)>,
    /// The document's own bytes, which the `RAW` rendering serves.
    content: Vec<u8>,
    /// The media type the `RAW` rendering reports for them.
    raw_media_type: &'static str,
}

/// Every document this suite reads both renderings of.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "text defined inline",
            document_id: "renderings-inline-text",
            ingested: Some(inline_text_document(
                "renderings-inline-text",
                "the pump is serviced every 90 days",
            )),
            object: None,
            content: b"the pump is serviced every 90 days".to_vec(),
            raw_media_type: "text/plain",
        },
        Row {
            case: "inline text whose byte count is not its character count",
            document_id: "renderings-inline-unicode",
            ingested: Some(inline_text_document(
                "renderings-inline-unicode",
                "Kühlmittel bleibt über 4 °C — Fass 7",
            )),
            object: None,
            content: "Kühlmittel bleibt über 4 °C — Fass 7".as_bytes().to_vec(),
            raw_media_type: "text/plain",
        },
        Row {
            case: "inline bytes under a media type of their own",
            document_id: "renderings-inline-bytes",
            ingested: Some(inline_byte_document(
                "renderings-inline-bytes",
                "text/markdown",
                b"# Bay 2\n\nthe filter is replaced with the pump",
            )),
            object: None,
            content: b"# Bay 2\n\nthe filter is replaced with the pump".to_vec(),
            raw_media_type: "text/markdown",
        },
        Row {
            case: "inline bytes that are not text at all",
            document_id: "renderings-inline-binary",
            ingested: Some(inline_byte_document(
                "renderings-inline-binary",
                "application/pdf",
                &[0x25, 0x50, 0x44, 0x46, 0x2d, 0x31, 0x00, 0xff, 0xfe, 0x0a],
            )),
            object: None,
            content: vec![0x25, 0x50, 0x44, 0x46, 0x2d, 0x31, 0x00, 0xff, 0xfe, 0x0a],
            raw_media_type: "application/pdf",
        },
        Row {
            case: "an object of the store, typed by the write",
            document_id: "renderings-object-text",
            ingested: None,
            object: Some(("renderings/handbook.txt", Some("text/plain"))),
            content: b"coolant is stored in drum 7 and must stay above 4 degrees".to_vec(),
            raw_media_type: "text/plain",
        },
        Row {
            case: "an object of the store written with no content type",
            document_id: "renderings-object-untyped",
            ingested: None,
            object: Some(("renderings/untyped", None)),
            content: b"barley stew on Monday and flatbread on Friday".to_vec(),
            // The object store's documented default for a write that named none, which is
            // what a `GetObject` of the same object reports.
            raw_media_type: "binary/octet-stream",
        },
    ]
}

/// The suite's knowledge base with every row of [`rows`] ingested into one custom data
/// source.
async fn seeded(emulator: &Emulator, name: &str) -> crate::document_content::Ingested {
    let source = emulator.custom_source(name).await;
    for row in rows() {
        let ingested = match (&row.ingested, row.object) {
            (Some(ingested), _) => ingested.clone(),
            (None, Some((key, content_type))) => {
                emulator.put_object(key, &row.content, content_type);
                s3_document(row.document_id, key)
            }
            (None, None) => panic!("setup: row {:?} names no content", row.case),
        };
        emulator
            .ingest_documents(row.case, &source, json!([ingested]))
            .await;
    }
    source
}

/// RULE: the EXTRACTED rendering of a document the plane holds is served — `application/json`
/// with a pre-signed address whose `GET` yields the parsed text of that very document, and
/// the byte count the answer reports — whichever way the document's bytes reached the
/// knowledge base and whatever those bytes are.
#[tokio::test]
async fn the_extracted_rendering_of_every_held_document_is_served() {
    let emulator = Emulator::new();
    let source = seeded(&emulator, "renderings-extracted").await;

    for row in rows() {
        let reply = emulator
            .document_content(
                ACCOUNT_KEY,
                &source.knowledge_base_id,
                &source.data_source_id,
                row.document_id,
                Some(json!({ "outputFormat": OUTPUT_FORMAT_EXTRACTED })),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {:?}: expected the extracted rendering to be served, got {} {:?}",
            row.case,
            reply.status,
            reply.json(row.case)
        );
        let answer = reply.json(row.case);
        assert_eq!(
            answer["mimeType"].as_str(),
            Some(EXTRACTED_MEDIA_TYPE),
            "case {:?}: expected {EXTRACTED_MEDIA_TYPE} for the extracted rendering, got \
             {answer:?}",
            row.case
        );
        let url = answer["presignedUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: no presignedUrl in {answer:?}", row.case));
        let (status, served) = emulator.follow(row.case, url).await;
        assert_eq!(
            status, 200,
            "case {:?}: following the address must reach the parsed content, got {status}",
            row.case
        );
        assert_eq!(
            answer["documentContentLength"].as_u64(),
            Some(served.len() as u64),
            "case {:?}: expected the byte count of the content the address serves ({}), got \
             {answer:?}",
            row.case,
            served.len()
        );
        let parsed: Value = serde_json::from_slice(&served).unwrap_or_else(|error| {
            panic!(
                "case {:?}: expected the parsed rendering to be JSON, got {:?} ({error})",
                row.case,
                String::from_utf8_lossy(&served)
            )
        });
        assert_eq!(
            parsed["documentId"].as_str(),
            Some(row.document_id),
            "case {:?}: expected the parse to name the document it was made of, got {parsed:?}",
            row.case
        );
        assert_eq!(
            (
                parsed["knowledgeBaseId"].as_str(),
                parsed["dataSourceId"].as_str()
            ),
            (
                Some(source.knowledge_base_id.as_str()),
                Some(source.data_source_id.as_str())
            ),
            "case {:?}: expected the parse to name where the document lives, got {parsed:?}",
            row.case
        );
        assert_eq!(
            (
                parsed["mimeType"].as_str(),
                parsed["contentLength"].as_u64()
            ),
            (Some(row.raw_media_type), Some(row.content.len() as u64)),
            "case {:?}: expected the parse to describe the content it was made of, got \
             {parsed:?}",
            row.case
        );
        // The text is the one this emulator's ingestion reads out of a document's bytes:
        // the bytes read as text, which is the modality the ingestion records for every
        // document it takes in.
        assert_eq!(
            parsed["content"][0]["text"].as_str(),
            Some(String::from_utf8_lossy(&row.content).as_ref()),
            "case {:?}: expected the text the ingestion read of the document, got {parsed:?}",
            row.case
        );
        assert_eq!(
            parsed["textTruncated"].as_bool(),
            Some(false),
            "case {:?}: a document inside the ceiling is parsed whole, got {parsed:?}",
            row.case
        );
    }
}

/// RULE (what bounds the rendering): the parsed rendering is computed per read out of what
/// was once ingested, so it carries at most the leading `EXTRACTED_TEXT_MAX_BYTES` of a
/// document's text and says so of itself, while still reporting the content's own byte count.
/// A document inside that ceiling is parsed whole, which every row above asserts.
#[tokio::test]
async fn the_parsed_rendering_carries_at_most_the_ceiling_of_text() {
    let emulator = Emulator::new();
    let source = emulator.custom_source("renderings-ceiling").await;
    // One byte past the ceiling, so the case sits exactly on the bound it tests.
    let oversized = "p".repeat(EXTRACTED_TEXT_MAX_BYTES + 1);
    emulator
        .ingest_documents(
            "a document past the ceiling",
            &source,
            json!([inline_text_document("renderings-oversized", &oversized)]),
        )
        .await;

    let case = "a document one byte past the ceiling";
    let reply = emulator
        .document_content(
            ACCOUNT_KEY,
            &source.knowledge_base_id,
            &source.data_source_id,
            "renderings-oversized",
            Some(json!({ "outputFormat": OUTPUT_FORMAT_EXTRACTED })),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected the extracted rendering to be served, got {} {:?}",
        reply.status,
        reply.json(case)
    );
    let answer = reply.json(case);
    let url = answer["presignedUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no presignedUrl in {answer:?}"));
    let (status, served) = emulator.follow(case, url).await;
    assert_eq!(
        status, 200,
        "case {case:?}: following the address must reach the parsed content, got {status}"
    );
    let parsed: Value = serde_json::from_slice(&served)
        .unwrap_or_else(|error| panic!("case {case:?}: expected JSON, got {error}"));
    let text = parsed["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no parsed text in {parsed:?}"));
    assert_eq!(
        text.len(),
        EXTRACTED_TEXT_MAX_BYTES,
        "case {case:?}: expected the leading {EXTRACTED_TEXT_MAX_BYTES} bytes of the text, got \
         {} of them",
        text.len()
    );
    assert!(
        oversized.starts_with(text),
        "case {case:?}: the text carried must be the document's own leading text"
    );
    assert_eq!(
        (
            parsed["textTruncated"].as_bool(),
            parsed["contentLength"].as_u64()
        ),
        (Some(true), Some(oversized.len() as u64)),
        "case {case:?}: expected the parse to say it is the leading text of a document of {} \
         bytes, got {parsed:?}",
        oversized.len()
    );
    assert_eq!(
        answer["documentContentLength"].as_u64(),
        Some(served.len() as u64),
        "case {case:?}: expected the byte count of the content the address serves ({}), got \
         {answer:?}",
        served.len()
    );
}

/// RULE (the other rendering, over the same documents): `RAW` — the rendering a read naming
/// no format takes — reports the content's OWN media type and byte count and serves the
/// document's own bytes, so the two renderings of one document are two different contents at
/// two different addresses.
#[tokio::test]
async fn the_raw_rendering_still_serves_the_document_as_it_was_ingested() {
    let emulator = Emulator::new();
    let source = seeded(&emulator, "renderings-raw").await;

    for row in rows() {
        // Both ways a read asks for the ingested document: naming the format, and naming
        // none at all.
        let bodies = [
            ("naming RAW", Some(json!({ "outputFormat": OUTPUT_FORMAT_RAW }))),
            ("naming no format", None),
        ];
        let mut addresses: Vec<String> = Vec::new();
        for (leg, body) in bodies {
            let case = format!("{} {leg}", row.case);
            let reply = emulator
                .document_content(
                    ACCOUNT_KEY,
                    &source.knowledge_base_id,
                    &source.data_source_id,
                    row.document_id,
                    body,
                )
                .await;
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected the ingested document to be served, got {} {:?}",
                reply.status,
                reply.json(&case)
            );
            let answer = reply.json(&case);
            assert_eq!(
                (
                    answer["mimeType"].as_str(),
                    answer["documentContentLength"].as_u64()
                ),
                (Some(row.raw_media_type), Some(row.content.len() as u64)),
                "case {case:?}: expected the content's own media type and byte count, got \
                 {answer:?}"
            );
            let url = answer["presignedUrl"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no presignedUrl in {answer:?}"));
            let (status, served) = emulator.follow(&case, url).await;
            assert_eq!(
                status, 200,
                "case {case:?}: following the address must reach the content, got {status}"
            );
            assert_eq!(
                served.as_ref(),
                row.content.as_slice(),
                "case {case:?}: expected the ingested bytes, got {:?}",
                String::from_utf8_lossy(&served)
            );
            addresses.push(url.to_string());
        }

        // The extracted rendering of the same document is a different content at a
        // different address, so neither read can be mistaken for the other.
        let case = format!("{} extracted beside raw", row.case);
        let extracted = emulator
            .document_content(
                ACCOUNT_KEY,
                &source.knowledge_base_id,
                &source.data_source_id,
                row.document_id,
                Some(json!({ "outputFormat": OUTPUT_FORMAT_EXTRACTED })),
            )
            .await;
        let answer = extracted.json(&case);
        let parsed_url = answer["presignedUrl"].as_str().unwrap_or_default();
        assert!(
            !parsed_url.is_empty() && !addresses.contains(&parsed_url.to_string()),
            "case {case:?}: expected the parsed rendering at an address of its own, got \
             {parsed_url:?} beside {addresses:?}"
        );
    }
}

/// RULE: the one refusal the pair of members earns is the one the model documents — a
/// `mediaId` asks for an image "instead of the document", so the only rendering such a read
/// may ask for is `RAW` — stated in the service's sentence for that pair. The same rendering
/// WITHOUT a media id is served, which is what makes the refusal about the pair.
#[tokio::test]
async fn a_rendering_other_than_raw_is_refused_only_beside_a_media_id() {
    let emulator = Emulator::new();
    let source = seeded(&emulator, "renderings-media-pair").await;
    let document = "renderings-inline-text";

    // (case, the request body, the answer it earns: `None` when it is served)
    let rows: Vec<(&str, Value, Option<String>)> = vec![
        (
            "the extracted rendering beside a media id",
            json!({ "mediaId": MEDIA_ID, "outputFormat": OUTPUT_FORMAT_EXTRACTED }),
            Some("OutputFormat EXTRACTED cannot be used when mediaId is supplied".to_string()),
        ),
        (
            // The pair's rule is about the PRESENCE of a media id beside a rendering other
            // than the ingested one, so it holds for every media id of the modelled form.
            "the extracted rendering beside another media id",
            json!({
                "mediaId": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
                "outputFormat": OUTPUT_FORMAT_EXTRACTED,
            }),
            Some("OutputFormat EXTRACTED cannot be used when mediaId is supplied".to_string()),
        ),
        (
            "the extracted rendering with no media id",
            json!({ "outputFormat": OUTPUT_FORMAT_EXTRACTED }),
            None,
        ),
    ];

    for (case, body, refused) in rows {
        let reply = emulator
            .document_content(
                ACCOUNT_KEY,
                &source.knowledge_base_id,
                &source.data_source_id,
                document,
                Some(body),
            )
            .await;
        match refused {
            Some(message) => {
                assert_eq!(
                    (reply.error_code(case).as_str(), reply.status),
                    ("ValidationException", 400),
                    "case {case:?}: expected the modelled refusal of the pair, got {} {:?}",
                    reply.status,
                    reply.json(case)
                );
                assert_eq!(
                    reply.message(case),
                    message,
                    "case {case:?}: expected the service's sentence for this class, got {:?}",
                    reply.message(case)
                );
            }
            None => assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected the rendering to be served, got {} {:?}",
                reply.status,
                reply.json(case)
            ),
        }
    }
}

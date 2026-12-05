// SPDX-License-Identifier: CC0-1.0

//! The annotation of a document is a function of the SUBMITTED TEXT alone.
//!
//! The invariant behind every rule in `annotation_reads_the_submitted_text.rs`: the
//! tags, the types, the spans and the confidences a synchronous inference call answers
//! with are computed from the text that call carries, so
//!
//! * the same document submitted twice is annotated identically — nothing a call reads
//!   changes what a later caller sees;
//! * a document carried in a BATCH is annotated exactly as the single-document operation
//!   annotates it, since batching changes only how many documents one request carries;
//! * and two documents that differ anywhere are annotated differently, so no answer is a
//!   per-shape constant the request cannot reach.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// Two documents that differ in one word, and a third that differs in every word, so an
/// answer that followed the response SHAPE rather than the text would be equal for all
/// three.
const DOCUMENTS: &[(&str, &str)] = &[
    ("a report", "The quarterly report mentions Revenue and Margin."),
    ("the same report, one word apart", "The monthly report mentions Revenue and Margin."),
    ("another document", "Analysts track the market closely."),
];

/// The `(Text, Tag)` of every token of one `DetectSyntax`-shaped answer.
fn tags(output: &Value) -> Vec<(String, String)> {
    output["SyntaxTokens"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|token| {
            (
                token["Text"].as_str().unwrap_or_default().to_string(),
                token["PartOfSpeech"]["Tag"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn the_same_document_is_annotated_identically_however_often_it_is_submitted() {
    let comprehend = Comprehend::new();

    for (case, text) in DOCUMENTS {
        let request = json!({ "Text": text, "LanguageCode": "en" });
        for operation in ["DetectSyntax", "DetectEntities", "DetectTargetedSentiment"] {
            let first = comprehend.ok(operation, &request).await;
            let again = comprehend.ok(operation, &request).await;
            assert_eq!(
                first, again,
                "case {case:?} ({operation}): the answer is a function of the submitted \
                 text, so expected the same answer twice, got {first} then {again}"
            );
        }
    }
}

#[tokio::test]
async fn a_batched_document_is_annotated_as_the_single_document_operation_annotates_it() {
    let comprehend = Comprehend::new();

    let texts: Vec<&str> = DOCUMENTS.iter().map(|(_, text)| *text).collect();
    let batched = comprehend
        .ok(
            "BatchDetectSyntax",
            &json!({ "TextList": texts, "LanguageCode": "en" }),
        )
        .await;
    let results = batched["ResultList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        results.len(),
        texts.len(),
        "expected one result per document, got {batched}"
    );

    let mut read: Vec<(&str, Vec<(String, String)>)> = Vec::new();
    for ((case, text), result) in DOCUMENTS.iter().zip(&results) {
        let single = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_eq!(
            tags(result),
            tags(&single),
            "case {case:?}: a batched document must be tagged as the single-document \
             operation tags it, got {:?}",
            tags(result)
        );
        read.push((case, tags(result)));
    }

    // Documents that differ are annotated differently: one word apart changes that
    // word's reading and nothing else, and an unrelated document shares no reading
    // sequence with them.
    let (_, first) = &read[0];
    let (_, second) = &read[1];
    assert_ne!(
        first, second,
        "two documents one word apart are not annotated alike, got {first:?}"
    );
    assert_eq!(
        first.len(),
        second.len(),
        "the two reports are written with the same number of words, got {first:?} \
         against {second:?}"
    );
    let differing = first
        .iter()
        .zip(second)
        .filter(|(left, right)| left != right)
        .count();
    assert_eq!(
        differing, 1,
        "the two reports differ in ONE word, so exactly that token's reading differs, \
         got {differing} differing tokens in {first:?} against {second:?}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! Comprehend's single-document key-phrase inference: `DetectKeyPhrases`.
//!
//! THE RULE, asserted over a SET of documents and over every value the modelled
//! `LanguageCode` enum names rather than over one recorded call: a reported key phrase is
//! a span CUT OUT OF the submitted document — `Text` is exactly the document's
//! `BeginOffset..EndOffset` characters, the spans walk the document forwards without
//! overlapping, and `Score` is the confidence of the analysis that found the phrase, in
//! `(0, 1]` — and the analysis is a function of the document and `LanguageCode` alone. One
//! document cannot be analysed differently for having been submitted alone rather than in
//! a batch, so `DetectKeyPhrases` and `BatchDetectKeyPhrases` report the SAME phrases for
//! the same document, and a document the extractor finds no phrase in is answered with an
//! empty list rather than an invented phrase.
//!
//! The documented per-document byte quota is a precondition of the request: a document
//! past it is refused with the modelled `TextSizeLimitExceededException` and the one
//! size-report sentence every real-time inference operation shares. A `LanguageCode`
//! outside the modelled enum is refused at the request-validation boundary, in the clause
//! this service states for an enumerated type — which names the member and the accepted
//! set and echoes no value the request carried; `validation_message_wording.rs` pins that
//! sentence for every operation at once.
//!
//! What a phrase IS for a language the part-of-speech tagger reads is asserted in
//! `noun_phrase_key_phrases.rs`, and the rules every language shares in `key_phrases.rs`;
//! both drive the same extractor through the batched operation.

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::ops::types::LANGUAGE_CODE_VALUES;

use crate::comprehend_client::{
    error_code, error_message, expected_text_size_message, Comprehend,
};
use crate::sync_inference::DOCUMENTS as SHARED_DOCUMENTS;

/// The quota THIS operation's own modelled member documents, in UTF-8 bytes:
/// `DetectKeyPhrasesRequest$Text` reads "A UTF-8 text string. The string must contain
/// less than 100 KB of UTF-8 encoded characters"
/// (`smithy_query(query="operation",operation="DetectKeyPhrases")`), read as a count of
/// BYTES like every quota in this crate. Written out here, from the model's prose, so the
/// suite pins the DOCUMENTED bound rather than whatever the code currently believes — the
/// batched sibling's smaller per-document quota ("The maximum size of each document is
/// 5 KB", pinned by `sync_inference_refusals.rs`) is that member's, not this one's.
const MAX_TEXT_BYTES: usize = 100_000;

/// The error code a request-validation refusal answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The documents the rule is asserted over, beside the crate's shared per-language table:
/// `(case, LanguageCode, document, whether it carries a content word to extract a phrase
/// from)`.
///
/// These add what single-document extraction generalises over and the shared table does
/// not carry: punctuation standing inside a phrase, a phrase that repeats, a one-word
/// document, a document of digits alone (a bare number is no key phrase), and a document
/// carrying no word at all.
const KEY_PHRASE_DOCUMENTS: &[(&str, &str, &str, bool)] = &[
    (
        "english invoice",
        "en",
        "Hello Zhang Wei. Your AnyCompany Financial Services, LLC credit card account \
         1111-0000-1111-0000 has a minimum payment of $24.53 that is due by July 31st.",
        true,
    ),
    (
        "english repeated phrase",
        "en",
        "The natural language processing service finds insights in documents. The \
         natural language processing service reads plain text.",
        true,
    ),
    ("english one word", "en", "Seattle", true),
    ("english digits alone", "en", "1234567890", false),
    ("english no word at all", "en", "!!! ... ???", false),
    (
        "italian apostrophe inside a phrase",
        "it",
        "Il tempo a Roma è molto bello in questo periodo dell'anno.",
        true,
    ),
];

/// Every document this suite asserts the rule over: the crate's shared per-language table
/// — one document per language it carries (every modelled `LanguageCode` but `zh-TW`,
/// which the identification engine does not tell apart and which that table therefore
/// omits; the whole enum is covered by the refusal suite below) — plus the rows above.
/// Each shared document is prose in its own language, so each carries a content word.
fn documents() -> Vec<(&'static str, &'static str, &'static str, bool)> {
    SHARED_DOCUMENTS
        .iter()
        .map(|(case, language, text)| (*case, *language, *text, true))
        .chain(KEY_PHRASE_DOCUMENTS.iter().copied())
        .collect()
}

/// The `[begin, end)` character slice of `document`, the substring a `KeyPhrase`'s offsets
/// name.
fn character_slice(document: &str, begin: usize, end: usize) -> String {
    document
        .chars()
        .skip(begin)
        .take(end.saturating_sub(begin))
        .collect()
}

/// Assert every invariant one document's `KeyPhrases` list must satisfy, and return the
/// list.
fn assert_phrases_describe_document(case: &str, document: &str, phrases: &[Value]) {
    let characters = document.chars().count();
    let mut previous_end = 0usize;
    for phrase in phrases {
        let text = phrase["Text"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected KeyPhrase.Text, got {phrase}"));
        let begin = phrase["BeginOffset"].as_u64().unwrap_or_else(|| {
            panic!("case {case:?}: expected KeyPhrase.BeginOffset, got {phrase}")
        }) as usize;
        let end = phrase["EndOffset"]
            .as_u64()
            .unwrap_or_else(|| panic!("case {case:?}: expected KeyPhrase.EndOffset, got {phrase}"))
            as usize;
        let score = phrase["Score"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: expected KeyPhrase.Score, got {phrase}"));

        assert!(
            begin < end && end <= characters,
            "case {case:?}: expected 0 <= BeginOffset < EndOffset <= {characters}, got \
             {begin}..{end} for {phrase}"
        );
        assert_eq!(
            text,
            character_slice(document, begin, end),
            "case {case:?}: KeyPhrase.Text is not the document's {begin}..{end} \
             characters, got {phrase}"
        );
        assert!(
            score > 0.0 && score <= 1.0,
            "case {case:?}: expected a Score in (0, 1], got {score} for {phrase}"
        );
        assert!(
            begin >= previous_end,
            "case {case:?}: expected the spans in order of appearance and disjoint, got \
             {begin}..{end} after a span ending at {previous_end} in {phrases:?}"
        );
        previous_end = end;
    }
}

/// The `KeyPhrases` list `DetectKeyPhrases` reports for `document` in `language`.
async fn detected(comprehend: &Comprehend, language: &str, document: &str) -> Vec<Value> {
    let output = comprehend
        .ok(
            "DetectKeyPhrases",
            &json!({ "Text": document, "LanguageCode": language }),
        )
        .await;
    output["KeyPhrases"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a KeyPhrases array, got {output}"))
        .clone()
}

#[tokio::test]
async fn every_reported_phrase_is_a_span_of_the_submitted_document() {
    let comprehend = Comprehend::new();

    for (case, language, document, has_content_word) in documents() {
        let phrases = detected(&comprehend, language, document).await;
        assert_phrases_describe_document(case, document, &phrases);
        // A document that carries a content word carries at least one key phrase; one
        // that carries none — punctuation alone, or a bare number — carries no phrase
        // rather than an invented one.
        assert_eq!(
            !phrases.is_empty(),
            has_content_word,
            "case {case:?}: expected key phrases only for a document carrying a content \
             word (has_content_word={has_content_word}), got {phrases:?}"
        );
    }
}

#[tokio::test]
async fn one_document_is_analysed_the_same_alone_as_in_a_batch() {
    let comprehend = Comprehend::new();

    for (case, language, document, _) in documents() {
        let alone = detected(&comprehend, language, document).await;
        // The same document inside a batch, and beside another document, so batching
        // cannot change what it is analysed as.
        let batched = comprehend
            .ok(
                "BatchDetectKeyPhrases",
                &json!({
                    "TextList": [document, "An unrelated sentence travels beside it."],
                    "LanguageCode": language,
                }),
            )
            .await;
        let in_batch = batched["ResultList"][0]["KeyPhrases"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected the batch result, got {batched}"))
            .clone();
        assert_eq!(
            alone, in_batch,
            "case {case:?}: one document's phrases cannot depend on how it was submitted"
        );
        // And repeating the single-document call answers the same list: the analysis
        // holds no state.
        let again = detected(&comprehend, language, document).await;
        assert_eq!(
            alone, again,
            "case {case:?}: repeating the call must answer the same phrases"
        );
    }
}

#[tokio::test]
async fn a_document_past_the_byte_quota_is_refused_before_it_is_analysed() {
    let comprehend = Comprehend::new();

    // Rows span what the rule generalises over: the documented bound itself and one byte
    // on each side of it, a length far past it, and the length the BATCHED sibling's
    // smaller per-document quota would refuse — which this operation accepts, because the
    // quota is the one its own member documents.
    let rows: &[(&str, usize, bool)] = &[
        ("the batched sibling's per-document quota", 5_000, true),
        ("one byte past the batched quota", 5_001, true),
        ("one byte under this operation's quota", MAX_TEXT_BYTES - 1, true),
        ("exactly at this operation's quota", MAX_TEXT_BYTES, true),
        ("one byte past this operation's quota", MAX_TEXT_BYTES + 1, false),
        ("the quota misread as kibibytes", 100 * 1024, false),
        ("far past the quota", 250_000, false),
    ];

    for (case, bytes, accepted) in rows {
        // Words rather than one long run, so an accepted document really is analysed.
        let document = "phrase ".repeat(bytes / 7 + 1)[..*bytes].to_string();
        let (status, response) = comprehend
            .call(
                "DetectKeyPhrases",
                &json!({ "Text": document, "LanguageCode": "en" }),
            )
            .await;
        if *accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a document within the quota is analysed, got {status}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "TextSizeLimitExceededException",
            "case {case:?}: expected the modelled size error, got {response}"
        );
        assert_eq!(
            error_message(&response),
            expected_text_size_message(MAX_TEXT_BYTES, *bytes),
            "case {case:?}: unexpected size-report sentence, got {response}"
        );
        assert!(
            response.get("KeyPhrases").is_none(),
            "case {case:?}: a refused call carries no phrases, got {response}"
        );
    }
}

#[tokio::test]
async fn a_language_outside_the_modelled_enum_is_refused_without_echoing_it() {
    let comprehend = Comprehend::new();

    // Rows span codes outside the modelled set in the forms a client sends them: a
    // well-formed code of another language, one that differs from a modelled code only in
    // case, a regional variant of a modelled one, and a string that is no language code.
    for rejected in ["nl", "EN", "en-GB", "klingon"] {
        let (status, response) = comprehend
            .call(
                "DetectKeyPhrases",
                &json!({ "Text": "Quarterly report attached.", "LanguageCode": rejected }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {rejected:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            VALIDATION_EXCEPTION,
            "case {rejected:?}: expected {VALIDATION_EXCEPTION}, got {response}"
        );
        let message = error_message(&response);
        // The clause names the MEMBER and the accepted set, and echoes no value the
        // request carried.
        assert!(
            message.contains("Value at 'languageCode' failed to satisfy constraint:"),
            "case {rejected:?}: the clause must name the member without a value, got \
             {message:?}"
        );
        assert!(
            !message.contains(&format!("'{rejected}'")),
            "case {rejected:?}: the refusal echoed the rejected value: {message:?}"
        );
        for accepted in LANGUAGE_CODE_VALUES {
            assert!(
                message.contains(accepted),
                "case {rejected:?}: the accepted set must name {accepted:?}, got \
                 {message:?}"
            );
        }
    }

    // The other side of the rule: every code the enum DOES name is analysed rather than
    // refused for its language.
    for accepted in LANGUAGE_CODE_VALUES {
        let (status, response) = comprehend
            .call(
                "DetectKeyPhrases",
                &json!({ "Text": "Quarterly report attached.", "LanguageCode": accepted }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {accepted:?}: a modelled language is analysed, got {status}: {response}"
        );
    }
}

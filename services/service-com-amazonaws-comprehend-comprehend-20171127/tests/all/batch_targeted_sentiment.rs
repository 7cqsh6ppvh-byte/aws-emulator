// SPDX-License-Identifier: CC0-1.0

//! Comprehend's batched targeted-sentiment inference: `BatchDetectTargetedSentiment`.
//!
//! The rule these suites assert, over a TABLE of batches rather than one recorded
//! request: a batch answers one entry per submitted document, carrying that
//! document's zero-based position in `TextList` as `Index` and the entities of THAT
//! document alone — the same entities the single-document sibling
//! `DetectTargetedSentiment` reports for the same text — so batching changes how many
//! documents one request carries and never what any of them is analysed into, and
//! submitting the same documents in another order moves each document's answer to its
//! new position instead of changing it.
//!
//! The documented quotas are preconditions OF THE REQUEST: a document is measured in
//! UTF-8 BYTES rather than characters, and a batch carrying one past the quota, or
//! more documents than the count quota, is refused whole.

use serde_json::{json, Value};
use service_com_amazonaws_comprehend_comprehend_20171127::ops::types::{
    LANGUAGE_CODE_VALUES, SENTIMENT_TYPE_VALUES, TARGETED_SENTIMENT_ENTITY_TYPE_VALUES,
};

use crate::comprehend_client::{error_code, error_message, expected_text_size_message, Comprehend};

/// The operation under test.
const OPERATION: &str = "BatchDetectTargetedSentiment";

/// The single-document sibling a batch has to agree with, document by document.
const SINGLE: &str = "DetectTargetedSentiment";

/// The documented ceiling on the number of documents in one batch, from
/// `BatchDetectTargetedSentimentRequest$TextList` ("The list can contain a maximum of
/// 25 documents") and from the `BatchSizeLimitExceededException` the operation
/// declares ("The number of documents in the request exceeds the limit of 25").
const MAX_BATCH_DOCUMENTS: usize = 25;

/// The documented ceiling on each document in a batch, in UTF-8 bytes: the
/// per-document real-time quota the whole batch family enforces
/// (`crate::state::REALTIME_TEXT_QUOTA_BYTES`), which the member documentation rounds
/// to "The maximum size of each document is 5 KB" and states of the "UTF-8 encoded
/// text of the input documents".
const MAX_DOCUMENT_BYTES: usize = 5_000;

/// The one language targeted sentiment reads, from
/// `BatchDetectTargetedSentimentRequest$LanguageCode`: "Currently, English is the only
/// supported language."
const ANALYSED_LANGUAGE: &str = "en";

/// Documents spanning what the per-document rule generalises over: how many entities
/// a document mentions, which rule places a mention (a name, a legal-entity suffix,
/// an honorific, a calendar name, a numeral, a pronoun), how many sentences it has,
/// which script it is written in, and a document with no mention at all.
const DOCUMENTS: &[(&str, &str)] = &[
    ("one proper noun", "Acme shipped the parcel on time."),
    (
        "one name mentioned twice",
        "Amazon refunded the fee. Amazon apologised for the delay.",
    ),
    (
        "a name and a pronoun",
        "Maria rewrote the parser. She was brilliant about it.",
    ),
    (
        "legal-entity suffix",
        "Initech Inc. shipped a terrible release.",
    ),
    (
        "honorific and name",
        "Dr Okonkwo explained the diagnosis very clearly.",
    ),
    (
        "calendar name and numeral",
        "The invoice arrived in March 2024 and the total was 1,250.",
    ),
    (
        "multi-byte characters before the mention",
        "The café was lovely and Zoë was wonderful to us.",
    ),
    ("no words at all", "!!! ... ???"),
    ("one character", "a"),
];

/// The request body carrying `text_list`.
fn body(text_list: &[&str]) -> Value {
    json!({ "TextList": text_list, "LanguageCode": ANALYSED_LANGUAGE })
}

/// The batch built by taking `size` documents from [`DOCUMENTS`], cycling when the
/// batch is longer than the table.
fn batch_of(size: usize) -> Vec<&'static str> {
    (0..size)
        .map(|position| DOCUMENTS[position % DOCUMENTS.len()].1)
        .collect()
}

/// The `ResultList` of a successful call, asserted to carry one entry per submitted
/// document with that document's own `Index`.
async fn aligned_results(
    comprehend: &Comprehend,
    case: &str,
    text_list: &[&str],
) -> Vec<Value> {
    let output = comprehend.ok(OPERATION, &body(text_list)).await;

    let results = output["ResultList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ResultList array, got {output}"))
        .clone();
    assert_eq!(
        results.len(),
        text_list.len(),
        "case {case:?}: expected one result per submitted document, got {results:?}"
    );
    assert_eq!(
        output["ErrorList"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: an accepted batch leaves no document unanalysed, got {output}"
    );

    for (position, item) in results.iter().enumerate() {
        let index = item["Index"].as_i64().unwrap_or_else(|| {
            panic!("case {case:?}: expected an Index on the result at position {position}: {item}")
        });
        assert_eq!(
            index, position as i64,
            "case {case:?}: expected the result at position {position} to carry Index \
             {position}, got {index} in {item}"
        );
        assert!(
            item["Entities"].is_array(),
            "case {case:?}: expected an Entities array at position {position}, got {item}"
        );
    }

    results
}

/// The `Entities` the single-document sibling reports for `text`.
async fn single_document_entities(comprehend: &Comprehend, text: &str) -> Value {
    let output = comprehend
        .ok(SINGLE, &json!({ "Text": text, "LanguageCode": ANALYSED_LANGUAGE }))
        .await;
    output["Entities"].clone()
}

#[tokio::test]
async fn every_document_gets_one_result_carrying_its_own_index_and_its_own_entities() {
    let comprehend = Comprehend::new();

    // Batch sizes spanning the modelled range: the `@length` floor of 1, a pair, a
    // batch longer than the document table, and the documented ceiling of 25.
    for size in [1usize, 2, 11, MAX_BATCH_DOCUMENTS] {
        let text_list = batch_of(size);
        let case = format!("{size} documents");
        let results = aligned_results(&comprehend, &case, &text_list).await;

        for (position, text) in text_list.iter().enumerate() {
            let expected = single_document_entities(&comprehend, text).await;
            assert_eq!(
                results[position]["Entities"], expected,
                "case {case:?}: the entities at position {position} are not the ones \
                 {SINGLE} reports for {text:?}, got {}",
                results[position]
            );
        }
    }
}

#[tokio::test]
async fn each_reported_mention_is_its_own_documents_substring() {
    let comprehend = Comprehend::new();

    // One batch carrying every document of the table, so each case's offsets are
    // checked against ITS document rather than against the batch.
    let text_list = batch_of(DOCUMENTS.len());
    let results = aligned_results(&comprehend, "the whole document table", &text_list).await;

    for ((label, text), item) in DOCUMENTS.iter().zip(results.iter()) {
        let characters: Vec<char> = text.chars().collect();
        let entities = item["Entities"].as_array().cloned().unwrap_or_default();

        for (entity_index, entity) in entities.iter().enumerate() {
            let mentions = entity["Mentions"].as_array().cloned().unwrap_or_default();
            assert!(
                !mentions.is_empty(),
                "case {label:?}: entity {entity_index} reports no mention at all: {entity}"
            );

            for (mention_index, mention) in mentions.iter().enumerate() {
                let at = format!("case {label:?}: entity {entity_index} mention {mention_index}");
                let kind = mention["Type"].as_str().unwrap_or_default();
                assert!(
                    TARGETED_SENTIMENT_ENTITY_TYPE_VALUES.contains(&kind),
                    "{at}: reports {kind:?}, which is not a modelled \
                     TargetedSentimentEntityType value: {mention}"
                );
                let begin = mention["BeginOffset"].as_i64().unwrap_or(-1);
                let end = mention["EndOffset"].as_i64().unwrap_or(-1);
                assert!(
                    begin >= 0 && end > begin && end as usize <= characters.len(),
                    "{at}: expected 0 <= BeginOffset < EndOffset <= {} characters, got \
                     [{begin}, {end}) in {mention}",
                    characters.len()
                );

                let slice: String = characters[begin as usize..end as usize].iter().collect();
                assert_eq!(
                    mention["Text"].as_str().unwrap_or_default(),
                    slice,
                    "{at}: Text is not this document's substring at [{begin}, {end}), which \
                     is {slice:?}"
                );

                let sentiment = mention["MentionSentiment"]["Sentiment"]
                    .as_str()
                    .unwrap_or_default();
                assert!(
                    SENTIMENT_TYPE_VALUES.contains(&sentiment),
                    "{at}: {sentiment:?} is not a modelled SentimentType value: {mention}"
                );

                for score_member in ["Score", "GroupScore"] {
                    let score = mention[score_member].as_f64().unwrap_or(-1.0);
                    assert!(
                        score > 0.0 && score <= 1.0,
                        "{at}: expected {score_member} in (0, 1], got {score} in {mention}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn results_follow_their_documents_across_a_reorder() {
    let comprehend = Comprehend::new();

    let documents = batch_of(DOCUMENTS.len());
    let submitted: Vec<Value> = aligned_results(&comprehend, "submission order", &documents)
        .await
        .iter()
        .map(|item| item["Entities"].clone())
        .collect();

    // Orders spanning what the rule generalises over: reversed, rotated by one, two
    // documents swapped, a subset, and one document submitted twice.
    let reversed: Vec<usize> = (0..documents.len()).rev().collect();
    let rotated: Vec<usize> = (1..documents.len()).chain(0..1).collect();
    let mut swapped: Vec<usize> = (0..documents.len()).collect();
    swapped.swap(0, documents.len() - 1);
    let orders: Vec<(&str, Vec<usize>)> = vec![
        ("reversed", reversed),
        ("rotated by one", rotated),
        ("first and last swapped", swapped),
        ("a subset", vec![3, 1, 6]),
        ("one document twice", vec![2, 5, 2]),
    ];

    for (label, order) in orders {
        let text_list: Vec<&str> = order.iter().map(|from| documents[*from]).collect();
        let results = aligned_results(&comprehend, label, &text_list).await;

        for (position, from) in order.iter().enumerate() {
            assert_eq!(
                results[position]["Entities"], submitted[*from],
                "case {label:?}: the result at position {position} must carry the entities \
                 of the document submitted there ({:?}, submitted at position {from} in the \
                 original order), got {}",
                text_list[position], results[position]
            );
        }
    }
}

#[tokio::test]
async fn repeating_a_batch_answers_the_same_entities() {
    let comprehend = Comprehend::new();

    // The answer is a function of the request alone, so nothing a later caller reads
    // is changed by the call.
    let text_list = batch_of(4);
    let first = comprehend.ok(OPERATION, &body(&text_list)).await;
    let second = comprehend.ok(OPERATION, &body(&text_list)).await;
    assert_eq!(
        first, second,
        "case \"repeated batch\": expected the same answer twice, got {first} then {second}"
    );
}

#[tokio::test]
async fn a_documents_size_is_counted_in_utf8_bytes_not_characters() {
    let comprehend = Comprehend::new();

    // Rows span what the rule generalises over: the character width of the script the
    // document is written in (1, 2, 3 and 4 UTF-8 bytes per character), the quota
    // exactly, one character past it, and a document whose CHARACTER count is well
    // under the quota while its byte count is past it.
    let filler = [
        ("ASCII", 'a', 1usize),
        ("two-byte Latin", 'é', 2),
        ("three-byte CJK", '語', 3),
        ("four-byte emoji", '😀', 4),
    ];

    for (script, character, width) in filler {
        // The largest whole number of these characters that fits the byte quota, and
        // one character more.
        let fitting = MAX_DOCUMENT_BYTES / width;
        for characters in [fitting, fitting + 1] {
            let document: String = std::iter::repeat_n(character, characters).collect();
            let bytes = document.len();
            let case = format!("{script}: {characters} characters, {bytes} bytes");

            let (status, response) = comprehend
                .call(OPERATION, &body(&["Acme was wonderful.", &document]))
                .await;

            if bytes > MAX_DOCUMENT_BYTES {
                assert_eq!(
                    status, 400,
                    "case {case:?}: past the {MAX_DOCUMENT_BYTES} byte quota, expected 400, \
                     got {status}: {response}"
                );
                assert_eq!(
                    error_code(&response),
                    "TextSizeLimitExceededException",
                    "case {case:?}: expected TextSizeLimitExceededException, got {response}"
                );
                assert_eq!(
                    error_message(&response),
                    expected_text_size_message(MAX_DOCUMENT_BYTES, bytes),
                    "case {case:?}: the refusal must name the quota and this document's \
                     UTF-8 byte length, got {response}"
                );
                assert!(
                    response.get("ResultList").is_none(),
                    "case {case:?}: a refused batch carries no partial ResultList, got \
                     {response}"
                );
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: inside the {MAX_DOCUMENT_BYTES} byte quota, expected 200, \
                     got {status}: {response}"
                );
                assert_eq!(
                    response["ResultList"].as_array().map(Vec::len),
                    Some(2),
                    "case {case:?}: expected one result per submitted document, got {response}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_batch_past_the_documented_document_count_is_refused_whole() {
    let comprehend = Comprehend::new();

    // The documented ceiling, one document past it, and twice it.
    for size in [
        MAX_BATCH_DOCUMENTS,
        MAX_BATCH_DOCUMENTS + 1,
        MAX_BATCH_DOCUMENTS * 2,
    ] {
        let text_list = batch_of(size);
        let (status, response) = comprehend.call(OPERATION, &body(&text_list)).await;
        let case = format!("{size} documents");

        if size > MAX_BATCH_DOCUMENTS {
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status}: {response}"
            );
            assert_eq!(
                error_code(&response),
                "BatchSizeLimitExceededException",
                "case {case:?}: expected BatchSizeLimitExceededException, got {response}"
            );
            // The message states the quota that was broken and nothing about the
            // request that broke it, so it reads identically for every batch size.
            assert_eq!(
                error_message(&response),
                format!(
                    "Please use a smaller number of items in a single batch. Maximum batch \
                     size is {MAX_BATCH_DOCUMENTS}."
                ),
                "case {case:?}: unexpected refusal sentence in {response}"
            );
            assert!(
                response.get("ResultList").is_none(),
                "case {case:?}: a refused batch carries no partial ResultList, got {response}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
        }
    }
}

#[tokio::test]
async fn a_language_outside_the_set_targeted_sentiment_reads_is_refused() {
    let comprehend = Comprehend::new();

    // Every value the modelled `LanguageCode` enum names, so the row the operation
    // admits and every row it does not are both covered.
    for code in LANGUAGE_CODE_VALUES {
        let (status, response) = comprehend
            .call(
                OPERATION,
                &json!({ "TextList": ["Acme was wonderful."], "LanguageCode": code }),
            )
            .await;

        if *code == ANALYSED_LANGUAGE {
            assert_eq!(
                status, 200,
                "case {code:?}: the language targeted sentiment reads, expected 200, got \
                 {status}: {response}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {code:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {code:?}: a value outside the operation's own set is a request-validation \
             refusal, got {response}"
        );
        assert_eq!(
            error_message(&response),
            format!(
                "Value '{code}' at 'languageCode'failed to satisfy constraint: Member must \
                 satisfy enum value set: [{ANALYSED_LANGUAGE}]"
            ),
            "case {code:?}: unexpected refusal sentence in {response}"
        );
    }
}

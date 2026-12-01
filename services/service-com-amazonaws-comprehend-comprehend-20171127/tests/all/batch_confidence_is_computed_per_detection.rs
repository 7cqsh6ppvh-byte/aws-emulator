// SPDX-License-Identifier: CC0-1.0

//! What the `BatchDetect*` family reports as a CONFIDENCE, as the ONE convention the
//! whole synchronous-inference layer follows rather than as one recorded answer.
//!
//! Every confidence-valued member these operations report is one tally over the
//! material the detection it reports on was made from, weighed against the reading no
//! evidence closes off. Three consequences, asserted here over tables rather than over
//! a single document:
//!
//! 1. STRICTLY INSIDE `(0, 1)`. No evidence closes off the reading that the analysis is
//!    wrong, and none supports a reading the material says nothing about, so neither
//!    bound is ever reported: not a part-of-speech `Score` of exactly 1, and not a
//!    `SentimentScore` member of exactly 0.
//! 2. COMPUTED FROM THAT DETECTION IN THAT DOCUMENT. A batch is a fan-out, so the
//!    confidences an entry carries are the ones the single-document operation returns
//!    for the same text, and a document's answer does not depend on which position of
//!    the batch it rode in.
//! 3. NEVER A LITERAL THE RESPONSE PATH SUPPLIES. Two detections whose material differs
//!    are reported differently, within one document and across the documents of one
//!    batch, so a client can rank them.
//!
//! The rows of each table differ along what the rule generalises over — the language,
//! the amount of material, how much of it the analysis settles, and the polarity the
//! document carries — and no assertion compares a number with a recorded answer: each
//! one is a relation between answers this emulator computed.

use serde_json::{json, Value};

use crate::batch_inference_calibration::{batch_results, distinct};
use crate::comprehend_client::Comprehend;

/// Every `Score` of `member` in one batch entry, in report order.
fn scores_of(case: &str, entry: &Value, member: &str) -> Vec<f64> {
    entry[member]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} array, got {entry}"))
        .iter()
        .map(|detection| {
            detection["Score"]
                .as_f64()
                .or_else(|| detection["PartOfSpeech"]["Score"].as_f64())
                .unwrap_or_else(|| panic!("case {case:?}: expected a Score, got {detection}"))
        })
        .collect()
}

/// Assert every confidence of `values` lies strictly inside `(0, 1)`.
fn inside_the_open_interval(case: &str, member: &str, values: &[f64]) {
    for value in values {
        assert!(
            *value > 0.0 && *value < 1.0,
            "case {case:?}: expected every {member} confidence strictly inside (0, 1), \
             got {value} in {values:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 1. BatchDetectDominantLanguage
// ---------------------------------------------------------------------------

/// `(case, document)`. The rows differ along the language and script the document is
/// written in and along how much material the identification can rest on: a long
/// sentence, a short one, the same language again at a different length, and a
/// non-Latin script.
const LANGUAGE_DOCUMENTS: &[(&str, &str)] = &[
    (
        "a long english paragraph",
        "Good afternoon, and thank you for the detailed report you sent yesterday. The \
         weather in London is rather pleasant today, so the team will meet in the park.",
    ),
    (
        "a short english sentence",
        "The flight was delayed again.",
    ),
    (
        "a long german paragraph",
        "Guten Tag, und vielen Dank für den ausführlichen Bericht von gestern. Das \
         Wetter in Berlin ist heute sehr schön, deshalb trifft sich das Team im Park.",
    ),
    (
        "a short french sentence",
        "Le train est arrivé en retard ce matin.",
    ),
    (
        "a japanese sentence",
        "こんにちは、今日はお元気ですか。東京の天気はとても良いです。",
    ),
];

#[tokio::test]
async fn every_dominant_language_confidence_is_its_own_documents() {
    let comprehend = Comprehend::new();
    let text_list: Vec<&str> = LANGUAGE_DOCUMENTS
        .iter()
        .map(|(_, document)| *document)
        .collect();
    let results = batch_results(
        &comprehend,
        "BatchDetectDominantLanguage",
        &json!({ "TextList": text_list }),
    )
    .await;

    let mut leading: Vec<(&str, f64)> = Vec::new();
    for (position, (case, document)) in LANGUAGE_DOCUMENTS.iter().enumerate() {
        let batched = scores_of(case, &results[position], "Languages");
        assert!(
            !batched.is_empty(),
            "case {case:?}: expected the document's candidates, got {}",
            results[position]
        );
        inside_the_open_interval(case, "Languages[*].Score", &batched);

        // 2. The batch is a fan-out of the single-document identification: the same
        // text submitted alone is answered with the same confidences, to every digit.
        let single = comprehend
            .ok("DetectDominantLanguage", &json!({ "Text": document }))
            .await;
        let alone: Vec<f64> = single["Languages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|language| language["Score"].as_f64().unwrap_or(f64::NAN))
            .collect();
        assert_eq!(
            batched, alone,
            "case {case:?}: a batched document is identified by the same path as a \
             single one, so expected {alone:?}, got {batched:?}"
        );
        leading.push((case, batched[0]));
    }

    // 3. The documents of ONE batch are reported apart: the confidence follows each
    // document's own material, so a client ranking the batch reads an ordering.
    let values: Vec<f64> = leading.iter().map(|(_, score)| *score).collect();
    assert_eq!(
        distinct(values.iter().copied()),
        values.len(),
        "expected one confidence per document rather than a shared magnitude, got \
         {leading:?}"
    );

    // And the ordering is evidence-shaped: the same language identified from a
    // paragraph is reported above the same language identified from one short sentence.
    let of = |case: &str| -> f64 {
        leading
            .iter()
            .find(|(name, _)| *name == case)
            .map_or(f64::NAN, |(_, score)| *score)
    };
    let long = of("a long english paragraph");
    let short = of("a short english sentence");
    assert!(
        long > short,
        "expected the identification resting on a paragraph to be reported above the \
         one resting on a short sentence, got {long} against {short}"
    );
}

// ---------------------------------------------------------------------------
// 2. BatchDetectKeyPhrases
// ---------------------------------------------------------------------------

/// `(case, document, the phrase whose confidence the row names, whether every word of
/// that phrase is a word the analysis SETTLES)`.
///
/// The rows differ along the material a phrase rests on: a long compound every word of
/// which one word class claims, a short one, and a phrase headed by a gerund whose
/// verbal reading the position it stands in only prefers against — which is what a
/// confidence that follows the span has to separate.
const KEY_PHRASE_DOCUMENTS: &[(&str, &str, &str, bool)] = &[
    (
        "a long settled noun phrase",
        "The quarterly compliance report covers the invoice.",
        "The quarterly compliance",
        true,
    ),
    (
        "a short settled noun phrase",
        "The report covers the invoice.",
        "The report",
        true,
    ),
    (
        "a phrase headed by a gerund the position only prefers",
        "The language processing service works.",
        "The language processing service",
        false,
    ),
];

#[tokio::test]
async fn every_key_phrase_confidence_is_its_own_spans() {
    let comprehend = Comprehend::new();
    let text_list: Vec<&str> = KEY_PHRASE_DOCUMENTS
        .iter()
        .map(|(_, document, _, _)| *document)
        .collect();
    let results = batch_results(
        &comprehend,
        "BatchDetectKeyPhrases",
        &json!({ "TextList": text_list, "LanguageCode": "en" }),
    )
    .await;

    let mut named: Vec<(&str, bool, f64)> = Vec::new();
    for (position, (case, document, phrase, settled)) in KEY_PHRASE_DOCUMENTS.iter().enumerate() {
        let entry = &results[position];
        let confidences = scores_of(case, entry, "KeyPhrases");
        inside_the_open_interval(case, "KeyPhrases[*].Score", &confidences);

        // 2. A document's phrases do not depend on the position it rode in: the same
        // document submitted on its own comes back with the same spans and the same
        // confidences.
        let alone = batch_results(
            &comprehend,
            "BatchDetectKeyPhrases",
            &json!({ "TextList": [document], "LanguageCode": "en" }),
        )
        .await;
        assert_eq!(
            entry["KeyPhrases"], alone[0]["KeyPhrases"],
            "case {case:?}: a document's key phrases are its own, so expected {}, got {}",
            alone[0]["KeyPhrases"],
            entry["KeyPhrases"]
        );

        let reported = entry["KeyPhrases"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .find(|candidate| candidate["Text"].as_str() == Some(*phrase))
            .and_then(|candidate| candidate["Score"].as_f64())
            .unwrap_or_else(|| panic!("case {case:?}: no phrase {phrase:?} in {entry}"));
        named.push((case, *settled, reported));
    }

    // 3. A phrase resting on a word whose other reading the analysis left LIVE is
    // reported materially below one every word of which it settles — the separation a
    // client thresholds on, which a confidence drawn from a per-shape ladder erases.
    let settled: Vec<(&str, f64)> = named
        .iter()
        .filter(|(_, settled, _)| *settled)
        .map(|(case, _, score)| (*case, *score))
        .collect();
    let live: Vec<(&str, f64)> = named
        .iter()
        .filter(|(_, settled, _)| !*settled)
        .map(|(case, _, score)| (*case, *score))
        .collect();
    for (settled_case, settled_score) in &settled {
        for (live_case, live_score) in &live {
            assert!(
                settled_score > live_score,
                "case {settled_case:?} vs {live_case:?}: expected a phrase every word of \
                 which the analysis settles above one resting on a live reading, got \
                 {settled_score} against {live_score}"
            );
        }
    }
    // Two phrases the analysis settles are still reported apart, by the material each
    // of them covers.
    let values: Vec<f64> = settled.iter().map(|(_, score)| *score).collect();
    assert_eq!(
        distinct(values.iter().copied()),
        values.len(),
        "expected each settled phrase to be reported from its own span rather than from \
         one shared value, got {settled:?}"
    );
}

// ---------------------------------------------------------------------------
// 3. BatchDetectSentiment
// ---------------------------------------------------------------------------

/// The four modelled members of `SentimentScore`.
const SENTIMENT_MEMBERS: &[&str] = &["Positive", "Negative", "Neutral", "Mixed"];

/// `(case, document, whether the engine reads a DIRECTION in the document)`. The rows
/// differ along the polarity the document carries and how much of it does: plain fact,
/// one evaluative word, a run of them, the other direction, and both directions at
/// once.
const SENTIMENT_DOCUMENTS: &[(&str, &str, bool)] = &[
    (
        "plain fact",
        "The invoice was issued on Tuesday and filed the same afternoon.",
        false,
    ),
    (
        "one positive word",
        "The release notes were helpful.",
        true,
    ),
    (
        "several positive words",
        "Wonderful, excellent work — the release was delightful and the team was superb.",
        true,
    ),
    (
        "several negative words",
        "Terrible, awful work — the release was dreadful and the outage was appalling.",
        true,
    ),
    (
        "both polarities at once",
        "The food was delicious but the service was terrible.",
        true,
    ),
];

#[tokio::test]
async fn every_sentiment_member_is_a_room_the_document_leaves() {
    let comprehend = Comprehend::new();
    let text_list: Vec<&str> = SENTIMENT_DOCUMENTS
        .iter()
        .map(|(_, document, _)| *document)
        .collect();
    let results = batch_results(
        &comprehend,
        "BatchDetectSentiment",
        &json!({ "TextList": text_list, "LanguageCode": "en" }),
    )
    .await;

    let mut by_member: Vec<(&str, Vec<(&str, f64)>)> = Vec::new();
    for (position, (case, document, directed)) in SENTIMENT_DOCUMENTS.iter().enumerate() {
        let entry = &results[position];
        let members: Vec<(&str, f64)> = SENTIMENT_MEMBERS
            .iter()
            .map(|member| {
                let score = entry["SentimentScore"][member].as_f64().unwrap_or_else(|| {
                    panic!("case {case:?}: expected SentimentScore.{member}, got {entry}")
                });
                (*member, score)
            })
            .collect();

        // 1. Four confidences of ONE distribution, none of them a bound: a reading the
        // document's material says nothing about keeps the room a missed word leaves
        // it, rather than the flat 0 of an impossible reading.
        let total: f64 = members.iter().map(|(_, score)| score).sum();
        assert!(
            (total - 1.0).abs() < 1e-5,
            "case {case:?}: the four confidences are one distribution, so they sum to 1, \
             got {total} from {entry}"
        );
        inside_the_open_interval(
            case,
            "SentimentScore",
            &members.iter().map(|(_, score)| *score).collect::<Vec<f64>>(),
        );

        // The members the verdict leaves are rooms THIS document leaves those
        // readings, so they are ordered by what it says: `MIXED` asks for a word of
        // each polarity to have been missed, so it stays below either signed room — and
        // where the engine reads a direction in the document, the two signed rooms are
        // reported apart, so a client comparing them reads the document's lean rather
        // than one shared floor.
        let verdict = entry["Sentiment"].as_str().unwrap_or_default().to_string();
        let member = |name: &str| -> f64 {
            members
                .iter()
                .find(|(reported, _)| *reported == name)
                .map_or(f64::NAN, |(_, score)| *score)
        };
        if verdict != "MIXED" {
            let signed = member("Positive").min(member("Negative"));
            assert!(
                member("Mixed") < signed,
                "case {case:?}: MIXED asks for a word of each polarity to have been \
                 missed, so expected it below the narrower signed room {signed}, got {}",
                member("Mixed")
            );
        }
        if *directed {
            let residuals: Vec<f64> = members
                .iter()
                .filter(|(reported, _)| !verdict.eq_ignore_ascii_case(reported))
                .map(|(_, score)| *score)
                .collect();
            assert_eq!(
                distinct(residuals.iter().copied()),
                residuals.len(),
                "case {case:?}: expected the residual members to be reported apart, got \
                 {residuals:?} in {entry}"
            );
        }

        // 2. The batch is a fan-out of the single-document scorer.
        let single = comprehend
            .ok(
                "DetectSentiment",
                &json!({ "Text": document, "LanguageCode": "en" }),
            )
            .await;
        assert_eq!(
            entry["SentimentScore"], single["SentimentScore"],
            "case {case:?}: a batched document is scored by the same path as a single \
             one, so expected {}, got {}",
            single["SentimentScore"], entry["SentimentScore"]
        );
        by_member.push((case, members));
    }

    // 3. The same member across two documents is not one literal: it is the room each
    // document leaves that reading, which is what a client comparing documents reads.
    for member in SENTIMENT_MEMBERS {
        let across: Vec<f64> = by_member
            .iter()
            .map(|(_, members)| {
                members
                    .iter()
                    .find(|(name, _)| name == member)
                    .map_or(f64::NAN, |(_, score)| *score)
            })
            .collect();
        assert_eq!(
            distinct(across.iter().copied()),
            across.len(),
            "expected SentimentScore.{member} to differ between the documents of one \
             batch, got {across:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 4. BatchDetectSyntax
// ---------------------------------------------------------------------------

/// `(case, document, the token whose other reading stays LIVE in it)`.
///
/// The rows differ along the construction the document writes and along the length of
/// the words the analysis settles, which is the material a per-token confidence rests
/// on.
const SYNTAX_DOCUMENTS: &[(&str, &str, &str)] = &[
    (
        "a word two classes claim that no position settles",
        "The dog barks after dark.",
        "after",
    ),
    (
        "a gerund the position only prefers one reading of",
        "The language processing service works.",
        "processing",
    ),
];

#[tokio::test]
async fn every_part_of_speech_confidence_is_its_own_tokens() {
    let comprehend = Comprehend::new();
    let text_list: Vec<&str> = SYNTAX_DOCUMENTS
        .iter()
        .map(|(_, document, _)| *document)
        .collect();
    let results = batch_results(
        &comprehend,
        "BatchDetectSyntax",
        &json!({ "TextList": text_list, "LanguageCode": "en" }),
    )
    .await;

    for (position, (case, document, live)) in SYNTAX_DOCUMENTS.iter().enumerate() {
        let entry = &results[position];
        let confidences = scores_of(case, entry, "SyntaxTokens");
        assert!(
            !confidences.is_empty(),
            "case {case:?}: expected the document's tokens, got {entry}"
        );
        // 1. The tagger's own evidence never closes off the reading that it read the
        // token wrongly, so no token is reported at the certainty 1 — not the ones a
        // single word class claims either.
        inside_the_open_interval(case, "SyntaxTokens[*].PartOfSpeech.Score", &confidences);

        // 2. The batch is a fan-out of the single-document tagger.
        let single = comprehend
            .ok(
                "DetectSyntax",
                &json!({ "Text": document, "LanguageCode": "en" }),
            )
            .await;
        assert_eq!(
            entry["SyntaxTokens"], single["SyntaxTokens"],
            "case {case:?}: a batched document is tagged by the same path as a single \
             one, so expected {}, got {}",
            single["SyntaxTokens"], entry["SyntaxTokens"]
        );

        // 3. The tokens whose class nothing contests are not one shared literal: each
        // is reported at what its OWN material leaves, so two words of different
        // length come back apart — and the token one of whose readings stays live is
        // reported below every one of them.
        let of = |word: &str| -> f64 {
            entry["SyntaxTokens"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .find(|token| token["Text"].as_str() == Some(word))
                .and_then(|token| token["PartOfSpeech"]["Score"].as_f64())
                .unwrap_or_else(|| panic!("case {case:?}: no token {word:?} in {entry}"))
        };
        let contested = of(live);
        let uncontested: Vec<f64> = entry["SyntaxTokens"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|token| token["Text"].as_str() != Some(*live))
            .filter(|token| {
                token["Text"]
                    .as_str()
                    .is_some_and(|text| text.chars().any(char::is_alphabetic))
            })
            .map(|token| token["PartOfSpeech"]["Score"].as_f64().unwrap_or(f64::NAN))
            .collect();
        assert!(
            distinct(uncontested.iter().copied()) > 1,
            "case {case:?}: expected the tokens nothing contests to be reported from \
             their own material rather than from one shared literal, got {uncontested:?}"
        );
        for score in &uncontested {
            assert!(
                *score > contested,
                "case {case:?}: expected {live:?}, one of whose readings stays live, to \
                 be reported below every token nothing contests, got {contested} against \
                 {score}"
            );
        }
    }
}

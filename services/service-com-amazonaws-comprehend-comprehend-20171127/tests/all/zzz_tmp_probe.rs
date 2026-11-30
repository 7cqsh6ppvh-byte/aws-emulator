// SPDX-License-Identifier: CC0-1.0

//! One document read by the single-document analysers, and what their CONFIDENCES add
//! up to over the whole of it, pinned as a baseline.
//!
//! `displaced_reading_confidences.rs` asserts the rule each confidence follows, one
//! kind of evidence at a time; this one reads a whole document through the analysers
//! that score every unit of it — `DetectSyntax` scores each token, and
//! `DetectTargetedSentiment` each mention and each grouping — and pins what a caller
//! that FILTERS on those confidences sees: that the values spread over the document's
//! own units instead of arriving as one saturated literal per response shape, which is
//! what a rule asserted on a short sentence cannot show.
//!
//! It is the confidence counterpart of `zz_probe.rs`, which pins the discrete parts
//! (the tags, the spans, the types) of the same analysers' answers.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// One document carrying a company name followed by a product of its own, a nominal
/// compound, a relative clause, a personal name in running text, an employer, a city,
/// an e-mail address and a date — so every rule that decides a token's class, and
/// every rule that places or groups a mention, fires somewhere in it.
const DOCUMENT: &str = "Amazon Comprehend is a natural language processing service \
                        that uses machine learning to find insights and relationships \
                        in text. John Smith works at Example Corp in Seattle. You can \
                        reach him at john.smith@example.com for more details today.";

/// An English single-document request carrying [`DOCUMENT`].
fn request() -> Value {
    json!({ "Text": DOCUMENT, "LanguageCode": "en" })
}

/// The threshold a caller gates a per-token decision on ("accept a tag above this,
/// otherwise treat the token as ambiguous and fall back"), which is what the spread of
/// the reported confidences has to be readable against.
const AMBIGUITY_THRESHOLD: f64 = 0.99;

#[tokio::test]
async fn the_token_confidences_of_a_whole_document_spread_over_its_tokens() {
    let comprehend = Comprehend::new();
    let output = comprehend.ok("DetectSyntax", &request()).await;
    let tokens = output["SyntaxTokens"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("expected SyntaxTokens, got {output}"));
    assert!(
        tokens.len() > 30,
        "expected the document's tokens, got {} of them",
        tokens.len()
    );

    let mut scores: Vec<(String, f64)> = Vec::new();
    for token in &tokens {
        let text = token["Text"].as_str().unwrap_or_default().to_string();
        let score = token["PartOfSpeech"]["Score"].as_f64().unwrap_or(f64::NAN);
        assert!(
            score > 0.0 && score <= 1.0,
            "expected a PartOfSpeech.Score in (0, 1] for {text:?}, got {score} in {token}"
        );
        scores.push((text, score));
    }

    // A caller thresholding each token on its confidence splits THIS document in two:
    // the tokens whose class its position only prefers fall below, the rest clear it.
    // One saturated literal would let every token of every document through.
    let ambiguous: Vec<&(String, f64)> = scores
        .iter()
        .filter(|(_, score)| *score <= AMBIGUITY_THRESHOLD)
        .collect();
    assert!(
        !ambiguous.is_empty() && ambiguous.len() < scores.len(),
        "expected the document's tokens to split on a confidence of \
         {AMBIGUITY_THRESHOLD}, got {} of {} below it: {scores:?}",
        ambiguous.len(),
        scores.len()
    );

    // And above that threshold the values still follow each token's evidence: a token
    // whose class rests on the position it stands in is reported apart from one no
    // other reading competes for.
    let spread = crate::batch_inference_calibration::distinct(scores.iter().map(|(_, score)| *score));
    assert!(
        spread >= 4,
        "expected the confidences to follow each token's own evidence, got {spread} \
         distinct values across {scores:?}"
    );
}

#[tokio::test]
async fn the_mention_confidences_of_a_whole_document_spread_over_its_mentions() {
    let comprehend = Comprehend::new();
    let output = comprehend.ok("DetectTargetedSentiment", &request()).await;
    let entities = output["Entities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("expected Entities, got {output}"));
    assert!(
        entities.len() > 2,
        "expected the document's entity groups, got {} of them: {output}",
        entities.len()
    );

    let mut reported: Vec<(String, f64, f64)> = Vec::new();
    for entity in &entities {
        let group = entity["Mentions"].as_array().cloned().unwrap_or_default();
        for (position, mention) in group.iter().enumerate() {
            let score = mention["Score"].as_f64().unwrap_or(f64::NAN);
            let group_score = mention["GroupScore"].as_f64().unwrap_or(f64::NAN);
            assert!(
                score > 0.0 && score < 1.0,
                "expected a Score strictly inside (0, 1), got {score} in {mention}"
            );
            assert!(
                group_score > 0.0 && group_score <= 1.0,
                "expected a GroupScore in (0, 1], got {group_score} in {mention}"
            );
            // A group holding more than one mention CLAIMS that they name one entity,
            // and the claim rests on the links that put them there — so no mention of
            // such a group, the one that opened it included, is reported as certain.
            if group.len() > 1 {
                assert!(
                    group_score < 1.0,
                    "a group of {} mentions claims they name one entity, so expected \
                     mention {position} below a certainty, got {group_score} in \
                     {mention}",
                    group.len()
                );
            }
            reported.push((
                mention["Text"].as_str().unwrap_or_default().to_string(),
                score,
                group_score,
            ));
        }
    }

    // The relevance confidences follow each mention: a shared per-shape constant would
    // report every mention of the document alike.
    let spread =
        crate::batch_inference_calibration::distinct(reported.iter().map(|(_, score, _)| *score));
    assert!(
        spread >= 4,
        "expected each mention's Score to follow its own evidence, got {spread} \
         distinct values across {reported:?}"
    );
}

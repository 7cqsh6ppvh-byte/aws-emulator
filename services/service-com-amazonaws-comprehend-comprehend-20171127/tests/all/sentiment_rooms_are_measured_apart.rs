// SPDX-License-Identifier: CC0-1.0

//! The rule every reported `SentimentScore` distribution obeys: the four members are
//! FOUR readings of one document, each carrying what that document leaves it, so no
//! two of them are reported as one value and none of them is an exact fraction of
//! another.
//!
//! Where that can go wrong, and what this suite pins. A document the engine measures
//! no net polarity in — any document of plain fact — says nothing about WHICH
//! polarity its material could have carried, so a room divided between the positive
//! and the negative reading by one scalar read off that net polarity hands the two
//! readings the identical number, and the `MIXED` room, their product, exactly a
//! quarter of the room they share. Two members reported as one literal say a positive
//! and a negative sentiment are exactly as likely in this text, which a client
//! comparing residuals ("ambiguous if a second sentiment is within an order of
//! magnitude of the first") reads as a measurement; it is a property of the split.
//!
//! The rows below span what the rule generalises over: the direction of the polarity
//! a document carries, whether it carries both, how much of its material carries any,
//! how long the document is, and which engine reads it — VADER for English and that
//! language's own polarity lexicon for every other value of the modelled
//! `LanguageCode` enum. The recorded case (a short English document of plain fact) is
//! one row of it.
//!
//! The same scorer answers all three paths the distribution reaches the wire on, so
//! each is asserted here: `DetectSentiment`, the `BatchDetectSentiment` fan-out, and
//! the per-mention `MentionSentiment.SentimentScore` of `DetectTargetedSentiment`.
//!
//! The last suite holds the same rule where it also applies: the confidence
//! `DetectDominantLanguage` and its batch form report is a measurement over the
//! letters the identification was made from, counted in what those letters narrow, so
//! two documents writing the same NUMBER of letters are not handed one confidence
//! either.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// The members of the modelled `SentimentScore` shape.
const MEMBERS: &[&str] = &["Positive", "Negative", "Neutral", "Mixed"];

/// `(case, LanguageCode, document)`.
///
/// The rows differ in the polarity the document carries, in whether it carries both,
/// in how much of its material carries any, in its length and in the engine that
/// reads it.
const DOCUMENTS: &[(&str, &str, &str)] = &[
    (
        "english plain fact, one short sentence",
        "en",
        "The quarterly report is published on the investor relations page.",
    ),
    (
        "english plain fact, figures and no evaluative word",
        "en",
        "Shipment 4711 left the depot at noon and reached the terminal at 18:30.",
    ),
    (
        "english plain fact, the same material at four times the length",
        "en",
        "The quarterly report is published on the investor relations page. The \
         statement lists the segments by revenue. The appendix sets out the \
         accounting policies. The filing is available in the archive as well.",
    ),
    (
        "english, one positive word among neutral material",
        "en",
        "The release notes were helpful.",
    ),
    (
        "english, wholly positive",
        "en",
        "Wonderful, excellent work — the release was delightful and the team was superb.",
    ),
    (
        "english, wholly negative",
        "en",
        "Terrible, awful work — the release was dreadful and the outage was appalling.",
    ),
    (
        "english, both polarities in one sentence",
        "en",
        "The release was excellent but the outage was awful.",
    ),
    (
        "spanish plain fact, the lexicon engine on a spaced script",
        "es",
        "El informe trimestral se publica en la pagina de relaciones con inversores.",
    ),
    (
        "spanish, wholly positive",
        "es",
        "Excelente trabajo, el servicio es maravilloso y muy comodo.",
    ),
    (
        "japanese plain fact, the lexicon engine on an unspaced script",
        "ja",
        "四半期報告書は投資家向けのページに掲載されています。",
    ),
];

/// The four members of one `SentimentScore`, in [`MEMBERS`] order.
fn members(case: &str, scores: &Value) -> Vec<(&'static str, f64)> {
    MEMBERS
        .iter()
        .map(|member| {
            let score = scores[*member].as_f64().unwrap_or_else(|| {
                panic!("case {case:?}: expected SentimentScore.{member}, got {scores}")
            });
            (*member, score)
        })
        .collect()
}

/// Assert everything one reported distribution must satisfy: four readings of one
/// document, each strictly possible, summing to the whole, none of them a copy of
/// another and none an exact fraction of one.
fn assert_one_distribution(case: &str, scores: &Value) {
    let read = members(case, scores);

    for (member, score) in &read {
        assert!(
            *score > 0.0 && *score < 1.0,
            "case {case:?}: every reading of a document stays possible and none is \
             certain, so {member} is strictly inside (0, 1), got {score} in {scores}"
        );
    }

    let total: f64 = read.iter().map(|(_, score)| score).sum();
    assert!(
        (total - 1.0).abs() < 1e-5,
        "case {case:?}: the four members are one distribution over the document, so \
         they sum to 1, got {total} from {scores}"
    );

    for (index, (member, score)) in read.iter().enumerate() {
        for (other, other_score) in read.iter().skip(index + 1) {
            assert!(
                score != other_score,
                "case {case:?}: {member} and {other} are two different readings of the \
                 document, so they are measured apart rather than handed one value, \
                 got {score} for both in {scores}"
            );
            // The signature of a room SPLIT between two members instead of measured
            // for each: one member comes back as exactly half, or exactly twice, the
            // other. A measurement of two different readings lands on no such ratio.
            let ratio = score / other_score;
            for (name, fraction) in [("half", 0.5f64), ("twice", 2.0f64)] {
                assert!(
                    (ratio - fraction).abs() > 1e-9,
                    "case {case:?}: {member} is exactly {name} {other}, which is a \
                     fraction of one room rather than a reading of the document, got \
                     {score} against {other_score} in {scores}"
                );
            }
        }
    }
}

#[tokio::test]
async fn no_two_members_of_one_distribution_are_reported_as_one_value() {
    let comprehend = Comprehend::new();

    for (case, language_code, text) in DOCUMENTS {
        let answer = comprehend
            .ok(
                "DetectSentiment",
                &json!({ "Text": text, "LanguageCode": language_code }),
            )
            .await;
        assert_one_distribution(case, &answer["SentimentScore"]);

        // The verdict is the arg-max of the distribution the answer carries, so the
        // label and the four members cannot disagree.
        let read = members(case, &answer["SentimentScore"]);
        let winner = read
            .iter()
            .copied()
            .reduce(|best, candidate| if candidate.1 > best.1 { candidate } else { best })
            .map(|(member, _)| member.to_uppercase())
            .unwrap_or_default();
        assert_eq!(
            answer["Sentiment"].as_str().unwrap_or_default(),
            winner,
            "case {case:?}: Sentiment is the arg-max of SentimentScore, got {answer}"
        );
    }
}

#[tokio::test]
async fn the_batch_fan_out_reports_the_same_distribution_the_single_document_path_does() {
    let comprehend = Comprehend::new();

    // One batch per language, since one `LanguageCode` covers every document of a
    // batch, and the documents are submitted in an order they do not appear in
    // singly, so nothing in the answer can be keyed to anything but the document.
    for language_code in ["en", "es", "ja"] {
        let rows: Vec<(&str, &str)> = DOCUMENTS
            .iter()
            .filter(|(_, code, _)| code == &language_code)
            .map(|(case, _, text)| (*case, *text))
            .rev()
            .collect();
        let text_list: Vec<&str> = rows.iter().map(|(_, text)| *text).collect();
        let batched = comprehend
            .ok(
                "BatchDetectSentiment",
                &json!({ "TextList": text_list, "LanguageCode": language_code }),
            )
            .await;
        let results = batched["ResultList"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            results.len(),
            rows.len(),
            "case {language_code:?}: expected one result per submitted document, got \
             {batched}"
        );

        for (position, (case, text)) in rows.iter().enumerate() {
            let item = &results[position];
            assert_one_distribution(case, &item["SentimentScore"]);
            let single = comprehend
                .ok(
                    "DetectSentiment",
                    &json!({ "Text": text, "LanguageCode": language_code }),
                )
                .await;
            assert_eq!(
                item["SentimentScore"], single["SentimentScore"],
                "case {case:?}: a document is scored the same whether it travels alone \
                 or in a batch, got {item} against {single}"
            );
        }
    }
}

/// How much room a reading keeps is a function of the DOCUMENT, so the same kind of
/// material at a different length does not report the same residuals.
#[tokio::test]
async fn the_room_a_reading_keeps_follows_the_document_that_leaves_it() {
    let comprehend = Comprehend::new();

    let short = DOCUMENTS[0];
    let long = DOCUMENTS[2];
    let read = |answer: &Value, case: &str| -> Vec<(&'static str, f64)> {
        members(case, &answer["SentimentScore"])
    };

    let short_answer = comprehend
        .ok(
            "DetectSentiment",
            &json!({ "Text": short.2, "LanguageCode": short.1 }),
        )
        .await;
    let long_answer = comprehend
        .ok(
            "DetectSentiment",
            &json!({ "Text": long.2, "LanguageCode": long.1 }),
        )
        .await;

    let short_read = read(&short_answer, short.0);
    let long_read = read(&long_answer, long.0);
    for ((member, short_score), (_, long_score)) in short_read.iter().zip(long_read.iter()) {
        if *member == "Neutral" {
            // The supported reading concedes the other three their rooms, so it moves
            // the other way; the rooms themselves are what this asserts.
            continue;
        }
        assert!(
            long_score > short_score,
            "case {:?} against {:?}: a longer document leaves an unsupported reading \
             more room, so its {member} is above the short document's, got {long_score} \
             against {short_score}",
            long.0,
            short.0
        );
    }
}

/// The document the targeted-sentiment suite reads: two sentences of plain fact, each
/// naming one entity, each holding the SAME number of words. Under a room counted as a
/// tally of words the two mentions are handed one identical distribution; under a room
/// counted in what each sentence's own characters narrow they are two measurements.
const TARGETED_DOCUMENT: &str = "Example Corp published the quarterly report. Seattle \
                                 hosted the regional planning meeting.";

/// The mention of `name` in a `DetectTargetedSentiment` answer, with its
/// `MentionSentiment.SentimentScore`.
fn mention_of(answer: &Value, name: &str) -> Value {
    for entity in answer["Entities"].as_array().cloned().unwrap_or_default() {
        for mention in entity["Mentions"].as_array().cloned().unwrap_or_default() {
            if mention["Text"].as_str() == Some(name) {
                return mention["MentionSentiment"]["SentimentScore"].clone();
            }
        }
    }
    panic!("case {name:?}: expected a mention of {name:?}, got {answer}")
}

#[tokio::test]
async fn every_mention_sentiment_distribution_is_measured_apart_too() {
    let comprehend = Comprehend::new();

    let answer = comprehend
        .ok(
            "DetectTargetedSentiment",
            &json!({ "Text": TARGETED_DOCUMENT, "LanguageCode": "en" }),
        )
        .await;
    let entities = answer["Entities"].as_array().cloned().unwrap_or_default();
    assert!(
        !entities.is_empty(),
        "case \"targeted sentiment\": expected the document's entities, got {answer}"
    );

    let mut mentions = 0usize;
    for (entity, index) in entities.iter().zip(0..) {
        for (mention, position) in entity["Mentions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .zip(0..)
        {
            let case = format!("entity {index} mention {position}");
            assert_one_distribution(&case, &mention["MentionSentiment"]["SentimentScore"]);
            mentions += 1;
        }
    }
    assert!(
        mentions > 1,
        "case \"targeted sentiment\": expected a mention per named entity of the \
         document, got {answer}"
    );

    // Two mentions standing in two different sentences of one document are two
    // readings over two pieces of material, so neither sentence's room is a copy of
    // the other's — however alike the two sentences are counted as tallies of words.
    let first = mention_of(&answer, "Example Corp");
    let second = mention_of(&answer, "Seattle");
    for member in MEMBERS {
        assert!(
            first[*member] != second[*member],
            "case \"two sentences of one document\": {member} is measured over each \
             sentence's own material, so the two mentions do not share one value, got \
             {first} against {second}"
        );
    }
}

/// Two documents of plain fact holding the SAME number of words: the room a reading
/// keeps is measured over each document's own material, so neither document's
/// residuals are a copy of the other's.
const EQUAL_LENGTH_DOCUMENTS: &[(&str, &str)] = &[
    (
        "nine words about a filing",
        "The quarterly filing lists the segments by revenue today.",
    ),
    (
        "nine words about a shipment",
        "Shipment 4711 reached the inland terminal before midday yesterday.",
    ),
];

#[tokio::test]
async fn two_documents_of_the_same_length_do_not_share_a_residual() {
    let comprehend = Comprehend::new();

    let mut answers: Vec<(&str, Value)> = Vec::new();
    for (case, text) in EQUAL_LENGTH_DOCUMENTS {
        let answer = comprehend
            .ok(
                "DetectSentiment",
                &json!({ "Text": text, "LanguageCode": "en" }),
            )
            .await;
        assert_one_distribution(case, &answer["SentimentScore"]);
        assert_eq!(
            text.split_whitespace().count(),
            EQUAL_LENGTH_DOCUMENTS[0].1.split_whitespace().count(),
            "case {case:?}: the rows are the same number of words apart from their \
             spelling, which is what the rule is asserted over"
        );
        answers.push((case, answer["SentimentScore"].clone()));
    }

    let [(first_case, first), (second_case, second)] = &answers[..] else {
        panic!("expected one answer per row, got {answers:?}");
    };
    for member in MEMBERS {
        assert!(
            first[*member] != second[*member],
            "case {first_case:?} against {second_case:?}: {member} is measured over \
             each document's own material rather than counted off its words, so two \
             documents of one length do not share it, got {first} against {second}"
        );
    }
}

/// `(case, document)`: two documents the identification engine reads in the SAME
/// language, writing the same NUMBER of letters with different letters.
///
/// The leading `Score` is a confidence about the material the identification was made
/// from, so it is measured over that material — the letters, counted in what they
/// narrow — and two documents of one length are not handed one value. The rows are
/// the same length to the letter, which is what the rule is asserted over.
const EQUAL_LETTER_DOCUMENTS: &[(&str, &str)] = &[
    (
        "an english sentence about a harbour",
        "The harbour was quiet when the morning ferry arrived from the island.",
    ),
    (
        "an english sentence about a bakery",
        "A baker opened the shutters before dawn and set the bread on the shelf.",
    ),
];

/// The letters of `text`, which is the material an identification rests on.
fn letters(text: &str) -> usize {
    text.chars().filter(|character| character.is_alphabetic()).count()
}

#[tokio::test]
async fn two_documents_writing_the_same_number_of_letters_do_not_share_a_confidence() {
    let comprehend = Comprehend::new();

    let mut leading: Vec<(&str, f64)> = Vec::new();
    for (case, text) in EQUAL_LETTER_DOCUMENTS {
        assert_eq!(
            letters(text),
            letters(EQUAL_LETTER_DOCUMENTS[0].1),
            "case {case:?}: the rows write the same number of letters apart from which \
             letters they are, which is what the rule is asserted over"
        );
        let answer = comprehend
            .ok("DetectDominantLanguage", &json!({ "Text": text }))
            .await;
        let score = answer["Languages"][0]["Score"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: expected a leading candidate, got {answer}")
        });
        assert!(
            score > 0.0 && score < 1.0,
            "case {case:?}: an identification is never certain and never impossible, \
             got {score} in {answer}"
        );
        leading.push((case, score));
    }

    let [(first_case, first), (second_case, second)] = &leading[..] else {
        panic!("expected one answer per row, got {leading:?}");
    };
    assert!(
        first != second,
        "case {first_case:?} against {second_case:?}: the confidence is measured over \
         the letters the identification was made from rather than counted off them, so \
         two documents of one length do not share it, got {first} against {second}"
    );

    // And the batch fan-out reports the same confidence for the same document, since
    // one document is identified by one engine however it was submitted.
    let text_list: Vec<&str> = EQUAL_LETTER_DOCUMENTS.iter().map(|(_, text)| *text).collect();
    let batched = comprehend
        .ok(
            "BatchDetectDominantLanguage",
            &json!({ "TextList": text_list }),
        )
        .await;
    for (position, (case, score)) in leading.iter().enumerate() {
        let batched_score = batched["ResultList"][position]["Languages"][0]["Score"]
            .as_f64()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the batched candidate, got {batched}")
            });
        assert_eq!(
            batched_score, *score,
            "case {case:?}: a document is identified the same whether it travels alone \
             or in a batch, got {batched_score} against {score} in {batched}"
        );
    }
}

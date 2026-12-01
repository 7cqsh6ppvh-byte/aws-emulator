// SPDX-License-Identifier: CC0-1.0

//! A confidence belongs to the DETECTION it is reported for and to the QUESTION the
//! operation asked, not to a value the scorer keeps on hand.
//!
//! One rule, asserted over tables whose rows differ along what the rule generalises
//! over — which characters a detection covers, how many of them, in what document, and
//! which operation reported it:
//!
//! 1. Two detections the analysis gives the same KIND and AMOUNT of evidence — one
//!    rule class, the same number of characters — are still separated by the material
//!    they are written with, in one document and across two, so no confidence is a
//!    value the scorer reuses for unrelated detections.
//! 2. A batch member is scored from that member: its scores are the single-document
//!    answer for the same text, and two members of one batch do not share a value.
//! 3. `DetectEntities` and `DetectPiiEntities` answer two questions about the same
//!    span, so each reports its own confidence for it; neither reports the other's.
//! 4. `DetectToxicContent` reports one score per content type, measured by that type's
//!    own detectors, so a benign segment is not answered with one literal repeated.
//! 5. `DetectSentiment`'s `Mixed` is a room on the scale the other members are read
//!    on: the room the document's own material leaves it, below either signed room
//!    where the document is one-sided and above every other member where it is not.
//! 6. `DetectDominantLanguage` rests on the material the engine read the language in:
//!    figures carry no language and do not make an identification more certain.
//!
//! No assertion compares a number with a recorded answer: every one is a relation
//! between answers this emulator computed, or between the members of one.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// An English single-document request carrying `text`.
fn document(text: &str) -> Value {
    json!({ "Text": text, "LanguageCode": "en" })
}

/// How two confidences are compared for IDENTITY: two detections scored off one value
/// the scorer keeps report the same float to every digit the wire carries, while two
/// confidences measured from different material differ far above this.
fn digits(score: f64) -> String {
    format!("{score:.12}")
}

/// Every `(Text, Score)` of the `Entities` list of `answer`, in report order.
fn entities_of(case: &str, answer: &Value) -> Vec<(String, f64)> {
    answer["Entities"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an Entities array, got {answer}"))
        .iter()
        .map(|entity| {
            (
                entity["Text"].as_str().unwrap_or_default().to_string(),
                entity["Score"]
                    .as_f64()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a Score, got {entity}")),
            )
        })
        .collect()
}

/// The `Score` the `Entities` list of `answer` reports for the detection spanning
/// `begin..end`, by the offsets the answer carries.
fn score_at(case: &str, answer: &Value, begin: u64, end: u64) -> Option<f64> {
    answer["Entities"].as_array()?.iter().find_map(|entity| {
        (entity["BeginOffset"].as_u64() == Some(begin) && entity["EndOffset"].as_u64() == Some(end))
            .then(|| {
                entity["Score"]
                    .as_f64()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a Score, got {entity}"))
            })
    })
}

// ---------------------------------------------------------------------------
// 1. One rule class, one length: the material still separates the detections
// ---------------------------------------------------------------------------

/// `(case, document, the mention the row is about)`. Every mention is a personal name
/// of EIGHT characters placed by the same rule class in the same frame, so the rows
/// differ in nothing the analysis counts except the characters themselves — which is
/// exactly what a confidence drawn from a value the scorer keeps cannot tell apart.
const EQUAL_LENGTH_MENTIONS: &[(&str, &str, &str)] = &[
    ("one spelling", "Contact Ann Wood about the migration plan.", "Ann Wood"),
    ("another", "Contact Bob Zinn about the migration plan.", "Bob Zinn"),
    ("a third", "Contact Eve Sayx about the migration plan.", "Eve Sayx"),
];

#[tokio::test]
async fn two_mentions_of_one_length_are_not_reported_with_one_confidence() {
    let comprehend = Comprehend::new();
    let mut reported: Vec<(&str, &str, f64)> = Vec::new();

    for (case, text, mention) in EQUAL_LENGTH_MENTIONS {
        let answer = comprehend.ok("DetectEntities", &document(text)).await;
        let found = entities_of(case, &answer);
        let score = found
            .iter()
            .find(|(reported, _)| reported == mention)
            .map(|(_, score)| *score)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected {mention:?} among {found:?}, got {answer}")
            });
        assert!(
            score > 0.0 && score < 1.0,
            "case {case:?}: a detection is a confidence and never a certainty, got {score}"
        );
        reported.push((case, mention, score));
    }

    let distinct: BTreeSet<String> = reported
        .iter()
        .map(|(_, _, score)| digits(*score))
        .collect();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "the rows differ only in the characters the mention is written with, so each is \
         reported with what ITS OWN characters narrow; one value standing for several \
         is a constant of the scorer: got {reported:?}"
    );
}

#[tokio::test]
async fn one_document_does_not_report_two_unrelated_detections_alike() {
    let comprehend = Comprehend::new();

    // One document, several detections of the same kind and the same length placed by
    // one rule class: a scorer that counts only HOW MANY characters a rule accounted
    // for reports them all alike.
    let text = "Contact Ann Wood, Bob Zinn and Eve Sayx about the migration plan.";
    let answer = comprehend.ok("DetectEntities", &document(text)).await;
    let found = entities_of("three names of one length", &answer);
    assert!(
        found.len() >= 3,
        "case \"three names of one length\": expected the three names, got {answer}"
    );
    let distinct: BTreeSet<String> = found.iter().map(|(_, score)| digits(*score)).collect();
    assert_eq!(
        distinct.len(),
        found.len(),
        "case \"three names of one length\": each detection is reported with what its \
         own characters narrow in this document, so no two of them are one value, got \
         {found:?}"
    );
}

#[tokio::test]
async fn the_same_mention_is_read_as_part_of_the_document_it_stands_in() {
    let comprehend = Comprehend::new();

    // The same characters, the same frame, the same rule: what differs is the material
    // the rest of the document is written with, which is what the mention's own
    // characters are read against.
    let rows = [
        (
            "among plain English",
            "Contact Ann Wood about the migration plan.",
        ),
        (
            "among a technical inventory",
            "Contact Ann Wood about zzz qqq xxx vvv kkk jjj.",
        ),
    ];
    let mut reported: Vec<(&str, f64)> = Vec::new();
    for (case, text) in rows {
        let answer = comprehend.ok("DetectEntities", &document(text)).await;
        let found = entities_of(case, &answer);
        let score = found
            .iter()
            .find(|(text, _)| text == "Ann Wood")
            .map(|(_, score)| *score)
            .unwrap_or_else(|| panic!("case {case:?}: expected Ann Wood among {found:?}"));
        reported.push((case, score));
    }
    assert_ne!(
        digits(reported[0].1),
        digits(reported[1].1),
        "the mention is read as part of the document it stands in, so the two documents \
         do not report one value for it, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// 2. A batch member is scored from that member
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_batch_member_carries_the_confidences_of_its_own_document() {
    let comprehend = Comprehend::new();
    let members = [
        "Contact Ann Wood about the migration plan.",
        "Contact Bob Zinn about the migration plan.",
        "Dr. Jane Doe joined Example Corporation in Berlin on 14 March 2023.",
    ];

    let batch = comprehend
        .ok(
            "BatchDetectEntities",
            &json!({ "TextList": members, "LanguageCode": "en" }),
        )
        .await;
    let results = batch["ResultList"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("expected a ResultList, got {batch}"));
    assert_eq!(
        results.len(),
        members.len(),
        "one result per submitted document, got {batch}"
    );

    let mut seen: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for (index, (text, result)) in members.iter().zip(&results).enumerate() {
        let case = format!("member {index}");
        // Batching changes how many documents one request carries, never how a
        // document is analysed.
        let single = comprehend.ok("DetectEntities", &document(text)).await;
        assert_eq!(
            result["Entities"], single["Entities"],
            "case {case:?}: the member is analysed as the document it is, so its \
             entities are the single-document answer for the same text, got \
             {result} against {single}"
        );

        for entity in result["Entities"].as_array().cloned().unwrap_or_default() {
            let score = digits(entity["Score"].as_f64().unwrap_or(f64::NAN));
            let mention = entity["Text"].as_str().unwrap_or_default().to_string();
            if let Some((member, other)) = seen.get(&score) {
                assert!(
                    *member == index || *other == mention,
                    "case {case:?}: {mention:?} is reported with {score}, which member \
                     {member} already reports for {other:?} — one value standing for \
                     two detections of two documents is a constant of the scorer: \
                     {batch}"
                );
            }
            seen.insert(score, (index, mention));
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Two questions about one span have two answers
// ---------------------------------------------------------------------------

/// Documents whose PII-bearing spans the entity recogniser is what places: a personal
/// name and a place name carry no closed form of their own. The rows differ in how many
/// such spans the document carries, how long each is, and what stands beside it.
const RECOGNISED_PII_DOCUMENTS: &[(&str, &str)] = &[
    (
        "a name and a place",
        "Contact Ann Wood in Lisbon about the migration plan.",
    ),
    (
        "a longer name and two places",
        "Contact Theodora Marchetti in Lisbon or Seattle about the migration plan.",
    ),
    (
        "a name beside a structured value",
        "Contact Ann Wood at ann.wood@example.com about the migration plan.",
    ),
];

#[tokio::test]
async fn a_span_two_operations_report_carries_each_operations_own_confidence() {
    let comprehend = Comprehend::new();

    for (case, text) in RECOGNISED_PII_DOCUMENTS {
        let entities = comprehend.ok("DetectEntities", &document(text)).await;
        let pii = comprehend.ok("DetectPiiEntities", &document(text)).await;
        let detections = pii["Entities"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected an Entities array, got {pii}"));
        assert!(
            !detections.is_empty(),
            "case {case:?}: expected the document's PII spans, got {pii}"
        );

        let mut compared = 0usize;
        for detection in &detections {
            let score = detection["Score"]
                .as_f64()
                .unwrap_or_else(|| panic!("case {case:?}: expected a Score, got {detection}"));
            assert!(
                score > 0.0 && score < 1.0,
                "case {case:?}: expected a Score inside (0, 1), got {score} in {pii}"
            );
            let (begin, end) = (
                detection["BeginOffset"].as_u64().unwrap_or_default(),
                detection["EndOffset"].as_u64().unwrap_or_default(),
            );
            // Where the entity answer reports the SAME characters, the two operations
            // asked two questions of them — which `EntityType` they name, and whether
            // they are a value of a `PiiEntityType` — so each answers on its own scale.
            if let Some(entity) = score_at(case, &entities, begin, end) {
                compared += 1;
                assert_ne!(
                    digits(score),
                    digits(entity),
                    "case {case:?}: the PII answer reports {score} for {begin}..{end}, \
                     which is the confidence the entity answer reports for the same \
                     characters — a confidence belongs to the question it answers, so \
                     one number cannot be both: {entities} against {pii}"
                );
            }
        }
        assert!(
            compared > 0,
            "case {case:?}: expected at least one span both operations report, got \
             {entities} against {pii}"
        );

        // And no PII detection is reported with the confidence of ANOTHER span, in
        // either answer.
        let mut seen: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for detection in &detections {
            let score = digits(detection["Score"].as_f64().unwrap_or(f64::NAN));
            let span = (
                detection["BeginOffset"].as_u64().unwrap_or_default(),
                detection["EndOffset"].as_u64().unwrap_or_default(),
            );
            if let Some(other) = seen.get(&score) {
                assert_eq!(
                    *other, span,
                    "case {case:?}: {score} is reported for {span:?} and for {other:?} \
                     — two detections the document evidences differently carrying one \
                     value is a pool rather than each detection's own evidence: {pii}"
                );
            }
            seen.insert(score, span);
        }
    }
}

// ---------------------------------------------------------------------------
// 4. One score per content type, from that type's own detectors
// ---------------------------------------------------------------------------

/// Segments nothing toxic is placed in, differing in how much they give the detectors
/// to read. A type nothing was placed of keeps the room its OWN detectors' readings
/// leave, and the detectors of the seven types read different material, so the vector
/// is seven values rather than one repeated.
const BENIGN_SEGMENTS: &[(&str, &str)] = &[
    ("three words", "The report arrived"),
    (
        "a sentence",
        "The quarterly report is published on the investor relations page.",
    ),
    (
        "two sentences",
        "The quarterly report is published on the investor relations page. Maria Lopez \
         moved to Lisbon in March and joined the research team.",
    ),
];

#[tokio::test]
async fn every_content_type_keeps_the_room_its_own_detectors_leave() {
    let comprehend = Comprehend::new();

    for (case, text) in BENIGN_SEGMENTS {
        let answer = comprehend
            .ok(
                "DetectToxicContent",
                &json!({ "LanguageCode": "en", "TextSegments": [{ "Text": text }] }),
            )
            .await;
        let entry = &answer["ResultList"][0];
        let labels = entry["Labels"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Labels array, got {answer}"));
        assert_eq!(
            labels.len(),
            7,
            "case {case:?}: the vector carries one entry per modelled content type, got \
             {answer}"
        );
        let scores: Vec<(String, f64)> = labels
            .iter()
            .map(|label| {
                (
                    label["Name"].as_str().unwrap_or_default().to_string(),
                    label["Score"].as_f64().unwrap_or(f64::NAN),
                )
            })
            .collect();
        for (name, score) in &scores {
            assert!(
                *score > 0.0 && *score <= 1.0,
                "case {case:?}: expected a Score inside (0, 1] for {name}, got {score}"
            );
        }
        let distinct: BTreeSet<String> = scores.iter().map(|(_, score)| digits(*score)).collect();
        assert_eq!(
            distinct.len(),
            scores.len(),
            "case {case:?}: each type keeps the room ITS OWN detectors' readings leave, \
             so a client can tell the types apart; identical values tie them and make \
             the top-label choice arbitrary: got {scores:?}"
        );

        // The overall score is derived from the vector rather than copied from a member
        // of it.
        let toxicity = entry["Toxicity"].as_f64().unwrap_or(f64::NAN);
        let strongest = scores.iter().map(|(_, score)| *score).fold(0.0f64, f64::max);
        assert!(
            toxicity > strongest,
            "case {case:?}: with nothing placed the overall Toxicity is what the whole \
             vector's rooms add up to, so it is above every one of them, got {toxicity} \
             with {scores:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 5. MIXED is a room on the scale the other members are read on
// ---------------------------------------------------------------------------

/// `(case, document, whether the document carries material of BOTH polarities)`: the
/// rows differ in which polarity the document carries, how much of it does, and whether
/// it carries both — which is what decides how much room the MIXED reading keeps.
const SENTIMENT_DOCUMENTS: &[(&str, &str, bool)] = &[
    (
        "plain fact",
        "The quarterly report is published on the investor relations page.",
        false,
    ),
    ("one positive word", "The release notes were helpful.", false),
    (
        "wholly positive",
        "Wonderful, excellent work — the release was delightful and the team was superb.",
        false,
    ),
    (
        "wholly negative",
        "Terrible, awful work — the release was dreadful and the outage was appalling.",
        false,
    ),
    (
        "mostly positive with one complaint",
        "Wonderful, excellent work — the release was delightful and the team was superb, \
         though the rollout was confusing.",
        true,
    ),
    (
        "both polarities in balance",
        "The release was excellent but the outage was awful.",
        true,
    ),
];

#[tokio::test]
async fn the_mixed_reading_keeps_a_room_on_the_scale_the_others_are_read_on() {
    let comprehend = Comprehend::new();

    for (case, text, carries_both) in SENTIMENT_DOCUMENTS {
        let answer = comprehend.ok("DetectSentiment", &document(text)).await;
        let member = |name: &str| -> f64 {
            answer["SentimentScore"][name]
                .as_f64()
                .unwrap_or_else(|| panic!("case {case:?}: expected {name}, got {answer}"))
        };
        let mixed = member("Mixed");
        if !carries_both {
            // MIXED says both polarities stand in the document at once, which one word
            // of the other polarity the engine's lexicon missed is enough to leave
            // open: a one-sided document keeps the room its own material leaves that
            // reading — below either signed room, since both have to be open for it to
            // be — rather than the flat zero of an impossible reading.
            let signed = member("Positive").min(member("Negative"));
            assert!(
                mixed > 0.0 && mixed < signed,
                "case {case:?}: the document carries material of at most one polarity, \
                 so the MIXED reading keeps the room the document leaves it, below the \
                 narrower signed room {signed}, got {mixed} in {answer}"
            );
            continue;
        }
        // Where the document DOES carry both, MIXED keeps a room — and that room is
        // counted as the other members are, a weight over the document's own words,
        // rather than the PRODUCT of two such rooms, which is a quantity on the square
        // of the scale the others are read on and lands orders of magnitude below them.
        let others: Vec<(&str, f64)> = ["Positive", "Negative", "Neutral"]
            .into_iter()
            .map(|name| (name, member(name)))
            .collect();
        let narrowest = others
            .iter()
            .map(|(_, score)| *score)
            .fold(f64::INFINITY, f64::min);
        assert!(
            mixed > 0.0,
            "case {case:?}: the document carries both polarities, so the MIXED reading \
             is open and reported above zero, got {mixed} in {answer}"
        );
        assert!(
            mixed * 100.0 > narrowest,
            "case {case:?}: MIXED is a room the document's own material leaves, counted \
             as the other members are, so it stays on their scale rather than orders of \
             magnitude below them, got {mixed} against {others:?} in {answer}"
        );
    }
}

// ---------------------------------------------------------------------------
// 6. An identification rests on the material the language was read in
// ---------------------------------------------------------------------------

#[tokio::test]
async fn figures_do_not_make_an_identification_more_certain() {
    let comprehend = Comprehend::new();
    let leading = |answer: &Value| -> f64 {
        answer["Languages"][0]["Score"]
            .as_f64()
            .unwrap_or_else(|| panic!("expected a leading candidate, got {answer}"))
    };

    // The same sentence, with a run of figures added: a number, a version or a measure
    // is written the same way whatever language the document is in, so the engine reads
    // no language in it and the identification rests on no more material than before.
    let sentence = "Good morning, the weather in London is rather pleasant today.";
    let padded = format!("{sentence} 4711 4712 4713 4714 4715 4716 4717 4718 4719 4720");
    let plain = leading(&comprehend.ok("DetectDominantLanguage", &json!({ "Text": sentence })).await);
    let with_figures =
        leading(&comprehend.ok("DetectDominantLanguage", &json!({ "Text": padded })).await);
    assert!(
        with_figures <= plain + 1e-9,
        "case \"figures beside the sentence\": figures carry no language, so they do not \
         raise the confidence the sentence's own letters support, got {with_figures} \
         against {plain}"
    );

    // While more of the language itself does.
    let longer = format!("{sentence} {sentence}");
    let with_letters =
        leading(&comprehend.ok("DetectDominantLanguage", &json!({ "Text": longer })).await);
    assert!(
        with_letters > plain,
        "case \"more of the language\": the identification rests on more material, so it \
         is reported above the shorter document, got {with_letters} against {plain}"
    );
}

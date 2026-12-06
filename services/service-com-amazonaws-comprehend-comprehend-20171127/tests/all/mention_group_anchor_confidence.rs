// SPDX-License-Identifier: CC0-1.0

//! `TargetedSentimentMention$GroupScore` — "the confidence that all the entities
//! mentioned in the group relate to the same entity" — read at the mention that ANCHORS
//! each reported co-reference group, over a table of documents rather than one recorded
//! request.
//!
//! The rule: the member reports what the group CLAIMS, read of the mention it is reported
//! on. A group that holds one mention claims that this mention relates to the entity this
//! mention names: no co-reference link had to be believed for that, and the group holds
//! no other mention that could turn out to name something else, so nothing is left open
//! and the member is the certainty 1. A group SEVERAL mentions share claims more than
//! that — each of them relates to one entity, which rests on the links that put them
//! there — so every mention of such a group, the one that opened it included, is reported
//! with what a link's own evidence leaves, strictly below that certainty.
//!
//! The rule is a rule about the group, not about one document, so it is asserted over a
//! table of documents differing along what it generalises over — which rule placed the
//! lone mention (a recognised name, a legal-entity suffix, an honorific, a pronoun, a
//! determiner-headed common noun, a numeral), how many such groups one document yields,
//! and how long the mention is — and through BOTH paths that report a group: the
//! single-document `DetectTargetedSentiment` and the `BatchDetectTargetedSentiment`
//! fan-out, which analyses each document of a batch into the entities of that document
//! alone.

use serde_json::{json, Value};

use crate::comprehend_client::Comprehend;

/// The one language targeted sentiment reads, from the modelled `LanguageCode`
/// documentation of both operations ("Currently, English is the only supported
/// language").
const ANALYSED_LANGUAGE: &str = "en";

/// `(case, document, the text of the mention whose group is read, how many mentions that
/// group holds)`.
const GROUPINGS: &[(&str, &str, &str, usize)] = &[
    (
        "a recognised name mentioned once",
        "Acme shipped the parcel.",
        "Acme",
        1,
    ),
    (
        "a legal-entity suffix mentioned once",
        "Initech Inc. shipped a terrible release.",
        "Initech Inc",
        1,
    ),
    (
        "a determiner-headed common noun",
        "The service was available all morning.",
        "service",
        1,
    ),
    (
        "a name under an honorific",
        "Dr Okonkwo explained the diagnosis clearly.",
        "Okonkwo",
        1,
    ),
    ("a pronoun mentioned once", "I signed the parcel.", "I", 1),
    (
        "a numeral",
        "The invoice total was 1,250 in the end.",
        "1,250",
        1,
    ),
    (
        "a long capitalised span no lexicon names",
        "Zyrtex Qualmon shipped the parcel yesterday.",
        "Zyrtex Qualmon",
        1,
    ),
    (
        "the same name written twice",
        "Amazon refunded the fee. Amazon apologised.",
        "Amazon",
        2,
    ),
    (
        "a surname joining a full name",
        "Alice Lennox filed it. Lennox signed it.",
        "Alice Lennox",
        2,
    ),
    (
        "a pronoun referring back one sentence on",
        "Maria wrote the note. She shipped the parcel.",
        "Maria",
        2,
    ),
    (
        "three mentions of one name",
        "Alice Lennox filed it. Alice Lennox apologised. Lennox signed it.",
        "Alice Lennox",
        3,
    ),
];

/// A single-document request carrying `text`.
fn document(text: &str) -> Value {
    json!({ "Text": text, "LanguageCode": ANALYSED_LANGUAGE })
}

/// The entity groups of one answer, each as its `Mentions` list.
fn groups_of(case: &str, at: &str, output: &Value) -> Vec<Vec<Value>> {
    output["Entities"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: {at}: expected Entities, got {output}"))
        .iter()
        .map(|entity| {
            entity["Mentions"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: {at}: expected Mentions, got {entity}"))
        })
        .collect()
}

/// The `GroupScore` of every mention of one group, in the order the group reports them.
fn group_scores(case: &str, at: &str, group: &[Value]) -> Vec<f64> {
    group
        .iter()
        .map(|mention| {
            mention["GroupScore"].as_f64().unwrap_or_else(|| {
                panic!("case {case:?}: {at}: expected a GroupScore on every mention, got {mention}")
            })
        })
        .collect()
}

/// Assert the rule of ONE reported group, whatever document it came from: a group of one
/// reports the certainty its claim is, and a group of several reports every one of its
/// mentions below that certainty.
fn assert_group_rule(case: &str, at: &str, group: &[Value]) {
    let scores = group_scores(case, at, group);
    assert!(
        !scores.is_empty(),
        "case {case:?}: {at}: a reported entity holds at least one mention"
    );
    if scores.len() == 1 {
        assert_eq!(
            scores[0], 1.0,
            "case {case:?}: {at}: a group of one rests on no co-reference link, so \
             expected a GroupScore of 1, got {}",
            scores[0]
        );
        return;
    }
    for (position, score) in scores.iter().enumerate() {
        assert!(
            *score > 0.0 && *score < 1.0,
            "case {case:?}: {at}: a group of {} mentions claims they relate to one \
             entity, so expected mention {position} inside (0, 1), got {score} across \
             {scores:?}",
            scores.len()
        );
    }
}

/// The group a case names, found by the text of the mention that opens it.
fn opened_by<'a>(case: &str, groups: &'a [Vec<Value>], opening: &str) -> &'a Vec<Value> {
    groups
        .iter()
        .find(|group| {
            group
                .first()
                .and_then(|mention| mention["Text"].as_str())
                == Some(opening)
        })
        .unwrap_or_else(|| panic!("case {case:?}: no group opened by {opening:?} in {groups:?}"))
}

#[tokio::test]
async fn a_group_of_one_is_the_certainty_its_claim_is_and_a_shared_group_is_not() {
    let comprehend = Comprehend::new();
    // Per case, what the named group reports of the mention that opened it: the certainty
    // of a group of one, or the claim a group several mentions share rests on.
    let mut reported: Vec<(&str, usize, f64)> = Vec::new();

    for (case, text, opening, size) in GROUPINGS {
        let output = comprehend
            .ok("DetectTargetedSentiment", &document(text))
            .await;
        let groups = groups_of(case, "Entities", &output);

        // The rule holds of every group the document yields, not only of the one the row
        // names: a document mentioning several entities once each reports the certainty
        // for each of them.
        for (position, group) in groups.iter().enumerate() {
            assert_group_rule(case, &format!("Entities[{position}]"), group);
        }

        let named = opened_by(case, &groups, opening);
        assert_eq!(
            named.len(),
            *size,
            "case {case:?}: expected {size} mention(s) of {opening:?}'s entity, got {named:?}"
        );
        let scores = group_scores(case, "the named group", named);
        reported.push((case, *size, scores[0]));
    }

    // Groups of one are reported at the certainty, and every group a link holds together
    // below it — so a caller gating on the member can tell the two apart.
    let lone: Vec<&(&str, usize, f64)> = reported.iter().filter(|(_, size, _)| *size == 1).collect();
    let shared: Vec<&(&str, usize, f64)> = reported.iter().filter(|(_, size, _)| *size > 1).collect();
    assert!(
        lone.len() >= 5 && shared.len() >= 3,
        "expected the table to span both kinds of group, got {lone:?} and {shared:?}"
    );
    let highest_shared = shared
        .iter()
        .map(|(_, _, score)| *score)
        .fold(f64::NEG_INFINITY, f64::max);
    for (case, _, score) in &lone {
        assert!(
            *score > highest_shared,
            "case {case:?}: a group of one rests on no link, so expected it above every \
             group a link holds together ({highest_shared}), got {score}"
        );
    }

    // The claim a shared group rests on follows the links' own evidence, so those groups
    // are not reported alike either.
    let spread =
        crate::batch_inference_calibration::distinct(shared.iter().map(|(_, _, score)| *score));
    assert!(
        spread >= 3,
        "expected each shared group's claim to follow the links behind it, got {spread} \
         distinct value(s) across {shared:?}"
    );
}

#[tokio::test]
async fn the_batch_fan_out_reports_each_documents_groups_by_the_same_rule() {
    let comprehend = Comprehend::new();

    let text_list: Vec<&str> = GROUPINGS.iter().map(|(_, text, ..)| *text).collect();
    let output = comprehend
        .ok(
            "BatchDetectTargetedSentiment",
            &json!({ "TextList": text_list, "LanguageCode": ANALYSED_LANGUAGE }),
        )
        .await;
    let results = output["ResultList"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("expected a ResultList, got {output}"));
    assert_eq!(
        results.len(),
        GROUPINGS.len(),
        "expected one result per submitted document, got {results:?}"
    );

    for (position, (case, text, opening, size)) in GROUPINGS.iter().enumerate() {
        let result = &results[position];
        assert_eq!(
            result["Index"].as_u64(),
            Some(position as u64),
            "case {case:?}: expected the result at position {position} to carry that \
             Index, got {result}"
        );
        let at = format!("ResultList[{position}]");
        let groups = groups_of(case, &at, result);
        for (group_position, group) in groups.iter().enumerate() {
            assert_group_rule(case, &format!("{at}.Entities[{group_position}]"), group);
        }

        let named = opened_by(case, &groups, opening);
        assert_eq!(
            named.len(),
            *size,
            "case {case:?}: expected {size} mention(s) of {opening:?}'s entity in {at}, \
             got {named:?}"
        );

        // A batch is a fan-out: document by document it answers exactly what the
        // single-document path answers for the same text, this member included.
        let single = comprehend
            .ok("DetectTargetedSentiment", &document(text))
            .await;
        assert_eq!(
            result["Entities"], single["Entities"],
            "case {case:?}: expected {at}.Entities to be what DetectTargetedSentiment \
             reports for the same document, got {result} against {single}"
        );
    }
}

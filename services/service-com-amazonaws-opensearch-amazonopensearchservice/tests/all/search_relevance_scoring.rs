// SPDX-License-Identifier: CC0-1.0

//! RELEVANCE on the domain's own search surface, driven over the real wire path: a signed
//! request to the endpoint a domain publishes, through the multi-service router, into the
//! mounted service.
//!
//! The rule, over the documents one index holds:
//!
//! > a search answers the documents its query selected MOST RELEVANT FIRST, each carrying the
//! > `_score` the engine's default similarity computed for it from the index's own corpus — a
//! > term few documents hold outweighs one nearly all of them hold, a document repeating a
//! > term outranks one carrying it once, and a short field outranks a long one carrying the
//! > same term — while a field whose mapping asks for the BOOLEAN similarity scores every
//! > document carrying the term alike, and `_explain` reports the arithmetic each score came
//! > from.
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::rest_prefixed;

/// The domain whose published endpoint every request below is addressed to.
const DOMAIN: &str = "relevance-domain";

/// The index the documents are written into, and the analyzed field they carry their text in.
const INDEX: &str = "ranked";
const FIELD: &str = "body";

/// The field whose mapping asks for the similarity that reads no corpus at all, beside the
/// analyzed field above.
const BOOLEAN_FIELD: &str = "label";

/// `CreateDomain`, then the index whose mappings carry one analyzed field and one field asking
/// for the boolean similarity.
async fn given_index(emulator: &Emulator) {
    let created = emulator
        .create(json!({
            "DomainName": DOMAIN,
            "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
            "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    let index = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{INDEX}"),
        Some(json!({
            "mappings": { "properties": {
                FIELD: { "type": "text" },
                BOOLEAN_FIELD: { "type": "text", "similarity": "boolean" },
            } },
        })),
    )
    .await;
    assert_eq!(
        index.status, 200,
        "case \"PUT /{INDEX}\": expected 200, got {} with {:?}",
        index.status, index.body
    );
}

/// Write one document and publish it to search at once, so what the search reads is decided by
/// the query and not by when a refresh happened to fall due.
async fn written(emulator: &Emulator, id: &str, source: Value) {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{INDEX}/_doc/{id}?refresh=true"),
        Some(source),
    )
    .await;
    assert!(
        answer.status == 200 || answer.status == 201,
        "case \"write {INDEX}/{id}\": expected 200 or 201, got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// `POST /{INDEX}/_search` with the body `body`.
async fn searched(emulator: &Emulator, body: Value) -> Answer {
    rest_prefixed(
        emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(body),
    )
    .await
}

/// The ids and scores an answer's hits carry, in the order the answer reports them.
fn ranked(answer: &Answer) -> Vec<(String, f64)> {
    answer.body["hits"]["hits"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|hit| {
            (
                hit["_id"].as_str().unwrap_or_default().to_string(),
                hit["_score"].as_f64().unwrap_or_default(),
            )
        })
        .collect()
}

/// The score one document carries for `query`, out of the hits it is among.
fn score_of(answer: &Answer, id: &str) -> f64 {
    ranked(answer)
        .into_iter()
        .find(|(hit, _)| hit == id)
        .map(|(_, score)| score)
        .unwrap_or_else(|| panic!("expected {id:?} among the hits, got {:?}", answer.body))
}

/// The documents the corpus below holds: a common term in every one of them, a term exactly
/// one holds, and the three pivot documents that differ only in how often they carry one term
/// and how long the field holding it is.
async fn given_corpus(emulator: &Emulator) {
    given_index(emulator).await;
    // Nine documents carrying the common term, one of which also carries the rare one.
    for ordinal in 0..9 {
        let id = format!("c{ordinal:03}");
        let text = if ordinal == 4 {
            "zebra common text".to_string()
        } else {
            "common text".to_string()
        };
        written(emulator, &id, json!({ FIELD: text, BOOLEAN_FIELD: "pivot" })).await;
    }
    // The pivots: one field length and one term frequency apart, so each factor of the
    // formula can be read on its own.
    written(
        emulator,
        "pivot-twice",
        json!({ FIELD: "pivot pivot", BOOLEAN_FIELD: "pivot" }),
    )
    .await;
    written(
        emulator,
        "pivot-short",
        json!({ FIELD: "pivot filler", BOOLEAN_FIELD: "pivot" }),
    )
    .await;
    written(
        emulator,
        "pivot-long",
        json!({
            FIELD: "pivot filler filler filler filler filler filler filler",
            BOOLEAN_FIELD: "pivot",
        }),
    )
    .await;
}

/// RULE: the hits are answered most relevant first, and the document holding the term few
/// documents hold leads — because its idf outweighs a term nearly every document carries.
#[tokio::test]
async fn hits_are_answered_most_relevant_first() {
    let emulator = Emulator::new();
    given_corpus(&emulator).await;

    // (case, the query, the id that must lead) — rows spanning what the rule generalises
    // over: a term one document holds against a term nine hold, the rare term alone, a term
    // one document repeats, and a composition one document satisfies twice over.
    let rows: [(&str, Value, &str); 4] = [
        (
            "a rare term beside a common one",
            json!({ "match": { FIELD: "zebra common" } }),
            "c004",
        ),
        (
            "the rare term alone",
            json!({ "match": { FIELD: "zebra" } }),
            "c004",
        ),
        (
            "a term one document repeats",
            json!({ "match": { FIELD: "pivot" } }),
            "pivot-twice",
        ),
        (
            "a composition one document satisfies twice over",
            json!({ "bool": { "should": [
                { "match": { FIELD: "zebra" } },
                { "match": { FIELD: "common" } },
            ] } }),
            "c004",
        ),
    ];
    for (case, query, leader) in rows {
        let answer = searched(&emulator, json!({ "query": query })).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let ranked = ranked(&answer);
        assert_eq!(
            ranked.first().map(|(id, _)| id.as_str()),
            Some(leader),
            "case {case:?}: expected {leader:?} to lead, got {ranked:?}"
        );
        // Descending, which is the order the hits are answered in.
        for pair in ranked.windows(2) {
            assert!(
                pair[0].1 >= pair[1].1,
                "case {case:?}: expected descending scores, got {ranked:?}"
            );
        }
        // The greatest score among the hits is what the answer reports as its max_score.
        let max_score = answer.body["hits"]["max_score"].as_f64();
        assert_eq!(
            max_score,
            ranked.first().map(|(_, score)| *score),
            "case {case:?}: expected max_score to be the leading hit's score, got \
             {max_score:?} with {ranked:?}"
        );
    }
}

/// RULE (the factors of that order): a document repeating a term outranks one carrying it
/// once, a short field outranks a long one carrying the same term, and a term few documents
/// hold is worth more than one nearly all of them hold.
#[tokio::test]
async fn the_score_reads_term_frequency_field_length_and_document_frequency() {
    let emulator = Emulator::new();
    given_corpus(&emulator).await;

    let pivot = searched(&emulator, json!({ "query": { "match": { FIELD: "pivot" } } })).await;
    assert_eq!(
        pivot.status, 200,
        "case \"the pivot query\": expected 200, got {} with {:?}",
        pivot.status, pivot.body
    );
    let twice = score_of(&pivot, "pivot-twice");
    let short = score_of(&pivot, "pivot-short");
    let long = score_of(&pivot, "pivot-long");
    assert!(
        twice > short,
        "case \"term frequency\": expected the document repeating the term to score above the \
         one carrying it once, got {twice} and {short}"
    );
    assert!(
        short > long,
        "case \"field length\": expected the shorter field to score above the longer one, got \
         {short} and {long}"
    );

    // The same document, asked about two terms of very different document frequency: the one
    // a single document holds is worth more than the one nine hold.
    let rare = searched(&emulator, json!({ "query": { "match": { FIELD: "zebra" } } })).await;
    let common = searched(&emulator, json!({ "query": { "match": { FIELD: "common" } } })).await;
    let rare_score = score_of(&rare, "c004");
    let common_score = score_of(&common, "c004");
    assert!(
        rare_score > common_score,
        "case \"document frequency\": expected the term one document holds to outweigh the \
         term nine hold, got {rare_score} and {common_score}"
    );
    // A query no document matches reports no hit and no score at all.
    let none = searched(&emulator, json!({ "query": { "match": { FIELD: "bistro" } } })).await;
    assert_eq!(
        (
            none.body["hits"]["total"]["value"].as_u64(),
            none.body["hits"]["max_score"].clone()
        ),
        (Some(0), Value::Null),
        "case \"a term no document carries\": expected no hit and no max_score, got {:?}",
        none.body
    );
}

/// RULE: a field whose mapping asks for the boolean similarity scores every document carrying
/// the term alike — the corpus counts for nothing on such a field.
#[tokio::test]
async fn a_field_asking_for_the_boolean_similarity_scores_every_match_alike() {
    let emulator = Emulator::new();
    given_corpus(&emulator).await;

    let answer = searched(
        &emulator,
        json!({ "query": { "match": { BOOLEAN_FIELD: "pivot" } }, "size": 20 }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the boolean-similarity field\": expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    let ranked = ranked(&answer);
    assert!(
        ranked.len() >= 3,
        "case \"the boolean-similarity field\": expected every document to match, got {ranked:?}"
    );
    for (id, score) in &ranked {
        assert!(
            (score - 1.0).abs() < f64::EPSILON,
            "case {id:?}: expected the boolean similarity's own weight of 1.0, got {score}"
        );
    }
}

/// RULE: `_explain` reports the arithmetic the score came from — the same value the hit
/// carries, with the document frequency and the term frequency it was computed from — and says
/// so where the query matches the document not at all.
#[tokio::test]
async fn explain_reports_the_arithmetic_behind_the_score() {
    let emulator = Emulator::new();
    given_corpus(&emulator).await;

    let query = json!({ "query": { "match": { FIELD: "zebra" } } });
    let searched = searched(&emulator, query.clone()).await;
    let scored = score_of(&searched, "c004");

    let explained = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_explain/c004"),
        Some(query.clone()),
    )
    .await;
    assert_eq!(
        (explained.status, explained.body["matched"].as_bool()),
        (200, Some(true)),
        "case \"a document the query matches\": expected a matched explanation, got {} with \
         {:?}",
        explained.status,
        explained.body
    );
    let value = explained.body["explanation"]["value"].as_f64();
    assert_eq!(
        value,
        Some(scored),
        "case \"the explained value\": expected the score the hit carries ({scored}), got \
         {value:?}"
    );
    // The factors the formula multiplies are reported under it, each naming what it was
    // computed from.
    let rendered = explained.body["explanation"].to_string();
    for factor in ["idf, computed as log(1 + (N - n + 0.5)", "tf, computed as freq /"] {
        assert!(
            rendered.contains(factor),
            "case {factor:?}: expected the explanation to report the factor, got {rendered}"
        );
    }

    // (case, the document explained, the status and whether it matched)
    let rows: [(&str, &str, u16, bool); 2] = [
        ("a document the query does not match", "c000", 200, false),
        ("a document the index does not hold", "nonesuch", 404, false),
    ];
    for (case, id, status, matched) in rows {
        let answer = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{INDEX}/_explain/{id}"),
            Some(query.clone()),
        )
        .await;
        assert_eq!(
            (answer.status, answer.body["matched"].as_bool()),
            (status, Some(matched)),
            "case {case:?}: expected ({status}, matched {matched}), got {} with {:?}",
            answer.status,
            answer.body
        );
    }
}

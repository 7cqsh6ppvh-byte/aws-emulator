// SPDX-License-Identifier: CC0-1.0

//! What a TERM-LEVEL clause of a search compares against, driven over the real wire path: a
//! request addressed to the domain through the multi-service router, into the mounted service.
//!
//! The rule under test: **a term-level clause (`term`, `terms`) is NOT analysed, and what it
//! compares its value against is what the field INDEXES — the whole value for a field that
//! indexes values whole (a `keyword`, a number, a boolean, an instant) and each token of its
//! own analysis chain for an analysed field (a `text`) — so a multi-word or mixed-case value
//! matches no document of an analysed field, while each of the lowercase tokens that value
//! analyses to matches the documents holding it. A `match` on the same field asks the same
//! question of the terms ITS text analyses to, which is what makes the two clauses differ.**
//!
//! The rows span what the rule generalises over: the mapped type of the field asked about
//! (`text`, `keyword`, a `keyword` multi-field of a text field, an integer, a boolean, a
//! date), the shape of the value (one token, several, mixed case, a number, an instant in
//! another of its forms), and the clause asking (`term`, `terms`, and a `match` beside them as
//! the analysed control).
//!
//! The control-plane harness comes from [`super::domain_lifecycle`], the created domain from
//! [`super::data_source_registry`] and the data-plane wire from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of them.

use serde_json::{json, Value};

use super::data_source_registry::created_domain;
use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::rest_prefixed;

/// The domain and the index every case here drives.
const DOMAIN: &str = "term-level-queries";
const INDEX: &str = "catalog";

/// The mappings the index carries: one field per kind of indexing the rule distinguishes —
/// an analysed `text`, a `keyword` holding whole values, a text field with a `keyword`
/// multi-field, a number, a boolean and an instant. The types are the ones
/// `smithy_query(query="shape",shape="...")` plays no part in: the index mapping vocabulary is
/// the engine's, read from the field types this plane's own mapping API takes.
fn mappings() -> Value {
    json!({
        "mappings": {
            "properties": {
                "code": { "type": "text" },
                "code_exact": { "type": "keyword" },
                "title": {
                    "type": "text",
                    "fields": { "raw": { "type": "keyword" } }
                },
                "count": { "type": "integer" },
                "flag": { "type": "boolean" },
                "at": { "type": "date" },
            }
        }
    })
}

/// The documents the rows are read over, as `(id, source)`.
fn documents() -> Vec<(&'static str, Value)> {
    vec![
        (
            "d1",
            json!({
                "code": "Alpha Beta",
                "code_exact": "Alpha Beta",
                "title": "Alpha Beta",
                "count": 7,
                "flag": true,
                "at": "2026-01-02",
            }),
        ),
        (
            "d2",
            json!({
                "code": "gamma",
                "code_exact": "gamma",
                "title": "gamma",
                "count": 8,
                "flag": false,
                "at": "2026-01-03",
            }),
        ),
    ]
}

/// One case: the query asked, and the documents the rule says it selects.
struct Row {
    case: &'static str,
    query: Value,
    hits: &'static [&'static str],
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term on an analysed field for a multi-word, mixed-case value",
            query: json!({ "term": { "code": "Alpha Beta" } }),
            hits: &[],
        },
        Row {
            case: "a term on that field for one of the tokens it analyses to",
            query: json!({ "term": { "code": "alpha" } }),
            hits: &["d1"],
        },
        Row {
            case: "a term on that field for the other token",
            query: json!({ "term": { "code": "beta" } }),
            hits: &["d1"],
        },
        Row {
            case: "a term on that field for a token in the case the source wrote it",
            query: json!({ "term": { "code": "Alpha" } }),
            hits: &[],
        },
        Row {
            case: "a term on that field for a single-token value",
            query: json!({ "term": { "code": "gamma" } }),
            hits: &["d2"],
        },
        Row {
            case: "a term on a keyword field for the whole value",
            query: json!({ "term": { "code_exact": "Alpha Beta" } }),
            hits: &["d1"],
        },
        Row {
            case: "a term on that keyword field for one token of it",
            query: json!({ "term": { "code_exact": "alpha" } }),
            hits: &[],
        },
        Row {
            case: "a term on the keyword multi-field of a text field",
            query: json!({ "term": { "title.raw": "Alpha Beta" } }),
            hits: &["d1"],
        },
        Row {
            case: "the same value on the analysed field above it",
            query: json!({ "term": { "title": "Alpha Beta" } }),
            hits: &[],
        },
        Row {
            case: "a terms clause naming tokens of both documents",
            query: json!({ "terms": { "code": ["alpha", "gamma"] } }),
            hits: &["d1", "d2"],
        },
        Row {
            case: "a terms clause naming the unanalysed whole value",
            query: json!({ "terms": { "code": ["Alpha Beta"] } }),
            hits: &[],
        },
        Row {
            case: "a term on a number",
            query: json!({ "term": { "count": 7 } }),
            hits: &["d1"],
        },
        Row {
            case: "a term on a boolean",
            query: json!({ "term": { "flag": true } }),
            hits: &["d1"],
        },
        Row {
            case: "a term on an instant",
            query: json!({ "term": { "at": "2026-01-03" } }),
            hits: &["d2"],
        },
        Row {
            case: "a match on the analysed field, which analyses its own text",
            query: json!({ "match": { "code": "Alpha Beta" } }),
            hits: &["d1"],
        },
        Row {
            case: "a match_phrase on the analysed field, over the terms in order",
            query: json!({ "match_phrase": { "code": "alpha beta" } }),
            hits: &["d1"],
        },
        Row {
            case: "a match on the keyword field, which is not analysed",
            query: json!({ "match": { "code_exact": "Alpha Beta" } }),
            hits: &["d1"],
        },
    ]
}

/// The ids a search answered, in the order it answered them.
fn hit_ids(answer: &Answer) -> Vec<String> {
    answer.body["hits"]["hits"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .filter_map(|hit| hit["_id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: a term-level clause compares its own value, unanalysed, against the terms the field
/// indexes.
#[tokio::test]
async fn a_term_level_clause_compares_the_terms_the_field_indexes() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    let created = rest_prefixed(
        &emulator,
        DOMAIN,
        "PUT",
        &format!("/{INDEX}"),
        Some(mappings()),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"PUT /{INDEX}\": expected the index to be created, got {} with {:?}",
        created.status, created.body
    );
    for (id, source) in documents() {
        let written = rest_prefixed(
            &emulator,
            DOMAIN,
            "PUT",
            &format!("/{INDEX}/_doc/{id}?refresh=true"),
            Some(source),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case \"PUT /{INDEX}/_doc/{id}\": expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );
    }

    for row in rows() {
        let case = row.case;
        let answered = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{INDEX}/_search"),
            Some(json!({ "query": row.query, "sort": [{ "code_exact": "asc" }] })),
        )
        .await;
        let expected: Vec<String> = row.hits.iter().map(|id| (*id).to_string()).collect();
        assert_eq!(
            (answered.status, hit_ids(&answered)),
            (200, expected.clone()),
            "case {case:?}: expected {expected:?}, got {} with {:?}",
            answered.status,
            answered.body
        );
        assert_eq!(
            answered.body["hits"]["total"]["value"].as_u64(),
            Some(expected.len() as u64),
            "case {case:?}: expected the total to count the same hits, got {:?}",
            answered.body["hits"]
        );
        // The same question asked as a COUNT answers the same number: the two routes resolve
        // the documents the same way.
        let counted = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{INDEX}/_count"),
            Some(json!({ "query": row.query })),
        )
        .await;
        assert_eq!(
            (counted.status, counted.body["count"].as_u64()),
            (200, Some(expected.len() as u64)),
            "case {case:?}: expected the count to agree with the search, got {} with {:?}",
            counted.status,
            counted.body
        );
    }
}

/// RULE: the same distinction holds for the documents a by-query write selects, because a
/// by-query write resolves its documents through the very same reading of the query — a
/// `term` naming a multi-word value on an analysed field selects nothing to delete, and the
/// field's own tokens select the document.
#[tokio::test]
async fn a_by_query_write_selects_by_the_same_terms() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    let index = "by-query-terms";
    let created = rest_prefixed(
        &emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}"),
        Some(mappings()),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"PUT /{index}\": expected the index to be created, got {} with {:?}",
        created.status, created.body
    );
    for (id, source) in documents() {
        let written = rest_prefixed(
            &emulator,
            DOMAIN,
            "PUT",
            &format!("/{index}/_doc/{id}?refresh=true"),
            Some(source),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case \"PUT /{index}/_doc/{id}\": expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );
    }

    // (the case, the clause, how many documents it must select)
    for (case, query, selected) in [
        (
            "the unanalysed whole value on an analysed field",
            json!({ "term": { "code": "Alpha Beta" } }),
            0_u64,
        ),
        (
            "one token of that field",
            json!({ "term": { "code": "alpha" } }),
            1,
        ),
    ] {
        let answered = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{index}/_delete_by_query"),
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(
            (
                answered.status,
                answered.body["total"].as_u64(),
                answered.body["deleted"].as_u64()
            ),
            (200, Some(selected), Some(selected)),
            "case {case:?}: expected {selected} documents selected, got {} with {:?}",
            answered.status,
            answered.body
        );
    }
}

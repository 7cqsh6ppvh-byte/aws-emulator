// SPDX-License-Identifier: CC0-1.0

//! The TERM-LEVEL and VECTOR queries of the domain's search surface, and the per-document
//! REVISION a hit reports — driven over the real wire path: a signed request to the endpoint a
//! domain publishes, through the multi-service router, into the mounted service.
//!
//! Three rules, each over a set of inputs rather than over one query:
//!
//! > a `prefix` clause selects exactly the documents holding a term that BEGINS with the text
//! > it carries, compared against the terms the field indexes — the value itself for a field
//! > holding its values whole and each token for an analyzed one — and the same clause under
//! > `_count` reports how many there are;
//! >
//! > a `knn` clause over a `knn_vector` field answers the NEAREST `k` documents to the vector
//! > it carries, ordered by decreasing similarity;
//! >
//! > a hit reports the `_version` of the revision the searchable view holds for the document
//! > where the request asked for versions, and reports none where it did not.
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// The domain whose published endpoint every request below is addressed to.
const DOMAIN: &str = "term-query-domain";

/// The index the documents are written into.
const INDEX: &str = "catalog";

/// `CreateDomain`, then the index whose mappings carry an exact-term field, an analyzed field
/// and a vector field.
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
            "settings": { "index": { "knn": true } },
            "mappings": { "properties": {
                "sku": { "type": "keyword" },
                "title": { "type": "text" },
                "embedding": { "type": "knn_vector", "dimension": 2 },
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

/// Write one document and publish it to search at once.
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

/// The ids an answer's hits carry, in the order the answer reports them.
fn hit_ids(answer: &Answer) -> Vec<String> {
    answer.body["hits"]["hits"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|hit| hit["_id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The documents the prefix rows below are asked of: exact-term skus and analyzed titles.
async fn given_catalog(emulator: &Emulator) {
    given_index(emulator).await;
    for (id, sku, title) in [
        ("d1", "orig-0001", "Origin kettle"),
        ("d2", "orig-0002", "original teapot"),
        ("d3", "repl-0003", "Replacement kettle"),
        ("d4", "ORIG-0004", "origami press"),
    ] {
        written(emulator, id, json!({ "sku": sku, "title": title })).await;
    }
}

/// RULE: a `prefix` selects exactly the documents holding a term that begins with the text,
/// on an exact-term field and on an analyzed one, and `_count` over the same clause reports
/// how many there are.
#[tokio::test]
async fn a_prefix_clause_selects_the_documents_whose_term_begins_with_it() {
    let emulator = Emulator::new();
    given_catalog(&emulator).await;

    // (case, the clause, the ids it must select) — rows spanning what the rule generalises
    // over: the field's own kind (whole values against analyzed tokens), the length of the
    // prefix, a prefix no term begins with, the whole term, and the case of both sides.
    let rows: [(&str, Value, Vec<&str>); 7] = [
        (
            "a prefix of an exact-term field",
            json!({ "prefix": { "sku": "orig-" } }),
            vec!["d1", "d2"],
        ),
        (
            "a longer prefix of the same field",
            json!({ "prefix": { "sku": "orig-0002" } }),
            vec!["d2"],
        ),
        (
            "a one-character prefix",
            json!({ "prefix": { "sku": "r" } }),
            vec!["d3"],
        ),
        (
            "a prefix no term begins with",
            json!({ "prefix": { "sku": "zzz" } }),
            vec![],
        ),
        (
            "a prefix in another case, compared as written",
            json!({ "prefix": { "sku": "ORIG-" } }),
            vec!["d4"],
        ),
        (
            "the same prefix with the case ignored",
            json!({ "prefix": { "sku": { "value": "ORIG-", "case_insensitive": true } } }),
            vec!["d1", "d2", "d4"],
        ),
        (
            "a prefix of an analyzed field's own tokens",
            json!({ "prefix": { "title": "orig" } }),
            vec!["d1", "d2", "d4"],
        ),
    ];
    for (case, clause, expected) in rows {
        let answer = searched(
            &emulator,
            json!({ "query": clause.clone(), "sort": [{ "sku": "asc" }] }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let mut found = hit_ids(&answer);
        found.sort();
        let mut expected: Vec<String> = expected.iter().map(|id| (*id).to_string()).collect();
        expected.sort();
        assert_eq!(
            found, expected,
            "case {case:?}: expected the hits {expected:?}, got {found:?}"
        );
        // The same clause under `_count` reports exactly as many documents.
        let counted = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{INDEX}/_count"),
            Some(json!({ "query": clause })),
        )
        .await;
        assert_eq!(
            (counted.status, counted.body["count"].as_u64()),
            (200, Some(expected.len() as u64)),
            "case {case:?}: expected a count of {}, got {} with {:?}",
            expected.len(),
            counted.status,
            counted.body
        );
    }
}

/// RULE: a `knn` clause answers the nearest `k` documents to the vector it carries, ordered by
/// decreasing similarity.
#[tokio::test]
async fn a_knn_clause_answers_the_nearest_neighbours_in_order() {
    let emulator = Emulator::new();
    given_index(&emulator).await;
    // Four documents at known distances from the origin, so the order a query at the origin
    // asks for is known without reading any score.
    for (id, vector) in [
        ("near", json!([0.0, 1.0])),
        ("middle", json!([0.0, 2.0])),
        ("far", json!([0.0, 4.0])),
        ("furthest", json!([0.0, 8.0])),
    ] {
        written(&emulator, id, json!({ "sku": id, "embedding": vector })).await;
    }
    // A document holding no vector at all is a neighbour of nothing.
    written(&emulator, "unmapped", json!({ "sku": "unmapped" })).await;

    // (case, the vector asked about, k, the ids in the order they must come)
    let rows: [(&str, Value, u64, Vec<&str>); 4] = [
        (
            "every neighbour of the origin",
            json!([0.0, 0.0]),
            4,
            vec!["near", "middle", "far", "furthest"],
        ),
        (
            "the two nearest of the origin",
            json!([0.0, 0.0]),
            2,
            vec!["near", "middle"],
        ),
        (
            "a single nearest neighbour",
            json!([0.0, 0.0]),
            1,
            vec!["near"],
        ),
        (
            "neighbours of a point among them",
            json!([0.0, 5.0]),
            3,
            vec!["far", "furthest", "middle"],
        ),
    ];
    for (case, vector, k, expected) in rows {
        let answer = searched(
            &emulator,
            json!({ "query": { "knn": { "embedding": { "vector": vector, "k": k } } } }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let found = hit_ids(&answer);
        assert_eq!(
            found, expected,
            "case {case:?}: expected the neighbours {expected:?} in that order, got {found:?}"
        );
        let total = answer.body["hits"]["total"]["value"].as_u64();
        assert_eq!(
            total,
            Some(expected.len() as u64),
            "case {case:?}: expected the neighbours asked for to be the whole total, got \
             {total:?}"
        );
    }

    // (case, the clause the request sent, the error type it earns) — a clause stating no
    // vector or no neighbour count states no vector search at all.
    let refusals: [(&str, Value, &str); 2] = [
        (
            "a knn clause naming no vector",
            json!({ "knn": { "embedding": { "k": 2 } } }),
            "parsing_exception",
        ),
        (
            "a knn clause asking for no neighbour",
            json!({ "knn": { "embedding": { "vector": [0.0, 1.0], "k": 0 } } }),
            "illegal_argument_exception",
        ),
    ];
    for (case, clause, expected) in refusals {
        let answer = searched(&emulator, json!({ "query": clause })).await;
        assert_eq!(
            (answer.status, error_type(&answer)),
            (400, expected.to_string()),
            "case {case:?}: expected the engine's own refusal, got {} with {:?}",
            answer.status,
            answer.body
        );
    }
}

/// RULE: a hit reports the `_version` of the revision the searchable view holds where the
/// request asked for versions, and reports none where it did not.
#[tokio::test]
async fn a_hit_reports_the_revision_the_request_asked_for() {
    let emulator = Emulator::new();
    given_index(&emulator).await;
    written(&emulator, "v1", json!({ "sku": "v1", "title": "first" })).await;

    // (case, how many times the document has been written, the version a hit must report)
    for expected in 1..=3_u64 {
        if expected > 1 {
            written(
                &emulator,
                "v1",
                json!({ "sku": "v1", "title": format!("revision {expected}") }),
            )
            .await;
        }
        let answer = searched(&emulator, json!({ "query": { "match_all": {} }, "version": true }))
            .await;
        assert_eq!(
            answer.status, 200,
            "case \"version {expected}\": expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = answer.body["hits"]["hits"][0]["_version"].as_u64();
        assert_eq!(
            reported,
            Some(expected),
            "case \"version {expected}\": expected the revision the view holds, got \
             {reported:?} with {:?}",
            answer.body
        );
    }

    // (case, the body the search sent, whether the hit carries the member)
    let rows: [(&str, Value, bool); 3] = [
        (
            "a search asking for versions",
            json!({ "query": { "match_all": {} }, "version": true }),
            true,
        ),
        (
            "a search asking for none",
            json!({ "query": { "match_all": {} } }),
            false,
        ),
        (
            "a search asking for them off",
            json!({ "query": { "match_all": {} }, "version": false }),
            false,
        ),
    ];
    for (case, body, carries) in rows {
        let answer = searched(&emulator, body).await;
        let present = answer.body["hits"]["hits"][0]
            .get("_version")
            .is_some_and(|version| !version.is_null());
        assert_eq!(
            present, carries,
            "case {case:?}: expected the hit to carry a version: {carries}, got {:?}",
            answer.body["hits"]["hits"][0]
        );
    }
}

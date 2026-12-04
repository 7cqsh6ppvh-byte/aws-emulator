// SPDX-License-Identifier: CC0-1.0

//! What a WRITE adds to its index's mappings, and what an aggregation computes over the
//! documents a query selected — driven over the real wire path: a signed request to the
//! endpoint a domain publishes, through the multi-service router, into the mounted service.
//!
//! Two rules:
//!
//! > a field no mapping and no template covers is mapped BY THE WRITE that introduced it,
//! > with the type its value derives — a string as analyzed text with an exact-term
//! > sub-field, a whole number as a long, a fraction as a float, a boolean as a boolean, an
//! > ISO instant as a date, an object as an object whose own members are mapped the same way —
//! > and `GET /{index}/_mapping` reports that type thereafter, while a level of the mappings
//! > that asks for no dynamic mapping gains no field;
//! >
//! > an aggregation is computed over the documents the query selected: a `terms` aggregation
//! > reports one bucket per distinct value most frequent first, and the metric aggregations
//! > report the arithmetic of the values those documents hold.
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::rest_prefixed;

/// The domain whose published endpoint every request below is addressed to.
const DOMAIN: &str = "mapping-domain";

/// The index the documents are written into.
const INDEX: &str = "introduced";

/// `CreateDomain`, and nothing else: the index below is the one a WRITE creates, which is the
/// index no mapping of its own covers.
async fn given_domain(emulator: &Emulator) {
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
}

/// Write one document into `index` and publish it to search at once.
async fn written(emulator: &Emulator, index: &str, id: &str, source: Value) {
    let answer = rest_prefixed(
        emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}/_doc/{id}?refresh=true"),
        Some(source),
    )
    .await;
    assert!(
        answer.status == 200 || answer.status == 201,
        "case \"write {index}/{id}\": expected 200 or 201, got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// `GET /{index}/_mapping`, as the mappings of that one index.
async fn mappings(emulator: &Emulator, index: &str) -> Value {
    let answer = rest_prefixed(emulator, DOMAIN, "GET", &format!("/{index}/_mapping"), None).await;
    assert_eq!(
        answer.status, 200,
        "case \"GET /{index}/_mapping\": expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body[index]["mappings"].clone()
}

/// RULE: the write that first carries a field maps it with the type its value derives, and a
/// read of the mappings reports that type thereafter.
#[tokio::test]
async fn a_write_maps_the_fields_its_document_introduces() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;

    // (case, the value the document carries, the type the mapping must report) — rows
    // spanning the JSON types the derivation covers, including the two strings that are told
    // apart by date detection.
    let rows: [(&str, Value, &str); 6] = [
        ("a string", json!("zebra stripes"), "text"),
        ("a whole number", json!(42), "long"),
        ("a fraction", json!(1.5), "float"),
        ("a boolean", json!(true), "boolean"),
        ("an ISO instant", json!("2026-01-01"), "date"),
        ("a count of milliseconds as text", json!("1767225600000"), "text"),
    ];
    for (ordinal, (case, value, expected)) in rows.into_iter().enumerate() {
        let field = format!("introduced_{ordinal}");
        written(
            &emulator,
            INDEX,
            &format!("d{ordinal}"),
            json!({ field.clone(): value }),
        )
        .await;
        let mappings = mappings(&emulator, INDEX).await;
        let reported = mappings["properties"][&field]["type"].as_str();
        assert_eq!(
            reported,
            Some(expected),
            "case {case:?}: expected the field mapped as {expected:?}, got {reported:?} in \
             {mappings:?}"
        );
        if expected == "text" {
            // A string field is mapped WITH the exact-term sub-field dynamic mapping adds
            // beside it, which is what makes one field searchable as text and usable as a
            // term.
            let sub = mappings["properties"][&field]["fields"]["keyword"]["type"].as_str();
            assert_eq!(
                sub,
                Some("keyword"),
                "case {case:?}: expected the exact-term sub-field beside it, got {mappings:?}"
            );
        }
    }

    // An OBJECT is mapped as the object it is, with its own members mapped the same way.
    written(
        &emulator,
        INDEX,
        "nested",
        json!({ "actor": { "id": "a-1", "age": 7 } }),
    )
    .await;
    let mappings = mappings(&emulator, INDEX).await;
    let actor = &mappings["properties"]["actor"]["properties"];
    assert_eq!(
        (actor["id"]["type"].as_str(), actor["age"]["type"].as_str()),
        (Some("text"), Some("long")),
        "case \"an object field\": expected its members mapped on their own, got {mappings:?}"
    );

    // The field a write mapped is one a query can be written against, which is what makes
    // the reported type usable rather than decorative.
    let found = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({ "query": { "match": { "introduced_0": "zebra" } } })),
    )
    .await;
    assert_eq!(
        (found.status, found.body["hits"]["total"]["value"].as_u64()),
        (200, Some(1)),
        "case \"a query against the dynamically mapped field\": expected the document it \
         mapped, got {} with {:?}",
        found.status,
        found.body
    );
}

/// RULE (the other side of the same rule): a level of the mappings that asks for no dynamic
/// mapping gains no field, whichever way the request wrote the parameter.
#[tokio::test]
async fn a_level_asking_for_no_dynamic_mapping_gains_no_field() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;

    // (case, the `dynamic` the index was created with, whether the field is mapped)
    let rows: [(&str, Value, bool); 4] = [
        ("the parameter left unset", Value::Null, true),
        ("the parameter written as true", json!(true), true),
        ("the parameter written as false", json!(false), false),
        ("the parameter written as the text false", json!("false"), false),
    ];
    for (ordinal, (case, dynamic, mapped)) in rows.into_iter().enumerate() {
        let index = format!("{INDEX}-dynamic-{ordinal}");
        let mut body = json!({ "mappings": { "properties": {
            "known": { "type": "keyword" },
        } } });
        if !dynamic.is_null() {
            body["mappings"]["dynamic"] = dynamic;
        }
        let created = rest_prefixed(
            &emulator,
            DOMAIN,
            "PUT",
            &format!("/{index}"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the index created, got {} with {:?}",
            created.status, created.body
        );
        written(
            &emulator,
            &index,
            "d1",
            json!({ "known": "k", "newcomer": "zebra" }),
        )
        .await;
        let mappings = mappings(&emulator, &index).await;
        let reported = mappings["properties"]["newcomer"]["type"].as_str();
        assert_eq!(
            reported.is_some(),
            mapped,
            "case {case:?}: expected the field mapped: {mapped}, got {mappings:?}"
        );
    }
}

/// RULE: an aggregation is computed over the documents the query selected — the `terms`
/// buckets most frequent first, and the metrics over the values those documents hold.
#[tokio::test]
async fn aggregations_are_computed_over_the_selected_documents() {
    let emulator = Emulator::new();
    given_domain(&emulator).await;
    let index = format!("{INDEX}-aggregated");
    let created = rest_prefixed(
        &emulator,
        DOMAIN,
        "PUT",
        &format!("/{index}"),
        Some(json!({ "mappings": { "properties": {
            "colour": { "type": "keyword" },
            "price": { "type": "integer" },
            "listed": { "type": "boolean" },
        } } })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"PUT /{index}\": expected 200, got {} with {:?}",
        created.status, created.body
    );
    // Three colours at different frequencies, and one document the query below leaves out.
    for (id, colour, price, listed) in [
        ("a1", "red", 10, true),
        ("a2", "red", 20, true),
        ("a3", "red", 30, true),
        ("a4", "blue", 40, true),
        ("a5", "blue", 50, true),
        ("a6", "green", 60, true),
        ("a7", "green", 1_000, false),
    ] {
        written(
            &emulator,
            &index,
            id,
            json!({ "colour": colour, "price": price, "listed": listed }),
        )
        .await;
    }

    let answer: Answer = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{index}/_search"),
        Some(json!({
            "size": 0,
            "query": { "term": { "listed": "true" } },
            "aggs": {
                "by_colour": { "terms": { "field": "colour" } },
                "price_stats": { "stats": { "field": "price" } },
                "price_total": { "sum": { "field": "price" } },
            },
        })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the aggregation search\": expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    let buckets: Vec<(String, u64)> = answer.body["aggregations"]["by_colour"]["buckets"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|bucket| {
            (
                bucket["key"].as_str().unwrap_or_default().to_string(),
                bucket["doc_count"].as_u64().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        buckets,
        vec![
            ("red".to_string(), 3),
            ("blue".to_string(), 2),
            ("green".to_string(), 1),
        ],
        "case \"the terms buckets\": expected one bucket per value, most frequent first, got \
         {buckets:?}"
    );

    // The metrics are over the SELECTED documents — the one the query left out is in none of
    // them, which is what makes the arithmetic the query's own.
    let stats = &answer.body["aggregations"]["price_stats"];
    assert_eq!(
        (
            stats["count"].as_u64(),
            stats["min"].as_f64(),
            stats["max"].as_f64(),
            stats["sum"].as_f64(),
            stats["avg"].as_f64(),
        ),
        (Some(6), Some(10.0), Some(60.0), Some(210.0), Some(35.0)),
        "case \"the stats metric\": expected the arithmetic of the selected documents, got \
         {stats:?}"
    );
    assert_eq!(
        answer.body["aggregations"]["price_total"]["value"].as_f64(),
        Some(210.0),
        "case \"the sum metric\": expected the same sum the multi-value metric reports, got \
         {:?}",
        answer.body["aggregations"]
    );
}

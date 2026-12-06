// SPDX-License-Identifier: CC0-1.0

//! How a domain's index reads the LEAVES of an object field that holds an ARRAY of
//! sub-objects — driven over the real wire path: a signed request to the domain's own data
//! plane, through the multi-service router, into the mounted service.
//!
//! One rule, asserted over tables of inputs rather than one recorded call:
//!
//! > a field path addresses a document's own members, and an array standing at any step of
//! > that path is walked element-wise: the leaves of an `object` field's sub-objects are
//! > FLATTENED into multi-valued fields of the document holding them, with nothing recording
//! > which sub-object each value came from — so a conjunction over two such leaves selects a
//! > document whose values came from DIFFERENT sub-objects as readily as one whose single
//! > sub-object carries both. A field mapped `nested` is the exception the mapping exists
//! > for: its sub-objects are documents of their own, which the top-level query reads none of
//! > and only a `nested` clause naming that path asks a question of, one sub-object at a
//! > time.
//!
//! Which matters because an `object` field is the default and by far the most common way a
//! client models a repeated sub-structure: read as holding nothing, every term, match, range,
//! `exists` and aggregation over its leaves answers empty, and the whole reason to choose
//! `nested` over `object` — sub-document isolation against flattening — cannot be observed.
//!
//! The rows differ along what the rule generalises over: how many sub-objects the array holds
//! and which of them carries which value, whether the field holds an array at all (a single
//! sub-object, and a path with no array in it), how deep the arrays nest (an array of objects
//! holding arrays of objects), the TYPE of the leaf (a keyword, an analyzed text, a number
//! compared by a range), and the clause form asking the question (`term`, `terms`, `match`,
//! `range`, `exists`, `prefix`, a `terms` aggregation and an order).
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::rest_prefixed;

/// The domain whose own data plane every request below is addressed to.
const DOMAIN: &str = "object-plane";

/// The index every row is read over.
const INDEX: &str = "cases";

/// The mapping that index is created with: the same leaves under an `object` field and under
/// a `nested` one, so the only difference between the two halves of the rule is the mapping.
///
/// The member names and the two object types are the mapping parameters the engine documents
/// for an object field ("object" and "nested", under `properties`); nothing here is read off
/// a request.
fn cases_mapping() -> Value {
    json!({
        "settings": { "index": { "number_of_shards": 1, "number_of_replicas": 0 } },
        "mappings": { "properties": {
            "case": { "type": "keyword" },
            "tickets": { "type": "object", "properties": {
                "assignee": { "type": "keyword" },
                "state": { "type": "keyword" },
                "age": { "type": "integer" },
                "note": { "type": "text" },
            } },
            "owner": { "type": "object", "properties": {
                "name": { "type": "keyword" },
            } },
            "releases": { "type": "object", "properties": {
                "versions": { "type": "object", "properties": {
                    "name": { "type": "keyword" },
                } },
            } },
            "audit": { "type": "nested", "properties": {
                "assignee": { "type": "keyword" },
                "state": { "type": "keyword" },
            } },
        } }
    })
}

/// The documents the tables are read over.
///
/// `c1` carries `alice` and `closed` in DIFFERENT sub-objects and `c2` carries both in ONE,
/// which is what separates a flattened reading from an isolated one; `c3` holds a single
/// sub-object rather than an array, `c4` an array of one, `c5` arrays nested two deep, and
/// `c6` nothing at the object field at all.
fn documents() -> Vec<(&'static str, Value)> {
    vec![
        (
            "c1",
            json!({
                "case": "c1",
                "tickets": [
                    { "assignee": "alice", "state": "open", "age": 3, "note": "needs review" },
                    { "assignee": "bob", "state": "closed", "age": 9, "note": "escalated now" },
                ],
                "audit": [
                    { "assignee": "alice", "state": "open" },
                    { "assignee": "bob", "state": "closed" },
                ],
            }),
        ),
        (
            "c2",
            json!({
                "case": "c2",
                "tickets": [
                    { "assignee": "alice", "state": "closed", "age": 7, "note": "escalated too" },
                ],
                "audit": [{ "assignee": "alice", "state": "closed" }],
            }),
        ),
        (
            "c3",
            json!({
                "case": "c3",
                "tickets": { "assignee": "carol", "state": "open", "age": 1 },
                "owner": { "name": "carol" },
            }),
        ),
        (
            "c4",
            json!({
                "case": "c4",
                "tickets": [{ "assignee": "dan", "state": "open", "age": 11 }],
                "owner": [{ "name": "dan" }],
            }),
        ),
        (
            "c5",
            json!({
                "case": "c5",
                "releases": [
                    { "versions": [{ "name": "1.0" }, { "name": "1.1" }] },
                    { "versions": [{ "name": "2.0" }] },
                ],
            }),
        ),
        ("c6", json!({ "case": "c6", "tickets": [] })),
    ]
}

/// `CreateDomain`, then the index, its documents and the refresh that publishes them.
async fn given_indexed(emulator: &Emulator) {
    let created = emulator
        .create(json!({
            "DomainName": DOMAIN,
            "EngineVersion": "OpenSearch_2.11",
            "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
            "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    let index = rest_prefixed(emulator, DOMAIN, "PUT", &format!("/{INDEX}"), Some(cases_mapping()))
        .await;
    assert_eq!(
        index.status, 200,
        "case \"PUT /{INDEX}\": expected 200, got {} with {:?}",
        index.status, index.body
    );
    for (id, source) in documents() {
        let written = rest_prefixed(
            emulator,
            DOMAIN,
            "PUT",
            &format!("/{INDEX}/_doc/{id}"),
            Some(source.clone()),
        )
        .await;
        assert_eq!(
            (written.status, written.body["result"].as_str()),
            (201, Some("created")),
            "case write {INDEX}/{id}: expected 201 created, got {} with {:?}",
            written.status,
            written.body
        );
    }
    let refreshed =
        rest_prefixed(emulator, DOMAIN, "POST", &format!("/{INDEX}/_refresh"), None).await;
    assert_eq!(
        refreshed.status, 200,
        "case \"POST /{INDEX}/_refresh\": expected 200, got {} with {:?}",
        refreshed.status, refreshed.body
    );
}

/// One search of that index, ordered by the document's own `case` so the hits of every row
/// are compared in one stated order.
async fn search(emulator: &Emulator, query: Value) -> Answer {
    rest_prefixed(
        emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({ "query": query, "sort": [{ "case": "asc" }], "size": 20 })),
    )
    .await
}

/// The ids a search answered, in the order it answered them.
fn hit_ids(answer: &Answer) -> Vec<String> {
    answer.body["hits"]["hits"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .map(|hit| hit["_id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// One row of a table: the clause asked, and the documents that hold what it asks.
struct Row {
    case: &'static str,
    query: Value,
    expected: Vec<&'static str>,
}

/// Ask every row of `rows` and assert the hits and the total.
async fn asked(emulator: &Emulator, rows: &[Row]) {
    for row in rows {
        let answered = search(emulator, row.query.clone()).await;
        let expected: Vec<String> = row.expected.iter().map(|id| (*id).to_string()).collect();
        assert_eq!(
            (answered.status, hit_ids(&answered)),
            (200, expected.clone()),
            "case {:?}: expected {expected:?}, got {} with {:?}",
            row.case,
            answered.status,
            answered.body
        );
        assert_eq!(
            answered.body["hits"]["total"]["value"].as_u64(),
            Some(expected.len() as u64),
            "case {:?}: expected the total to count the same hits, got {:?}",
            row.case,
            answered.body
        );
    }
}

/// RULE (the sequence the whole rule serves): a conjunction over two leaves of an `object`
/// field holding an array of sub-objects selects the document whose values came from
/// different sub-objects as readily as the one whose single sub-object carries both — the
/// flattening that makes `nested` necessary.
#[tokio::test]
async fn a_conjunction_over_object_leaves_matches_across_sub_objects() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let both = search(
        &emulator,
        json!({ "bool": { "must": [
            { "term": { "tickets.assignee": "alice" } },
            { "term": { "tickets.state": "closed" } },
        ] } }),
    )
    .await;
    assert_eq!(
        (both.status, hit_ids(&both)),
        (200, vec!["c1".to_string(), "c2".to_string()]),
        "case \"alice AND closed over a flattened object field\": expected the cross-matching \
         document and the one holding both in one sub-object, got {} with {:?}",
        both.status,
        both.body
    );

    // The read changed nothing a later caller sees: the same conjunction answers the same
    // hits, and each document still reads back as it was written.
    let again = search(
        &emulator,
        json!({ "bool": { "must": [
            { "term": { "tickets.assignee": "alice" } },
            { "term": { "tickets.state": "closed" } },
        ] } }),
    )
    .await;
    assert_eq!(
        (again.status, hit_ids(&again)),
        (200, vec!["c1".to_string(), "c2".to_string()]),
        "case \"the same conjunction asked twice\": expected the same hits, got {} with {:?}",
        again.status,
        again.body
    );
    let read = rest_prefixed(&emulator, DOMAIN, "GET", &format!("/{INDEX}/_doc/c1"), None).await;
    assert_eq!(
        (read.status, &read.body["_source"]["tickets"]),
        (200, &documents()[0].1["tickets"]),
        "case \"reading c1 behind those searches\": expected the source the write carried, got \
         {} with {:?}",
        read.status,
        read.body
    );
}

/// RULE: every leaf of such a field is a multi-valued field of the document, whatever the
/// clause form asking about it and whatever the leaf's own mapped type — for an array of
/// sub-objects, for a single sub-object, and through arrays nested two deep.
#[tokio::test]
async fn object_leaves_are_read_as_multi_valued_fields_of_the_document() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let rows: Vec<Row> = vec![
        Row {
            case: "a term on a leaf the first sub-object of the array carries",
            query: json!({ "term": { "tickets.assignee": "alice" } }),
            expected: vec!["c1", "c2"],
        },
        Row {
            case: "a term on a leaf a LATER sub-object of the array carries",
            query: json!({ "term": { "tickets.assignee": "bob" } }),
            expected: vec!["c1"],
        },
        Row {
            case: "a term on a leaf of a single sub-object, with no array in the path",
            query: json!({ "term": { "tickets.assignee": "carol" } }),
            expected: vec!["c3"],
        },
        Row {
            case: "a term on a leaf of an array of one",
            query: json!({ "term": { "tickets.assignee": "dan" } }),
            expected: vec!["c4"],
        },
        Row {
            case: "a terms clause naming values held by different documents",
            query: json!({ "terms": { "tickets.state": ["closed", "absent"] } }),
            expected: vec!["c1", "c2"],
        },
        Row {
            case: "a term no sub-object carries",
            query: json!({ "term": { "tickets.assignee": "zoe" } }),
            expected: vec![],
        },
        Row {
            case: "an exists on a leaf of the object field",
            query: json!({ "exists": { "field": "tickets.assignee" } }),
            expected: vec!["c1", "c2", "c3", "c4"],
        },
        Row {
            case: "an exists on a leaf no document holds a sub-object for",
            query: json!({ "exists": { "field": "releases.versions.name" } }),
            expected: vec!["c5"],
        },
        Row {
            case: "a term through arrays nested two deep",
            query: json!({ "term": { "releases.versions.name": "1.1" } }),
            expected: vec!["c5"],
        },
        Row {
            case: "a term through those arrays on the second outer sub-object",
            query: json!({ "term": { "releases.versions.name": "2.0" } }),
            expected: vec!["c5"],
        },
        Row {
            case: "a range over a numeric leaf, satisfied by one sub-object of the array",
            query: json!({ "range": { "tickets.age": { "gte": 9 } } }),
            expected: vec!["c1", "c4"],
        },
        Row {
            case: "a range over that leaf no sub-object falls in",
            query: json!({ "range": { "tickets.age": { "gte": 100 } } }),
            expected: vec![],
        },
        Row {
            case: "a match on an ANALYZED leaf, over the terms its own chain produced",
            query: json!({ "match": { "tickets.note": "escalated" } }),
            expected: vec!["c1", "c2"],
        },
        Row {
            case: "a prefix on a keyword leaf",
            query: json!({ "prefix": { "tickets.state": { "value": "clos" } } }),
            expected: vec!["c1", "c2"],
        },
        Row {
            case: "a term on a leaf of an object field holding ONE sub-object",
            query: json!({ "term": { "owner.name": "carol" } }),
            expected: vec!["c3"],
        },
        Row {
            case: "a term on that leaf where the field holds an array instead",
            query: json!({ "term": { "owner.name": "dan" } }),
            expected: vec!["c4"],
        },
        Row {
            case: "a conjunction satisfied within one sub-object only",
            query: json!({ "bool": { "must": [
                { "term": { "tickets.assignee": "bob" } },
                { "term": { "tickets.state": "closed" } },
            ] } }),
            expected: vec!["c1"],
        },
        Row {
            case: "a must_not over a flattened leaf",
            query: json!({ "bool": {
                "must": [{ "exists": { "field": "tickets.assignee" } }],
                "must_not": [{ "term": { "tickets.assignee": "alice" } }],
            } }),
            expected: vec!["c3", "c4"],
        },
    ];

    asked(&emulator, &rows).await;
}

/// RULE: those same per-document values are what every OTHER reader of the field reads — a
/// bucketing of them and an order taken on them — so one flattened leaf is read one way.
#[tokio::test]
async fn object_leaves_bucket_and_order_as_the_values_the_document_holds() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let bucketed = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({
            "size": 0,
            "aggs": { "by_assignee": { "terms": { "field": "tickets.assignee" } } }
        })),
    )
    .await;
    let buckets: Vec<(String, u64)> = bucketed.body["aggregations"]["by_assignee"]["buckets"]
        .as_array()
        .map(|buckets| {
            buckets
                .iter()
                .map(|bucket| {
                    (
                        bucket["key"].as_str().unwrap_or_default().to_string(),
                        bucket["doc_count"].as_u64().unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (bucketed.status, buckets),
        (
            200,
            vec![
                ("alice".to_string(), 2),
                ("bob".to_string(), 1),
                ("carol".to_string(), 1),
                ("dan".to_string(), 1),
            ]
        ),
        "case \"a terms aggregation over tickets.assignee\": expected one bucket per value held \
         by any sub-object, got {} with {:?}",
        bucketed.status,
        bucketed.body
    );

    let ordered = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({
            "query": { "exists": { "field": "tickets.age" } },
            "sort": [{ "tickets.age": "desc" }],
            "size": 20
        })),
    )
    .await;
    assert_eq!(
        (ordered.status, hit_ids(&ordered)),
        (
            200,
            vec![
                "c4".to_string(),
                "c1".to_string(),
                "c2".to_string(),
                "c3".to_string()
            ]
        ),
        "case \"an order on tickets.age\": expected the documents ranked by the values their \
         sub-objects hold, got {} with {:?}",
        ordered.status,
        ordered.body
    );
}

/// RULE (the other half): a `nested` field's sub-objects are documents of their own — the
/// top-level query reads none of their leaves, and a `nested` clause naming that path asks
/// its question of one sub-object at a time, so a conjunction over two leaves selects only a
/// document where ONE sub-object carries both values.
#[tokio::test]
async fn a_nested_field_keeps_its_sub_documents_apart() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let rows: Vec<Row> = vec![
        Row {
            case: "a term on a nested field's leaf, asked by the top-level query",
            query: json!({ "term": { "audit.assignee": "alice" } }),
            expected: vec![],
        },
        Row {
            case: "an exists on a nested field's leaf, likewise",
            query: json!({ "exists": { "field": "audit.state" } }),
            expected: vec![],
        },
        Row {
            case: "a conjunction over a nested field's leaves, asked at the top level",
            query: json!({ "bool": { "must": [
                { "term": { "audit.assignee": "alice" } },
                { "term": { "audit.state": "closed" } },
            ] } }),
            expected: vec![],
        },
        Row {
            case: "that conjunction asked of each sub-document of the nested field",
            query: json!({ "nested": { "path": "audit", "query": { "bool": { "must": [
                { "term": { "audit.assignee": "alice" } },
                { "term": { "audit.state": "closed" } },
            ] } } } }),
            expected: vec!["c2"],
        },
        Row {
            case: "one leaf asked of each of those sub-documents",
            query: json!({
                "nested": { "path": "audit", "query": { "term": { "audit.assignee": "alice" } } }
            }),
            expected: vec!["c1", "c2"],
        },
        Row {
            case: "a leaf no sub-document of any document carries",
            query: json!({
                "nested": { "path": "audit", "query": { "term": { "audit.assignee": "zoe" } } }
            }),
            expected: vec![],
        },
        Row {
            case: "a value one sub-document carries beside another's",
            query: json!({ "nested": { "path": "audit", "query": { "bool": { "must": [
                { "term": { "audit.assignee": "bob" } },
                { "term": { "audit.state": "closed" } },
            ] } } } }),
            expected: vec!["c1"],
        },
    ];

    asked(&emulator, &rows).await;
}

/// RULE: those sub-documents are what a `nested` AGGREGATION summarises — its `doc_count`
/// counts them rather than the documents the query selected, and its own section is computed
/// over each of them — while an aggregation of the document itself reads none of their
/// values.
#[tokio::test]
async fn a_nested_aggregation_summarises_the_sub_documents_of_the_field() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let summarised = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({
            "size": 0,
            "aggs": { "audit": {
                "nested": { "path": "audit" },
                "aggs": { "by_state": { "terms": { "field": "audit.state" } } }
            } }
        })),
    )
    .await;
    let section = &summarised.body["aggregations"]["audit"];
    assert_eq!(
        (summarised.status, section["doc_count"].as_u64()),
        (200, Some(3)),
        "case \"a nested aggregation over audit\": expected a bucket counting every \
         sub-document of the field, got {} with {:?}",
        summarised.status,
        summarised.body
    );
    let buckets: Vec<(String, u64)> = section["by_state"]["buckets"]
        .as_array()
        .map(|buckets| {
            buckets
                .iter()
                .map(|bucket| {
                    (
                        bucket["key"].as_str().unwrap_or_default().to_string(),
                        bucket["doc_count"].as_u64().unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        buckets,
        vec![("closed".to_string(), 2), ("open".to_string(), 1)],
        "case \"a terms sub-aggregation inside that nested aggregation\": expected one bucket \
         per value the sub-documents hold, counting sub-documents, got {:?}",
        summarised.body
    );

    // The same terms aggregation asked of the DOCUMENT reads none of those values.
    let flattened = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({
            "size": 0,
            "aggs": { "by_state": { "terms": { "field": "audit.state" } } }
        })),
    )
    .await;
    assert_eq!(
        (
            flattened.status,
            flattened.body["aggregations"]["by_state"]["buckets"].as_array(),
        ),
        (200, Some(&Vec::new())),
        "case \"a terms aggregation on a nested field's leaf, asked of the document\": expected \
         no bucket, got {} with {:?}",
        flattened.status,
        flattened.body
    );

    // And a nested aggregation naming a path this index maps as a flattened object, or none at
    // all, is refused rather than reported empty.
    for (case, aggs, stated) in [
        (
            "a nested aggregation naming a flattened object field",
            json!({ "tickets": {
                "nested": { "path": "tickets" },
                "aggs": { "by_state": { "terms": { "field": "tickets.state" } } }
            } }),
            "[nested] failed to find nested object under path [tickets]",
        ),
        (
            "a nested aggregation stating no path",
            json!({ "audit": { "nested": {}, "aggs": { "n": { "value_count": { "field": "case" } } } } }),
            "[nested] aggregation [audit] must name the [path] it reads",
        ),
    ] {
        let answered = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{INDEX}/_search"),
            Some(json!({ "size": 0, "aggs": aggs })),
        )
        .await;
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected the aggregation to be refused, got {} with {:?}",
            answered.status, answered.body
        );
        assert!(
            answered.body.to_string().contains(stated),
            "case {case:?}: expected the refusal to state {stated:?}, got {:?}",
            answered.body
        );
    }
}

/// RULE: a `nested` clause states the path it asks about and the question it asks, and a
/// clause missing either — or naming a path the index maps as no `nested` field — is REFUSED
/// rather than answered with no hits, which would say the sub-documents hold no such value.
#[tokio::test]
async fn a_nested_clause_that_cannot_be_asked_is_refused() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a nested clause naming a path mapped as a flattened object",
            json!({ "nested": { "path": "tickets", "query": { "match_all": {} } } }),
            "[nested] failed to find nested object under path [tickets]",
        ),
        (
            "a nested clause naming a path the mappings do not map at all",
            json!({ "nested": { "path": "ghosts", "query": { "match_all": {} } } }),
            "[nested] failed to find nested object under path [ghosts]",
        ),
        (
            "a nested clause stating no path",
            json!({ "nested": { "query": { "match_all": {} } } }),
            "[nested] requires 'path' field",
        ),
        (
            "a nested clause stating no query",
            json!({ "nested": { "path": "audit" } }),
            "[nested] requires 'query' field",
        ),
    ];

    for (case, query, stated) in &rows {
        let answered = search(&emulator, query.clone()).await;
        let reported = answered.body.to_string();
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected the clause to be refused, got {} with {:?}",
            answered.status, answered.body
        );
        assert!(
            reported.contains(stated),
            "case {case:?}: expected the refusal to state {stated:?}, got {:?}",
            answered.body
        );
    }

    // The refusals left the index readable: the flattened leaves still answer.
    let answered = search(&emulator, json!({ "term": { "tickets.assignee": "alice" } })).await;
    assert_eq!(
        (answered.status, hit_ids(&answered)),
        (200, vec!["c1".to_string(), "c2".to_string()]),
        "case \"a term after those refusals\": expected the same hits, got {} with {:?}",
        answered.status,
        answered.body
    );
}

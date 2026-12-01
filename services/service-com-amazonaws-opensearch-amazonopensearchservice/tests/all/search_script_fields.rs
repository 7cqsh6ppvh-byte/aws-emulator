// SPDX-License-Identifier: CC0-1.0

//! The `script_fields` a `_search` body declares, driven over the real wire path: a signed
//! request to the endpoint a domain publishes, through the multi-service router, into the
//! mounted service.
//!
//! The rule, over the set of things one search may ask for:
//!
//! > a search whose body declares `script_fields` answers EVERY hit of the page it is answered
//! > with a `fields` object keyed by each name that section declares, whose value is the ARRAY
//! > of values that name's script produced for THAT hit — computed from the values the hit's
//! > own document holds, and independent of everything else the body asks for: a narrowed
//! > `_source` is still narrowed, the `sort`, `from` and `size` still decide which hits the
//! > page carries, and each page of a walk carries the script fields of the hits on it.
//!
//! The rows span what a script field may be: the kinds of value a script produces (a number, a
//! fraction, a text, a boolean, a list, a count), the kinds of field it reads (a number, a
//! keyword, a multi-valued keyword), what it reads them through (`doc`, its own `params`, the
//! hit's `_source`), how many of them one request declares, and which page of a sorted walk is
//! being answered.
//!
//! The harness is [`super::domain_lifecycle`]'s and the data-plane request helper is
//! [`super::domain_rest_data_plane`]'s; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// The domain whose published endpoint every request below is addressed to.
const DOMAIN: &str = "scripted-field-domain";

/// The index the table is read over: numbers to compute with, a `keyword` to read whole, a
/// MULTI-VALUED keyword to count, and an analyzed `text` field, which an index holds no
/// per-document values for.
const INDEX: &str = "catalogue";

/// The documents the scripts are computed over: (id, category, rank, price, tags).
const DOCUMENTS: [(&str, &str, i64, i64, &[&str]); 6] = [
    ("d1", "books", 1, 25, &["red", "blue"]),
    ("d2", "books", 2, 10, &["blue"]),
    ("d3", "tools", 3, 40, &[]),
    ("d4", "tools", 4, 15, &["red", "green", "blue"]),
    ("d5", "paper", 5, 30, &["green"]),
    ("d6", "paper", 6, 55, &["red"]),
];

/// `CreateDomain`, then the index and the documents the script fields are computed over.
async fn given_indexed(emulator: &Emulator) {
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
            "settings": { "number_of_shards": 1, "number_of_replicas": 0 },
            "mappings": { "properties": {
                "category": { "type": "keyword" },
                "rank": { "type": "integer" },
                "price": { "type": "integer" },
                "tags": { "type": "keyword" },
                "title": { "type": "text" },
            } },
        })),
    )
    .await;
    assert_eq!(
        index.status, 200,
        "case \"PUT /{INDEX}\": expected 200, got {} with {:?}",
        index.status, index.body
    );
    for (id, category, rank, price, tags) in DOCUMENTS {
        let written = rest_prefixed(
            emulator,
            DOMAIN,
            "PUT",
            &format!("/{INDEX}/_doc/{id}"),
            Some(json!({
                "category": category,
                "rank": rank,
                "price": price,
                "tags": tags,
                "title": format!("the {category} of rank {rank}"),
            })),
        )
        .await;
        assert!(
            written.status == 200 || written.status == 201,
            "case \"write {INDEX}/{id}\": expected 200 or 201, got {} with {:?}",
            written.status,
            written.body
        );
    }
}

/// One `POST /{INDEX}/_search`.
async fn search(emulator: &Emulator, body: Value) -> Answer {
    rest_prefixed(
        emulator,
        DOMAIN,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(body),
    )
    .await
}

/// The `fields` member of each hit the answer carries, in the order the hits are answered —
/// `Value::Null` for a hit carrying no such member at all, which is what distinguishes a hit
/// answered without the section from one answered with it.
fn answered_fields(answered: &Answer) -> Vec<Value> {
    answered.body["hits"]["hits"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .map(|hit| hit.get("fields").cloned().unwrap_or(Value::Null))
                .collect()
        })
        .unwrap_or_default()
}

/// The `reason` an answer's error carries.
fn reason_of(answered: &Answer) -> String {
    answered.body["error"]["reason"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// RULE: every hit of the page carries the values the request's own scripts computed for it.
#[tokio::test]
async fn every_hit_carries_the_values_its_script_fields_computed() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    // The sorted walk every row below reads a page of, ascending by `rank`, so the hits of a
    // page are known and each row states what each of them must carry.
    //
    // (case, the body the client sends, the `fields` object each hit of the page must carry)
    let rows: [(&str, Value, Vec<Value>); 9] = [
        (
            "a script over a numeric field, first page",
            json!({
                "size": 3, "from": 0,
                "sort": [{ "rank": { "order": "asc" } }],
                "_source": ["category", "rank"],
                "script_fields": { "rank_doubled": { "script": {
                    "lang": "painless",
                    "source": "doc['rank'].value * 2",
                } } },
            }),
            vec![
                json!({ "rank_doubled": [2] }),
                json!({ "rank_doubled": [4] }),
                json!({ "rank_doubled": [6] }),
            ],
        ),
        (
            // The SAME walk, a later page: every page carries the script fields of its own
            // hits, so a client paging through a result set never loses them.
            "the same script, a later page of the same walk",
            json!({
                "size": 3, "from": 3,
                "sort": [{ "rank": { "order": "asc" } }],
                "_source": ["category", "rank"],
                "script_fields": { "rank_doubled": { "script": {
                    "lang": "painless",
                    "source": "doc['rank'].value * 2",
                } } },
            }),
            vec![
                json!({ "rank_doubled": [8] }),
                json!({ "rank_doubled": [10] }),
                json!({ "rank_doubled": [12] }),
            ],
        ),
        (
            "a script naming no language, which is painless",
            json!({
                "size": 2,
                "sort": [{ "rank": { "order": "desc" } }],
                "script_fields": { "rank_plus_one": { "script": {
                    "source": "doc['rank'].value + 1",
                } } },
            }),
            vec![
                json!({ "rank_plus_one": [7] }),
                json!({ "rank_plus_one": [6] }),
            ],
        ),
        (
            "a script written as its source alone",
            json!({
                "size": 1,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": { "rank_squared": { "script": "doc['rank'].value * doc['rank'].value" } },
            }),
            vec![json!({ "rank_squared": [1] })],
        ),
        (
            // A value that is not a whole number: the script's own arithmetic decides, and the
            // value is answered as it computed it.
            "a script producing a fraction",
            json!({
                "size": 2,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": { "half_price": { "script": {
                    "source": "doc['price'].value * 0.5",
                } } },
            }),
            vec![json!({ "half_price": [12.5] }), json!({ "half_price": [5] })],
        ),
        (
            "several script fields at once, over a text, a boolean and a number",
            json!({
                "size": 2,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": {
                    "label": { "script": {
                        "source": "doc['category'].value + '-' + doc['rank'].value",
                    } },
                    "high": { "script": { "source": "doc['rank'].value > 1" } },
                    "rank_doubled": { "script": { "source": "doc['rank'].value * 2" } },
                },
            }),
            vec![
                json!({ "label": ["books-1"], "high": [false], "rank_doubled": [2] }),
                json!({ "label": ["books-2"], "high": [true], "rank_doubled": [4] }),
            ],
        ),
        (
            // A MULTI-VALUED field: the values are a list the script can count and read.
            "a script counting a multi-valued field's values",
            json!({
                "size": 3,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": {
                    "tag_count": { "script": { "source": "doc['tags'].size()" } },
                    "first_tag": { "script": {
                        "source": "doc['tags'].empty ? 'none' : doc['tags'].value",
                    } },
                },
            }),
            vec![
                // d1 holds `red` and `blue`; the values are sorted, so the first is `blue`.
                json!({ "tag_count": [2], "first_tag": ["blue"] }),
                json!({ "tag_count": [1], "first_tag": ["blue"] }),
                json!({ "tag_count": [0], "first_tag": ["none"] }),
            ],
        ),
        (
            "a script reading the parameters it declared",
            json!({
                "size": 2,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": { "scaled": { "script": {
                    "source": "doc['rank'].value * params.factor",
                    "params": { "factor": 10 },
                } } },
            }),
            vec![json!({ "scaled": [10] }), json!({ "scaled": [20] })],
        ),
        (
            // A script that produces a LIST produces that list, rather than a list holding it.
            "a script producing a list, read off the hit's own source",
            json!({
                "size": 2,
                "sort": [{ "rank": { "order": "asc" } }],
                "script_fields": { "pair": { "script": {
                    "source": "[params._source.category, doc['rank'].value]",
                } } },
            }),
            vec![json!({ "pair": ["books", 1] }), json!({ "pair": ["books", 2] })],
        ),
    ];
    for (case, body, expected) in rows {
        let answered = search(&emulator, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            answered.status, answered.body
        );
        let answered_fields = answered_fields(&answered);
        assert_eq!(
            answered_fields, expected,
            "case {case:?}: expected each hit to carry {expected:?}, got {answered_fields:?} \
             in {:?}",
            answered.body["hits"]
        );
    }
}

/// RULE (the independence half): the section a request declared changes nothing else about the
/// answer — the total, the order, the page and the narrowed `_source` are what they are
/// without it — and a request declaring no script field carries no `fields` member at all.
#[tokio::test]
async fn the_section_changes_nothing_else_about_the_answer() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let asked = json!({
        "size": 2, "from": 1,
        "sort": [{ "rank": { "order": "asc" } }],
        "_source": ["category", "rank"],
        "query": { "range": { "rank": { "gte": 2 } } },
    });    let mut declared = asked.clone();
    declared["script_fields"] = json!({ "rank_doubled": { "script": {
        "source": "doc['rank'].value * 2",
    } } });

    let without = search(&emulator, asked).await;
    let with = search(&emulator, declared).await;
    for (case, answered) in [("without the section", &without), ("with it", &with)] {
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            answered.status, answered.body
        );
    }
    // The hits, the total and the narrowed source are the same answer either way.
    assert_eq!(
        (
            with.body["hits"]["total"].clone(),
            with.body["hits"]["hits"]
                .as_array()
                .map(|hits| hits
                    .iter()
                    .map(|hit| (hit["_id"].clone(), hit["_source"].clone()))
                    .collect::<Vec<_>>()),
        ),
        (
            without.body["hits"]["total"].clone(),
            without.body["hits"]["hits"]
                .as_array()
                .map(|hits| hits
                    .iter()
                    .map(|hit| (hit["_id"].clone(), hit["_source"].clone()))
                    .collect::<Vec<_>>()),
        ),
        "case \"the section beside everything else\": expected the same total, hits and \
         narrowed source either way, got {:?} against {:?}",
        with.body["hits"],
        without.body["hits"]
    );
    // The source each hit carries is the one it carries without the section, and the computed
    // field is answered BESIDE it: the page the request asked for is `from: 1` of the ranks
    // the query selected (2 upwards), so its first hit is the one of rank 3.
    assert_eq!(
        (
            with.body["hits"]["hits"][0]["_source"].clone(),
            with.body["hits"]["hits"][0]["fields"].clone(),
        ),
        (
            without.body["hits"]["hits"][0]["_source"].clone(),
            json!({ "rank_doubled": [6] }),
        ),
        "case \"the source beside the section\": expected the same source and the computed \
         field, got {:?}",
        with.body["hits"]["hits"][0]
    );
    // A request that declared no script field carries no such member: an empty object would
    // tell a client the section was asked for and produced nothing.
    let answered_fields = answered_fields(&without);
    assert_eq!(
        answered_fields,
        vec![Value::Null, Value::Null],
        "case \"no section at all\": expected no hit to carry a fields member, got \
         {answered_fields:?}"
    );
}

/// RULE: a script field this cluster cannot run is REFUSED, never answered with the section
/// dropped — a source the engine cannot compile, a language it has no engine for, a section it
/// cannot read, and more fields than the index's own `index.max_script_fields` allows.
#[tokio::test]
async fn a_script_field_this_cluster_cannot_run_refuses_the_search() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    // The index's own default limit on how many script fields one search may declare
    // (`index.max_script_fields`, whose default is 32).
    const MAX_SCRIPT_FIELDS: usize = 32;
    let mut too_many = ::serde_json::Map::new();
    for at in 0..=MAX_SCRIPT_FIELDS {
        too_many.insert(
            format!("field_{at}"),
            json!({ "script": { "source": "doc['rank'].value" } }),
        );
    }

    let too_many_reason = format!(
        "Trying to retrieve too many script_fields. Must be less than or equal to: \
         [{MAX_SCRIPT_FIELDS}] but was [{}]. This limit can be set by changing the \
         [index.max_script_fields] index level setting.",
        MAX_SCRIPT_FIELDS + 1
    );

    // (case, the body the client sends, the type the cause carries, the reason it carries)
    let rows: [(&str, Value, &str, &str); 5] = [
        (
            "a source the engine cannot compile",
            json!({ "script_fields": { "broken": { "script": {
                "source": "doc['rank'.value *",
            } } } }),
            "script_exception",
            "compile error",
        ),
        (
            "a language this cluster has no engine for",
            json!({ "script_fields": { "scripted": { "script": {
                "lang": "groovy",
                "source": "doc['rank'].value",
            } } } }),
            "illegal_argument_exception",
            "script_lang not supported [groovy]",
        ),
        (
            "a section that is not an object",
            json!({ "script_fields": "doc['rank'].value" }),
            "parsing_exception",
            "Unknown key for a VALUE_STRING in [script_fields].",
        ),
        (
            "a script field that is not an object",
            json!({ "script_fields": { "scripted": "doc['rank'].value" } }),
            "parsing_exception",
            "Expected [START_OBJECT] in [scripted] but found [VALUE_STRING]",
        ),
        (
            "more script fields than the index allows",
            json!({ "script_fields": Value::Object(too_many) }),
            "illegal_argument_exception",
            &too_many_reason,
        ),
    ];
    for (case, body, expected_type, expected_reason) in rows {
        let refused = search(&emulator, body).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected 400, got {} with {:?}",
            refused.status, refused.body
        );
        // A refusal a SHARD raised is reported under the search-phase envelope, with the cause
        // it raised beside it; one the body's reader raised is the refusal itself.
        let reported = (error_type(&refused), reason_of(&refused));
        let caused = (
            refused.body["error"]["caused_by"]["type"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            refused.body["error"]["caused_by"]["reason"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        let expected = (expected_type.to_string(), expected_reason.to_string());
        assert!(
            reported == expected || caused == expected,
            "case {case:?}: expected the engine's own {expected:?}, got {reported:?} and \
             {caused:?} in {:?}",
            refused.body
        );
    }

    // A field the index holds no PER-DOCUMENT values for — an analyzed `text` field with
    // `fielddata` left off — is one no script can read a value of, so the search is refused
    // rather than answered with a value the index could not have given it.
    let refused = search(
        &emulator,
        json!({ "size": 1, "script_fields": { "titled": { "script": {
            "source": "doc['title'].value",
        } } } }),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case \"a script over a field with no per-document values\": expected 400, got {} with \
         {:?}",
        refused.status, refused.body
    );

    // ... and a field declared `ignore_failure` is simply absent from the hit whose script
    // raised, which is what that option is for.
    let answered = search(
        &emulator,
        json!({
            "size": 1,
            "sort": [{ "rank": { "order": "asc" } }],
            "script_fields": {
                "titled": {
                    "script": { "source": "doc['title'].value" },
                    "ignore_failure": true,
                },
                "rank_doubled": { "script": { "source": "doc['rank'].value * 2" } },
            },
        }),
    )
    .await;
    assert_eq!(
        (answered.status, answered_fields(&answered)),
        (200, vec![json!({ "rank_doubled": [2] })]),
        "case \"a script field that ignores its own failure\": expected the hit to carry the \
         fields that did produce a value, got {} with {:?}",
        answered.status,
        answered.body
    );
}

/// RULE: a script is bounded by this cluster's own ceilings, so one that never returns is
/// stopped and the search is refused rather than held open.
#[tokio::test]
async fn a_script_that_never_returns_is_stopped() {
    let emulator = Emulator::new();
    given_indexed(&emulator).await;

    let refused = search(
        &emulator,
        json!({ "size": 1, "script_fields": { "spinning": { "script": {
            "source": "while (true) {} return 1;",
        } } } }),
    )
    .await;
    assert_eq!(
        (refused.status, error_type(&refused)),
        (400, "illegal_argument_exception".to_string()),
        "case \"a script with no exit\": expected the cluster's own bound to refuse it, got {} \
         with {:?}",
        refused.status,
        refused.body
    );
}

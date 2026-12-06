// SPDX-License-Identifier: CC0-1.0

//! The UPDATE BY QUERY API of a domain's data plane, driven over the real wire path: a
//! request addressed to the domain through the multi-service router, into the mounted
//! service. What is asserted is what a client sees.
//!
//! The rule under test: **`POST /{index}/_update_by_query` applies the request's script to
//! exactly the documents its query selected — their stored source is what the script left in
//! `ctx._source`, their `_version` advances, and what the script left in `ctx.op` decides
//! whether there is a write at all (`index` writes, `noop` leaves the document and its
//! revision alone, `delete` removes it) — while every document the query did NOT select keeps
//! its source and its `_version`; and the call answers the by-query report counting what it
//! really did.** A request carrying no query selects every document of the index, and one
//! carrying no script writes each selected document back as it stands.
//!
//! The rows span what the rule generalises over: which clause selects the subset (a `term`, a
//! `terms`, no query at all), what the script does (set a field, compute one from the
//! document's own value and the request's `params`, ask for no write, ask for the removal),
//! and whether a script is carried at all — each read back through `GET /{index}/_doc/{id}`,
//! which is realtime, so what a case asserts is the document the write stored.
//!
//! The control-plane harness comes from [`super::domain_lifecycle`], the created domain from
//! [`super::data_source_registry`] and the data-plane wire from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of them.

use serde_json::{json, Value};

use super::data_source_registry::created_domain;
use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// The domain every case here drives.
const DOMAIN: &str = "by-query-updates";

/// The mappings the seeded index carries, so what each clause compares is stated rather than
/// left to dynamic mapping: the two exact-term fields a `term` selects by, and the number the
/// script computes over.
fn mappings() -> Value {
    json!({
        "mappings": {
            "properties": {
                "level": { "type": "keyword" },
                "tag": { "type": "keyword" },
                "count": { "type": "integer" },
            }
        }
    })
}

/// The documents every row starts from, as `(id, source)`.
fn seed() -> Vec<(&'static str, Value)> {
    vec![
        ("a", json!({ "level": "warn", "tag": "seed", "count": 1 })),
        ("b", json!({ "level": "info", "tag": "seed", "count": 2 })),
        ("c", json!({ "level": "debug", "tag": "seed", "count": 3 })),
    ]
}

/// What a row expects of ONE document once the write has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The document's source is this JSON and its `_version` is the next one.
    Written(&'static str),
    /// Source and `_version` exactly as the seed left them.
    Untouched,
    /// The index no longer holds it.
    Gone,
}

/// The figures a row expects the report to carry.
#[derive(Debug, Clone, Copy)]
struct Report {
    total: u64,
    updated: u64,
    deleted: u64,
    noops: u64,
}

/// One case: the body sent, what each seeded document must come out as, and the report.
struct Row {
    case: &'static str,
    body: Value,
    documents: Vec<(&'static str, After)>,
    report: Report,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term clause selecting one document, a script setting a field",
            body: json!({
                "query": { "term": { "level": "warn" } },
                "script": {
                    "source": "ctx._source.tag = \"rewritten\"",
                    "lang": "painless",
                },
            }),
            documents: vec![
                (
                    "a",
                    After::Written(r#"{"level":"warn","tag":"rewritten","count":1}"#),
                ),
                ("b", After::Untouched),
                ("c", After::Untouched),
            ],
            report: Report {
                total: 1,
                updated: 1,
                deleted: 0,
                noops: 0,
            },
        },
        Row {
            case: "a terms clause selecting two, a script computing over the document and \
                   the request's params",
            body: json!({
                "query": { "terms": { "level": ["warn", "info"] } },
                "script": {
                    "source": "ctx._source.count = ctx._source.count * 2; \
                               ctx._source.tag = params.mark",
                    "params": { "mark": "marked" },
                },
            }),
            documents: vec![
                (
                    "a",
                    After::Written(r#"{"level":"warn","tag":"marked","count":2}"#),
                ),
                (
                    "b",
                    After::Written(r#"{"level":"info","tag":"marked","count":4}"#),
                ),
                ("c", After::Untouched),
            ],
            report: Report {
                total: 2,
                updated: 2,
                deleted: 0,
                noops: 0,
            },
        },
        Row {
            case: "no query at all, which selects every document",
            body: json!({ "script": { "source": "ctx._source.tag = \"all\"" } }),
            documents: vec![
                ("a", After::Written(r#"{"level":"warn","tag":"all","count":1}"#)),
                ("b", After::Written(r#"{"level":"info","tag":"all","count":2}"#)),
                (
                    "c",
                    After::Written(r#"{"level":"debug","tag":"all","count":3}"#),
                ),
            ],
            report: Report {
                total: 3,
                updated: 3,
                deleted: 0,
                noops: 0,
            },
        },
        Row {
            case: "no script at all, which writes each selected document back as it stands",
            body: json!({ "query": { "term": { "level": "info" } } }),
            documents: vec![
                ("a", After::Untouched),
                (
                    "b",
                    After::Written(r#"{"level":"info","tag":"seed","count":2}"#),
                ),
                ("c", After::Untouched),
            ],
            report: Report {
                total: 1,
                updated: 1,
                deleted: 0,
                noops: 0,
            },
        },
        Row {
            case: "a script asking for no write",
            body: json!({
                "query": { "match_all": {} },
                "script": { "source": "ctx.op = \"noop\"" },
            }),
            documents: vec![
                ("a", After::Untouched),
                ("b", After::Untouched),
                ("c", After::Untouched),
            ],
            report: Report {
                total: 3,
                updated: 0,
                deleted: 0,
                noops: 3,
            },
        },
        Row {
            case: "a script asking for the selected document's removal",
            body: json!({
                "query": { "term": { "level": "debug" } },
                "script": { "source": "ctx.op = \"delete\"" },
            }),
            documents: vec![
                ("a", After::Untouched),
                ("b", After::Untouched),
                ("c", After::Gone),
            ],
            report: Report {
                total: 1,
                updated: 0,
                deleted: 1,
                noops: 0,
            },
        },
    ]
}

/// Create `index` on the domain with the mappings above and index the seed into it, published
/// so a query selects it.
async fn given_index(emulator: &Emulator, index: &str) {
    let created = rest_prefixed(emulator, DOMAIN, "PUT", &format!("/{index}"), Some(mappings()))
        .await;
    assert_eq!(
        created.status, 200,
        "case \"PUT /{index}\": expected the index to be created, got {} with {:?}",
        created.status, created.body
    );
    for (id, source) in seed() {
        let written = rest_prefixed(
            emulator,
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
}

/// `GET /{index}/_doc/{id}` — the realtime read of one document, which is what says what the
/// write stored.
async fn read(emulator: &Emulator, index: &str, id: &str) -> Answer {
    rest_prefixed(emulator, DOMAIN, "GET", &format!("/{index}/_doc/{id}"), None).await
}

/// RULE: the script touches exactly the documents the query selected, and nothing else.
#[tokio::test]
async fn a_scripted_update_by_query_touches_exactly_the_matched_documents() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;

    for (ordinal, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let index = format!("updates-{ordinal}");
        given_index(&emulator, &index).await;
        // The revision every seeded document starts at, read before the write so the case
        // asserts the ADVANCE rather than a number.
        let before: Vec<(&str, u64)> = {
            let mut held = Vec::new();
            for (id, _) in &row.documents {
                let answer = read(&emulator, &index, id).await;
                held.push((
                    *id,
                    answer.body["_version"].as_u64().unwrap_or_else(|| {
                        panic!(
                            "case {case:?} ({id}): expected the seeded document to carry a \
                             _version, got {} with {:?}",
                            answer.status, answer.body
                        )
                    }),
                ));
            }
            held
        };

        let answered = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{index}/_update_by_query"),
            Some(row.body.clone()),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected the by-query report, got {} with {:?}",
            answered.status, answered.body
        );
        let report = &answered.body;
        assert_eq!(
            (
                report["total"].as_u64(),
                report["updated"].as_u64(),
                report["deleted"].as_u64(),
                report["noops"].as_u64(),
                report["version_conflicts"].as_u64(),
                report["timed_out"].as_bool(),
                report["failures"].as_array().map(Vec::len),
            ),
            (
                Some(row.report.total),
                Some(row.report.updated),
                Some(row.report.deleted),
                Some(row.report.noops),
                Some(0),
                Some(false),
                Some(0),
            ),
            "case {case:?}: expected the report to count {:?}, got {report:?}",
            row.report
        );
        assert_eq!(
            (
                report["batches"].as_u64(),
                report["retries"]["bulk"].as_u64(),
                report["retries"]["search"].as_u64(),
                report["requests_per_second"].as_f64(),
                report["throttled_millis"].as_u64(),
            ),
            (
                Some(if row.report.total == 0 { 0 } else { 1 }),
                Some(0),
                Some(0),
                Some(-1.0),
                Some(0),
            ),
            "case {case:?}: expected the report's paging and throttle figures, got {report:?}"
        );

        for (id, after) in &row.documents {
            let answer = read(&emulator, &index, id).await;
            let seeded = before
                .iter()
                .find_map(|(held, version)| (held == id).then_some(*version))
                .unwrap_or_default();
            match after {
                After::Written(expected) => {
                    let expected: Value = serde_json::from_str(expected)
                        .expect("the expected source of a row parses");
                    assert_eq!(
                        (answer.status, answer.body["_source"].clone()),
                        (200, expected.clone()),
                        "case {case:?} ({id}): expected the script's own document {expected:?}, \
                         got {} with {:?}",
                        answer.status,
                        answer.body
                    );
                    assert_eq!(
                        answer.body["_version"].as_u64(),
                        Some(seeded + 1),
                        "case {case:?} ({id}): expected the write to advance the revision to \
                         {}, got {:?}",
                        seeded + 1,
                        answer.body
                    );
                }
                After::Untouched => {
                    let seed_source = seed()
                        .into_iter()
                        .find_map(|(held, source)| (held == *id).then_some(source))
                        .expect("every row names a seeded document");
                    assert_eq!(
                        (
                            answer.status,
                            answer.body["_source"].clone(),
                            answer.body["_version"].as_u64()
                        ),
                        (200, seed_source.clone(), Some(seeded)),
                        "case {case:?} ({id}): expected the document the query did not select \
                         to be untouched at revision {seeded}, got {} with {:?}",
                        answer.status,
                        answer.body
                    );
                }
                After::Gone => {
                    assert_eq!(
                        answer.status, 404,
                        "case {case:?} ({id}): expected the removed document to be gone, got {} \
                         with {:?}",
                        answer.status, answer.body
                    );
                }
            }
        }
    }
}

/// RULE: `max_docs` caps how many of the selected documents the write touches, and the report
/// counts what it really did.
#[tokio::test]
async fn max_docs_caps_the_documents_one_update_by_query_touches() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    // The whole table of caps the rule generalises over: none, one, and more than the query
    // selects.
    for (case, cap, expected) in [
        ("a cap of one", Some(1_u64), 1_u64),
        ("a cap of two", Some(2), 2),
        ("a cap past what the query selects", Some(9), 3),
        ("no cap at all", None, 3),
    ] {
        let index = format!("capped-{}", cap.unwrap_or_default());
        given_index(&emulator, &index).await;
        let mut body = json!({
            "query": { "match_all": {} },
            "script": { "source": "ctx._source.tag = \"capped\"" },
        });
        if let Some(cap) = cap {
            body["max_docs"] = json!(cap);
        }
        let answered = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{index}/_update_by_query"),
            Some(body),
        )
        .await;
        assert_eq!(
            (
                answered.status,
                answered.body["total"].as_u64(),
                answered.body["updated"].as_u64()
            ),
            (200, Some(expected), Some(expected)),
            "case {case:?}: expected {expected} documents touched, got {} with {:?}",
            answered.status,
            answered.body
        );
        // ... and exactly that many documents really carry the script's value.
        let mut rewritten = 0_u64;
        for (id, _) in seed() {
            let answer = read(&emulator, &index, id).await;
            if answer.body["_source"]["tag"].as_str() == Some("capped") {
                rewritten += 1;
            }
        }
        assert_eq!(
            rewritten, expected,
            "case {case:?}: expected {expected} documents to carry the script's value, got \
             {rewritten}"
        );
    }
}

/// RULE: the refusals the route answers — a missing index, a method it does not serve, a
/// script no engine of this cluster can compile, a script naming another language, and a
/// stored script the cluster state does not hold.
#[tokio::test]
async fn an_update_by_query_is_refused_as_the_engine_refuses_it() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    let index = "refusals";
    given_index(&emulator, index).await;

    let absent = rest_prefixed(
        &emulator,
        DOMAIN,
        "POST",
        "/no-such-index/_update_by_query",
        Some(json!({ "query": { "match_all": {} } })),
    )
    .await;
    assert_eq!(
        (
            absent.status,
            error_type(&absent),
            absent.body["error"]["reason"].as_str()
        ),
        (
            404,
            "index_not_found_exception".to_string(),
            Some("no such index [no-such-index]")
        ),
        "case \"an index the cluster does not hold\": expected the missing-index refusal, got \
         {} with {:?}",
        absent.status,
        absent.body
    );

    let wrong_method = rest_prefixed(
        &emulator,
        DOMAIN,
        "GET",
        &format!("/{index}/_update_by_query"),
        None,
    )
    .await;
    assert_eq!(
        wrong_method.status, 405,
        "case \"a method the route does not serve\": expected 405, got {} with {:?}",
        wrong_method.status, wrong_method.body
    );

    // (the case, the script the request carries, the error type, the reason)
    let scripts: Vec<(&str, Value, &str, Option<&str>)> = vec![
        (
            "a source the engine cannot compile",
            json!({ "source": "ctx._source.tag = (" }),
            "script_exception",
            Some("compile error"),
        ),
        (
            "a language this cluster registers no engine for",
            json!({ "source": "1", "lang": "expression" }),
            "illegal_argument_exception",
            Some("script_lang not supported [expression]"),
        ),
        (
            "a stored script the cluster state does not hold",
            json!({ "id": "stored-one" }),
            "illegal_argument_exception",
            Some("unable to find script [stored-one] using lang [painless] in cluster state"),
        ),
        (
            "a script carrying no source at all",
            json!({ "params": { "mark": "x" } }),
            "illegal_argument_exception",
            Some("must provide [source] for an inline script"),
        ),
    ];
    for (case, script, expected_type, expected_reason) in scripts {
        let refused = rest_prefixed(
            &emulator,
            DOMAIN,
            "POST",
            &format!("/{index}/_update_by_query"),
            Some(json!({ "query": { "match_all": {} }, "script": script })),
        )
        .await;
        assert_eq!(
            (
                refused.status,
                error_type(&refused),
                refused.body["error"]["reason"].as_str()
            ),
            (400, expected_type.to_string(), expected_reason),
            "case {case:?}: expected the engine's own refusal, got {} with {:?}",
            refused.status,
            refused.body
        );
    }

    // A refused request wrote NOTHING: every seeded document is still at its first revision
    // with the source the seed carried.
    for (id, source) in seed() {
        let answer = read(&emulator, index, id).await;
        assert_eq!(
            (
                answer.body["_source"].clone(),
                answer.body["_version"].as_u64()
            ),
            (source.clone(), Some(1)),
            "case \"after the refusals\" ({id}): expected the document untouched, got {} with \
             {:?}",
            answer.status,
            answer.body
        );
    }
}

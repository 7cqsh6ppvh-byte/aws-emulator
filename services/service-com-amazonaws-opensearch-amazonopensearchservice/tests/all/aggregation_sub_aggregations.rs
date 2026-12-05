// SPDX-License-Identifier: CC0-1.0

//! SUB-AGGREGATIONS and bucket ORDER on the domain's own `_search`, driven over the real wire
//! path: a request addressed to the endpoint a domain published, through the multi-service
//! router, into the mounted service. What is asserted is what a client sees.
//!
//! Two rules, each over a SET of bodies rather than one recorded call:
//!
//! * an aggregation body names exactly ONE aggregation type, and the engine counts the type
//!   keys it carries while excluding the reserved members — the two spellings of the
//!   sub-aggregation section (`aggs`, `aggregations`) and the caller's annotation (`meta`) —
//!   so a bucket aggregation carrying sub-aggregations and an annotation is EXECUTED, each
//!   bucket carrying the results of the sub-aggregations over the documents that fell in it,
//!   while a body that really names zero or two types is refused `400 parsing_exception`;
//! * a `terms` aggregation reports its buckets in the order its `order` member asks for —
//!   `_count`, `_key` or one of its own single-value sub-aggregations, ascending or
//!   descending — and most frequent first where the body asks for none.
//!
//! Every expected value is computed from the documents the suite indexes, so no assertion
//! repeats a number the emulator happened to answer. The control-plane harness comes from
//! [`super::domain_lifecycle`] and the data-plane dispatch from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::Emulator;
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// The index every case of this suite aggregates over.
const INDEX: &str = "catalogue";

/// The documents the suite indexes: a keyword `category` and a numeric `price`, with the
/// categories at DIFFERENT frequencies and the prices at different totals, so ordering by
/// count, by key and by a per-bucket metric each give a different answer.
fn documents() -> Vec<(&'static str, f64)> {
    vec![
        ("alpha", 10.0),
        ("alpha", 20.0),
        ("alpha", 30.0),
        ("beta", 100.0),
        ("beta", 50.0),
        ("gamma", 7.0),
        ("delta", 400.0),
    ]
}

/// The categories the documents above carry, with how many documents and what total price
/// each has — computed from [`documents`], so the expectations are derived rather than
/// written out.
fn buckets() -> Vec<(String, usize, f64)> {
    let mut held: Vec<(String, usize, f64)> = Vec::new();
    for (category, price) in documents() {
        match held.iter_mut().find(|(name, _, _)| name == category) {
            Some((_, count, total)) => {
                *count += 1;
                *total += price;
            }
            None => held.push((category.to_string(), 1, price)),
        }
    }
    held
}

/// Create a domain, an index whose `category` is a keyword and whose `price` is a number, and
/// index [`documents`] into it.
async fn given_aggregated_index(emulator: &Emulator, domain: &str) {
    let created = emulator.create(json!({ "DomainName": domain })).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    let index = rest_prefixed(
        emulator,
        domain,
        "PUT",
        &format!("/{INDEX}"),
        Some(json!({
            "settings": { "index": { "number_of_shards": 1, "number_of_replicas": 0 } },
            "mappings": { "properties": {
                "category": { "type": "keyword" },
                "price": { "type": "double" },
            } },
        })),
    )
    .await;
    assert_eq!(
        index.status, 200,
        "case PUT /{INDEX}: expected 200, got {} with {:?}",
        index.status, index.body
    );
    for (at, (category, price)) in documents().into_iter().enumerate() {
        let written = rest_prefixed(
            emulator,
            domain,
            "PUT",
            &format!("/{INDEX}/_doc/{at}"),
            Some(json!({ "category": category, "price": price })),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case index document {at}: expected 201, got {} with {:?}",
            written.status, written.body
        );
    }
    let refreshed = rest_prefixed(emulator, domain, "POST", &format!("/{INDEX}/_refresh"), None)
        .await;
    assert_eq!(
        refreshed.status, 200,
        "case POST /{INDEX}/_refresh: expected 200, got {} with {:?}",
        refreshed.status, refreshed.body
    );
}

/// Run one aggregation body and answer what the search came to.
async fn aggregated(emulator: &Emulator, domain: &str, aggs: Value) -> super::domain_lifecycle::Answer
{
    rest_prefixed(
        emulator,
        domain,
        "POST",
        &format!("/{INDEX}/_search"),
        Some(json!({ "size": 0, "aggs": aggs })),
    )
    .await
}

/// One sub-aggregation case: the member the body names its section under, the section itself,
/// and what each bucket must then carry — read off [`buckets`] so the expectation is computed
/// from the documents.
struct SubAggregationRow {
    case: &'static str,
    /// `aggs` or `aggregations`: both name the same section.
    section: &'static str,
    /// The sub-aggregations the bucket aggregation carries.
    subs: Value,
    /// What the bucket for a category holding `count` documents of total `total` carries.
    expected: fn(usize, f64) -> Value,
}

/// The table: the sub-aggregation sections a bucket aggregation may carry, under both
/// spellings of the section member, over each metric type this engine computes.
fn sub_aggregation_rows() -> Vec<SubAggregationRow> {
    vec![
        SubAggregationRow {
            case: "an avg and a sum under `aggs`",
            section: "aggs",
            subs: json!({
                "avg_price": { "avg": { "field": "price" } },
                "sum_price": { "sum": { "field": "price" } },
            }),
            expected: |count, total| {
                json!({
                    "avg_price": { "value": total / count as f64 },
                    "sum_price": { "value": total },
                })
            },
        },
        SubAggregationRow {
            case: "an avg and a sum under `aggregations`",
            section: "aggregations",
            subs: json!({
                "avg_price": { "avg": { "field": "price" } },
                "sum_price": { "sum": { "field": "price" } },
            }),
            expected: |count, total| {
                json!({
                    "avg_price": { "value": total / count as f64 },
                    "sum_price": { "value": total },
                })
            },
        },
        SubAggregationRow {
            case: "a value_count under `aggs`",
            section: "aggs",
            subs: json!({ "prices": { "value_count": { "field": "price" } } }),
            expected: |count, _| json!({ "prices": { "value": count } }),
        },
    ]
}

/// RULE: the reserved members of an aggregation body name no aggregation TYPE, so a bucket
/// aggregation carrying a sub-aggregation section — under either of its two spellings — and a
/// `meta` annotation is EXECUTED, with each bucket carrying its sub-aggregations' results over
/// the documents that fell in it.
#[tokio::test]
async fn a_bucket_aggregation_carrying_sub_aggregations_is_executed() {
    let emulator = Emulator::new();
    let domain = "aggs-subs";
    given_aggregated_index(&emulator, domain).await;

    for row in sub_aggregation_rows() {
        let case = row.case;
        let mut terms = json!({ "terms": { "field": "category", "size": 10 } });
        terms[row.section] = row.subs.clone();
        let answer = aggregated(&emulator, domain, json!({ "by_category": terms })).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the search to be executed, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = &answer.body["aggregations"]["by_category"]["buckets"];
        for (category, count, total) in buckets() {
            let bucket = reported
                .as_array()
                .and_then(|buckets| {
                    buckets
                        .iter()
                        .find(|bucket| bucket["key"].as_str() == Some(category.as_str()))
                })
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                bucket["doc_count"],
                json!(count),
                "case {case:?}: expected bucket {category:?} to count {count} documents, got \
                 {bucket:?}"
            );
            let expected = (row.expected)(count, total);
            for (name, value) in expected.as_object().expect("the row's expectation") {
                assert_eq!(
                    &bucket[name], value,
                    "case {case:?}: expected bucket {category:?} to carry {name}={value:?}, got \
                     {bucket:?}"
                );
            }
        }
    }
}

/// RULE: the annotation one request may carry is BOUNDED, over every aggregation it names and
/// every level they nest — an annotation is answered back inside every bucket the aggregation
/// that named it reports, so a request past the budget is refused rather than answered from it.
#[tokio::test]
async fn an_annotation_past_what_one_request_may_carry_is_refused() {
    let emulator = Emulator::new();
    let domain = "aggs-meta-bound";
    given_aggregated_index(&emulator, domain).await;

    // The budget is the crate's own, so the rows are stated relative to it rather than to a
    // number written here: one annotation well within it, one request whose annotations ADD UP
    // to past it, and one single annotation past it on its own.
    let filler = |bytes: usize| json!({ "label": "x".repeat(bytes) });
    let rows: [(&str, Value, u16); 3] = [
        (
            "an annotation well within the budget",
            json!({ "by_category": {
                "terms": { "field": "category" },
                "meta": filler(512),
            } }),
            200,
        ),
        (
            "two annotations that add up to past it",
            json!({
                "by_category": {
                    "terms": { "field": "category" },
                    "meta": filler(3_000),
                },
                "total": { "sum": { "field": "price" }, "meta": filler(3_000) },
            }),
            400,
        ),
        (
            "one annotation past it on its own",
            json!({ "by_category": {
                "terms": { "field": "category" },
                "meta": filler(64 * 1024),
            } }),
            400,
        ),
    ];
    for (case, aggs, status) in rows {
        let answer = aggregated(&emulator, domain, aggs).await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status}, got {} with {:?}",
            answer.status, answer.body
        );
        if status != 200 {
            assert_eq!(
                error_type(&answer),
                "parsing_exception",
                "case {case:?}: expected the engine's parse refusal, got {:?}",
                answer.body
            );
        }
    }
}

/// RULE: a `meta` annotation names no aggregation type either, and the engine answers it back
/// verbatim beside what the aggregation computed.
#[tokio::test]
async fn an_aggregations_meta_annotation_is_answered_back_beside_the_result() {
    let emulator = Emulator::new();
    let domain = "aggs-meta";
    given_aggregated_index(&emulator, domain).await;

    let annotations: [(&str, Value); 3] = [
        ("an object annotation", json!({ "unit": "eur" })),
        ("an annotation beside a sub-aggregation section", json!({ "owner": "reports" })),
        ("a nested annotation", json!({ "chart": { "kind": "bar" } })),
    ];
    for (case, meta) in annotations {
        let answer = aggregated(
            &emulator,
            domain,
            json!({
                "by_category": {
                    "terms": { "field": "category" },
                    "meta": meta.clone(),
                    "aggs": { "sum_price": { "sum": { "field": "price" } } },
                }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the search to be executed, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["aggregations"]["by_category"]["meta"], meta,
            "case {case:?}: expected the annotation answered back as {meta:?}, got {:?}",
            answer.body["aggregations"]["by_category"]
        );
    }
}

/// One ordering case: the `order` the body asks for, and the bucket keys that order puts the
/// documents in — computed from [`buckets`] rather than written out.
struct OrderRow {
    case: &'static str,
    /// The `order` member, or `Value::Null` for a body that names none.
    order: Value,
    /// The keys, in the order the buckets must be reported in.
    expected: fn() -> Vec<String>,
}

/// The keys of [`buckets`] sorted by `reading`, ascending, with a tie broken by the key — the
/// ordering the engine takes.
fn ordered_by(reading: fn(usize, f64) -> f64, ascending: bool) -> Vec<String> {
    let mut held = buckets();
    held.sort_by(|(left_key, left_count, left_total), (right_key, right_count, right_total)| {
        let ordering = reading(*left_count, *left_total)
            .partial_cmp(&reading(*right_count, *right_total))
            .unwrap_or(std::cmp::Ordering::Equal);
        let ordering = if ascending { ordering } else { ordering.reverse() };
        ordering.then_with(|| left_key.cmp(right_key))
    });
    held.into_iter().map(|(key, _, _)| key).collect()
}

/// The keys of [`buckets`] in key order.
fn ordered_by_key(ascending: bool) -> Vec<String> {
    let mut keys: Vec<String> = buckets().into_iter().map(|(key, _, _)| key).collect();
    keys.sort();
    if !ascending {
        keys.reverse();
    }
    keys
}

/// The table: every order path a `terms` aggregation takes, in both directions.
fn order_rows() -> Vec<OrderRow> {
    vec![
        OrderRow {
            case: "no order at all, which is most frequent first",
            order: Value::Null,
            #[allow(clippy::cast_precision_loss)]
            expected: || ordered_by(|count, _| count as f64, false),
        },
        OrderRow {
            case: "_count descending",
            order: json!({ "_count": "desc" }),
            #[allow(clippy::cast_precision_loss)]
            expected: || ordered_by(|count, _| count as f64, false),
        },
        OrderRow {
            case: "_count ascending",
            order: json!({ "_count": "asc" }),
            #[allow(clippy::cast_precision_loss)]
            expected: || ordered_by(|count, _| count as f64, true),
        },
        OrderRow {
            case: "_key ascending",
            order: json!({ "_key": "asc" }),
            expected: || ordered_by_key(true),
        },
        OrderRow {
            case: "_key descending",
            order: json!({ "_key": "desc" }),
            expected: || ordered_by_key(false),
        },
        OrderRow {
            case: "a sub-aggregation's own value, ascending",
            order: json!({ "sum_price": "asc" }),
            expected: || ordered_by(|_, total| total, true),
        },
        OrderRow {
            case: "a sub-aggregation's own value, descending",
            order: json!({ "sum_price": "desc" }),
            expected: || ordered_by(|_, total| total, false),
        },
        OrderRow {
            case: "a list of orders, whose first entry decides",
            order: json!([{ "_key": "asc" }]),
            expected: || ordered_by_key(true),
        },
    ]
}

/// RULE: a `terms` aggregation reports its buckets in the order its `order` member asks for —
/// the bucket's count, its key, or the single value one of its own sub-aggregations computed —
/// and most frequent first where the body asks for none.
#[tokio::test]
async fn a_terms_aggregation_reports_its_buckets_in_the_order_asked_for() {
    let emulator = Emulator::new();
    let domain = "aggs-order";
    given_aggregated_index(&emulator, domain).await;

    for row in order_rows() {
        let case = row.case;
        let mut terms = json!({ "field": "category" });
        if !row.order.is_null() {
            terms["order"] = row.order.clone();
        }
        let answer = aggregated(
            &emulator,
            domain,
            json!({
                "by_category": {
                    "terms": terms,
                    // The sub-aggregation an order path may name, carried in every case so
                    // the only difference between the rows is the order itself.
                    "aggs": { "sum_price": { "sum": { "field": "price" } } },
                }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the search to be executed, got {} with {:?}",
            answer.status, answer.body
        );
        let keys: Vec<String> = answer.body["aggregations"]["by_category"]["buckets"]
            .as_array()
            .map(|buckets| {
                buckets
                    .iter()
                    .filter_map(|bucket| bucket["key"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let expected = (row.expected)();
        assert_eq!(
            keys, expected,
            "case {case:?}: expected the buckets ordered {expected:?}, got {keys:?} from {:?}",
            answer.body["aggregations"]
        );
    }
}

/// RULE: `size` bounds how many buckets a `terms` aggregation REPORTS, and the documents whose
/// bucket fell outside the reported ones are counted in `sum_other_doc_count` — whichever
/// order the request asked for.
#[tokio::test]
async fn a_truncated_terms_aggregation_counts_the_remainder() {
    let emulator = Emulator::new();
    let domain = "aggs-truncated";
    given_aggregated_index(&emulator, domain).await;

    #[allow(clippy::cast_precision_loss)]
    let ranked = ordered_by(|count, _| count as f64, false);
    for size in 1..=ranked.len() {
        let answer = aggregated(
            &emulator,
            domain,
            json!({
                "by_category": { "terms": { "field": "category", "size": size } }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case size {size}: expected the search to be executed, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = answer.body["aggregations"]["by_category"].clone();
        let keys: Vec<String> = reported["buckets"]
            .as_array()
            .map(|buckets| {
                buckets
                    .iter()
                    .filter_map(|bucket| bucket["key"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            keys,
            ranked[..size].to_vec(),
            "case size {size}: expected the first {size} buckets, got {keys:?} from {reported:?}"
        );
        let remainder: usize = buckets()
            .into_iter()
            .filter(|(key, _, _)| !keys.contains(key))
            .map(|(_, count, _)| count)
            .sum();
        assert_eq!(
            reported["sum_other_doc_count"],
            json!(remainder),
            "case size {size}: expected {remainder} documents counted as the remainder, got \
             {reported:?}"
        );
    }
}

/// One refused body: what it asks for, the status it earns, and the engine's error type.
struct RefusalRow {
    case: &'static str,
    aggs: Value,
    status: u16,
    error_type: &'static str,
    /// A fragment the reason has to carry, so the sentence is asserted and not only its type.
    reason: &'static str,
}

/// The table: the aggregation bodies the engine refuses, beside the ones it executes — a body
/// that really names two types or none, an order path naming nothing the aggregation computes
/// a single value for, and a direction the engine's sort-order reader does not take.
fn refusal_rows() -> Vec<RefusalRow> {
    vec![
        RefusalRow {
            case: "two aggregation types in one body",
            aggs: json!({ "by_category": {
                "terms": { "field": "category" },
                "sum": { "field": "price" },
            } }),
            status: 400,
            error_type: "parsing_exception",
            reason: "[by_category] aggregation must name exactly one type",
        },
        RefusalRow {
            case: "a body naming only the reserved members",
            aggs: json!({ "by_category": {
                "aggs": { "sum_price": { "sum": { "field": "price" } } },
                "meta": { "unit": "eur" },
            } }),
            status: 400,
            error_type: "parsing_exception",
            reason: "[by_category] aggregation must name exactly one type",
        },
        RefusalRow {
            case: "an order path naming no sub-aggregation at all",
            aggs: json!({ "by_category": {
                "terms": { "field": "category", "order": { "nothing": "asc" } },
            } }),
            status: 400,
            error_type: "aggregation_execution_exception",
            reason: "Invalid aggregation order path [nothing]",
        },
        RefusalRow {
            case: "an order path naming a multi-value sub-aggregation",
            aggs: json!({ "by_category": {
                "terms": { "field": "category", "order": { "price_stats": "asc" } },
                "aggs": { "price_stats": { "stats": { "field": "price" } } },
            } }),
            status: 400,
            error_type: "aggregation_execution_exception",
            reason: "Invalid aggregation order path [price_stats]",
        },
        RefusalRow {
            case: "a direction the sort-order reader does not take",
            aggs: json!({ "by_category": {
                "terms": { "field": "category", "order": { "_key": "sideways" } },
            } }),
            status: 400,
            error_type: "parsing_exception",
            reason: "Unknown SortOrder",
        },
        RefusalRow {
            case: "sub-aggregations under a metric, which opens no bucket",
            aggs: json!({ "total": {
                "sum": { "field": "price" },
                "aggs": { "nested": { "avg": { "field": "price" } } },
            } }),
            status: 400,
            error_type: "aggregation_initialization_exception",
            reason: "cannot accept sub-aggregations",
        },
    ]
}

/// RULE: a body that really names zero or more than one aggregation type, or an order the
/// aggregation cannot be read in, is REFUSED with the engine's own type and sentence — the
/// reserved members are what the type count excludes, not what it refuses.
#[tokio::test]
async fn an_aggregation_the_engine_cannot_read_is_refused() {
    let emulator = Emulator::new();
    let domain = "aggs-refused";
    given_aggregated_index(&emulator, domain).await;

    for row in refusal_rows() {
        let case = row.case;
        let answer = aggregated(&emulator, domain, row.aggs.clone()).await;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected {} , got {} with {:?}",
            row.status, answer.status, answer.body
        );
        assert_eq!(
            error_type(&answer),
            row.error_type,
            "case {case:?}: expected the error type {}, got {:?}",
            row.error_type,
            answer.body
        );
        let reason = answer.body["error"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reason.contains(row.reason),
            "case {case:?}: expected the reason to carry {:?}, got {reason:?}",
            row.reason
        );
    }
}

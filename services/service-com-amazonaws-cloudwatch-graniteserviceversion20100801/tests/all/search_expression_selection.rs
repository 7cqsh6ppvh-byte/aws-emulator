// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for which series a `SEARCH` expression selects: the boolean filter it
//! carries, and what makes one of its terms match a name.
//!
//! Two rules are under test, both read off CloudWatch's search expression syntax and both
//! asserted over a TABLE whose rows span what each generalises over:
//!
//! * the filter is a boolean expression — `OR` loosest, `AND` (written out or implied by two
//!   terms side by side) tighter, `NOT` tightest — and a parenthesised group is ONE operand of
//!   the expression around it, however deeply the groups nest ("You can use AND, OR and NOT",
//!   Metric Math Syntax and Functions);
//! * a term matches a name through that name's TOKENS: a name is split on its own
//!   non-alphanumeric and case boundaries and the parts of a run of them joined back together
//!   are tokens of it too, so every delimiter form of one composite matches it, and a term
//!   whose own split falls inside a token matches nothing.
//!
//! The suite drives the service over the wire it speaks (`awsJson1_0`, `POST /` with
//! `X-Amz-Target`), so only the series the shared store really holds can be selected.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// A minute-aligned instant a few minutes in the past: inside the ingest window a publish
/// documents, and aligned so a read starting here starts where it says.
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 5.0 * MINUTE
}

/// Publish one datapoint of value 1 into the series `metric` of `namespace`, at `base`.
async fn publish(
    router: &smithy_server_runtime::MultiServiceRouter,
    namespace: &str,
    metric: &str,
    dimensions: &Value,
    base: f64,
) {
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": namespace,
            "MetricData": [{
                "MetricName": metric,
                "Dimensions": dimensions,
                "Value": 1.0,
                "Timestamp": base,
            }],
        }),
    )
    .await;
}

/// The labels of the series `query` selects, in a stable order.
///
/// A bare `SEARCH` reports one result per matched series, each labelled by the metric's name
/// and its dimension values, so the labels name exactly what the query selected. A result
/// carrying no value at all is a series the query did NOT select.
async fn selected(
    router: &smithy_server_runtime::MultiServiceRouter,
    base: f64,
    query: &str,
) -> Vec<String> {
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "e1",
                "Expression": format!("SEARCH('{query}', 'Sum', 60)"),
                "Period": 60,
            }],
            "StartTime": base,
            "EndTime": base + MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let mut labels: Vec<String> = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetMetricData returns MetricDataResults, got {body}"))
        .iter()
        .filter(|result| {
            result
                .get("Values")
                .and_then(Value::as_array)
                .is_some_and(|values| !values.is_empty())
        })
        .map(|result| {
            result
                .get("Label")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    labels.sort();
    labels
}

/// The namespace the boolean-filter rows search.
const GROUPED: &str = "Metrics/Grouped";

/// RULE: a parenthesised group is one operand of the expression around it, and `OR` binds
/// looser than `AND`, which binds looser than `NOT` — so the group is what makes a filter
/// select a set no precedence alone can express.
#[tokio::test]
async fn a_parenthesised_group_is_one_operand_of_the_filter() {
    let router = build_router();
    let base = base_time();
    for (metric, function) in [
        ("Errors", "ProjectB-api"),
        ("Invocations", "ProjectA-api"),
        ("Invocations", "Other-api"),
    ] {
        publish(
            &router,
            GROUPED,
            metric,
            &json!([{"Name": "FunctionName", "Value": function}]),
            base,
        )
        .await;
    }

    // (the filter, the labels of the series it selects)
    let rows: [(&str, &[&str]); 7] = [
        (
            "(Errors OR Invocations)",
            &[
                "Errors ProjectB-api",
                "Invocations Other-api",
                "Invocations ProjectA-api",
            ],
        ),
        (
            "MetricName=\"Errors\" OR (MetricName=\"Invocations\" AND (ProjectA OR ProjectB))",
            &["Errors ProjectB-api", "Invocations ProjectA-api"],
        ),
        // Without the group, `AND` binds tighter than `OR`: the same set, stated by precedence.
        (
            "MetricName=\"Errors\" OR MetricName=\"Invocations\" AND ProjectA",
            &["Errors ProjectB-api", "Invocations ProjectA-api"],
        ),
        // With the group round the `OR`, it is the left operand of the `AND` instead.
        (
            "(MetricName=\"Errors\" OR MetricName=\"Invocations\") AND ProjectA",
            &["Invocations ProjectA-api"],
        ),
        ("NOT (Errors OR ProjectA)", &["Invocations Other-api"]),
        ("Invocations NOT ProjectA", &["Invocations Other-api"]),
        ("((((Errors))))", &["Errors ProjectB-api"]),
    ];
    for (filter, expected) in rows {
        let actual = selected(&router, base, &format!("{{{GROUPED},FunctionName}} {filter}")).await;
        assert_eq!(
            actual, expected,
            "case filter {filter:?}: expected the series {expected:?}, got {actual:?}"
        );
    }
}

/// The namespace the delimiter rows search.
const DELIMITED: &str = "Metrics/Delimited";

/// RULE: a name's tokens are its own non-alphanumeric and case boundaries, and the parts of a
/// run of them joined back together are tokens too — so a term written with ANY delimiter, or
/// with none, names the same tokens and selects the composite that carries them.
#[tokio::test]
async fn a_term_selects_a_composite_name_whatever_delimiter_it_uses() {
    let router = build_router();
    let base = base_time();
    for metric in ["Network-Errors_2", "DiskReads"] {
        publish(&router, DELIMITED, metric, &json!([]), base).await;
    }

    // (the term, the labels it selects)
    let rows: [(&str, &[&str]); 9] = [
        ("network-errors", &["Network-Errors_2"]),
        ("network/errors", &["Network-Errors_2"]),
        ("network+errors", &["Network-Errors_2"]),
        ("Network_Errors", &["Network-Errors_2"]),
        ("NetworkErrors", &["Network-Errors_2"]),
        ("networkerrors", &["Network-Errors_2"]),
        ("errors", &["Network-Errors_2"]),
        ("disk-reads", &["DiskReads"]),
        // The tokens of a term have to follow one another in the name.
        ("errors-network", &[]),
    ];
    for (term, expected) in rows {
        let actual = selected(&router, base, &format!("{{{DELIMITED}}} {term}")).await;
        assert_eq!(
            actual, expected,
            "case term {term:?}: expected the series {expected:?}, got {actual:?}"
        );
    }
}

/// The namespace the tokenisation rows search.
const TOKENIZED: &str = "Metrics/Tokenized";

/// RULE: tokens are matched without regard to case, including the composites a capitalised
/// name generates — and a term whose OWN split falls inside one of a name's tokens names a
/// token that name does not carry, so it selects nothing.
#[tokio::test]
async fn a_term_split_inside_a_token_selects_nothing() {
    let router = build_router();
    let base = base_time();
    for metric in ["CustomCount1", "DiskReads"] {
        publish(&router, TOKENIZED, metric, &json!([]), base).await;
    }

    // (the term, the labels it selects)
    let rows: [(&str, &[&str]); 9] = [
        ("count", &["CustomCount1"]),
        ("COUNT", &["CustomCount1"]),
        ("CustomCount", &["CustomCount1"]),
        ("Count1", &["CustomCount1"]),
        ("customcount", &["CustomCount1"]),
        ("count1", &["CustomCount1"]),
        // Its own split is `cou` + `NT`, and neither is a token of the name.
        ("couNT", &[]),
        // Part of a token is no token either.
        ("cust", &[]),
        ("reads", &["DiskReads"]),
    ];
    for (term, expected) in rows {
        let actual = selected(&router, base, &format!("{{{TOKENIZED}}} {term}")).await;
        assert_eq!(
            actual, expected,
            "case term {term:?}: expected the series {expected:?}, got {actual:?}"
        );
    }
}

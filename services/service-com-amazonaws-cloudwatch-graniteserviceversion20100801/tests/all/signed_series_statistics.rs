// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for which statistics a span holding a NEGATIVE value defines.
//!
//! RULE: every statistic outside the basic five is a place in, or a trimming of, the window's
//! own distribution — a percentile, the interquartile mean, a trimmed or Winsorized mean, a
//! trimmed count or sum, a percentile rank — and such a statistic is unavailable once any of
//! the metric's values is negative ("Percentile statistics are not available for metrics when
//! any of the metric values are negative numbers.", `GetMetricStatistics`): the series comes
//! back with no datapoint for it, while the basic five are folded as always.
//!
//! The rows span the family (every one of those statistics, in both documented forms) and the
//! sign of the window (a signed series and its all-positive twin, which is the positive
//! control), so a statistic served for one sign and withheld for the other cannot pass as the
//! same number for both.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace this suite publishes into.
const NAMESPACE: &str = "Metrics/SignedDistribution";

/// A minute-aligned instant a few minutes in the past.
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 5.0 * MINUTE
}

/// The values the `Stat` read of `metric` answers over the one window `base` opens.
async fn read(
    router: &smithy_server_runtime::MultiServiceRouter,
    metric: &str,
    base: f64,
    stat: &str,
) -> Vec<f64> {
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "m1",
                "MetricStat": {
                    "Metric": {"Namespace": NAMESPACE, "MetricName": metric},
                    "Period": 60,
                    "Stat": stat,
                },
            }],
            "StartTime": base,
            "EndTime": base + MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetMetricData returns MetricDataResults, got {body}"));
    assert_eq!(
        results.len(),
        1,
        "case {metric} {stat}: one query answers one result, got {body}"
    );
    results[0]
        .get("Values")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// RULE: a window holding a negative value defines none of the statistics computed over its
/// distribution, and its all-positive twin defines every one of them.
#[tokio::test]
async fn a_signed_window_defines_no_statistic_over_its_distribution() {
    let router = build_router();
    let base = base_time();
    // The one datum of each series publishes the values themselves, which is what a
    // distribution statistic is computed from: the signed series, and its all-positive twin.
    for (metric, values) in [("Signed", json!([-1.0, 2.0, 3.0])), ("Positive", json!([1.0, 2.0, 3.0]))]
    {
        ok(
            &router,
            "PutMetricData",
            &json!({
                "Namespace": NAMESPACE,
                "MetricData": [{
                    "MetricName": metric,
                    "Values": values,
                    "Timestamp": base,
                }],
            }),
        )
        .await;
    }

    // Every statistic computed over the window's own distribution, in both documented forms:
    // the percentile family, the interquartile mean, the bare and the spanned trimmed forms,
    // the Winsorized mean and the percentile rank ("CloudWatch statistics definitions", the
    // page `MetricStreamStatisticsConfiguration$AdditionalStatistics` points at).
    let over_the_distribution: [&str; 10] = [
        "p50",
        "p90",
        "IQM",
        "tm90",
        "TM(10%:90%)",
        "wm90",
        "WM(0%:100%)",
        "tc90",
        "TS(0%:100%)",
        "PR(:300)",
    ];
    for stat in over_the_distribution {
        let signed = read(&router, "Signed", base, stat).await;
        assert!(
            signed.is_empty(),
            "case {stat} over the signed series: expected no datapoint, got {signed:?}"
        );
        let positive = read(&router, "Positive", base, stat).await;
        assert_eq!(
            positive.len(),
            1,
            "case {stat} over the all-positive twin: expected the window's one value, got \
             {positive:?}"
        );
    }

    // The basic five are folded out of the aggregates every datapoint carries, so the sign of
    // a value does not withhold them: this is what tells a withheld statistic from a series
    // that holds no data at all.
    // (the statistic, its value over -1, 2, 3)
    let folded: [(&str, f64); 5] = [
        ("SampleCount", 3.0),
        ("Sum", 4.0),
        ("Average", 4.0 / 3.0),
        ("Minimum", -1.0),
        ("Maximum", 3.0),
    ];
    for (stat, expected) in folded {
        let actual = read(&router, "Signed", base, stat).await;
        assert_eq!(
            actual.len(),
            1,
            "case {stat} over the signed series: expected the window's one value, got {actual:?}"
        );
        assert!(
            (actual[0] - expected).abs() < 1e-9,
            "case {stat} over the signed series: expected {expected}, got {}",
            actual[0]
        );
    }
}

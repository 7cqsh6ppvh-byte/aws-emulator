// SPDX-License-Identifier: CC0-1.0

//! WHERE a read's first period window opens, end to end over the wire.
//!
//! ONE rule, asserted over a table: **a read's start time is rounded DOWN before anything is
//! folded — "CloudWatch rounds the specified time stamp as follows: Start time less than 15 days
//! ago - Round down to the nearest whole minute. […] If you set Period to 5, 10, 20, or 30, the
//! start time of your request is rounded down to the nearest time that corresponds to even 5-,
//! 10-, 20-, or 30-second divisions of a minute."
//! (`smithy_query(query="doc",shape="GetMetricStatisticsInput",member="StartTime")`, in the same
//! words as `GetMetricDataInput$StartTime`) — and the windows the read answers run in whole
//! periods FROM that rounded instant, so the first of them answers every observation it covers.
//! Two reads whose start times round onto the same instant therefore answer the same windows,
//! holding the same datapoints, however far inside the first window each caller's own start time
//! landed.**
//!
//! The rows differ along what the rule generalises over: the period asked for (two sub-minute
//! periods, which round the start onto their own even division of a minute, the minute itself,
//! and two multiples of it, which round onto the whole minute), and how far inside the first
//! window the caller's start time lands (its first instant, one second in, past an observation
//! inside it, and its last second). Each row is read by BOTH readers of a series, because one
//! fold answers for both.
//!
//! The other side of the rule is tabled too: rounding the start DOWN never reaches past the
//! window it opens — an observation before the rounded start, and one at the exclusive end of
//! the range, are answered by no read of that range.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/StartTimeRounding";

/// The dimension set every series of this suite carries, so a read selects exactly its own
/// series.
fn dimensions() -> Value {
    json!([{"Name": "Service", "Value": "api"}])
}

/// A minute-aligned instant an hour in the past: recent enough to sit inside the sub-minute
/// retention tier the finest period of this suite reads at, far enough back that the widest
/// range a row reads still closes in the past, and aligned so an offset a row publishes or reads
/// at is the whole of that instant's offset inside its minute.
fn base_minute() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 60.0 * MINUTE
}

/// Publish ONE high-resolution observation of `metric` at `stamp` — "Setting this to 1 specifies
/// this metric as a high-resolution metric, so that CloudWatch stores the metric with sub-minute
/// resolution down to one second" (`MetricDatum$StorageResolution`), so the instant an
/// observation is stored at is the second it was published at and the window it is reported in is
/// the one the read's grid puts that second in.
async fn publish(router: &MultiServiceRouter, metric: &str, stamp: f64, value: f64) {
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": metric,
                "Dimensions": dimensions(),
                "Value": value,
                "Unit": "Count",
                "Timestamp": stamp,
                "StorageResolution": 1,
            }],
        }),
    )
    .await;
}

/// The `(Timestamp, Sum)` datapoints `GetMetricStatistics` answers with over `[start, end)` at
/// `period`, oldest first.
async fn statistics_points(
    router: &MultiServiceRouter,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Vec<(f64, f64)> {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions(),
            "StartTime": start,
            "EndTime": end,
            "Period": period,
            "Statistics": ["Sum"],
        }),
    )
    .await;
    let mut points: Vec<(f64, f64)> = body["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| {
            (
                point["Timestamp"].as_f64().unwrap_or_default(),
                point["Sum"].as_f64().unwrap_or_default(),
            )
        })
        .collect();
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
}

/// The same datapoints as `GetMetricData` answers with, oldest first.
async fn metric_data_points(
    router: &MultiServiceRouter,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Vec<(f64, f64)> {
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "m1",
                "MetricStat": {
                    "Metric": {
                        "Namespace": NAMESPACE,
                        "MetricName": metric,
                        "Dimensions": dimensions(),
                    },
                    "Period": period,
                    "Stat": "Sum",
                },
            }],
            "StartTime": start,
            "EndTime": end,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let result = &body["MetricDataResults"][0];
    let stamps: Vec<f64> = result["Timestamps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    let values: Vec<f64> = result["Values"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    assert_eq!(
        stamps.len(),
        values.len(),
        "a result's Timestamps and Values stay in step, got {result}"
    );
    let mut points: Vec<(f64, f64)> = stamps.into_iter().zip(values).collect();
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
}

/// Both readers of a series, so one rule is asserted of each.
async fn both_readers(
    router: &MultiServiceRouter,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Vec<(&'static str, Vec<(f64, f64)>)> {
    vec![
        (
            "GetMetricStatistics",
            statistics_points(router, metric, period, start, end).await,
        ),
        (
            "GetMetricData",
            metric_data_points(router, metric, period, start, end).await,
        ),
    ]
}

/// The periods a row reads at, beside the span the documented rounding puts that period's start
/// time on: an even 5-, 10-, 20- or 30-second division of a minute for those four periods, and
/// the whole minute for every other period of a start less than 15 days old.
const PERIODS: [(i64, f64); 5] = [
    (10, 10.0),
    (30, 30.0),
    (60, 60.0),
    (300, 60.0),
    (900, 60.0),
];

#[tokio::test]
async fn every_start_time_inside_one_window_answers_that_whole_window() {
    let router = build_router();
    let base = base_minute();

    for (index, (period, rounding)) in PERIODS.into_iter().enumerate() {
        // Two observations inside the FIRST window of the grid: one at the instant the window
        // opens and one a third of the way into the rounding span, so a read that opened at its
        // caller's own start time rather than at the rounded one would answer a window short of
        // one of them.
        let early = base;
        let inside = base + (rounding / 3.0).floor();
        let metric = format!("Rounded{index}");
        publish(&router, &metric, early, 2.0).await;
        publish(&router, &metric, inside, 3.0).await;
        #[allow(clippy::cast_precision_loss)]
        let span = period as f64;
        let end = base + 2.0 * span;
        let expected = Some((base, 5.0));

        // Where inside the first window the caller's own start time lands: its first instant,
        // one second in, past the observation inside it, and its last second. All four round onto
        // the instant that window opens at, so all four answer that window.
        for offset in [0.0, 1.0, inside - base + 1.0, rounding - 1.0] {
            let case = format!("Period {period} read from {offset}s into its first window");
            for (reader, got) in both_readers(&router, &metric, period, base + offset, end).await {
                let first = got.first().copied();
                assert_eq!(
                    first, expected,
                    "case {case:?}: expected {reader} to answer the window the rounded start \
                     opens, stamped {base} and holding both observations ({expected:?}), got \
                     {first:?} of {got:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_start_time_rounds_down_no_further_than_its_own_window() {
    let router = build_router();
    let base = base_minute();

    // One row per period, each read from the LAST instant of the window its start rounds onto,
    // which is as far from the caller's own instant as the rounding ever reaches.
    for (index, (period, rounding)) in PERIODS.into_iter().enumerate() {
        let metric = format!("Bounded{index}");
        #[allow(clippy::cast_precision_loss)]
        let span = period as f64;
        // One observation a second BEFORE the window the read's start rounds onto, and one AT the
        // exclusive end of the range: neither is a datapoint of the range.
        let before = base - 1.0;
        let end = base + span;
        publish(&router, &metric, before, 7.0).await;
        publish(&router, &metric, end, 9.0).await;
        // And one inside the window, so the read answers a datapoint at all.
        publish(&router, &metric, base + 1.0, 4.0).await;

        let case = format!("Period {period} read from the last instant of its first window");
        for (reader, got) in both_readers(&router, &metric, period, base + rounding - 1.0, end).await
        {
            assert_eq!(
                got,
                vec![(base, 4.0)],
                "case {case:?}: expected {reader} to answer only the window the start rounds \
                 onto, holding neither the observation at {before} nor the one at the exclusive \
                 end {end}, got {got:?}"
            );
        }
    }
}

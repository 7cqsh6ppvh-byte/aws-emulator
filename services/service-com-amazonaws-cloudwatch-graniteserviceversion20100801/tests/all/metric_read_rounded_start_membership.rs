// SPDX-License-Identifier: CC0-1.0

//! WHICH observations the first period window of a read holds, end to end over the wire.
//!
//! THE RULE: a read's start time is rounded DOWN once — "The value specified is inclusive; results
//! include data points with the specified time stamp. […] CloudWatch rounds the specified time
//! stamp as follows: Start time less than 15 days ago - Round down to the nearest whole minute.
//! For example, 12:32:34 is rounded down to 12:32:00."
//! (`smithy_query(query="doc",shape="GetMetricStatisticsInput",member="StartTime")`, in the same
//! words as `GetMetricDataInput$StartTime`) — and that ONE rounded instant is both the stamp the
//! first window carries and the inclusive lower bound on MEMBERSHIP of that window: the window
//! that begins at the rounded start holds every observation at or after it, so a caller whose
//! start time lands part-way inside a window is answered that window WHOLE. Every statistic of it
//! — `SampleCount`, `Sum`, `Minimum`, `Maximum`, `Average`, the five
//! `smithy_query(query="shape",shape="Statistic")` admits — is therefore the statistic of the
//! whole window, and two reads of one range whose start times differ only inside that window
//! answer identically.
//!
//! The rows differ along what the rule generalises over: the period read at (the whole minute the
//! start rounds onto, and two multiples of it, so the window the start lands in is one, five and
//! fifteen minutes wide), how far inside that window the caller's own start time lands (its first
//! instant, one second in, half a minute in and its last second), which statistic is asked for
//! (all five), and which reader is asked (both readers of a series, which answer from one fold).
//! The series is published at the DEFAULT storage resolution — "if you do not specify it the
//! default of 60 is used" (`MetricDatum$StorageResolution`) — which is the class a client
//! publishes by default and the one whose observations are aggregated at whole minutes while being
//! SELECTED by their own time stamps.
//!
//! The other side of the rule is tabled too: rounding down reaches no further than the window the
//! caller's start time lands in, so an observation stamped before that window is answered by no
//! read of the range.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, now_secs, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/RoundedStartMembership";

/// How far back each series is published: an hour, so every range sits in the "Start time less
/// than 15 days ago" band, whose start times round onto the whole minute, and closes in the past.
const AGE_SECS: f64 = 3_600.0;

/// How many one-per-minute observations each series holds, values `1.0 ..= 10.0`.
const MINUTES_PUBLISHED: i64 = 10;

/// The five basic statistics a read can ask for (`smithy_query(query="shape",shape="Statistic")`),
/// each the statistic OF the window it is computed over — so each is asserted of the whole first
/// window rather than of the part of it that follows the caller's own start time.
const STATISTICS: [&str; 5] = ["SampleCount", "Sum", "Minimum", "Maximum", "Average"];

/// The periods a row reads at, in seconds: the whole minute a start time of this age rounds onto,
/// and two multiples of it, so the window the caller's start lands inside is one, five and fifteen
/// minutes wide and folds a different set of the published minutes.
const PERIODS: [i64; 3] = [60, 300, 900];

/// Where inside the minute the start rounds onto the caller's own start time lands: the instant it
/// opens, one second in, half-way in, and its last second. All four round onto the same whole
/// minute, so all four ask for the same window.
const OFFSETS_INTO_THE_MINUTE: [f64; 4] = [0.0, 1.0, 30.0, 59.0];

/// The dimension set every series of this suite carries, so a read selects exactly its own series.
fn dimensions() -> Value {
    json!([{"Name": "Service", "Value": "api"}])
}

/// A minute-aligned instant [`AGE_SECS`] in the past, aligned to the widest period a row reads at
/// so no row's first window opens before the series begins.
#[allow(clippy::cast_precision_loss)]
fn base_instant() -> f64 {
    let widest = PERIODS[PERIODS.len() - 1] as f64;
    ((now_secs() - AGE_SECS) / widest).floor() * widest
}

/// Publish one observation of `metric` stamped `at`, at the DEFAULT storage resolution.
async fn publish(router: &MultiServiceRouter, metric: &str, at: f64, value: f64) {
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
                "Timestamp": at,
            }],
        }),
    )
    .await;
}

/// One observation per minute at `base + 0m ..`, values `1.0` upward — the shape of a series a
/// client publishes once a minute.
#[allow(clippy::cast_precision_loss)]
async fn publish_one_per_minute(router: &MultiServiceRouter, metric: &str, base: f64) {
    for minute in 0..MINUTES_PUBLISHED {
        let offset = minute as f64;
        publish(router, metric, base + offset * MINUTE, offset + 1.0).await;
    }
}

/// The `(Timestamp, value)` pairs `GetMetricStatistics` answers `statistic` with over
/// `[start, end)` at `period`, oldest first.
async fn statistics_points(
    router: &MultiServiceRouter,
    metric: &str,
    statistic: &str,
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
            "Statistics": [statistic],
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
                point[statistic].as_f64().unwrap_or_default(),
            )
        })
        .collect();
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
}

/// The same pairs as `GetMetricData` answers `statistic` with, oldest first.
async fn metric_data_points(
    router: &MultiServiceRouter,
    metric: &str,
    statistic: &str,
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
                    "Stat": statistic,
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

/// Both readers of a series, so one rule is asserted of each: one fold answers for both.
const READERS: [&str; 2] = ["GetMetricStatistics", "GetMetricData"];

/// Read `statistic` over `[start, end)` at `period` through `reader`.
async fn read(
    router: &MultiServiceRouter,
    reader: &str,
    metric: &str,
    statistic: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Vec<(f64, f64)> {
    match reader {
        "GetMetricStatistics" => {
            statistics_points(router, metric, statistic, period, start, end).await
        }
        _ => metric_data_points(router, metric, statistic, period, start, end).await,
    }
}

/// The instant the range of a `period` read closes at: the first window boundary at or after the
/// last published minute, so the range covers whole windows of the published series.
#[allow(clippy::cast_precision_loss)]
fn range_end(base: f64, period: i64) -> f64 {
    let span = period as f64;
    let published = MINUTES_PUBLISHED as f64 * MINUTE;
    base + (published / span).ceil() * span
}

/// What `statistic` is over the observations the first `period`-wide window from `base` holds:
/// the minutes of the series whose own time stamps fall in `[base, base + period)`, each
/// carrying its one-based minute number as its value.
#[allow(clippy::cast_precision_loss)]
fn expected_first_window(statistic: &str, period: i64) -> f64 {
    let covered = (period / 60).min(MINUTES_PUBLISHED);
    let count = covered as f64;
    let values: Vec<f64> = (1..=covered).map(|minute| minute as f64).collect();
    let sum: f64 = values.iter().sum();
    match statistic {
        "SampleCount" => count,
        "Sum" => sum,
        "Minimum" => values[0],
        "Maximum" => values[values.len() - 1],
        _ => sum / count,
    }
}

#[tokio::test]
async fn a_start_time_inside_a_window_is_answered_that_whole_window() {
    let router = build_router();
    let base = base_instant();
    let metric = "WholeWindow";
    publish_one_per_minute(&router, metric, base).await;

    for period in PERIODS {
        let end = range_end(base, period);
        for statistic in STATISTICS {
            let expected = expected_first_window(statistic, period);
            // The read whose start time IS the window's own first instant: the answer every
            // start time inside that window is held against below.
            let mut aligned: Vec<(&str, Vec<(f64, f64)>)> = Vec::with_capacity(READERS.len());
            for reader in READERS {
                aligned.push((
                    reader,
                    read(&router, reader, metric, statistic, period, base, end).await,
                ));
            }
            for (reader, points) in &aligned {
                let first = points.first().copied();
                assert_eq!(
                    first,
                    Some((base, expected)),
                    "case {reader} {statistic} at Period {period} read from the window's own \
                     start: expected the window stamped {base} to carry the statistic of every \
                     observation in it, got {first:?} of {points:?}"
                );
            }

            for offset in OFFSETS_INTO_THE_MINUTE {
                for (reader, whole) in &aligned {
                    let got =
                        read(&router, reader, metric, statistic, period, base + offset, end).await;
                    let first = got.first().copied();
                    assert_eq!(
                        first,
                        Some((base, expected)),
                        "case {reader} {statistic} at Period {period} read from {offset}s into \
                         the window: expected the window stamped {base} to carry the statistic \
                         of every observation at or after that rounded instant ({expected}), got \
                         {first:?} of {got:?}"
                    );
                    assert_eq!(
                        &got, whole,
                        "case {reader} {statistic} at Period {period} read from {offset}s into \
                         the window: expected the same datapoints as the read from the window's \
                         own start {base} ({whole:?}), got {got:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn rounding_down_reaches_no_further_than_the_window_the_start_lands_in() {
    let router = build_router();
    let base = base_instant();
    let metric = "BoundedDownwards";
    publish_one_per_minute(&router, metric, base).await;
    // One observation in the minute BEFORE the window every read of this test opens, carrying a
    // value no window of the series holds: rounding the start down onto the whole minute `base`
    // never reaches it, whichever instant inside that minute the caller asked from.
    let before = base - 30.0;
    let outlying = 99.0;
    publish(&router, metric, before, outlying).await;

    for period in PERIODS {
        let end = range_end(base, period);
        for offset in OFFSETS_INTO_THE_MINUTE {
            for reader in READERS {
                let maxima =
                    read(&router, reader, metric, "Maximum", period, base + offset, end).await;
                let expected = expected_first_window("Maximum", period);
                let first = maxima.first().copied();
                assert_eq!(
                    first,
                    Some((base, expected)),
                    "case {reader} at Period {period} read from {offset}s into the window: \
                     expected the window stamped {base} to exclude the observation stamped \
                     {before}, value {outlying}, so its Maximum is {expected}, got {first:?} of \
                     {maxima:?}"
                );
                assert!(
                    maxima.iter().all(|(stamp, _value)| *stamp >= base),
                    "case {reader} at Period {period} read from {offset}s into the window: \
                     expected no datapoint stamped before the rounded start {base}, got {maxima:?}"
                );
            }
        }
    }
}

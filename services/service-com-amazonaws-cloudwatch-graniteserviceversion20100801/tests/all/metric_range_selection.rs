// SPDX-License-Identifier: CC0-1.0

//! WHICH datapoints a requested range selects, and which bucket each selected one is reported
//! under, end to end over the wire.
//!
//! ONE rule, asserted over a table: **a stored datapoint is the AGGREGATE of the span its own
//! `StorageResolution` stores it in — its own second for a high-resolution datapoint ("Setting
//! this to 1 specifies this metric as a high-resolution metric, so that CloudWatch stores the
//! metric with sub-minute resolution down to one second") and the whole minute it was published in
//! for a regular-resolution one ("Setting this to 60 specifies this metric as a
//! regular-resolution metric, which CloudWatch stores at 1-minute resolution",
//! `smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`). A read selects it
//! by its OWN TIME STAMP — "The value specified is inclusive; results include data points with the
//! specified time stamp" (`GetMetricStatisticsInput$StartTime`) against "The value specified is
//! exclusive" (`$EndTime`), the start being the instant it rounds onto — reports it at the instant
//! that span begins, in the window of the read's own grid that instant falls in, and, where the
//! period is FINER than the span and so resolves nothing inside it, answers it only where the
//! range the request named holds the whole span.**
//!
//! So the storage granularity decides both the bucket a datapoint is reported at and which reads
//! can see it: a regular-resolution datapoint is reported under the minute it is stored in, not
//! under the instant inside that minute it happened to be published at, and at a sub-minute period
//! a range holding part of that minute holds neither its aggregate — whose value is over
//! observations the range does not reach — nor an instant to report it at. A range reaching both
//! ends of the minute answers it at every period, the sub-minute ones included: the half of the
//! rule the `metric_storage_resolution` and `sub_minute_window_selection` suites table over.
//!
//! The rows differ along what the rule generalises over: where inside its minute the observation
//! is published (the first second, the middle, and the last second — the phase that decides
//! whether the minute it is stored in reaches outside the range), the resolution it is published
//! at (1, 60 and omitted, which is documented to read as 60), and the period the read asks for
//! (every sub-minute period `MetricStat$Period` admits, plus one minute). Both readers of a series
//! are driven, because one fold answers for both.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/RangeSelection";

/// The value every observation carries, so a selected datapoint's `Sum` is the published value
/// itself.
const VALUE: f64 = 42.0;

/// How far either side of the publish instant the read's range reaches, in seconds: the window a
/// client that has just published one observation reads it back over, and narrow enough that the
/// minute a regular-resolution observation is stored in begins before the range does for most
/// phases of a minute.
const HALF_WINDOW: f64 = 30.0;

/// The sub-minute `Period` values a read may ask for — "the period can be 1, 5, 10, 20, 30, 60,
/// or any multiple of 60" (`GetMetricStatisticsInput$Period`) — plus the minute itself. Every
/// one of them divides a minute, so a bucket boundary of either storage resolution is also a
/// boundary the documented start-time rounding puts a window on.
const PERIODS: [i64; 6] = [1, 5, 10, 20, 30, 60];

/// The offsets into a minute an observation is published at: its first second, two phases that
/// straddle the half-window, and its last second.
const PHASES: [f64; 5] = [0.0, 20.0, 31.0, 50.0, 59.0];

/// The `StorageResolution` values a publish carries: the two the member documents, and the
/// omitted member, which "if you do not specify it the default of 60 is used".
const RESOLUTIONS: [Option<i64>; 3] = [Some(1), Some(60), None];

/// The instant the FIRST window of a read at `period` from `requested_start` opens at — the
/// documented rounding of a start time, which is where the read's grid begins and so which instant
/// each window is stamped with.
///
/// "CloudWatch rounds the specified time stamp as follows: Start time less than 15 days ago -
/// Round down to the nearest whole minute. […] If you set Period to 5, 10, 20, or 30, the start
/// time of your request is rounded down to the nearest time that corresponds to even 5-, 10-,
/// 20-, or 30-second divisions of a minute." (`GetMetricStatisticsInput$StartTime`) — every start
/// here is minutes old, so the span it rounds onto is the period's own division of a minute for
/// those four periods and the whole minute for every other.
fn grid_start(requested_start: f64, period: i64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let span = if [5, 10, 20, 30].contains(&period) {
        period as f64
    } else {
        MINUTE
    };
    (requested_start / span).floor() * span
}

/// The `(Timestamp, Sum)` datapoints a read at `period` over `[start, end)` must answer with, for
/// ONE observation published at `stamp` at `resolution` — the rule this suite asserts.
///
/// The observation is stored as the aggregate of a span: its own second at `StorageResolution` 1
/// and the whole minute it was published in at the documented default of 60. The read selects it by
/// its own time stamp and reports it at the instant that span begins, in the window of the read's
/// own grid ([`grid_start`]) that instant falls in — and where the period is FINER than the span,
/// which resolves nothing inside it, only where the range the request named holds the whole span.
fn answered_points(
    resolution: Option<i64>,
    stamp: f64,
    period: i64,
    start: f64,
    end: f64,
) -> Vec<(f64, f64)> {
    let stored_span = if resolution == Some(1) { 1.0 } else { MINUTE };
    let stored_at = (stamp / stored_span).floor() * stored_span;
    let grid = grid_start(start, period);
    #[allow(clippy::cast_precision_loss)]
    let span = period as f64;
    if stamp < grid || stamp >= end {
        return Vec::new();
    }
    if span < stored_span && (stored_at < start || stored_at + stored_span > end) {
        return Vec::new();
    }
    vec![(grid + ((stored_at - grid) / span).floor() * span, VALUE)]
}

/// A minute-aligned instant ten minutes in the past: recent enough to sit inside every retention
/// tier, and aligned so the phase a row publishes at is the whole of the observation's offset
/// inside its minute.
fn base_minute() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 10.0 * MINUTE
}

/// Publish ONE observation of `metric` at `stamp`, at the row's resolution.
async fn publish(
    router: &MultiServiceRouter,
    metric: &str,
    resolution: Option<i64>,
    stamp: f64,
) {
    let mut datum = json!({
        "MetricName": metric,
        "Dimensions": [{"Name": "Service", "Value": "api"}],
        "Value": VALUE,
        "Unit": "Count",
        "Timestamp": stamp,
    });
    if let Some(resolution) = resolution {
        datum["StorageResolution"] = json!(resolution);
    }
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": [datum]}),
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
            "Dimensions": [{"Name": "Service", "Value": "api"}],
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
                        "Dimensions": [{"Name": "Service", "Value": "api"}],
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
    stamps.into_iter().zip(values).collect()
}

#[tokio::test]
async fn a_read_answers_the_stored_spans_its_range_holds_at_the_instant_each_begins() {
    let router = build_router();
    let base = base_minute();

    for (index, (phase, (resolution, period))) in PHASES
        .iter()
        .flat_map(|phase| {
            RESOLUTIONS
                .iter()
                .flat_map(move |resolution| PERIODS.iter().map(move |period| (phase, (resolution, period))))
        })
        .enumerate()
    {
        let (phase, resolution, period) = (*phase, *resolution, *period);
        let case = format!(
            "published {phase} s into its minute at StorageResolution {resolution:?}, read at \
             Period {period}"
        );
        let metric = format!("Selected{index}");
        let stamp = base + phase;
        publish(&router, &metric, resolution, stamp).await;

        // What the rule answers with: the datapoint is the aggregate of the span its own
        // resolution stores it in — its own second at high resolution, the whole minute it was
        // published in otherwise — and the read answers it only where its RANGE holds that whole
        // span, at the instant the span begins, in the window of the read's own grid that instant
        // falls in ([`answered_points`], `crate::state::windows_by_unit`).
        let expected = answered_points(
            resolution,
            stamp,
            period,
            stamp - HALF_WINDOW,
            stamp + HALF_WINDOW,
        );

        for (reader, got) in [
            (
                "GetMetricStatistics",
                statistics_points(
                    &router,
                    &metric,
                    period,
                    stamp - HALF_WINDOW,
                    stamp + HALF_WINDOW,
                )
                .await,
            ),
            (
                "GetMetricData",
                metric_data_points(
                    &router,
                    &metric,
                    period,
                    stamp - HALF_WINDOW,
                    stamp + HALF_WINDOW,
                )
                .await,
            ),
        ] {
            assert_eq!(
                got, expected,
                "case {case:?}: expected {reader} to report the one published observation as \
                 {expected:?}, got {got:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_range_closing_before_the_observation_selects_nothing() {
    // The other side of the same rule: a range that closes before an observation was published
    // answers nothing at either storage resolution, because the read selects by the observation's
    // own time stamp and that range holds none. The minute a regular-resolution datapoint is
    // stored in decides which bucket a selected one is reported under (the suite's first test); it
    // does not make a range the datapoint's own time stamp falls outside answer it.
    let router = build_router();
    let base = base_minute();

    // (case, the StorageResolution published) — the span a datapoint is stored as differs per
    // row, and no row's observation is answered: the instant each was published at lies past the
    // end of the range.
    let rows: [(&str, Option<i64>); 3] = [
        ("high resolution", Some(1)),
        ("regular resolution", Some(60)),
        ("an omitted StorageResolution", None),
    ];

    for (index, (case, resolution)) in rows.into_iter().enumerate() {
        for period in PERIODS {
            let case = format!("{case} read at Period {period}");
            let metric = format!("Missed{index}x{period}");
            // Fifty seconds into the minute, read over the first thirty seconds of that same
            // minute: the minute the observation is stored in reaches into the range, and the
            // instant it was published at does not.
            publish(&router, &metric, resolution, base + 50.0).await;
            let expected = answered_points(resolution, base + 50.0, period, base, base + 30.0);
            assert!(
                expected.is_empty(),
                "case {case:?}: this row is the one the rule answers nothing for, got {expected:?}"
            );
            for (reader, got) in [
                (
                    "GetMetricStatistics",
                    statistics_points(&router, &metric, period, base, base + 30.0).await,
                ),
                (
                    "GetMetricData",
                    metric_data_points(&router, &metric, period, base, base + 30.0).await,
                ),
            ] {
                assert_eq!(
                    got, expected,
                    "case {case:?}: expected {reader} to select {expected:?}, got {got:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_range_holding_the_whole_stored_minute_answers_that_minute() {
    // The third side of the same rule: a regular-resolution observation IS answered at a
    // sub-minute period, at the whole minute it is stored in, whenever the read's range holds that
    // whole minute — which is what a client reading a series back over the minute it published
    // into asks for. The first test covers the ranges that hold only part of it, where the same
    // observation is answered by no window at all.
    let router = build_router();
    let base = base_minute();

    for (index, resolution) in RESOLUTIONS.into_iter().enumerate() {
        for period in PERIODS {
            // Published fifty seconds into its minute, read over a range that opens a minute
            // earlier and closes where that minute does: the stored span lies inside it at either
            // resolution, so every row answers at the instant its own resolution stores the
            // observation at.
            let stamp = base + 50.0;
            let metric = format!("Reached{index}x{period}");
            publish(&router, &metric, resolution, stamp).await;
            let case = format!(
                "StorageResolution {resolution:?} read at Period {period} over a range holding \
                 the stored minute"
            );
            let expected = answered_points(resolution, stamp, period, base - MINUTE, base + MINUTE);
            assert!(
                !expected.is_empty(),
                "case {case:?}: this row is one the rule answers a datapoint for"
            );
            for (reader, got) in [
                (
                    "GetMetricStatistics",
                    statistics_points(&router, &metric, period, base - MINUTE, base + MINUTE).await,
                ),
                (
                    "GetMetricData",
                    metric_data_points(&router, &metric, period, base - MINUTE, base + MINUTE)
                        .await,
                ),
            ] {
                assert_eq!(
                    got, expected,
                    "case {case:?}: expected {reader} to answer {expected:?}, got {got:?}"
                );
            }
        }
    }
}

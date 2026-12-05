// SPDX-License-Identifier: CC0-1.0

//! WHICH datapoints a SUB-MINUTE read answers with over a series stored at a coarser granularity,
//! end to end over the wire, over ranges that do and do not hold the span that series is stored in.
//!
//! ONE rule, asserted over a table: **a stored datapoint is the AGGREGATE of the span its own
//! `StorageResolution` stores it in — its own second for a high-resolution observation ("Setting
//! this to 1 specifies this metric as a high-resolution metric, so that CloudWatch stores the
//! metric with sub-minute resolution down to one second") and the whole minute it was published in
//! for a regular-resolution one ("Setting this to 60 specifies this metric as a
//! regular-resolution metric, which CloudWatch stores at 1-minute resolution. … This field is
//! optional, if you do not specify it the default of 60 is used",
//! `smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`) — reported at the
//! instant that span begins, in the window of the read's own grid that instant falls in; and a
//! period FINER than that span, which resolves nothing inside it, answers that aggregate only
//! where the range the request NAMED holds the whole span. The grid those windows are stamped from
//! opens at the requested start rounded down as `GetMetricStatisticsInput$StartTime` documents.**
//!
//! What that makes observable is the difference between the two storage classes a client opted
//! into. A high-resolution series is stored second by second, so the half-minute window around an
//! observation holds the whole second it is stored in and answers it there. A regular-resolution
//! series holds ONE aggregate per whole minute, over every observation of that minute: at a
//! sub-minute period a range holding part of that minute holds neither the aggregate — whose value
//! reaches observations outside the range — nor an instant to report it at, so such a read answers
//! NOTHING of it, while a range reaching both ends of the minute answers that aggregate stamped on
//! the minute, at a one-second period as much as at the minute's own. "For high-resolution metrics
//! that are collected at intervals of less than one minute, the period can be 1, 5, 10, 20, 30,
//! 60, or any multiple of 60." (`GetMetricStatisticsInput$Period`) — no read is refused and no
//! error code is involved; what differs is which datapoints the list holds.
//!
//! The rows differ along what the rule generalises over: the storage resolution published (1, 60
//! and the omitted member), the period the read asks for (every sub-minute period the member
//! lists, plus the minute itself and a multiple of it), and how much of the stored minute the
//! read's range holds (a half-minute window around the observation, a narrower one, a range
//! reaching a minute either side, and the minute itself). Both readers of a series are driven,
//! because one window fold answers for both, and every instant asserted is computed from the time
//! stamps the publish carried, so no row's outcome depends on how fast the host runs.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/SubMinuteWindows";

/// The unit every observation is published with.
const UNIT: &str = "Count";

/// The value every observation carries, so a reported datapoint's `Sum` is that value itself.
const VALUE: f64 = 42.0;

/// The periods a row reads at: every sub-minute period `GetMetricStatisticsInput$Period` lists
/// ("the period can be 1, 5, 10, 20, 30, 60, or any multiple of 60"), the minute itself, and one
/// multiple of it.
const PERIODS: [i64; 7] = [1, 5, 10, 20, 30, 60, 300];

/// The `StorageResolution` values a publish carries: the two the member documents, and the
/// omitted member, which takes the documented default of 60.
const RESOLUTIONS: [(&str, Option<i64>); 3] = [
    ("StorageResolution 1", Some(1)),
    ("StorageResolution 60", Some(60)),
    ("an omitted StorageResolution", None),
];

/// How far into its minute every observation of this suite is published: past the half-window the
/// first rows read over, so the minute it is stored in begins before those ranges do.
const PHASE_SECS: f64 = 47.0;

/// A minute-aligned instant ten minutes in the past: inside every retention tier a sub-minute
/// period can be read out of, and aligned so the phase above is the whole of the observation's
/// offset inside its minute.
fn base_minute() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 10.0 * MINUTE
}

/// The instant the FIRST window of a read at `period` from `requested_start` opens at.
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

/// Publish ONE observation of `metric` at `stamp`, at `resolution` (omitting the member where
/// `resolution` is `None`).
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
        "Unit": UNIT,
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
            assert_eq!(
                point["Unit"].as_str(),
                Some(UNIT),
                "a datapoint reports the unit its observations were published with, got {point}"
            );
            (
                point["Timestamp"].as_f64().unwrap_or_default(),
                point["Sum"].as_f64().unwrap_or_default(),
            )
        })
        .collect();
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
}

/// The same datapoints as `GetMetricData` answers with over the same range, oldest first.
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

/// The datapoints a read at `period` over a range opening at `opens_at` and closing at `closes_at`
/// must answer with, for one observation published at `stamp` at `resolution`.
///
/// The rule itself: the observation is stored as the aggregate of a span — its own second at high
/// resolution, the whole minute it was published in otherwise — reported at the instant that span
/// begins, in the window of the read's own grid ([`grid_start`]) that instant falls in; and a
/// period FINER than the span, which resolves nothing inside it, answers that aggregate only where
/// the range the request named holds the whole span.
fn expected_points(
    resolution: Option<i64>,
    stamp: f64,
    period: i64,
    opens_at: f64,
    closes_at: f64,
) -> Vec<(f64, f64)> {
    let stored_span = if resolution == Some(1) { 1.0 } else { MINUTE };
    let stored_at = (stamp / stored_span).floor() * stored_span;
    let grid = grid_start(opens_at, period);
    #[allow(clippy::cast_precision_loss)]
    let span = period as f64;
    if stamp < grid || stamp >= closes_at {
        return Vec::new();
    }
    if span < stored_span && (stored_at < opens_at || stored_at + stored_span > closes_at) {
        return Vec::new();
    }
    vec![(grid + ((stored_at - grid) / span).floor() * span, VALUE)]
}

#[tokio::test]
async fn a_read_answers_the_stored_spans_its_range_holds() {
    let router = build_router();
    let base = base_minute();
    let stamp = base + PHASE_SECS;

    // The ranges each row reads over, as offsets from the instant the observation was published
    // at: the half-minute window a client reads a just-published datapoint back over (which holds
    // part of that observation's minute but neither that minute's start nor its end), one opening
    // a second before the observation (which holds even less of the minute), one reaching a minute
    // either side (which holds the whole minute), and one that IS the stored minute.
    let ranges: [(&str, f64, f64); 4] = [
        (
            "a half-minute window around the publish instant",
            -30.0,
            30.0,
        ),
        ("a window opening one second before it", -1.0, 30.0),
        ("a window reaching a minute either side", -90.0, 90.0),
        (
            "a window that is exactly the stored minute",
            -PHASE_SECS,
            MINUTE - PHASE_SECS,
        ),
    ];

    for (index, (resolution_case, resolution)) in RESOLUTIONS.into_iter().enumerate() {
        for period in PERIODS {
            // One series per row, so each row asserts what its own publish did.
            let metric = format!("Window{index}x{period}");
            publish(&router, &metric, resolution, stamp).await;
            for (range_case, from, to) in ranges {
                let (start, end) = (stamp + from, stamp + to);
                let case = format!(
                    "{resolution_case} published {PHASE_SECS}s into its minute, read at Period \
                     {period} over {range_case} ([{start}, {end}))"
                );
                let expected = expected_points(resolution, stamp, period, start, end);
                for (reader, got) in both_readers(&router, &metric, period, start, end).await {
                    assert_eq!(
                        got, expected,
                        "case {case:?}: expected {reader} to answer {expected:?} — the stored \
                         span this range holds, at the instant it begins — got {got:?}"
                    );
                }
            }
        }
    }
}

/// One row of the twin test: how the read is made, and what it must answer with.
struct TwinCase {
    /// What the row varies, named in its assertions.
    case: &'static str,
    /// The metric the read names.
    metric: &'static str,
    /// The `Period` the read asks for.
    period: i64,
    /// The range the read covers, as offsets from the publish instant.
    range: (f64, f64),
    /// The `(Timestamp, Sum)` datapoints the read must answer with.
    expected: Vec<(f64, f64)>,
}

#[tokio::test]
async fn a_sub_minute_read_tells_the_two_storage_classes_apart() {
    // The recorded instance as one case: TWO observations published at ONE instant and one value,
    // one at high resolution and one at the default, read back over the half-minute window around
    // that instant at a one-second period and over a wider window at the minute.
    let router = build_router();
    let base = base_minute();
    let stamp = base + PHASE_SECS;
    publish(&router, "HighResMetric", Some(1), stamp).await;
    publish(&router, "StdResMetric", None, stamp).await;

    let cases = [
        TwinCase {
            case: "the high-resolution twin read at a one-second period",
            metric: "HighResMetric",
            period: 1,
            range: (-30.0, 30.0),
            expected: vec![(stamp, VALUE)],
        },
        TwinCase {
            case: "the regular-resolution twin read at a one-second period over a window holding \
                   only part of its stored minute",
            metric: "StdResMetric",
            period: 1,
            range: (-30.0, 30.0),
            expected: Vec::new(),
        },
        TwinCase {
            case: "the regular-resolution twin read at the minute it is stored at",
            metric: "StdResMetric",
            period: 60,
            range: (-90.0, 90.0),
            expected: vec![(base, VALUE)],
        },
        TwinCase {
            case: "the regular-resolution twin read at a one-second period over a window holding \
                   its stored minute",
            metric: "StdResMetric",
            period: 1,
            range: (-PHASE_SECS - 10.0, 30.0),
            expected: vec![(base, VALUE)],
        },
    ];

    for row in cases {
        let TwinCase {
            case,
            metric,
            period,
            range: (from, to),
            expected,
        } = row;
        let (start, end) = (stamp + from, stamp + to);
        for (reader, got) in both_readers(&router, metric, period, start, end).await {
            assert_eq!(
                got, expected,
                "case {case:?}: expected {reader} over [{start}, {end}) to answer {expected:?}, \
                 got {got:?}"
            );
        }
    }
}

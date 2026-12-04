// SPDX-License-Identifier: CC0-1.0

//! What a publish OUTSIDE the documented ingest window is refused with, and that the control
//! datum the same batch accepted is then readable at every `Period` a read may ask for.
//!
//! Two rules, each asserted over a table rather than over one case:
//!
//! 1. **A time stamp outside the ingest window is refused naming the REQUEST MEMBER PATH it
//!    arrived on and the BOUND it broke**: "You can specify time stamps that are as much as two
//!    weeks before the current date, and as much as 2 hours after the current day and time."
//!    (`PutMetricData`) — the fixed sentence of the bound, with the one-based position of the
//!    offending datum inside the list it rode in on, so a client can locate the batch element to
//!    fix rather than the instant one run carried.
//! 2. **The `Period` a read asks for decides which WINDOW a stored datapoint is reported in,
//!    never whether it is reported at all**: a datapoint is folded into the `Period`-wide window
//!    of the read's grid its own stored instant falls in, which is the whole minute it was
//!    published in for the regular resolution `MetricDatum$StorageResolution` defaults to —
//!    "Setting this to 60 specifies this metric as a regular-resolution metric, which CloudWatch
//!    stores at 1-minute resolution. ... This field is optional, if you do not specify it the
//!    default of 60 is used."
//!    (`smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`). So the datum
//!    a refused batch's sibling accepted reads back at a SUB-MINUTE period too, answering with
//!    the whole-minute aggregate it is stored as rather than with nothing.
//!
//! The expected windows of every row are computed from rule 2 alone: the stored instant is
//! folded into the window of the read's grid it falls in ([`expected_windows`]), which is laid
//! from the instant the requested start rounds onto ("CloudWatch rounds the specified time
//! stamp", `GetMetricStatisticsInput$StartTime`). Both readers of a series are driven, because
//! one window fold answers for both. Where each datapoint of the two storage CLASSES lands is
//! tabled by its own suites (`sub_minute_metric_reads`, `metric_data_mixed_resolution_folds`).
//!
//! The rows differ along what the rules generalise over: which documented bound of the ingest
//! window the time stamp broke and which batch position carried it, and the `Period` the
//! read-back asks for (every sub-minute value `GetMetricStatisticsInput$Period` enumerates, the
//! minute itself, and two multiples of it, one of which the read's own range is shorter than a
//! whole number of).
//!
//! Every instant asserted is computed from the time stamps the publish carried, so no row's
//! outcome depends on how fast the host runs.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, call, error_code, error_message, now_secs, ok};

/// One minute, in the epoch seconds a published time stamp carries.
const MINUTE: f64 = 60.0;

/// One hour, in the same unit.
const HOUR: f64 = 60.0 * MINUTE;

/// One day, in the same unit.
const DAY: f64 = 24.0 * HOUR;

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/AcceptedPublishReads";

/// The unit every observation is published with.
const UNIT: &str = "Count";

/// Every `Period` a row reads at: the five sub-minute granularities ("the period can be 1, 5,
/// 10, 20, 30, 60, or any multiple of 60", `GetMetricStatisticsInput$Period`), the minute a
/// regular-resolution series is stored at, and two multiples of it — 120, which the read's range
/// is shorter than a whole number of, and 300, the next granularity CloudWatch names.
const PERIODS: [i64; 8] = [1, 5, 10, 20, 30, 60, 120, 300];

/// How far back the data of a read is stamped: well inside the three-hour tier a sub-minute
/// period is served from ("Data points with a period of less than 60 seconds are available for
/// 3 hours.", `GetMetricStatistics`), and inside the two weeks a publish accepts.
const MINUTES_BACK: f64 = 10.0;

/// Where in its minute an observation is published: a second the minute's own start is not, so a
/// row that reported the datum at its publish instant rather than at the minute it is stored in
/// would fail.
const PUBLISH_SECOND: f64 = 2.0;

/// The value every observation carries, distinct from the sample count a window stands for so a
/// row's `Sum` cannot be read off its `SampleCount`.
const OBSERVED_VALUE: f64 = 1.5;

/// One window of a read's answer, as every assertion here compares them: the instant it is
/// stamped with, mapped to what it stood for.
type Windows = BTreeMap<i64, (f64, f64)>;

/// The start of the minute `MINUTES_BACK` minutes before the one this run is in.
fn published_minute() -> f64 {
    (now_secs() / MINUTE).floor() * MINUTE - MINUTES_BACK * MINUTE
}

/// Publish one datum of `metric` stamped `at`, at `resolution` seconds of storage resolution —
/// omitting the member where `resolution` is `None`, which "if you do not specify it the default
/// of 60 is used".
async fn publish(
    router: &MultiServiceRouter,
    metric: &str,
    at: f64,
    value: f64,
    resolution: Option<i64>,
) {
    let mut datum = json!({
        "MetricName": metric,
        "Value": value,
        "Unit": UNIT,
        "Timestamp": at,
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

/// The windows the rule says a read of `period`-wide windows from `grid` answers with, over
/// observations each stored at its own instant: every observation folded into the window of the
/// grid its stored instant falls in, keyed by that window's own start.
///
/// `stored` carries one entry per observation: the instant its storage resolution aggregates it
/// at, and the value it published. The fold is the rule itself, so a row's expectation is
/// computed rather than recorded.
fn expected_windows(grid: f64, period: f64, stored: &[(f64, f64)]) -> Windows {
    let mut windows: Windows = BTreeMap::new();
    for (at, value) in stored {
        let start = grid + ((at - grid) / period).floor() * period;
        #[allow(clippy::cast_possible_truncation)]
        let key = start as i64;
        let window = windows.entry(key).or_insert((0.0, 0.0));
        window.0 += 1.0;
        window.1 += value;
    }
    windows
}

/// The windows `GetMetricStatistics` answers with over `[start, end)` at `period`: each
/// datapoint's instant mapped to its `SampleCount` and `Sum`, asserted to carry the unit its
/// observations were published with.
async fn statistics_windows(
    router: &MultiServiceRouter,
    case: &str,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Windows {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "StartTime": start,
            "EndTime": end,
            "Period": period,
            "Statistics": ["SampleCount", "Sum"],
        }),
    )
    .await;
    let points = body["Datapoints"].as_array().cloned().unwrap_or_default();
    let mut windows: Windows = BTreeMap::new();
    for point in &points {
        assert_eq!(
            point["Unit"].as_str(),
            Some(UNIT),
            "case {case:?}: a datapoint reports the unit its observations were published with, \
             got {point}"
        );
        #[allow(clippy::cast_possible_truncation)]
        let at = point["Timestamp"].as_f64().unwrap_or_default() as i64;
        windows.insert(
            at,
            (
                point["SampleCount"].as_f64().unwrap_or_default(),
                point["Sum"].as_f64().unwrap_or_default(),
            ),
        );
    }
    assert_eq!(
        windows.len(),
        points.len(),
        "case {case:?}: GetMetricStatistics answers one datapoint per window, got {points:?}"
    );
    windows
}

/// The same windows as `GetMetricData` answers with, folded out of a `SampleCount` and a `Sum`
/// query over one series.
async fn metric_data_windows(
    router: &MultiServiceRouter,
    case: &str,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> Windows {
    let query = |id: &str, stat: &str| {
        json!({
            "Id": id,
            "MetricStat": {
                "Metric": {"Namespace": NAMESPACE, "MetricName": metric},
                "Period": period,
                "Stat": stat,
            },
            "ReturnData": true,
        })
    };
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [query("counts", "SampleCount"), query("sums", "Sum")],
            "StartTime": start,
            "EndTime": end,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let series = |id: &str| -> Vec<(i64, f64)> {
        let result = body["MetricDataResults"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|result| result["Id"].as_str() == Some(id))
            .unwrap_or(Value::Null);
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
            "case {case:?}: a result's Timestamps and Values stay in step, got {result}"
        );
        if !stamps.is_empty() {
            assert_eq!(
                result["StatusCode"].as_str(),
                Some("Complete"),
                "case {case:?}: a result answered over the whole range is Complete, got {result}"
            );
        }
        #[allow(clippy::cast_possible_truncation)]
        let folded = stamps
            .into_iter()
            .map(|at| at as i64)
            .zip(values)
            .collect();
        folded
    };
    let counts = series("counts");
    let sums = series("sums");
    assert_eq!(
        counts.iter().map(|(at, _)| *at).collect::<Vec<i64>>(),
        sums.iter().map(|(at, _)| *at).collect::<Vec<i64>>(),
        "case {case:?}: two statistics of one series are answered over the same windows"
    );
    counts
        .into_iter()
        .zip(sums)
        .map(|((at, count), (_, sum))| (at, (count, sum)))
        .collect()
}

/// Both readers' answers for one case, so every row asserts the shared window fold through each
/// of them.
async fn both_readers(
    router: &MultiServiceRouter,
    case: &str,
    metric: &str,
    period: i64,
    start: f64,
    end: f64,
) -> [(&'static str, Windows); 2] {
    [
        (
            "GetMetricStatistics",
            statistics_windows(router, case, metric, period, start, end).await,
        ),
        (
            "GetMetricData",
            metric_data_windows(router, case, metric, period, start, end).await,
        ),
    ]
}

/// The instant the windows of a read over `[start, …)` at `period` are stamped from: the
/// requested start, which every row puts on a whole minute — "Start time less than 15 days ago -
/// Round down to the nearest whole minute […] If you set Period to 5, 10, 20, or 30, the start
/// time of your request is rounded down to the nearest time that corresponds to even 5-, 10-,
/// 20-, or 30-second divisions of a minute." (`GetMetricStatisticsInput$StartTime`) — so a whole
/// minute rounds onto itself at every period under test and the grid IS that instant.
fn grid_of(start: f64) -> f64 {
    assert_eq!(
        start.rem_euclid(MINUTE),
        0.0,
        "every row reads from a whole minute, which rounds onto itself at every period"
    );
    start
}

#[tokio::test]
async fn a_publish_outside_the_ingest_window_is_refused_and_its_control_still_reads_back() {
    // (case, how far the refused time stamp is from now, which bound it broke)
    //
    // The rows walk both published bounds of the window — "You can specify time stamps that are
    // as much as two weeks before the current date, and as much as 2 hours after the current day
    // and time." (`PutMetricData`) — just outside each of them and far outside the past one.
    let rows: &[(&str, f64, &str)] = &[
        (
            "a minute past the two-week bound",
            -14.0 * DAY - MINUTE,
            "must specify a time within the past two weeks.",
        ),
        (
            "a month before now",
            -30.0 * DAY,
            "must specify a time within the past two weeks.",
        ),
        (
            "a minute past the two-hour bound",
            2.0 * HOUR + MINUTE,
            "must specify a time no more than two hours in the future.",
        ),
    ];

    for (case, offset, bound) in rows {
        let router = build_router();
        let minute = published_minute();
        // The offending datum rides at each batch position in turn, because the refusal names
        // the member path it arrived on — the one-based position inside `MetricData`.
        for position in 1..=3usize {
            let data: Vec<Value> = (1..=3usize)
                .map(|index| {
                    let at = if index == position {
                        now_secs() + offset
                    } else {
                        minute + PUBLISH_SECOND
                    };
                    json!({
                        "MetricName": format!("Batched{index}"),
                        "Value": OBSERVED_VALUE,
                        "Unit": UNIT,
                        "Timestamp": at,
                    })
                })
                .collect();
            let (status, body) = call(
                &router,
                "PutMetricData",
                &json!({"Namespace": NAMESPACE, "MetricData": data}),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?} at MetricData position {position}: expected the publish to be \
                 refused, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidParameterValueException",
                "case {case:?} at MetricData position {position}: expected the \
                 invalid-parameter-value refusal, got {body}"
            );
            let expected = format!("The parameter MetricData.member.{position}.Timestamp {bound}");
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?} at MetricData position {position}: expected the message \
                 {expected:?}, got {:?}",
                error_message(&body)
            );
        }

        // The refusal is about the time stamp, not about the series: a control datum inside the
        // window, published at the regular resolution the member defaults to, is stored and
        // READABLE at every period a read may ask for — including the sub-minute ones, where it
        // answers with the whole-minute aggregate it is stored as.
        let (start, end) = (minute - MINUTE, minute + 2.0 * MINUTE);
        let grid = grid_of(start);
        publish(
            &router,
            "Control",
            minute + PUBLISH_SECOND,
            OBSERVED_VALUE,
            None,
        )
        .await;
        for period in PERIODS {
            let read_case = format!(
                "the accepted control of {case:?} read at Period {period} over [{start}, {end})"
            );
            #[allow(clippy::cast_precision_loss)]
            let expected = expected_windows(grid, period as f64, &[(minute, OBSERVED_VALUE)]);
            for (reader, got) in
                both_readers(&router, &read_case, "Control", period, start, end).await
            {
                assert_eq!(
                    got, expected,
                    "case {read_case:?}: {reader} must answer with the stored minute's \
                     aggregate, expected {expected:?}, got {got:?}"
                );
            }
        }
    }
}

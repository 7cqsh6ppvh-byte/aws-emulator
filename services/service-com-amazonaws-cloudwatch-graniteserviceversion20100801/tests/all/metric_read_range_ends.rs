// SPDX-License-Identifier: CC0-1.0

//! The two ENDS of the range a metric read answers: WHICH observations of a series a requested
//! range holds.
//!
//! THE RULE: a read answers the observations whose OWN TIME STAMP falls inside the range it
//! answers — "The value specified is inclusive; results include data points with the
//! specified time stamp" (`GetMetricStatisticsInput$StartTime`) against "The value specified is
//! exclusive; results include data points up to the specified time stamp" (`$EndTime`) — and that
//! range OPENS at the instant the requested start rounds DOWN onto, "Start time less than 15 days
//! ago - Round down to the nearest whole minute" (`$StartTime`), because the windows the read
//! answers run in whole periods from there. So a range opened part way into a minute reaches back
//! to that whole minute and answers the observation of it too, while the end it named is the one
//! it closes at.
//!
//! What a client gets from it: a window of N publication cadences opened ON a rounding boundary
//! holds exactly N of a series' observations, so two series published at different cadences can be
//! told apart by counting the observations one identical window holds; a window opened part way
//! into a minute holds the observation of the minute it rounds back onto as well, which is the
//! same answer as the window that starts on that minute gives.
//!
//! The rows span what the rule generalises over: the cadence the series is published at (one minute
//! and five minutes), the phase the requested window opens at inside the minute its start rounds
//! onto (the boundary itself, its first second, a few seconds in, the middle and its last second),
//! and how many cadence periods the window spans (one and five). The two ends are read where they
//! bite: a window opening exactly on an observation holds it, and one closing exactly on an
//! observation does not.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, now_secs, ok};

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/RangeEnds";

/// One minute, in seconds.
const MINUTE: f64 = 60.0;

/// Five minutes, in seconds.
const FIVE_MINUTES: f64 = 300.0;

/// The cadences a row publishes its series at, in seconds: the narrowest regular cadence a read
/// may ask for a period of, and the five-minute one.
const CADENCES: &[f64] = &[MINUTE, FIVE_MINUTES];

/// How far past a cadence boundary a row opens its window, in seconds: the boundary itself, its
/// first second, a few seconds in (the phase a client polling a live series opens its window at),
/// the middle of a minute and its last second.
const PHASES: &[f64] = &[0.0, 1.0, 6.0, 37.0, 59.0];

/// How many cadence periods of the series each row publishes: enough that every window below lies
/// inside the published span with periods to spare on either side.
const PERIODS_PUBLISHED: i64 = 12;

/// The value every observation carries. What each case asserts is WHICH observations a range
/// holds, so one value serves every row.
const VALUE: f64 = 7.0;

/// The period every read of this suite asks for: one minute, which every published stamp below is
/// a multiple of, so each observation is reported at its own instant and the stamps a read answers
/// are the observations it selected.
const READ_PERIOD: f64 = MINUTE;

/// The five-minute clock boundary every row publishes from: far enough back that every window
/// below has closed, and recent enough to sit in the "Start time less than 15 days ago" band whose
/// start times round onto the whole minute, and inside the window a publish may stamp into ("You
/// can specify time stamps that are as much as two weeks before the current date",
/// `PutMetricData`).
fn anchor() -> f64 {
    ((now_secs() - 90.0 * MINUTE) / FIVE_MINUTES).floor() * FIVE_MINUTES
}

/// Publish one observation per `cadence` seconds from [`anchor`], each stamped exactly on its own
/// cadence boundary — the grid a service's own publisher samples on.
async fn publish_series(router: &MultiServiceRouter, metric: &str, cadence: f64) {
    let data: Vec<serde_json::Value> = (0..PERIODS_PUBLISHED)
        .map(|period| {
            #[allow(clippy::cast_precision_loss)]
            let at = anchor() + period as f64 * cadence;
            json!({
                "MetricName": metric,
                "Dimensions": [{"Name": "Service", "Value": "api"}],
                "Value": VALUE,
                "Unit": "Percent",
                "Timestamp": at,
            })
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// The `Timestamp` of every datapoint `GetMetricStatistics` answers for `metric` over
/// `[start, end)` at [`READ_PERIOD`], oldest first.
async fn stamps(router: &MultiServiceRouter, metric: &str, start: f64, end: f64) -> Vec<f64> {
    let body = ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{"Name": "Service", "Value": "api"}],
            "StartTime": start,
            "EndTime": end,
            "Period": READ_PERIOD,
            "Statistics": ["SampleCount"],
        }),
    )
    .await;
    let mut points: Vec<f64> = body["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| point["Timestamp"].as_f64().unwrap_or_default())
        .collect();
    points.sort_by(f64::total_cmp);
    points
}

/// The instant a requested `start` of this suite opens its range at: the whole minute it rounds
/// down onto. Every row's start is less than 15 days old and names a period of a whole minute or
/// more, which is the band and the period the minute rounding covers.
fn rounded(start: f64) -> f64 {
    (start / MINUTE).floor() * MINUTE
}

/// The observations of a series published every `cadence` seconds from [`anchor`] that the range
/// `[start, end)` holds, by the rule's own two ends: the cadence boundaries at or after `start` and
/// strictly before `end`. `start` is the instant the range OPENS at, which is where the requested
/// one rounds onto ([`rounded`]).
fn held_by(cadence: f64, start: f64, end: f64) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    (0..PERIODS_PUBLISHED)
        .map(|period| anchor() + period as f64 * cadence)
        .filter(|at| *at >= start && *at < end)
        .collect()
}

/// How many observations a window of `periods` cadences holds when it opens `phase` seconds past a
/// cadence boundary: that many, and one more when the phase puts the window's own start inside a
/// minute it rounds back onto — the observation of that minute is answered too.
fn held_count(periods: usize, phase: f64) -> usize {
    if phase == 0.0 {
        periods
    } else {
        periods + 1
    }
}

/// Rule: a window as long as the series' publication cadence holds exactly ONE observation of it
/// when it opens on a cadence boundary, and the one of the minute it rounds back onto as well when
/// it opens part way into a minute.
#[tokio::test]
async fn a_window_as_long_as_the_cadence_holds_the_observations_from_the_minute_it_rounds_onto() {
    let router = build_router();
    for (index, cadence) in CADENCES.iter().enumerate() {
        let metric = format!("OnePeriod{index}");
        publish_series(&router, &metric, *cadence).await;
        for phase in PHASES {
            let case =
                format!("a {cadence}-second series read over one period opened {phase} s in");
            // A window of one cadence period, opened `phase` seconds past a cadence boundary
            // well inside the published span.
            let start = anchor() + 4.0 * cadence + phase;
            let end = start + cadence;
            let expected = held_by(*cadence, rounded(start), end);
            assert_eq!(
                expected.len(),
                held_count(1, *phase),
                "case {case:?}: one cadence period of a series published every {cadence} s holds \
                 one observation, and one more when the start rounds back into the minute behind \
                 it, so the table expects {}, got {expected:?}",
                held_count(1, *phase)
            );
            let got = stamps(&router, &metric, start, end).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected the observations of [{}, {end}) as {expected:?}, got \
                 {got:?}",
                rounded(start)
            );
        }
    }
}

/// Rule, over a window of several cadence periods: it holds one observation per period of the
/// cadence, plus the one of the minute its start rounds back onto — so a client counting the
/// datapoints of a window opened on a boundary reads the cadence the series is published at.
#[tokio::test]
async fn a_window_of_five_cadence_periods_holds_five_observations_from_the_minute_it_rounds_onto() {
    let router = build_router();
    for (index, cadence) in CADENCES.iter().enumerate() {
        let metric = format!("FivePeriods{index}");
        publish_series(&router, &metric, *cadence).await;
        for phase in PHASES {
            let case =
                format!("a {cadence}-second series read over five periods opened {phase} s in");
            let start = anchor() + cadence + phase;
            let end = start + 5.0 * cadence;
            let expected = held_by(*cadence, rounded(start), end);
            assert_eq!(
                expected.len(),
                held_count(5, *phase),
                "case {case:?}: five cadence periods of a series published every {cadence} s hold \
                 five observations, and one more when the start rounds back into the minute behind \
                 it, so the table expects {}, got {expected:?}",
                held_count(5, *phase)
            );
            let got = stamps(&router, &metric, start, end).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected the observations of [{}, {end}) as {expected:?}, got \
                 {got:?}",
                rounded(start)
            );
        }
    }
}

/// Rule, read at the two ends themselves: the requested start is INCLUSIVE, so a window opening
/// exactly on an observation answers it, and the requested end is EXCLUSIVE, so a window closing
/// exactly on the next one does not — while a window moved one second past that first observation
/// rounds back onto it, so it answers that observation AND reaches the next.
#[tokio::test]
async fn the_requested_start_is_inclusive_and_the_requested_end_exclusive() {
    let router = build_router();
    for (index, cadence) in CADENCES.iter().enumerate() {
        let metric = format!("Ends{index}");
        publish_series(&router, &metric, *cadence).await;
        // A cadence boundary well inside the published span, and the next observation after it.
        let at = anchor() + 4.0 * cadence;
        let next = at + cadence;

        let case = format!("a {cadence}-second series read over [{at}, {next})");
        let got = stamps(&router, &metric, at, next).await;
        assert_eq!(
            got,
            vec![at],
            "case {case:?}: the start is inclusive and the end exclusive, so the observation at \
             {at} is answered and the one at {next} is not, got {got:?}"
        );

        let case = format!("the same series read over [{}, {})", at + 1.0, next + 1.0);
        let got = stamps(&router, &metric, at + 1.0, next + 1.0).await;
        assert_eq!(
            got,
            vec![at, next],
            "case {case:?}: a range opening one second past the observation at {at} rounds back \
             onto it, so it answers that one and reaches the one at {next}, got {got:?}"
        );
    }
}

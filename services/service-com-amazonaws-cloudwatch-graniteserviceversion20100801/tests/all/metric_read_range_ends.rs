// SPDX-License-Identifier: CC0-1.0

//! The two ENDS of the range a metric read answers: WHICH observations of a series a requested
//! range holds.
//!
//! THE RULE: a read answers the observations whose OWN TIME STAMP falls inside the range the
//! request named — "The value specified is inclusive; results include data points with the
//! specified time stamp" (`GetMetricStatisticsInput$StartTime`) against "The value specified is
//! exclusive; results include data points up to the specified time stamp" (`$EndTime`). The
//! documented rounding of the start time — "Start time less than 15 days ago - Round down to the
//! nearest whole minute" (`$StartTime`) — decides the GRID those observations are reported on and
//! nothing about which of them the read answers, so a range that opens part way into a minute
//! holds no observation of the minute behind it.
//!
//! What a client gets from it: a window as long as a series' publication cadence holds exactly ONE
//! of that series' observations, wherever the client opened the window — so two series published at
//! different cadences can be told apart by counting the observations one identical window holds,
//! and a window of N cadence periods never holds N + 1 of them.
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

/// The observations of a series published every `cadence` seconds from [`anchor`] that the range
/// `[start, end)` holds, by the rule's own two ends: the cadence boundaries at or after `start` and
/// strictly before `end`.
fn held_by(cadence: f64, start: f64, end: f64) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    (0..PERIODS_PUBLISHED)
        .map(|period| anchor() + period as f64 * cadence)
        .filter(|at| *at >= start && *at < end)
        .collect()
}

/// Rule: a window as long as the series' publication cadence holds exactly ONE observation of it,
/// whatever phase of a minute that window opens at — the observation of the cadence period the
/// window reaches, and not also the one behind its own start that the start-time rounding stamps a
/// window on.
#[tokio::test]
async fn a_window_as_long_as_the_cadence_holds_one_observation_whatever_phase_it_opens_at() {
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
            let expected = held_by(*cadence, start, end);
            assert_eq!(
                expected.len(),
                1,
                "case {case:?}: one cadence period of a series published every {cadence} s holds \
                 one observation, so the table expects one, got {expected:?}"
            );
            let got = stamps(&router, &metric, start, end).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected the observations of [{start}, {end}) as {expected:?}, \
                 got {got:?}"
            );
        }
    }
}

/// Rule, over a window of several cadence periods: it holds one observation per period of the
/// cadence and no more, wherever it opened — so a client counting the datapoints of one identical
/// window reads the cadence the series is published at.
#[tokio::test]
async fn a_window_of_five_cadence_periods_holds_five_observations_whatever_phase_it_opens_at() {
    let router = build_router();
    for (index, cadence) in CADENCES.iter().enumerate() {
        let metric = format!("FivePeriods{index}");
        publish_series(&router, &metric, *cadence).await;
        for phase in PHASES {
            let case =
                format!("a {cadence}-second series read over five periods opened {phase} s in");
            let start = anchor() + cadence + phase;
            let end = start + 5.0 * cadence;
            let expected = held_by(*cadence, start, end);
            assert_eq!(
                expected.len(),
                5,
                "case {case:?}: five cadence periods of a series published every {cadence} s hold \
                 five observations, so the table expects five, got {expected:?}"
            );
            let got = stamps(&router, &metric, start, end).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected the observations of [{start}, {end}) as {expected:?}, \
                 got {got:?}"
            );
        }
    }
}

/// Rule, read at the two ends themselves: the requested start is INCLUSIVE, so a window opening
/// exactly on an observation answers it, and the requested end is EXCLUSIVE, so a window closing
/// exactly on the next one does not — while a window moved one second past that first observation
/// leaves it behind and reaches the next instead.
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
            vec![next],
            "case {case:?}: a range opening one second past the observation at {at} leaves it \
             behind and reaches the one at {next}, got {got:?}"
        );
    }
}

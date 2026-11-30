// SPDX-License-Identifier: CC0-1.0

//! The cadence comparison a client actually makes: two twins read over ONE 300-second window that
//! opens part way into a minute, as a client polling a live series opens its window.
//!
//! THE RULE: a running instance publishes each guest measurement into `AWS/EC2` at the period its
//! monitoring state selects — one minute while detailed monitoring is in force ("Detailed
//! monitoring | You can get metrics in 1-minute periods") and five minutes while it is off ("All
//! other metrics are available in 5-minute periods"; Amazon EC2 User Guide, instance monitoring) —
//! and a read of a window 300 seconds long answers the observations stamped inside the range it
//! answers: from the instant its start rounds DOWN onto, "Start time less than 15 days ago - Round
//! down to the nearest whole minute", up to the end it named, "The value specified is exclusive"
//! (`GetMetricStatisticsInput$StartTime`/`$EndTime`). So one 300-second window opened ON a minute
//! holds FIVE readings of a 1-minute series and exactly ONE of a 5-minute series, and one opened
//! part way into a minute reaches back to that whole minute and so holds one more of each: the two
//! cadences are what tells a detailed instance from a basic twin, and no phase of the window the
//! client happens to ask about can hide that difference.
//!
//! The sibling `monitoring_cadence_switch` suite reads windows that open exactly on a five-minute
//! boundary; this one opens the same window at every phase of a minute, which is where the
//! documented rounding of a start time shows — the window the client asked about is answered from
//! the minute behind it, the same answer the client that asked from that minute gets.
//!
//! The rows span what the rule generalises over: the phase the window opens at (the boundary
//! itself, its first second, a few seconds in, the middle of a minute and its last second), the
//! metric and unit read (the CPU series the comparison is made on and one more guest measurement),
//! and both columns of the comparison (the instance `MonitorInstances` named and the twin it did
//! not). The harness is the publication suite's: Amazon CloudWatch mounted beside Amazon EC2 on one
//! engine, with the span driven by advancing the sampler's own clock rather than by waiting for
//! those periods to pass.

use smithy_server_runtime::MultiServiceRouter;

use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, p, poll_until_reported, sample_minutes, span_base,
    Datapoint, FIVE_MINUTES, MINUTE,
};

/// Which of the publication suite's phases this suite lays its span over: one far enough ahead of
/// the wall clock that the service's own sampler, which publishes the periods the WALL clock has
/// closed, cannot reach the span while a case is running.
const SPAN_PHASE: i64 = 1;

/// How many minutes of the span are sampled: wide enough that every window below is closed and
/// that the period AFTER it has closed too, since a reading measures a period that is over and so
/// is only due once the clock has passed that period's end.
const SPAN_MINUTES: i64 = 25;

/// Which minute of the span the compared window opens in: a multiple of five, so the window is a
/// whole period of both cadences before a phase is added to it.
const WINDOW_MINUTE: i64 = 10;

/// How far past that boundary each case opens the window, in seconds: the boundary itself, its
/// first second, a few seconds in (the phase a client that polls until a reading appears and then
/// opens a window lands on), the middle of a minute and its last second.
const PHASES: [i64; 5] = [0, 1, 6, 37, 59];

/// How many readings one 300-second window opened ON a minute holds of a series published every
/// minute.
const DETAILED_READINGS: usize = 5;

/// How many it holds of one published every five minutes.
const BASIC_READINGS: usize = 1;

/// The guest measurements this suite compares, with the unit each is measured in.
///
/// Both are metrics whose period the monitoring state selects, from the metrics Amazon EC2
/// documents for one INSTANCE (Amazon EC2 User Guide, "Instance metrics"); they are documented
/// metrics rather than Smithy shapes, so there is no model member to read them from.
const COMPARED: [(&str, &str); 2] = [("CPUUtilization", "Percent"), ("NetworkIn", "Bytes")];

/// The readings `instance_id` answers for `metric` over the 300-second window `[from, from + 300)`.
async fn window_readings(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    metric: &str,
    from: i64,
) -> Vec<Datapoint> {
    datapoints(router, case, instance_id, metric, from, from + FIVE_MINUTES).await
}

/// The stamps a series published every `cadence` seconds carries inside the range a 300-second
/// window opened at `from` answers: the cadence boundaries at or after the instant that start
/// rounds onto ([`rounded`]) and strictly before the window's own end, which is the rule's own two
/// ends.
fn stamps_inside(cadence: i64, from: i64) -> Vec<i64> {
    let opens = rounded(from);
    let first = opens.div_euclid(cadence) * cadence;
    (0..)
        .map(|step| first + step * cadence)
        .take_while(|at| *at < from + FIVE_MINUTES)
        .filter(|at| *at >= opens)
        .collect()
}

/// The instant a read opened at `from` answers from: the whole minute it rounds down onto, every
/// window here being read at a one-minute period and inside the "less than 15 days ago" band.
fn rounded(from: i64) -> i64 {
    from.div_euclid(MINUTE) * MINUTE
}

/// How many readings a window opened `phase` seconds past a minute holds of a series that gives
/// `on_the_minute` of them to a window opened on one: one more, the reading of the minute the start
/// rounds back onto being answered too.
fn readings_at(on_the_minute: usize, phase: i64) -> usize {
    on_the_minute + usize::from(phase > 0)
}

/// Rule: over ONE 300-second window, opened at any phase of a minute, the instance
/// `MonitorInstances` named answers the readings of its 1-minute periods and the twin it did not
/// name answers the reading of its 5-minute period — each from the minute the window's start rounds
/// onto, so a window opened part way into a minute answers one more of each.
#[tokio::test]
async fn one_window_at_any_phase_holds_the_readings_from_the_minute_its_start_rounds_onto() {
    let case = "twins from one launch, one of them monitored";
    let (router, engine) = emulator();
    let ids = launch(&router, case, 2).await;
    let (twin, named) = (ids[0].clone(), ids[1].clone());
    // `Monitoring` was omitted from the launch, so both twins are running under basic monitoring.
    poll_until_reported(&router, case, &twin, "running", "disabled").await;
    poll_until_reported(&router, case, &named, "running", "disabled").await;
    ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", named.clone())],
    )
    .await;
    poll_until_reported(&router, case, &named, "running", "enabled").await;
    poll_until_reported(&router, case, &twin, "running", "disabled").await;

    // One span of periods, sampled minute by minute: the named instance publishes into every
    // minute of it and the twin into every five.
    let base = span_base(SPAN_PHASE);
    sample_minutes(&engine, base, 0..SPAN_MINUTES);

    for phase in PHASES {
        let from = base + WINDOW_MINUTE * MINUTE + phase;
        for (metric, unit) in COMPARED {
            for (instance_id, cadence, on_the_minute) in [
                (&named, MINUTE, DETAILED_READINGS),
                (&twin, FIVE_MINUTES, BASIC_READINGS),
            ] {
                let case = format!(
                    "{metric} of {instance_id} at a {cadence}-second cadence, over the \
                     {FIVE_MINUTES}-second window opened {phase} s past the boundary"
                );
                let readings = window_readings(&router, &case, instance_id, metric, from).await;
                let stamps: Vec<i64> = readings.iter().map(|reading| reading.at).collect();
                let expected = stamps_inside(cadence, from);
                let expected_count = readings_at(on_the_minute, phase);
                assert_eq!(
                    expected.len(),
                    expected_count,
                    "case {case:?}: one {FIVE_MINUTES}-second window answered from the minute its \
                     start rounds onto holds {expected_count} readings of a {cadence}-second \
                     series, so the table expects that many, got {expected:?}"
                );
                assert_eq!(
                    stamps, expected,
                    "case {case:?}: expected the readings of [{}, {}) stamped {expected:?}, got \
                     {readings:?}",
                    rounded(from),
                    from + FIVE_MINUTES
                );
                for reading in &readings {
                    assert_eq!(
                        reading.unit, unit,
                        "case {case:?}: expected the unit {unit:?}, got {reading:?}"
                    );
                }
            }
        }
    }
}

/// Rule, read as the comparison itself: whatever phase the window opens at, the named instance
/// answers strictly more readings than the twin and some of its stamps are off the 5-minute grid,
/// while every stamp the twin answers is on it — the signal a client reads to tell detailed
/// monitoring from basic.
#[tokio::test]
async fn the_cadence_comparison_reaches_a_verdict_at_every_phase_of_the_window() {
    let case = "the detailed-versus-basic comparison";
    let (router, engine) = emulator();
    let ids = launch(&router, case, 2).await;
    let (twin, named) = (ids[0].clone(), ids[1].clone());
    ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", named.clone())],
    )
    .await;
    poll_until_reported(&router, case, &named, "running", "enabled").await;

    let base = span_base(SPAN_PHASE);
    sample_minutes(&engine, base, 0..SPAN_MINUTES);

    for phase in PHASES {
        let from = base + WINDOW_MINUTE * MINUTE + phase;
        let case = format!(
            "{case} over the {FIVE_MINUTES}-second window opened {phase} s past the boundary"
        );
        let detailed = window_readings(&router, &case, &named, "CPUUtilization", from).await;
        let basic = window_readings(&router, &case, &twin, "CPUUtilization", from).await;
        assert!(
            detailed.len() > basic.len(),
            "case {case:?}: the monitored instance publishes more often, so one window must hold \
             more of its readings, got {detailed:?} against {basic:?}"
        );
        assert!(
            detailed
                .iter()
                .any(|reading| reading.at.rem_euclid(FIVE_MINUTES) != 0),
            "case {case:?}: a 1-minute period begins off the {FIVE_MINUTES}-second grid, so some \
             stamp of the monitored instance must be off it, got {detailed:?}"
        );
        assert!(
            basic
                .iter()
                .all(|reading| reading.at.rem_euclid(FIVE_MINUTES) == 0),
            "case {case:?}: a 5-minute period begins on a {FIVE_MINUTES}-second boundary, so \
             every stamp of the untouched twin is on that grid, got {basic:?}"
        );
    }
}

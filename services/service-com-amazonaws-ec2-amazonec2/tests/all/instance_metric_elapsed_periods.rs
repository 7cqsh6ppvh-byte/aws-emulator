// SPDX-License-Identifier: CC0-1.0

//! WHICH period of an instance's `AWS/EC2` series a reader can see at a given instant, and what
//! that makes of the 300-second comparison a client uses to tell detailed monitoring from basic.
//!
//! THE RULE: a datapoint of a series published at a period aggregates ONE window of the wall
//! clock whose bounds are multiples of that period ("CloudWatch aggregates data points based on
//! the length of the period that you specify", `GetMetricStatistics`) and carries the instant that
//! window BEGINS ("The time stamp used for the data point", `Datapoint$Timestamp`). A window is
//! only a reading once it has ELAPSED — the quantity is measured across the whole of it, so the
//! window the clock is still inside has not been measured yet. So at any instant `t` the newest
//! datapoint a reader can see of a `P`-second series is stamped `floor(t / P) * P - P`, and a
//! series therefore lags one whole period behind the clock: five minutes for the guest
//! measurements of an instance under basic monitoring ("All other metrics are available in
//! 5-minute periods"), one minute for those of an instance under detailed monitoring ("Detailed
//! monitoring | You can get metrics in 1-minute periods") and one minute for the status-check
//! metrics in either state ("Basic monitoring | Status check metrics are available in 1-minute
//! periods"; Amazon EC2 User Guide, instance monitoring).
//!
//! That lag is what makes the cadence comparison answerable at all. A client that polls a live
//! series takes the newest stamp it can see and reads the 300 seconds back from it — a span of
//! one whole basic period — expecting the basic twin to answer the ONE reading its period owes
//! against the five of a 1-minute twin. A series that published the window the clock is still
//! inside would answer TWO readings of the coarse series whenever that span happened to close on
//! a 5-minute boundary, so the two cadences would be indistinguishable and a basic instance would
//! look like it was publishing every minute.
//!
//! The rows span what the rule generalises over: the period (one minute and five), the cadence
//! class (a guest measurement, whose period the monitoring state selects, and a status check,
//! whose period it does not), the metric and the unit each is measured in, and the PHASE of the
//! instant the series is read at — on a boundary of either grid, one second past one, part way
//! through a period and at its last second, including the phases at which the newest 1-minute
//! stamp itself falls on the 5-minute grid, which is where a series published one period early
//! shows a second coarse reading. Every expected period and unit is spelled out here rather than
//! imported, so a wrong constant in the implementation cannot make a case pass.
//!
//! The harness is the publication suite's ([`super::instance_metric_publication`]): Amazon
//! CloudWatch mounted BESIDE Amazon EC2 on one engine, as the assembled router mounts them, every
//! datapoint read back through CloudWatch's own `GetMetricStatistics`, and the sampler's own clock
//! advanced tick by tick — the looks a running emulator takes — rather than waited for, so
//! fifteen minutes of two cadences are covered without spending fifteen minutes on them.

use smithy_server_runtime::MultiServiceRouter;

use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, p, poll_until_reported, sample_at, span_base, Datapoint,
    FIVE_MINUTES, MINUTE,
};

/// Which of the publication suite's phases this suite lays its span over: one far enough ahead of
/// the wall clock that the service's own sampler, which publishes the periods the WALL clock has
/// closed, cannot reach the span while a case is running — so the readings inside it are the ones
/// this suite's own looks took.
const SPAN_PHASE: i64 = 0;

/// How often the sampler is asked for the readings that have come due, in seconds: the tick a
/// running emulator's own clock takes, far shorter than the shortest period, so no elapsed period
/// waits long for the reading it owes.
const SAMPLE_TICK: i64 = 5;

/// Which monitoring state a row's instance publishes under, which is what selects the period of
/// its guest measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Monitoring {
    /// Detailed monitoring off, which is what a launch that says nothing about it leaves.
    Basic,
    /// Detailed monitoring on, which is what `MonitorInstances` leaves.
    Detailed,
}

/// One row of the table: a metric, the unit it is measured in, the twin it is read of and the
/// period one of its readings measures under that twin's monitoring state.
///
/// The catalog, the units and the two cadences come from the metrics Amazon EC2 documents for one
/// INSTANCE (Amazon EC2 User Guide, "Instance metrics" and "Status check metrics") and from the
/// monitoring sentences the module docs quote; they are documented metrics rather than Smithy
/// shapes, so there is no model member to read them from.
struct Row {
    /// What the row is called in a failure.
    case: &'static str,
    /// Which twin the series is read of.
    monitoring: Monitoring,
    /// The `MetricName` the series is published under.
    metric: &'static str,
    /// The `StandardUnit` its datapoints must carry.
    unit: &'static str,
    /// The period one of its readings measures, in seconds.
    period: i64,
}

/// The rows this suite drives: the CPU series the cadence comparison is made on under both
/// monitoring states, two more guest measurements in the other units of the catalog, and a
/// status-check metric under both states, whose minute period the monitoring state does not
/// select.
const ROWS: &[Row] = &[
    Row {
        case: "the CPU series of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "CPUUtilization",
        unit: "Percent",
        period: FIVE_MINUTES,
    },
    Row {
        case: "the CPU series of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "CPUUtilization",
        unit: "Percent",
        period: MINUTE,
    },
    Row {
        case: "a byte count of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "NetworkIn",
        unit: "Bytes",
        period: FIVE_MINUTES,
    },
    Row {
        case: "an operation count of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "DiskReadOps",
        unit: "Count",
        period: FIVE_MINUTES,
    },
    Row {
        case: "a byte count of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "NetworkOut",
        unit: "Bytes",
        period: MINUTE,
    },
    Row {
        case: "a status check of the basic twin",
        monitoring: Monitoring::Basic,
        metric: "StatusCheckFailed_System",
        unit: "Count",
        period: MINUTE,
    },
    Row {
        case: "a status check of the detailed twin",
        monitoring: Monitoring::Detailed,
        metric: "StatusCheckFailed_Instance",
        unit: "Count",
        period: MINUTE,
    },
];

/// The instants of the span, as offsets in seconds from its base, each row's series is read at:
/// the base itself (a boundary of both grids), its first second, a few seconds in, the last
/// second of a minute, a minute boundary, part way through a 5-minute period, the last second of
/// one, and the phases at which the newest 1-minute stamp itself lands on the 5-minute grid
/// (`[360, 420)`, since the base is a 5-minute boundary) — the phase a series published one
/// period early answers two coarse readings over one 300-second span at.
const LOOK_OFFSETS: &[i64] = &[
    0, 1, 7, 59, 60, 61, 137, 299, 300, 301, 360, 419, 420, 599, 600, 601, 737, 899,
];

/// The instants of the span the twin comparison is made at, as offsets in seconds from its base.
///
/// The same phases from the first 5-minute period of the span on, so the 300 seconds behind the
/// newest stamp are inside the span the sampler drove rather than partly before it: every one of
/// them is at least one 5-minute period past the base.
const COMPARISON_OFFSETS: &[i64] = &[300, 301, 360, 419, 420, 599, 600, 657, 899];

/// The metrics the twin comparison is made on, with the unit each is measured in: the CPU series
/// a client sizes an alarm period off, and one more guest measurement whose period the monitoring
/// state selects the same way.
const COMPARED: &[(&str, &str)] = &[("CPUUtilization", "Percent"), ("NetworkIn", "Bytes")];

/// The most readings of a 5-MINUTE series one 300-second span can hold: one, which is the whole
/// point of the comparison — a 5-minute period owes exactly one reading, so no span of one
/// period's length holds two of them.
const BASIC_READINGS_IN_A_SPAN: usize = 1;

/// How many readings of a 1-MINUTE series the same span holds, counted inclusively at both ends
/// as a client spanning two stamps counts them: the five of its whole minutes plus the reading at
/// the instant the span closes.
const DETAILED_READINGS_IN_A_SPAN: usize = 6;

/// How far back of the span every read opens, in seconds: many periods of the longest cadence, so
/// a reading of a window the clock has not finished — one stamped past where the rule puts the
/// newest reading — is INSIDE the window a case reads and is caught rather than hidden by it.
const READ_FROM_BEFORE_THE_SPAN: i64 = 6 * FIVE_MINUTES;

/// How far past the span every read closes, in seconds: past every instant any case looks at.
const READ_PAST_THE_SPAN: i64 = 6 * FIVE_MINUTES;

/// The start of the `period`-wide window `at` falls in, computed here rather than imported so the
/// expected grid is this suite's own.
fn window_start(at: i64, period: i64) -> i64 {
    at - at.rem_euclid(period)
}

/// The stamp of the newest reading of a `period`-second series a reader can see at `at`: the start
/// of the last window of that period to have ELAPSED, which is one whole period behind the
/// boundary the clock has just passed.
fn newest_stamp(at: i64, period: i64) -> i64 {
    window_start(at, period) - period
}

/// The two twins of one launch, the second of them moved to detailed monitoring, each settled in
/// the monitoring state it publishes under.
async fn settled_twins(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let ids = launch(router, case, 2).await;
    let (basic, detailed) = (ids[0].clone(), ids[1].clone());
    ec2_ok(
        router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", detailed.clone())],
    )
    .await;
    poll_until_reported(router, case, &basic, "running", "disabled").await;
    poll_until_reported(router, case, &detailed, "running", "enabled").await;
    (basic, detailed)
}

/// Advance the sampler's clock to `instant`, taking the looks a running emulator's own clock takes
/// on the way there, and leave `cursor` at the next tick after the last of them.
fn look_until(engine: &engine::InMemoryEngine, cursor: &mut i64, instant: i64) {
    while *cursor < instant {
        sample_at(engine, *cursor);
        *cursor += SAMPLE_TICK;
    }
    sample_at(engine, instant);
}

/// Every datapoint of `metric` for `instance_id` the whole span could hold, oldest first.
async fn whole_series(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    metric: &str,
    base: i64,
) -> Vec<Datapoint> {
    datapoints(
        router,
        case,
        instance_id,
        metric,
        base - READ_FROM_BEFORE_THE_SPAN,
        base + READ_PAST_THE_SPAN,
    )
    .await
}

/// Rule: the newest reading of a series a reader can see at any instant is of the last window of
/// its own period to have ELAPSED, stamped with that window's start — so the series lags one whole
/// period behind the clock, and inside the span it carries one reading of every elapsed period of
/// its own grid and none of the period the clock is still inside.
#[tokio::test]
async fn the_newest_reading_of_a_series_is_of_the_last_period_that_elapsed() {
    let case = "twins from one launch, one of them monitored";
    let (router, engine) = emulator();
    let (basic, detailed) = settled_twins(&router, case).await;
    let base = span_base(SPAN_PHASE);

    let mut cursor = base;
    for offset in LOOK_OFFSETS.iter().copied() {
        let at = base + offset;
        look_until(&engine, &mut cursor, at);
        for row in ROWS {
            let instance_id = match row.monitoring {
                Monitoring::Basic => &basic,
                Monitoring::Detailed => &detailed,
            };
            let case = format!("{} read at {offset} s into the span", row.case);
            let readings = whole_series(&router, &case, instance_id, row.metric, base).await;
            let expected = newest_stamp(at, row.period);
            let newest = readings.last().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the {}-second period beginning at {expected} has elapsed with \
                     the instance up in it, so the series owes its reading and cannot be empty",
                    row.period
                )
            });
            assert_eq!(
                newest.at, expected,
                "case {case:?}: at {at} the newest reading of a {}-second series is of the last \
                 period to have elapsed, which began at {expected}, got {newest:?} in {readings:?}",
                row.period
            );
            // Inside the span this suite drove, one reading of every elapsed period of this
            // series' own grid and nothing else: no period read twice, none skipped, and nothing
            // for the period the clock is still inside.
            let inside: Vec<i64> = readings
                .iter()
                .map(|reading| reading.at)
                .filter(|stamp| *stamp >= base)
                .collect();
            let owed: Vec<i64> = (0..)
                .map(|step| base + step * row.period)
                .take_while(|stamp| *stamp <= expected)
                .collect();
            assert_eq!(
                inside, owed,
                "case {case:?}: at {at} the span holds one reading of every elapsed {}-second \
                 period from {base} through {expected}, got {readings:?}",
                row.period
            );
            for reading in &readings {
                assert_eq!(
                    reading.at.rem_euclid(row.period),
                    0,
                    "case {case:?}: a reading is of one whole {}-second period, so it is stamped \
                     on that period's own grid, got {reading:?}",
                    row.period
                );
                assert_eq!(
                    reading.unit, row.unit,
                    "case {case:?}: expected the unit {:?}, got {reading:?}",
                    row.unit
                );
                assert_eq!(
                    reading.sample_count, 1.0,
                    "case {case:?}: one reading is taken of one instance per period, got \
                     {reading:?}"
                );
            }
        }
    }
}

/// Rule, read as the comparison a client makes: the 300 seconds behind the newest stamp of the
/// 1-minute twin hold the five readings of its own minutes and at most the ONE reading a 5-minute
/// period owes — never two of them, whatever phase the newest stamp falls on and even when it
/// falls on the 5-minute grid itself.
#[tokio::test]
async fn one_span_of_a_basic_period_holds_one_basic_reading_against_the_detailed_twin() {
    let case = "the detailed-versus-basic comparison";
    let (router, engine) = emulator();
    let (basic, detailed) = settled_twins(&router, case).await;
    let base = span_base(SPAN_PHASE);

    // How many of the cases compared a span that does hold a basic reading: the table is only a
    // comparison if some of its spans carry one, so a vacuous run of empty spans is a failure.
    let mut spans_holding_a_basic_reading = 0_usize;
    let mut cursor = base;
    for offset in COMPARISON_OFFSETS.iter().copied() {
        let at = base + offset;
        look_until(&engine, &mut cursor, at);
        for (metric, unit) in COMPARED.iter().copied() {
            let case = format!("{metric} compared {offset} s into the span");
            let detailed_readings = whole_series(&router, &case, &detailed, metric, base).await;
            let basic_readings = whole_series(&router, &case, &basic, metric, base).await;
            // The span a client polling the live series reads: the newest stamp it can see of the
            // 1-minute twin, and the 300 seconds before it — counted inclusively at both ends,
            // which is the WIDEST span those two instants could mean.
            let newest = detailed_readings
                .last()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the monitored twin publishes every minute, so it has a \
                         newest reading {offset} s into the span"
                    )
                })
                .at;
            let span = (newest - FIVE_MINUTES)..=newest;
            let in_span = |readings: &[Datapoint]| -> Vec<i64> {
                readings
                    .iter()
                    .map(|reading| reading.at)
                    .filter(|stamp| span.contains(stamp))
                    .collect()
            };
            let basic_in_span = in_span(&basic_readings);
            let detailed_in_span = in_span(&detailed_readings);
            assert!(
                basic_in_span.len() <= BASIC_READINGS_IN_A_SPAN,
                "case {case:?}: a 5-minute period owes one reading, so the \
                 {FIVE_MINUTES}-second span [{}, {newest}] cannot hold more than \
                 {BASIC_READINGS_IN_A_SPAN} of the basic twin's, got {basic_in_span:?} out of \
                 {basic_readings:?}",
                newest - FIVE_MINUTES
            );
            // And exactly WHICH one it holds: the newest reading the basic twin's own period has
            // made available by now, when that one falls inside the span, and nothing otherwise —
            // the period the clock is still inside owes no reading yet, so it cannot be the
            // second one.
            let newest_basic = newest_stamp(at, FIVE_MINUTES);
            let expected_basic: Vec<i64> = if span.contains(&newest_basic) {
                spans_holding_a_basic_reading += 1;
                vec![newest_basic]
            } else {
                Vec::new()
            };
            assert_eq!(
                basic_in_span, expected_basic,
                "case {case:?}: at {at} the basic twin's newest reading is of the 5-minute period \
                 beginning at {newest_basic}, so the span [{}, {newest}] holds \
                 {expected_basic:?}, got {basic_in_span:?} out of {basic_readings:?}",
                newest - FIVE_MINUTES
            );
            assert_eq!(
                detailed_in_span.len(),
                DETAILED_READINGS_IN_A_SPAN,
                "case {case:?}: the same span holds {DETAILED_READINGS_IN_A_SPAN} readings of a \
                 1-minute series, got {detailed_in_span:?} out of {detailed_readings:?}"
            );
            for stamp in &basic_in_span {
                assert_eq!(
                    stamp.rem_euclid(FIVE_MINUTES),
                    0,
                    "case {case:?}: a 5-minute period begins on a 5-minute boundary, so the one \
                     reading in the span is stamped on that grid, got {basic_in_span:?}"
                );
            }
            assert!(
                detailed_in_span
                    .iter()
                    .any(|stamp| stamp.rem_euclid(FIVE_MINUTES) != 0),
                "case {case:?}: a 1-minute period begins off the 5-minute grid, so some stamp of \
                 the monitored twin is off it, got {detailed_in_span:?}"
            );
            for reading in basic_readings.iter().chain(detailed_readings.iter()) {
                assert_eq!(
                    reading.unit, unit,
                    "case {case:?}: expected the unit {unit:?}, got {reading:?}"
                );
            }
        }
    }
    assert!(
        spans_holding_a_basic_reading > 0,
        "case {case:?}: the comparison is only made if some of the spans hold a reading of the \
         basic twin, and none of {COMPARISON_OFFSETS:?} did"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The cadence switch inside ONE CONTINUOUS run of samples, as a client drives it: an instance
//! that is being sampled without a gap, moved to detailed monitoring and then off it again, read
//! back through CloudWatch at one-minute granularity.
//!
//! THE RULE: a running instance publishes each of its guest measurements into `AWS/EC2`,
//! dimensioned on exactly `{InstanceId}` and in that metric's own unit, at the period its CURRENT
//! monitoring state selects — one minute while detailed monitoring is in force ("Detailed
//! monitoring | You can get metrics in 1-minute periods") and five minutes while it is off ("All
//! other metrics are available in 5-minute periods"), with the status-check metrics on one minute
//! in either state ("Basic monitoring | Status check metrics are available in 1-minute periods";
//! Amazon EC2 User Guide, instance monitoring). Each reading measures one whole period of that
//! cadence — a window of the wall clock whose bounds are multiples of the period's own length —
//! and carries the instant that window BEGINS, so a stamp off the 5-minute grid can only be a
//! reading of a 1-minute window. A reading is owed by the CLOCK once its window has closed, so
//! every reading a sampler has already passed the end of is in the series by the time anything
//! reads it, and a reading of a window the series has already passed is never taken twice.
//!
//! What this suite adds to its siblings is the SHAPE of the recorded scenario: the sibling suites
//! sample disjoint spans that lie ahead of the wall clock, with the monitoring state settled
//! before each span (`instance_metric_publication`) or with one switch between two of them
//! (`monitoring_cadence_switch`). Here ONE span is sampled at the sampler's own tick from end to
//! end, with `MonitorInstances` and `UnmonitorInstances` inside it, so each phase inherits the
//! bookkeeping the previous phase left behind — which is what a client that watches an instance
//! across both moves actually drives — and the three phases are then read as a client reads them:
//! the coarse grid before the first move, the minutes after it, and the coarse grid again after
//! the second, with the minutes published in between still readable.
//!
//! The rows span what the rule generalises over: the cadence class (three guest measurements,
//! whose period the monitoring state selects, and a status check, whose period it does not), the
//! metric and the unit each is measured in. Every expected period, stamp and unit is computed
//! here from the rule rather than imported, so a wrong constant in the implementation cannot make
//! a case pass.

use smithy_server_runtime::MultiServiceRouter;

use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, now_secs, p, poll_until_reported, FIVE_MINUTES, MINUTE,
};

/// How often the span below is sampled: the tick a sampler looks at the store on, far shorter
/// than the shortest period, so no window waits long for the reading it owes. The cadence does
/// not depend on it — the window that has closed is what decides a reading — which is what
/// sampling every few seconds across both moves is here to pin.
const TICK: i64 = 5;

/// Which minute of the span `MonitorInstances` is called at, and which minute
/// `UnmonitorInstances` is: multiples of five, so every window of either cadence lies wholly
/// inside one phase.
const MONITOR_MINUTE: i64 = 11;

/// Which minute the span is unmonitored at.
const UNMONITOR_MINUTE: i64 = 17;

/// How many minutes of the span are sampled in all: wide enough that the first full 300-second
/// window after the restore has closed and the reading of the one after it is owed too.
const SPAN_MINUTES: i64 = 35;

/// The monitoring states `MonitorInstances` may report for an instance it just named: the
/// transient one it enters at once, or the settled one when the move has already come due.
const ENABLING_STATES: [&str; 2] = ["pending", "enabled"];

/// The states `UnmonitorInstances` may report for one.
const DISABLING_STATES: [&str; 2] = ["disabling", "disabled"];

/// One row of the table: a metric a running instance publishes, the unit it is measured in and
/// the period it is published at in each monitoring state.
///
/// The catalog, the units and the two cadences come from the metrics Amazon EC2 documents for one
/// INSTANCE (Amazon EC2 User Guide, "Instance metrics" and "Status check metrics") and from the
/// monitoring sentences the module docs quote; they are documented metrics rather than Smithy
/// shapes, so there is no model member to read them from.
struct Row {
    /// The `MetricName` the series is published under.
    metric: &'static str,
    /// The `StandardUnit` its datapoints must carry.
    unit: &'static str,
    /// The period it is published at while detailed monitoring is OFF.
    basic_period: i64,
    /// The period it is published at while detailed monitoring is ON.
    detailed_period: i64,
}

/// The rows this suite drives: the CPU series the cadence comparison is made on, two more guest
/// measurements in the other units of the catalog, and one status-check metric, whose period the
/// monitoring state does not select.
const ROWS: &[Row] = &[
    Row {
        metric: "CPUUtilization",
        unit: "Percent",
        basic_period: FIVE_MINUTES,
        detailed_period: MINUTE,
    },
    Row {
        metric: "NetworkIn",
        unit: "Bytes",
        basic_period: FIVE_MINUTES,
        detailed_period: MINUTE,
    },
    Row {
        metric: "DiskReadOps",
        unit: "Count",
        basic_period: FIVE_MINUTES,
        detailed_period: MINUTE,
    },
    // "Status check metrics are available in 1-minute periods" under basic monitoring too, so
    // neither move changes this row's period.
    Row {
        metric: "StatusCheckFailed_System",
        unit: "Count",
        basic_period: MINUTE,
        detailed_period: MINUTE,
    },
];

/// The start of the `period`-wide window `at` falls in, computed here rather than imported so the
/// expected grid is this suite's own.
fn window_start(at: i64, period: i64) -> i64 {
    at - at.rem_euclid(period)
}

/// Sample every [`TICK`] seconds over `[from, to)`, as a sampler looking at the store does.
fn sample_through(engine: &engine::InMemoryEngine, from: i64, to: i64) {
    let mut at = from;
    while at < to {
        super::instance_metric_publication::sample_at(engine, at);
        at += TICK;
    }
}

/// The stamps a series published at `period` must carry inside `[from, to)` when the sampler has
/// been driven over the ticks of `[.., sampled_to)`.
///
/// Every multiple of the period inside the window — a reading measures a whole window of the
/// clock, so its stamp is one of those boundaries — except a window whose END no sample has
/// reached yet, which is no reading yet: the newest reading owed is the one the LAST tick before
/// `sampled_to` had passed the end of.
fn expected_stamps(period: i64, from: i64, to: i64, sampled_to: i64) -> Vec<i64> {
    let newest = window_start(sampled_to - TICK, period) - period;
    let mut stamps = Vec::new();
    let mut stamp = from + (period - from.rem_euclid(period)).rem_euclid(period);
    while stamp < to {
        if stamp <= newest {
            stamps.push(stamp);
        }
        stamp += period;
    }
    stamps
}

/// Drive one monitoring call over `instance_id` and answer the monitoring state it reported.
async fn monitoring_call(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    instance_id: &str,
) -> String {
    let body = ec2_ok(router, case, action, &[p("InstanceId.1", instance_id)]).await;
    let parsed = super::wire::document(case, &body);
    super::wire::set_items(parsed.root_element(), "instancesSet")
        .into_iter()
        .find(|item| super::wire::child_text(*item, "instanceId").as_deref() == Some(instance_id))
        .and_then(|item| {
            super::wire::child(item, "monitoring")
                .and_then(|monitoring| super::wire::child_text(monitoring, "state"))
        })
        .unwrap_or_else(|| panic!("case {case:?}: {action} must report {instance_id}: {body}"))
}

/// Assert that every row of the table carries exactly the stamps its `period` owes inside
/// `[from, to)`, each in that row's own unit, and answer the stamps of the row named `metric`.
async fn assert_window(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    window: (i64, i64),
    sampled_to: i64,
    period_of: fn(&Row) -> i64,
) {
    for row in ROWS {
        let period = period_of(row);
        let case = format!("{case}: {} at the {period}-second cadence", row.metric);
        let readings = datapoints(router, &case, instance_id, row.metric, window.0, window.1).await;
        let stamps: Vec<i64> = readings.iter().map(|reading| reading.at).collect();
        let expected = expected_stamps(period, window.0, window.1, sampled_to);
        assert_eq!(
            stamps, expected,
            "case {case:?}: expected one reading per {period}-second window of [{}, {}), stamped \
             {expected:?}, got {readings:?}",
            window.0, window.1
        );
        for reading in &readings {
            assert_eq!(
                reading.unit, row.unit,
                "case {case:?}: expected the unit {:?}, got {reading:?}",
                row.unit
            );
            assert_eq!(
                reading.sample_count, 1.0,
                "case {case:?}: expected one observation per window, got {reading:?}"
            );
        }
        // The cadence as a client tells it apart: a 1-minute window begins off the 5-minute grid
        // four times in five, and a 5-minute window never does.
        let off_grid: Vec<i64> = stamps
            .iter()
            .copied()
            .filter(|stamp| stamp.rem_euclid(FIVE_MINUTES) != 0)
            .collect();
        if period == MINUTE {
            assert!(
                !off_grid.is_empty(),
                "case {case:?}: a 1-minute cadence stamps a window off the {FIVE_MINUTES}-second \
                 grid, got {stamps:?}"
            );
        } else {
            assert!(
                off_grid.is_empty(),
                "case {case:?}: a {period}-second cadence stamps every window on its own grid, \
                 got {off_grid:?} off the {FIVE_MINUTES}-second one"
            );
        }
    }
}

/// The period a row is published at while detailed monitoring is OFF.
fn basic(row: &Row) -> i64 {
    row.basic_period
}

/// The period it is published at while detailed monitoring is ON.
fn detailed(row: &Row) -> i64 {
    row.detailed_period
}

/// Rule: across one continuous run of samples, an instance publishes on the 5-minute grid while
/// detailed monitoring is off, every minute from the moment `MonitorInstances` settles, and on
/// the 5-minute grid again from the moment `UnmonitorInstances` settles — with the minutes
/// published in between still readable afterwards, and no further 1-minute stamp inside the first
/// full 300-second window after the restore.
#[tokio::test]
async fn one_continuous_span_carries_each_cadence_the_monitoring_state_selected() {
    let case = "one instance sampled across both monitoring moves";
    let (router, engine) = emulator();
    let instance_id = launch(&router, case, 1).await.remove(0);
    // `Monitoring` was omitted from the launch, so the instance is running under basic monitoring
    // before anything switches.
    poll_until_reported(&router, case, &instance_id, "running", "disabled").await;

    // The span lies ahead of the wall clock, so the only readings inside it are the ones this
    // suite's own sampling takes.
    let base = window_start(now_secs(), FIVE_MINUTES) + FIVE_MINUTES;
    let monitor_at = base + MONITOR_MINUTE * MINUTE;
    let unmonitor_at = base + UNMONITOR_MINUTE * MINUTE;
    let span_end = base + SPAN_MINUTES * MINUTE;

    // PHASE ONE — basic monitoring, sampled without a gap up to the first move.
    sample_through(&engine, base, monitor_at);
    assert_window(
        &router,
        &format!("{case}, before MonitorInstances"),
        &instance_id,
        (base, base + 2 * FIVE_MINUTES),
        monitor_at,
        basic,
    )
    .await;

    // PHASE TWO — detailed monitoring, from the moment the move settles.
    let reported = monitoring_call(&router, case, "MonitorInstances", &instance_id).await;
    assert!(
        ENABLING_STATES.contains(&reported.as_str()),
        "case {case:?}: expected MonitorInstances to report a state in {ENABLING_STATES:?}, got \
         {reported:?}"
    );
    poll_until_reported(&router, case, &instance_id, "running", "enabled").await;
    sample_through(&engine, monitor_at, unmonitor_at);
    let detailed_window = (monitor_at, unmonitor_at);
    assert_window(
        &router,
        &format!("{case}, under detailed monitoring"),
        &instance_id,
        detailed_window,
        unmonitor_at,
        detailed,
    )
    .await;

    // PHASE THREE — the coarse cadence restored, from the moment the second move settles.
    let reported = monitoring_call(&router, case, "UnmonitorInstances", &instance_id).await;
    assert!(
        DISABLING_STATES.contains(&reported.as_str()),
        "case {case:?}: expected UnmonitorInstances to report a state in {DISABLING_STATES:?}, \
         got {reported:?}"
    );
    poll_until_reported(&router, case, &instance_id, "running", "disabled").await;
    sample_through(&engine, unmonitor_at, span_end);
    // The first FULL 300-second window after the restore, and everything the span holds after it:
    // the series keeps being published, on the 5-minute grid alone.
    let restored_from = window_start(unmonitor_at, FIVE_MINUTES) + FIVE_MINUTES;
    assert_window(
        &router,
        &format!("{case}, after UnmonitorInstances"),
        &instance_id,
        (restored_from, span_end),
        span_end,
        basic,
    )
    .await;

    // And what the minutes of phase two published is still readable: the restore changed the
    // cadence, not the history. Only the rows whose period the monitoring state SELECTS are
    // re-read here — the status check never stopped publishing into the minutes after the
    // restore, so its own window is the one phase three already asserted.
    for row in ROWS
        .iter()
        .filter(|row| row.detailed_period != row.basic_period)
    {
        let case = format!("{case}, re-reading the minutes of {}", row.metric);
        let readings = datapoints(
            &router,
            &case,
            &instance_id,
            row.metric,
            detailed_window.0,
            detailed_window.1,
        )
        .await;
        let stamps: Vec<i64> = readings.iter().map(|reading| reading.at).collect();
        let expected = expected_stamps(
            row.detailed_period,
            detailed_window.0,
            detailed_window.1,
            unmonitor_at,
        );
        assert_eq!(
            stamps, expected,
            "case {case:?}: expected the minutes published before the restore to be readable \
             unchanged, stamped {expected:?}, got {readings:?}"
        );
        assert!(
            stamps
                .iter()
                .any(|stamp| stamp.rem_euclid(FIVE_MINUTES) != 0),
            "case {case:?}: the readings of 1-minute windows are what the restore must not have \
             taken away, got {stamps:?}"
        );
    }
}

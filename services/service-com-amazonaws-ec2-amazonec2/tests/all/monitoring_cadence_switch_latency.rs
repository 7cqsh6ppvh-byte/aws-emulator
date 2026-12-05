// SPDX-License-Identifier: CC0-1.0

//! HOW SOON the finer cadence becomes observable after `MonitorInstances` settles, and from which
//! phase of the coarse grid the move was made.
//!
//! THE RULE: a running instance publishes each of its guest measurements into `AWS/EC2` at the
//! period its CURRENT monitoring state selects — one minute while detailed monitoring is in force
//! ("Detailed monitoring | You can get metrics in 1-minute periods") and five minutes while it is
//! off ("All other metrics are available in 5-minute periods"; Amazon EC2 User Guide, instance
//! monitoring) — and each reading is owed as soon as the window it measures has CLOSED. A window
//! of either cadence is a window of the wall clock whose bounds are multiples of its own length,
//! and a datapoint carries the instant its window begins ("The time stamp used for the data
//! point", `Datapoint$Timestamp`), so a stamp off the 5-minute grid can only be a reading of a
//! 1-minute window. Both halves together bound the WAIT: from the instant the move settles, the
//! first stamp off that grid is owed within two windows of the finer cadence — one for the window
//! the clock is inside when the move settles, and one more because the first window to close after
//! it can still begin on the coarse grid — whatever phase of the coarse grid the move was made at.
//! The instance the call did not name keeps publishing on the coarse grid, so that wait is also
//! what separates the two instances.
//!
//! This is the LATENCY and the PHASE of the move, which the sibling suites do not pin:
//! `monitoring_cadence_switch` makes its move on a 5-minute boundary and compares whole windows
//! well after it, `monitoring_cadence_unaligned_window` varies the phase of the window the CLIENT
//! reads rather than of the move, and `zz_probe_live_switch` waits for one off-grid stamp on the
//! wall clock. Here the move is made at every phase of a 5-minute window — its boundary, a few
//! seconds in, the start of its second minute, the worst phase for the bound (where the first
//! window to close still begins on the coarse grid), the middle of it and its last second — and
//! each case is held to the two-window bound, measured in the sampler's own simulated seconds.
//!
//! The rows span what the rule generalises over: the cadence class (guest measurements, whose
//! period the monitoring state selects, and a status check, whose period it does not), the metric
//! and the unit each is measured in. Every expected unit, grid and bound is spelled out here
//! rather than imported, so a wrong constant in the implementation cannot make a case pass.
//!
//! The harness is the publication suite's: Amazon CloudWatch mounted BESIDE Amazon EC2 on one
//! engine, as the assembled router mounts them, with the cadence driven by asking the sampler for
//! the readings due at instants of this suite's choosing rather than by waiting for those periods
//! to pass, and every datapoint read back through CloudWatch's own `GetMetricStatistics`. The
//! cases are independent — each runs on its own engine — so they are driven together.

use smithy_server_runtime::MultiServiceRouter;

use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, now_secs, p, poll_until_reported, sample_at, Datapoint,
    FIVE_MINUTES, MINUTE,
};

/// The grid the windows of the COARSE cadence begin on, in seconds: the five minutes the guest
/// measurements of an instance with basic monitoring are published at.
const COARSE_GRID: i64 = FIVE_MINUTES;

/// The length of a window of the FINER cadence, in seconds: the minute detailed monitoring
/// publishes at.
const FINE_WINDOW: i64 = MINUTE;

/// How long after the move the first stamp off the coarse grid is owed, in seconds: two windows of
/// the finer cadence, because the window the clock is inside when the move settles has not been
/// measured yet and the first window to close after it can still begin on the coarse grid.
const LATENCY_BUDGET_SECS: i64 = 2 * FINE_WINDOW;

/// How many minutes of the coarse cadence each case establishes BEFORE the move: more than one
/// whole window of it, so the series the move shortens already carries readings of that grid.
const BASIC_ERA_MINUTES: i64 = 10;

/// How far into each minute of the basic era its sample is taken, in seconds: NOT on a period
/// boundary, so a stamp on one can only be the window the reading was taken OF rather than the
/// instant the sampler happened to look.
const BASIC_SAMPLE_OFFSET_SECS: i64 = 7;

/// How often the sampler is asked after the move, in seconds: the tick a sampler looks at the
/// store on, so the instant a reading first appears at is measured to that tick.
const SAMPLE_TICK_SECS: i64 = 5;

/// Which phases of a coarse window the move is made at, in seconds from that window's start: its
/// boundary, a few seconds in, the start of its second minute, the worst phase for the bound (the
/// first minute to close after the move still begins on the coarse grid), the middle of it and its
/// last second.
const MOVE_PHASES: [i64; 6] = [0, 7, 60, 119, 137, 299];

/// The monitoring states `MonitorInstances` may report for an instance it just named: the
/// transient one it enters at once, or the settled one if the move has already come due.
const ENABLING_STATES: [&str; 2] = ["pending", "enabled"];

/// One row of the table: a metric a running instance publishes, the unit it is measured in and
/// whether the monitoring state is what selects its period at all.
///
/// The catalog, the units and the two cadences come from the metrics Amazon EC2 documents for one
/// INSTANCE (Amazon EC2 User Guide, "Instance metrics" and "Status check metrics") and from the
/// monitoring sentences the module docs quote; they are documented metrics rather than Smithy
/// shapes, so there is no model member to read them from.
struct MetricRow {
    /// The `MetricName` the series is published under.
    metric: &'static str,
    /// The `StandardUnit` its datapoints must carry.
    unit: &'static str,
    /// Whether the monitoring state selects this metric's period, and so whether the move is what
    /// takes its series off the coarse grid.
    switches_with_monitoring: bool,
}

/// The rows each case drives: the CPU series the cadence comparison is made on, one more guest
/// measurement in another unit, and one status-check metric, which is "available in 1-minute
/// periods" under basic monitoring too and so is off the coarse grid before anything moves.
const METRIC_ROWS: &[MetricRow] = &[
    MetricRow {
        metric: "CPUUtilization",
        unit: "Percent",
        switches_with_monitoring: true,
    },
    MetricRow {
        metric: "NetworkIn",
        unit: "Bytes",
        switches_with_monitoring: true,
    },
    MetricRow {
        metric: "StatusCheckFailed_System",
        unit: "Count",
        switches_with_monitoring: false,
    },
];

/// Whether `reading` is stamped OFF the coarse grid, which only a window of the finer cadence can
/// be: the single observation that tells the two cadences apart.
fn off_grid(reading: &Datapoint) -> bool {
    reading.at.rem_euclid(COARSE_GRID) != 0
}

/// The coarse boundary a case lays its span of simulated windows on: one AHEAD of the wall clock,
/// so the service's own sampler — which publishes the windows the WALL clock has closed — cannot
/// reach the span while the case runs, and the only readings inside it are the ones the case asked
/// for.
fn span_base() -> i64 {
    let now = now_secs();
    now - now.rem_euclid(COARSE_GRID) + 2 * COARSE_GRID
}

/// Drive `MonitorInstances` over one of two twins at `phase_secs` into a coarse window, and hold
/// the series to the rule: the named instance's guest measurements leave the coarse grid within
/// [`LATENCY_BUDGET_SECS`] of the move, the twin's do not, and a status check was off that grid in
/// both of them all along.
async fn a_move_at_this_phase_shortens_the_period_within_the_bound(phase_secs: i64) {
    let case = format!("MonitorInstances {phase_secs}s into a {COARSE_GRID}-second window");
    let (router, engine) = emulator();
    let ids = launch(&router, &case, 2).await;
    let (twin, named) = (ids[0].clone(), ids[1].clone());
    // `Monitoring` was omitted from the launch, so both twins are running under basic monitoring
    // before anything moves.
    poll_until_reported(&router, &case, &twin, "running", "disabled").await;
    poll_until_reported(&router, &case, &named, "running", "disabled").await;

    let base = span_base();
    let moved_at = base + BASIC_ERA_MINUTES * FINE_WINDOW + phase_secs;
    let range = (base, moved_at + LATENCY_BUDGET_SECS + FINE_WINDOW);
    // The basic era: every window of it is sampled just past the minute it closed on, so the
    // readings the coarse cadence owes for the span before the move are all in the series.
    for minute in 0..BASIC_ERA_MINUTES {
        sample_at(
            &engine,
            base + minute * FINE_WINDOW + BASIC_SAMPLE_OFFSET_SECS,
        );
    }
    for row in METRIC_ROWS {
        for instance_id in [&twin, &named] {
            let readings =
                datapoints(&router, &case, instance_id, row.metric, range.0, moved_at).await;
            assert!(
                !readings.is_empty(),
                "case {case:?}: the basic era must carry the readings its windows owe of {} for \
                 {instance_id}, got {readings:?}",
                row.metric
            );
            let strayed: Vec<&Datapoint> = readings.iter().filter(|r| off_grid(r)).collect();
            if row.switches_with_monitoring {
                assert!(
                    strayed.is_empty(),
                    "case {case:?}: before the move {} is published every {COARSE_GRID} seconds \
                     for {instance_id}, so every stamp begins on that grid, got {readings:?}",
                    row.metric
                );
            } else {
                assert!(
                    !strayed.is_empty(),
                    "case {case:?}: {} is published every {FINE_WINDOW} seconds whatever the \
                     monitoring state, so {instance_id} is off the {COARSE_GRID}-second grid \
                     before the move too, got {readings:?}",
                    row.metric
                );
            }
        }
    }

    monitor(&router, &case, &named).await;
    // The move the call started, settled — and nothing of the twin it did not name moved.
    poll_until_reported(&router, &case, &named, "running", "enabled").await;
    poll_until_reported(&router, &case, &twin, "running", "disabled").await;

    // From the instant the move was made, the sampler is asked on its tick until every series
    // whose period the move shortened carries a stamp off the coarse grid, or the bound is spent.
    let budget_end = moved_at + LATENCY_BUDGET_SECS;
    let mut first_off_grid: Vec<Option<(i64, Datapoint)>> = vec![None; METRIC_ROWS.len()];
    let mut at = moved_at;
    loop {
        sample_at(&engine, at);
        for (row, found) in METRIC_ROWS.iter().zip(first_off_grid.iter_mut()) {
            if !row.switches_with_monitoring || found.is_some() {
                continue;
            }
            let readings =
                datapoints(&router, &case, &named, row.metric, range.0, range.1).await;
            if let Some(reading) = readings.into_iter().find(off_grid) {
                *found = Some((at, reading));
            }
        }
        let all_found = METRIC_ROWS
            .iter()
            .zip(first_off_grid.iter())
            .all(|(row, found)| !row.switches_with_monitoring || found.is_some());
        if all_found || at >= budget_end {
            break;
        }
        at = (at + SAMPLE_TICK_SECS).min(budget_end);
    }

    for (row, found) in METRIC_ROWS.iter().zip(first_off_grid.iter()) {
        if !row.switches_with_monitoring {
            continue;
        }
        let readings = datapoints(&router, &case, &named, row.metric, range.0, range.1).await;
        let Some((seen_at, reading)) = found else {
            panic!(
                "case {case:?}: within {LATENCY_BUDGET_SECS} seconds of the move at {moved_at} \
                 the series of {} for {named} must carry a stamp off the {COARSE_GRID}-second \
                 grid, which only a {FINE_WINDOW}-second window can be, got {readings:?}",
                row.metric
            );
        };
        assert!(
            *seen_at <= budget_end,
            "case {case:?}: the first off-grid reading of {} is owed by {budget_end}, got it at \
             {seen_at} ({reading:?})",
            row.metric
        );
        assert_eq!(
            reading.unit, row.unit,
            "case {case:?}: expected {} in {:?}, got {reading:?}",
            row.metric, row.unit
        );
        assert_eq!(
            reading.at.rem_euclid(FINE_WINDOW),
            0,
            "case {case:?}: a {FINE_WINDOW}-second window begins on a whole minute, got \
             {reading:?}"
        );
        assert_eq!(
            reading.sample_count, 1.0,
            "case {case:?}: a window holds the one reading taken of it, got {reading:?}"
        );
        assert!(
            reading.at >= moved_at - LATENCY_BUDGET_SECS && reading.at <= *seen_at,
            "case {case:?}: the reading measures a {FINE_WINDOW}-second window the move had \
             already selected and that has closed by {seen_at}, so its stamp lies in \
             [{}, {seen_at}], got {reading:?}",
            moved_at - LATENCY_BUDGET_SECS
        );

        // The other column of the comparison: the twin the call did not name was not moved, so
        // every reading of the same span begins on the coarse grid.
        let twin_readings = datapoints(&router, &case, &twin, row.metric, range.0, range.1).await;
        assert!(
            !twin_readings.is_empty(),
            "case {case:?}: the twin keeps publishing {} on its own cadence, got \
             {twin_readings:?}",
            row.metric
        );
        for twin_reading in &twin_readings {
            assert!(
                !off_grid(twin_reading),
                "case {case:?}: {} of the twin {twin}, which the call did not name, is still \
                 published every {COARSE_GRID} seconds, so no stamp may be off that grid, got \
                 {twin_readings:?}",
                row.metric
            );
        }
    }
}

/// Call `MonitorInstances` over the one instance `instance_id` names, asserting it reports that
/// instance in a state the move has started from.
async fn monitor(router: &MultiServiceRouter, case: &str, instance_id: &str) {
    let body = ec2_ok(
        router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", instance_id.to_string())],
    )
    .await;
    assert_eq!(
        super::ec2_query::elements(&body, "instanceId"),
        vec![instance_id.to_string()],
        "case {case:?}: MonitorInstances reports the instances it acted on, which is the one it \
         named: {body}"
    );
    let reported = super::ec2_query::elements(&body, "state");
    assert!(
        reported.len() == 1 && ENABLING_STATES.contains(&reported[0].as_str()),
        "case {case:?}: expected one monitoring state in {ENABLING_STATES:?}, got {reported:?} in \
         {body}"
    );
}

/// Rule: once the move `MonitorInstances` starts has settled, the guest measurements of the
/// instance it NAMED are published every minute — so the series carries a stamp off the 5-minute
/// grid within two minutes of the move, from whatever phase of a 5-minute window the move was
/// made, while the twin it did not name keeps publishing on that grid and a status check was off
/// it in both all along.
#[tokio::test]
async fn the_finer_cadence_appears_within_two_of_its_windows_from_any_phase_of_the_move() {
    let [first, second, third, fourth, fifth, sixth] = MOVE_PHASES;
    // One case per phase, each on its own engine and its own simulated span, so what decides a
    // case is the span it drove and not how the cases were interleaved.
    tokio::join!(
        a_move_at_this_phase_shortens_the_period_within_the_bound(first),
        a_move_at_this_phase_shortens_the_period_within_the_bound(second),
        a_move_at_this_phase_shortens_the_period_within_the_bound(third),
        a_move_at_this_phase_shortens_the_period_within_the_bound(fourth),
        a_move_at_this_phase_shortens_the_period_within_the_bound(fifth),
        a_move_at_this_phase_shortens_the_period_within_the_bound(sixth),
    );
}

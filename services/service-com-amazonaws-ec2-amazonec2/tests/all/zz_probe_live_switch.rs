// SPDX-License-Identifier: CC0-1.0

//! The cadence switch on the WALL clock, as the client that reads the series drives it: the move
//! is made through Amazon EC2 and then nothing of that service is called again, exactly as a
//! client watching an instance's utilisation does.
//!
//! THE RULE: a running instance publishes its guest measurements at the period its monitoring
//! state selects — one minute while detailed monitoring is in force, five minutes while it is off
//! — and each reading is owed by the CLOCK once its window has closed. So the move
//! `MonitorInstances` settles becomes observable in the stamps of the series themselves: a
//! 5-minute window begins on a 5-minute boundary, so a stamp off that grid can only be a reading
//! of a 1-minute window. Whether it is observable must not depend on the client calling the
//! service that owes those readings again — it reads them from the service that holds the metric
//! store — so the poll below asks CloudWatch alone.
//!
//! This suite keeps the WALL clock, where its siblings drive the sampler's own clock over a span
//! of periods: `monitoring_cadence_continuous_span` pins which window each reading measures, and
//! this one pins that a client watching the series sees the finer cadence appear after the move
//! with no further call of its own. It is named to sort last, beside the other clock-driven
//! suites, because what it waits for is a period of the real clock closing.

use std::time::{Duration, Instant};

use super::instance_metric_publication::{
    datapoints, ec2_ok, emulator, launch, now_secs, p, poll_until_reported, Datapoint,
    FIVE_MINUTES, MINUTE,
};

/// How long the poll below keeps asking. Generous: the reading it waits for is owed at the first
/// 1-minute boundary after the move settles, so this is several times the work and still lets a
/// broken case fail rather than hang.
const OFF_GRID_DEADLINE: Duration = Duration::from_secs(300);

/// How long the poll waits between asks — short beside the cadence it is watching, so what the
/// case measures is the series and not the polling.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// How wide a range the series is read over: wide enough to cover every window the instance could
/// have published a reading of since it launched.
const RANGE_MINUTES: i64 = 40;

/// Rule: once `MonitorInstances` has settled, the instance's `CPUUtilization` series carries a
/// stamp off the 5-minute grid — which only a 1-minute window can produce, and which the series
/// carried none of while detailed monitoring was off — and a client sees it without calling
/// Amazon EC2 again.
#[tokio::test]
async fn the_settled_move_is_observable_to_a_client_that_only_reads_the_series() {
    let case = "detailed monitoring, watched from the metric store alone";
    let (router, _engine) = emulator();
    let instance_id = launch(&router, case, 1).await.remove(0);
    poll_until_reported(&router, case, &instance_id, "running", "disabled").await;
    // The control: `Monitoring` was omitted from the launch, so every reading the series holds so
    // far is a reading of a 5-minute window and begins on that grid.
    let range = || (now_secs() - RANGE_MINUTES * MINUTE, now_secs() + 10 * MINUTE);
    let (start, end) = range();
    let before = datapoints(&router, case, &instance_id, "CPUUtilization", start, end).await;
    for reading in &before {
        assert_eq!(
            reading.at.rem_euclid(FIVE_MINUTES),
            0,
            "case {case:?}: a 5-minute window begins on the 5-minute grid, got {reading:?}"
        );
    }

    ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", instance_id.clone())],
    )
    .await;
    poll_until_reported(&router, case, &instance_id, "running", "enabled").await;
    // The last call to EC2 of this case: from here the series is read, and nothing else. The
    // reading waited for is owed at the first 1-minute boundary the clock passes from here, so
    // what the poll waits for is one minute of the clock and not a period of the cadence the
    // move replaced.
    let moved_at = now_secs();

    let deadline = Instant::now() + OFF_GRID_DEADLINE;
    loop {
        let (start, end) = range();
        let readings = datapoints(&router, case, &instance_id, "CPUUtilization", start, end).await;
        let off_grid: Vec<&Datapoint> = readings
            .iter()
            .filter(|reading| reading.at.rem_euclid(FIVE_MINUTES) != 0)
            .collect();
        if let Some(reading) = off_grid.first() {
            assert_eq!(
                reading.unit, "Percent",
                "case {case:?}: CPUUtilization is a percentage, got {reading:?}"
            );
            assert_eq!(
                reading.at.rem_euclid(MINUTE),
                0,
                "case {case:?}: a 1-minute window begins on a whole minute, got {reading:?}"
            );
            assert!(
                reading.at >= moved_at - 2 * MINUTE,
                "case {case:?}: the 1-minute windows are the ones the settled move selected, so \
                 this reading measures a window about the instant it settled at ({moved_at}), \
                 got {reading:?}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: waited for a stamp off the {FIVE_MINUTES}-second grid after the move \
             settled at {moved_at} and the series carried {readings:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

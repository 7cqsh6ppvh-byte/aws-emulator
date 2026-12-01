// SPDX-License-Identifier: CC0-1.0

//! What the series of an instance under detailed monitoring carries on the WALL clock, read the
//! way a client reads it: the invariants every reading of it holds, whichever of them the clock
//! has published by the time the series is read.
//!
//! THE RULE: each datapoint of an instance's `AWS/EC2` series is one reading of one window of the
//! cadence the instance's monitoring state selects, carrying the instant that window BEGINS —
//! "The time stamp used for the data point" (`Datapoint$Timestamp`) — in that metric's own unit
//! and dimensioned on exactly `{InstanceId}`. So whatever the series holds when it is read: every
//! stamp is a boundary of that cadence, none is ahead of the clock (a window the clock is still
//! inside has not been measured yet), each stands for the one observation taken of its window,
//! and the undimensioned metric of the same name holds nothing, because "a metric is uniquely
//! defined by a name, a namespace, and zero or more dimensions".
//!
//! Beside [`super::zz_probe_live_switch`], which waits for the finer cadence to APPEAR after the
//! move: this one asserts what the readings published by then are, and that reading them again
//! answers the same series — a report of a series is not a write to it. It keeps the wall clock
//! for the same reason that suite does, and is named to sort beside it.

use std::time::{Duration, Instant};

use super::instance_metric_publication::{
    cloudwatch_ok, datapoints, ec2_ok, emulator, launch, now_secs, p, poll_until_reported,
    Datapoint, INSTANCE_ID_DIMENSION, MINUTE, NAMESPACE,
};

use serde_json::json;

/// The metric the invariants below are asserted of, and the unit it is measured in: "the
/// percentage of allocated EC2 compute units that are currently in use on the instance" (Amazon
/// EC2 User Guide, instance metrics).
const METRIC: (&str, &str) = ("CPUUtilization", "Percent");

/// How wide a range the series is read over: wide enough to cover every window the instance could
/// have published a reading of since it launched.
const RANGE_MINUTES: i64 = 40;

/// How long the poll below keeps asking for the first reading. Generous: under detailed monitoring
/// the first one is owed at the first 1-minute boundary after the guest came up, so this is several
/// times the work and still lets a broken case fail rather than hang.
const FIRST_READING_DEADLINE: Duration = Duration::from_secs(300);

/// How long it waits between asks.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Rule: every reading an instance's series carries is one observation of one window of its
/// cadence, stamped with that window's own start, in that metric's unit and under that instance's
/// dimension alone — and reading the series does not change it.
#[tokio::test]
async fn every_reading_the_series_carries_measures_a_window_that_has_closed() {
    let case = "an instance under detailed monitoring, read from the metric store";
    let (router, _engine) = emulator();
    let instance_id = launch(&router, case, 1).await.remove(0);
    ec2_ok(
        &router,
        case,
        "MonitorInstances",
        &[p("InstanceId.1", instance_id.clone())],
    )
    .await;
    poll_until_reported(&router, case, &instance_id, "running", "enabled").await;

    let (start, end) = (now_secs() - RANGE_MINUTES * MINUTE, now_secs() + MINUTE);
    // At least one reading, so every invariant below is asserted of something: under detailed
    // monitoring the first one is owed at the first 1-minute boundary after the guest came up, and
    // the poll waits for that CONDITION rather than for a span of time.
    let deadline = Instant::now() + FIRST_READING_DEADLINE;
    let readings: Vec<Datapoint> = loop {
        let readings = datapoints(&router, case, &instance_id, METRIC.0, start, end).await;
        if !readings.is_empty() {
            break readings;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: waited for the first reading of {} and the series carried none",
            METRIC.0
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    for reading in &readings {
        assert_eq!(
            reading.unit, METRIC.1,
            "case {case:?}: expected the unit {:?}, got {reading:?}",
            METRIC.1
        );
        assert_eq!(
            reading.at.rem_euclid(MINUTE),
            0,
            "case {case:?}: a window of either cadence begins on a whole minute, got {reading:?}"
        );
        assert!(
            reading.at <= now_secs(),
            "case {case:?}: a reading measures the window its stamp begins, so that instant must \
             have passed, got {reading:?}"
        );
        assert_eq!(
            reading.sample_count, 1.0,
            "case {case:?}: a window holds the one reading taken of it, got {reading:?}"
        );
        assert!(
            reading.average.is_finite(),
            "case {case:?}: a datapoint must carry a measurement, got {reading:?}"
        );
    }

    // Reading the series again answers the same readings: a report of what was measured is not a
    // write to it. A reading of a window that closed BETWEEN the two reads may have joined them,
    // which is the clock's own doing, so what must hold is that none of the first read's readings
    // changed or went away.
    let again: Vec<Datapoint> =
        datapoints(&router, case, &instance_id, METRIC.0, start, end).await;
    for reading in &readings {
        assert!(
            again.contains(reading),
            "case {case:?}: expected {reading:?} to still be in the series on a second read of \
             the same range, which carried {again:?}"
        );
    }

    // Dimensioned on exactly that instance: the same read with no dimension at all names a
    // different metric identity, which nothing published into.
    let undimensioned = cloudwatch_ok(
        &router,
        case,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": METRIC.0,
            "StartTime": start,
            "EndTime": end,
            "Period": MINUTE,
            "Statistics": ["Average"],
        }),
    )
    .await;
    assert_eq!(
        undimensioned["Datapoints"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: the series is dimensioned on {INSTANCE_ID_DIMENSION} alone, so the \
         undimensioned metric holds nothing, got {undimensioned}"
    );
}

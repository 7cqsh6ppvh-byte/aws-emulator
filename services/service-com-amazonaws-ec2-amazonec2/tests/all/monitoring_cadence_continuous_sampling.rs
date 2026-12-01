// SPDX-License-Identifier: CC0-1.0

//! What a CLIENT that keeps sampling an instance's series sees of the readings the clock owes, and
//! what ASKING for them may and may not change.
//!
//! THE RULE: the readings of an instance's `AWS/EC2` series are owed to the CLOCK — a period that
//! has closed has been measured whether or not anybody called — so every reading already due at an
//! instant is in the series by the time anything READS it, and asking for them again adds none:
//! one window of one series holds ONE reading however often the publishers are asked. That is what
//! makes a metric read a report and not a write: a client polling a series watches it advance with
//! the clock rather than with its own polling.
//!
//! The service that owes those readings is not the service a client reads them from — a client
//! watching an instance's utilisation calls Amazon CloudWatch and nothing of Amazon EC2 — so this
//! service records what it owes in the engine's register of due-datapoint publishers
//! ([`service_common::due_metric_publishers`]) when it is mounted, and the service that answers a
//! metric read asks that register before it answers. Both halves are asserted here: that mounting
//! records the publisher, and that asking it leaves each window of an already-sampled span exactly
//! as the sampler left it.

use service_common::due_metric_publishers::DueMetricPublishers;

use super::instance_metric_publication::{
    datapoints, emulator, launch, now_secs, poll_until_reported, sample_at, Datapoint, FIVE_MINUTES,
    MINUTE,
};

/// How often the span below is sampled: the tick a sampler looks at the store on.
const TICK: i64 = 5;

/// How many minutes of it are sampled, so the span holds more than one window of the 5-minute
/// cadence the launch below publishes at.
const SPAN_MINUTES: i64 = 11;

/// The start of the `period`-wide window `at` falls in.
fn window_start(at: i64, period: i64) -> i64 {
    at - at.rem_euclid(period)
}

/// Rule: mounting this service records it as a publisher that owes `AWS/EC2` datapoints to the
/// clock, so the service that answers a metric read can ask for the readings each instance's
/// cadence has already made due.
#[tokio::test]
async fn mounting_the_service_records_what_it_owes_the_clock() {
    let case = "an engine this service is mounted on";
    let (_router, engine) = emulator();
    let register = DueMetricPublishers::of(&*engine).expect("the engine vends the register");
    let owners = register.owners();
    assert!(
        !owners.is_empty(),
        "case {case:?}: expected this service to record the series it owes, got {owners:?}"
    );
}

/// Rule: asking for what the clock owes publishes the readings of the windows that have closed and
/// nothing else — so a span already sampled is unchanged by the asking, each of its windows holds
/// the one reading taken of it, and reading the series does not change what a later reader sees.
#[tokio::test]
async fn asking_for_the_owed_readings_leaves_one_reading_per_window() {
    let case = "a sampled span, with the publishers asked twice over it";
    let (router, engine) = emulator();
    let register = DueMetricPublishers::of(&*engine).expect("the engine vends the register");
    let instance_id = launch(&router, case, 1).await.remove(0);
    poll_until_reported(&router, case, &instance_id, "running", "disabled").await;

    // A span of the sampler's own clock, ahead of the wall clock so the only readings inside it are
    // the ones this case took: `Monitoring` was omitted from the launch, so its windows are the
    // 5-minute ones.
    let base = window_start(now_secs(), FIVE_MINUTES) + FIVE_MINUTES;
    let mut at = base;
    while at < base + SPAN_MINUTES * MINUTE {
        sample_at(&engine, at);
        at += TICK;
    }
    let window = (base, base + 2 * FIVE_MINUTES);
    let sampled: Vec<Datapoint> = datapoints(
        &router,
        case,
        &instance_id,
        "CPUUtilization",
        window.0,
        window.1,
    )
    .await;
    assert!(
        !sampled.is_empty(),
        "case {case:?}: the sampled span must carry the readings its windows owe, got {sampled:?}"
    );
    for reading in &sampled {
        assert_eq!(
            reading.sample_count, 1.0,
            "case {case:?}: a window holds the one reading taken of it, got {reading:?}"
        );
        assert_eq!(
            reading.at.rem_euclid(FIVE_MINUTES),
            0,
            "case {case:?}: a 5-minute window begins on the 5-minute grid, got {reading:?}"
        );
    }

    // What the service answering a metric read does, done twice: each pass publishes what the
    // instances' own stored due instants have already made due — which, for the windows of the span
    // above, is nothing further.
    register.publish_due(&engine);
    register.publish_due(&engine);
    let again: Vec<Datapoint> = datapoints(
        &router,
        case,
        &instance_id,
        "CPUUtilization",
        window.0,
        window.1,
    )
    .await;
    assert_eq!(
        again, sampled,
        "case {case:?}: asking for the owed readings must leave each window of an already-sampled \
         span exactly as the sampler left it"
    );
}

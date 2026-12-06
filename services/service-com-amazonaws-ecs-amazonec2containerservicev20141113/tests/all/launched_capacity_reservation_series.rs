// SPDX-License-Identifier: CC0-1.0

//! The READING behind the `AWS/ECS` reservation series a cluster publishes of the capacity its
//! container instances registered: how long one wait of a container OCCUPYING that capacity may
//! spend of this emulator's wall clock.
//!
//! RULE under test: **a wait a container's program names is spent — the program has not ended
//! while one of its waits is outstanding, so neither has the container nor its task's hold on
//! the host it was placed on — and the wall clock one wait may spend is bounded by this emulator
//! and never by the request. For a container occupying a container instance's capacity that
//! bound is stated in the PERIODS that capacity is reported over
//! (`state::PUBLISH_INTERVAL`, the cadence Amazon ECS publishes a cluster's reservation of it
//! at), never below the span this emulator gives a standalone task's work
//! (`state::CONTAINER_WORK_SPAN`), never above the wait itself, and never NARROWER than the
//! reading a container holding no host's capacity takes (`state::wait_ceiling`).** That is what
//! lets a client reading the capacity — the host's `remainingResources`, the share of the
//! cluster's registered resources the tasks placed on it reserve, the reservation of the
//! capacity provider behind it — wait for a whole period to CLOSE and still find the task
//! holding the host, instead of reading an idle cluster whose only task is already gone.
//!
//! The reading is `state::hosted_capacity_wait_ceiling`, a pure function of the seconds the wait
//! named, so this suite asserts it directly; what it means end to end — a task that goes on
//! holding its host's capacity, and a cluster that goes on publishing the share it holds — is
//! pinned in [`crate::hosted_capacity_holds_its_reservation`].
//!
//! The rows span what the rule generalises over: a wait SHORTER than the work span, one at it,
//! the tens-of-seconds band where the two readings part company, the minutes-long band a
//! long-lived workload is written in, and waits far beyond the cap — plus the invariants over a
//! sweep of the whole range.

use std::time::Duration;

use service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::{
    hosted_capacity_wait_ceiling, wait_ceiling, CONTAINER_WORK_SPAN, PUBLISH_INTERVAL,
};

/// How many published periods the longest such wait may spend.
///
/// Written out here rather than imported, so a change to the cap is a change this suite reports
/// instead of one it follows.
const CAP_PERIODS: u32 = 5;

/// One row of the reading table: the seconds a wait names, and the wall clock one wait of it
/// may spend in a container that is occupying a container instance's capacity.
struct Reading {
    case: &'static str,
    stated_millis: u64,
    spends_millis: u64,
}

/// The table. Its expectations are computed from the documented reading — a third of the
/// seconds named, held between one work span (`state::CONTAINER_WORK_SPAN`, 3 s) and
/// [`CAP_PERIODS`] publish periods of the series the capacity is reported on
/// (`state::PUBLISH_INTERVAL`, 60 s), and never above the wait itself — rather than read back
/// off the implementation.
const READINGS: &[Reading] = &[
    Reading {
        case: "a wait of no seconds at all",
        stated_millis: 0,
        spends_millis: 0,
    },
    Reading {
        // Below the floor: a wait of a second costs a second, because the reading is a CEILING
        // and never a stretch.
        case: "a wait of one second",
        stated_millis: 1_000,
        spends_millis: 1_000,
    },
    Reading {
        case: "a wait of exactly one work span",
        stated_millis: 3_000,
        spends_millis: 3_000,
    },
    Reading {
        case: "a wait of six seconds",
        stated_millis: 6_000,
        spends_millis: 3_000,
    },
    Reading {
        case: "a wait of thirty seconds",
        stated_millis: 30_000,
        spends_millis: 10_000,
    },
    Reading {
        // Past the span a container holding no host's capacity is given: a client reading the
        // host's capacity has to wait for a whole period to close before it can read one at all.
        case: "a wait of two minutes",
        stated_millis: 120_000,
        spends_millis: 40_000,
    },
    Reading {
        case: "a wait of ten minutes",
        stated_millis: 600_000,
        spends_millis: 200_000,
    },
    Reading {
        // At the cap: three times the cap in seconds named.
        case: "a wait of fifteen minutes",
        stated_millis: 900_000,
        spends_millis: 300_000,
    },
    Reading {
        case: "a wait of half an hour",
        stated_millis: 1_800_000,
        spends_millis: 300_000,
    },
    Reading {
        case: "a wait of an hour",
        stated_millis: 3_600_000,
        spends_millis: 300_000,
    },
    Reading {
        case: "a wait of a day",
        stated_millis: 86_400_000,
        spends_millis: 300_000,
    },
];

/// RULE: the wall clock ONE wait of a container occupying a container instance's capacity may
/// spend is ordered by the seconds it named, floored at one work span, capped in the periods
/// that capacity is published over, and never above the wait itself — and never NARROWER than
/// the span a container holding no host's capacity is given.
#[test]
fn one_wait_of_a_hosted_container_spends_the_span_the_published_period_bounds() {
    let floor = CONTAINER_WORK_SPAN;
    let cap = PUBLISH_INTERVAL * CAP_PERIODS;
    for row in READINGS {
        let case = row.case;
        let stated = Duration::from_millis(row.stated_millis);
        let spends = hosted_capacity_wait_ceiling(stated);
        assert_eq!(
            spends,
            Duration::from_millis(row.spends_millis),
            "case {case:?}: expected one wait of {stated:?} to spend {}ms, got {spends:?}",
            row.spends_millis
        );
        assert!(
            spends <= stated && spends <= cap,
            "case {case:?}: a wait may spend neither more than it named nor more than {cap:?}, \
             got {spends:?}"
        );
        assert!(
            spends >= floor.min(stated),
            "case {case:?}: a wait at or above one work span spends at least {floor:?}, got \
             {spends:?}"
        );
        assert!(
            spends >= wait_ceiling(stated),
            "case {case:?}: a container holding a host's capacity is never read over a narrower \
             window than one holding none, got {spends:?} against {:?}",
            wait_ceiling(stated)
        );
    }
}

/// RULE, as an invariant over the whole range rather than over the table alone: the reading
/// never answers more than the wait named or more than the cap, never falls as the wait grows,
/// and is never below the reading a container holding no host's capacity takes.
#[test]
fn the_hosted_reading_is_bounded_and_never_falls_as_the_wait_grows() {
    let cap = PUBLISH_INTERVAL * CAP_PERIODS;
    let mut previous = Duration::ZERO;
    // A sweep from nothing to well past the cap, in steps far finer than one work span.
    for step in 0..=1_000_u64 {
        let stated = Duration::from_millis(step * 2_000);
        let spends = hosted_capacity_wait_ceiling(stated);
        assert!(
            spends <= stated && spends <= cap,
            "case a wait of {stated:?}: may spend neither more than it named nor more than \
             {cap:?}, got {spends:?}"
        );
        assert!(
            spends >= previous,
            "case a wait of {stated:?}: a longer wait may never spend less, got {spends:?} after \
             {previous:?}"
        );
        assert!(
            spends >= wait_ceiling(stated),
            "case a wait of {stated:?}: never narrower than {:?}, got {spends:?}",
            wait_ceiling(stated)
        );
        previous = spends;
    }
    assert_eq!(
        previous, cap,
        "the sweep must reach the cap {cap:?}, got {previous:?}"
    );
}

/// RULE (the contrast): the two readings part company exactly where the window a client is
/// watching over does — a container holding no host's capacity is read over seconds, one
/// holding a host's over whole published periods — and they agree on every wait short enough
/// for neither cap to bind.
#[test]
fn the_two_readings_agree_until_the_narrower_cap_binds() {
    // Short waits: both readings are the ordered span, so they are the same reading.
    for seconds in [0_u64, 1, 3, 6, 30, 60, 90] {
        let stated = Duration::from_secs(seconds);
        let hosted = hosted_capacity_wait_ceiling(stated);
        let unhosted = wait_ceiling(stated);
        assert_eq!(
            hosted, unhosted,
            "case \"a wait of {seconds}s\": expected both readings to be the ordered span, got \
             {hosted:?} against {unhosted:?}"
        );
    }
    // And a wait of minutes: the hosted reading outlives the other by more than one published
    // period, which is what a client that has to wait for a period to close needs of it.
    for seconds in [120_u64, 600, 1_700, 3_600] {
        let stated = Duration::from_secs(seconds);
        let hosted = hosted_capacity_wait_ceiling(stated);
        let unhosted = wait_ceiling(stated);
        assert!(
            hosted > unhosted,
            "case \"a wait of {seconds}s\": expected the hosted reading to outlive the other, \
             got {hosted:?} against {unhosted:?}"
        );
    }
    let hour = Duration::from_secs(3_600);
    assert!(
        hosted_capacity_wait_ceiling(hour) >= wait_ceiling(hour) + PUBLISH_INTERVAL * 2,
        "case \"a wait of an hour\": expected the hosted reading to cover the two periods a \
         client waits out to read one closed one, got {:?} against {:?}",
        hosted_capacity_wait_ceiling(hour),
        wait_ceiling(hour)
    );
}

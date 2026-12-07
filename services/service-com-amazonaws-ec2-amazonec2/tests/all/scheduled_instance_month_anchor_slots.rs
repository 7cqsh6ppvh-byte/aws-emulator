// SPDX-License-Identifier: CC0-1.0

//! The day of the month a Scheduled Instance's monthly schedule comes round on, where the
//! month is too short to hold it.
//!
//! RULE: a monthly recurrence that names no `OccurrenceDays` is anchored on the day of the
//! month the TERM started on, and a month that is too short to have that day holds its slot
//! on that month's LAST day — so every `interval`th month of the term holds exactly the one
//! slot the schedule's frequency promises, whatever day of the month the term began on.
//! "The interval quantity. The interval unit depends on the value of `frequency`"
//! (`ScheduledInstanceRecurrence$Interval`, from
//! `smithy_query(query="shape",shape="ScheduledInstanceRecurrence")`), so a term that starts
//! on the 29th, 30th or 31st cannot drop a short month out of a schedule that comes round
//! every month, every second month or every third one.
//!
//! The complement, unchanged and pinned here too: a day the request itself NAMED
//! (`OccurrenceDays`, "for a monthly schedule, this is one or more days of the month (1-31)")
//! is the day the slot falls on, and a month that does not have it holds NO slot — a schedule
//! on the 31st skips February rather than sliding to the 28th, because the caller named the
//! day rather than a cadence.
//!
//! This suite reads the derivation directly
//! (`state::scheduled_instance_slot_boundaries`), which is the one place every report of a
//! purchase takes its two timeline members from, and hands it the instant to answer at. Both
//! the term's start and that instant are therefore fixed values rather than offsets from the
//! host clock, so every row means the same thing on every day of every year it is run on;
//! `crate::scheduled_instances` covers the same members over the wire at the clock's own
//! instant. The rows differ along what the rule generalises over: the day of the month the
//! term starts on (the 15th, the 29th, the 30th, the 31st), the length of the month the next
//! slot falls in (28, 29 in a leap year, 30, 31 days), the interval (every month, every second,
//! every third) and whether the schedule names its day at all.

use ::chrono::NaiveDate;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec,
};

/// The zone the purchases are bought in; the derivation under test reads none of the capacity
/// members, so one zone serves every row.
const ZONE: &str = "us-west-2a";

/// The slot every row buys, in hours, so the previous slot's end is the slot start plus this.
const SLOT_HOURS: i32 = 6;

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The instant `year-month-day` at 10:00 UTC, in seconds since the Unix epoch: the time of day
/// every row's term starts at, which is the time of day its slots fall at.
fn at(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(10, 0, 0))
        .expect("a date the calendar has")
        .and_utc()
        .timestamp()
}

/// One row: a monthly schedule whose term starts at `term_start`, read at `read_at`, whose next
/// slot must start at `expects`.
struct Row {
    case: &'static str,
    /// The day the term starts: `(year, month, day)`.
    term_start: (i32, u32, u32),
    /// Every `interval`th month of the term holds the schedule's slot.
    interval: i32,
    /// The days of the month the schedule names, or none at all for a schedule anchored on the
    /// term's own day.
    days: &'static [i32],
    /// The instant the timeline is read at: `(year, month, day)`, at the same time of day.
    read_at: (i32, u32, u32),
    /// The day the next slot must start on: `(year, month, day)`.
    expects: (i32, u32, u32),
}

/// The rows the rule is asserted over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The anchor the calendar always has: nothing to clamp, and the baseline the
            // clamped rows are read against.
            case: "a term starting on the 15th, read in the month it started",
            term_start: (2027, 1, 15),
            interval: 1,
            days: &[],
            read_at: (2027, 1, 16),
            expects: (2027, 2, 15),
        },
        Row {
            case: "a term starting on the 31st, whose next month has 28 days",
            term_start: (2027, 1, 31),
            interval: 1,
            days: &[],
            read_at: (2027, 2, 1),
            expects: (2027, 2, 28),
        },
        Row {
            case: "a term starting on the 31st, whose next month has 29 days in a leap year",
            term_start: (2028, 1, 31),
            interval: 1,
            days: &[],
            read_at: (2028, 2, 1),
            expects: (2028, 2, 29),
        },
        Row {
            case: "a term starting on the 31st, whose next month has 30 days",
            term_start: (2027, 3, 31),
            interval: 1,
            days: &[],
            read_at: (2027, 4, 1),
            expects: (2027, 4, 30),
        },
        Row {
            case: "a term starting on the 31st, whose next month has 31 days",
            term_start: (2027, 7, 31),
            interval: 1,
            days: &[],
            read_at: (2027, 8, 1),
            expects: (2027, 8, 31),
        },
        Row {
            case: "a term starting on the 30th, whose next month has 28 days",
            term_start: (2027, 1, 30),
            interval: 1,
            days: &[],
            read_at: (2027, 2, 1),
            expects: (2027, 2, 28),
        },
        Row {
            case: "a term starting on the 29th, whose next month has 28 days",
            term_start: (2027, 1, 29),
            interval: 1,
            days: &[],
            read_at: (2027, 2, 1),
            expects: (2027, 2, 28),
        },
        Row {
            case: "a term starting on the 29th, whose next month has 29 days in a leap year",
            term_start: (2028, 1, 29),
            interval: 1,
            days: &[],
            read_at: (2028, 2, 1),
            expects: (2028, 2, 29),
        },
        Row {
            // Every second month: the clamp holds for an interval that is not one, so the
            // cadence the frequency promises is kept.
            case: "every second month from a term starting on the 31st",
            term_start: (2026, 12, 31),
            interval: 2,
            days: &[],
            read_at: (2027, 1, 1),
            expects: (2027, 2, 28),
        },
        Row {
            // The row the recorded timeline check walks: a quarterly schedule whose third
            // month after the start is a short one still holds its slot.
            case: "every third month from a term starting on the 29th",
            term_start: (2026, 11, 29),
            interval: 3,
            days: &[],
            read_at: (2026, 12, 7),
            expects: (2027, 2, 28),
        },
        Row {
            // The complement: a day the REQUEST named is the day, and a month without it holds
            // no slot at all, so the next slot is a month further on.
            case: "a schedule the request anchored on the 31st skips a month without one",
            term_start: (2027, 1, 31),
            interval: 1,
            days: &[31],
            read_at: (2027, 2, 1),
            expects: (2027, 3, 31),
        },
        Row {
            // A named day every month has is served by the month it names, unclamped.
            case: "a schedule the request anchored on the 5th",
            term_start: (2027, 1, 31),
            interval: 1,
            days: &[5],
            read_at: (2027, 2, 6),
            expects: (2027, 3, 5),
        },
    ]
}

#[test]
fn a_monthly_schedule_falls_on_the_last_day_of_a_month_too_short_for_its_anchor() {
    for row in rows() {
        let case = row.case;
        let term_start = at(row.term_start.0, row.term_start.1, row.term_start.2);
        let engine = engine::InMemoryEngine::new();
        let store = engine.state::<Ec2State>();

        // Stored through the store's own writer, so the recurrence under test is the one a
        // purchase is held in rather than one this suite made up.
        let id = {
            let mut guard = store.lock();
            guard
                .insert_scheduled_instance(ScheduledInstanceSpec {
                    availability_zone: ZONE.to_string(),
                    instance_type: "c4.large".to_string(),
                    platform: "Linux/UNIX".to_string(),
                    network_platform: "EC2-VPC".to_string(),
                    instance_count: 1,
                    hourly_price: "0.095".to_string(),
                    slot_duration_in_hours: SLOT_HOURS,
                    recurrence: ScheduledInstanceRecurrence {
                        frequency: Some("Monthly".to_string()),
                        interval: Some(row.interval),
                        occurrence_day_set: (!row.days.is_empty()).then(|| row.days.to_vec()),
                        occurrence_relative_to_end: Some(false),
                        occurrence_unit: (!row.days.is_empty())
                            .then(|| "DayOfMonth".to_string()),
                    },
                    term_start_secs: term_start,
                    purchased_at_secs: term_start - SECONDS_PER_DAY,
                })
                .unwrap_or_else(|| panic!("case {case:?}: the purchase must be stored"))
        };

        let guard = store.lock();
        let record = guard
            .scheduled_instances
            .get(&id)
            .unwrap_or_else(|| panic!("case {case:?}: the stored purchase must be readable"));
        let read_at = at(row.read_at.0, row.read_at.1, row.read_at.2);
        let (next, previous_end) = scheduled_instance_slot_boundaries(record, read_at);

        let expected = at(row.expects.0, row.expects.1, row.expects.2);
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected} \
             ({:?}), got {next:?}",
            row.expects
        );
        // Every slot falls at the time of day the term started at, which is what makes the
        // instant above the slot's own and not merely its date.
        assert_eq!(
            (expected - term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {expected} \
             against a term starting at {term_start}"
        );
        // The slot the term started with has already run, so the previous end is a slot's
        // length after a start the term holds and never after the one still to come.
        let previous_end = previous_end
            .unwrap_or_else(|| panic!("case {case:?}: the term's first slot has already run"));
        assert!(
            previous_end >= term_start + i64::from(SLOT_HOURS) * SECONDS_PER_HOUR
                && previous_end < expected,
            "case {case:?}: expected the end of a slot already started, got {previous_end} \
             against a term starting at {term_start} and a next slot at {expected}"
        );
    }
}

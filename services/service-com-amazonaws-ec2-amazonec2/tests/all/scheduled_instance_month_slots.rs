// SPDX-License-Identifier: CC0-1.0

//! Which months a MONTHLY Scheduled Instance schedule puts a slot in, over a clock this suite
//! chooses rather than the host's — so the rule is asserted on the calendar cases a given run
//! of the wall clock would never reach.
//!
//! The rule: a monthly schedule comes round in every `Interval`th month of its term, so a
//! schedule that names no occurrence day — whose slot is "the same day of the month the term
//! started on" — puts that slot on the last day of a month too short to hold that day, rather
//! than skipping the month. The count a purchase is billed for is the months of the term over
//! the interval ([`ec2::state::scheduled_instance_occurrences_per_year`]), so a skipped month
//! would mean a term that charges for a slot the timeline never reports. A schedule that NAMES
//! days of the month is the other reading the same member publishes — there the day (1-31) is
//! what was selected, so a month without it holds no slot at all.
//!
//! The end-to-end report of these two members, over the wall clock, is
//! `tests/all/scheduled_instances.rs`; this suite drives
//! [`ec2::state::scheduled_instance_slot_boundaries`] directly because the instant of the read
//! is what decides which month the answer falls in.

use ::chrono::{NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
    SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The instant `date` at `hour`:00 UTC, in seconds since the Unix epoch.
fn at(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| panic!("{year}-{month:02}-{day:02} is a date of the calendar"));
    let at: NaiveDateTime = date
        .and_hms_opt(hour, 0, 0)
        .unwrap_or_else(|| panic!("{hour}:00:00 is a time of day"));
    at.and_utc().timestamp()
}

/// A monthly recurrence of `interval` months naming `days` of the month, or none at all.
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One stored purchase whose term starts at `term_start_secs` on `recurrence`.
fn record(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-month-slots".to_string(),
        spec: ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: 6,
            recurrence,
            term_start_secs,
            purchased_at_secs: term_start_secs - SECONDS_PER_DAY,
        },
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 0,
    }
}

#[test]
fn a_month_too_short_for_the_terms_own_day_holds_the_slot_on_its_last_day() {
    // (case, the term's start, the interval in months, the instant of the read, the next slot
    // the read must report)
    //
    // The rows span the days a month can be short of — the 29th, the 30th and the 31st — the
    // February of a leap year and of a common one, a 30-day month, an interval of one month and
    // of several, and a day every month has, which no clamp may move.
    let rows: Vec<(&str, i64, i32, i64, i64)> = vec![
        (
            "a term starting on the 31st, read in a 28-day February",
            at(2027, 1, 31, 9),
            1,
            at(2027, 2, 10, 9),
            at(2027, 2, 28, 9),
        ),
        (
            "a term starting on the 31st, read in a leap February",
            at(2028, 1, 31, 9),
            1,
            at(2028, 2, 10, 9),
            at(2028, 2, 29, 9),
        ),
        (
            "a term starting on the 30th, read in a 28-day February",
            at(2027, 1, 30, 17),
            1,
            at(2027, 2, 1, 17),
            at(2027, 2, 28, 17),
        ),
        (
            "a term starting on the 29th, read in a 28-day February",
            at(2027, 1, 29, 0),
            1,
            at(2027, 2, 1, 0),
            at(2027, 2, 28, 0),
        ),
        (
            "a term starting on the 31st, read before a 30-day month",
            at(2027, 3, 31, 12),
            1,
            at(2027, 4, 1, 12),
            at(2027, 4, 30, 12),
        ),
        (
            "every third month from a term starting on the 30th",
            at(2026, 11, 30, 8),
            3,
            at(2027, 1, 1, 8),
            // November + 3 months is February, which is short of the 30th.
            at(2027, 2, 28, 8),
        ),
        (
            "a day every month has is reported as it stands",
            at(2027, 1, 20, 6),
            1,
            at(2027, 2, 1, 6),
            at(2027, 2, 20, 6),
        ),
    ];

    for (case, term_start, interval, read_at, expected) in rows {
        let (next, previous) = scheduled_instance_slot_boundaries(
            &record(term_start, monthly(interval, &[])),
            read_at,
        );
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected}, got {next:?}"
        );
        // The slot that has already run is the term's own first one, so the read reports its
        // end rather than nothing: the clamp moves no earlier slot.
        assert_eq!(
            previous,
            Some(term_start + 6 * SECONDS_PER_HOUR),
            "case {case:?}: expected the end of the term's first slot, got {previous:?}"
        );
    }
}

#[test]
fn a_named_day_a_month_does_not_have_is_no_slot_in_that_month() {
    // The other reading of the same member: the request NAMED a day of the month, so a month
    // without that day holds no slot and the next one is in the following month that has it.
    // Rows span the three days a month can lack and an interval longer than one month.
    let rows: Vec<(&str, i64, i32, i32, i64, i64)> = vec![
        (
            "the 31st, read in a 28-day February",
            at(2027, 1, 15, 9),
            1,
            31,
            at(2027, 2, 1, 9),
            at(2027, 3, 31, 9),
        ),
        (
            "the 30th, read in a 28-day February",
            at(2027, 1, 15, 9),
            1,
            30,
            at(2027, 2, 1, 9),
            at(2027, 3, 30, 9),
        ),
        (
            "the 29th, read in a leap February",
            at(2028, 1, 15, 9),
            1,
            29,
            at(2028, 2, 1, 9),
            at(2028, 2, 29, 9),
        ),
        (
            "the 31st, every second month from a January term",
            at(2027, 1, 15, 9),
            2,
            31,
            at(2027, 2, 1, 9),
            // January, March, May …: the even months February and April hold no 31st, and
            // neither is an interval month here.
            at(2027, 3, 31, 9),
        ),
    ];

    for (case, term_start, interval, day, read_at, expected) in rows {
        let (next, _) = scheduled_instance_slot_boundaries(
            &record(term_start, monthly(interval, &[day])),
            read_at,
        );
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected}, got {next:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! A monthly scheduled-instance schedule that names no occurrence day keeps a slot in EVERY
//! month of its term.
//!
//! RULE: the slots of a monthly recurrence that names no `OccurrenceDays` fall on the day of
//! the month the term started on, one in every period the interval selects — and a month that
//! is shorter than that day holds its slot on that month's LAST day, because there is no 31st
//! of April. A month cannot drop out of the schedule: `ScheduledInstance$NextSlotStartTime` is
//! "the time for the next schedule to start", and a schedule that recurs monthly has a next
//! start in the next month it recurs in.
//!
//! The contrast, unchanged by this rule, is a recurrence that NAMES its days: "for a monthly
//! schedule, this is one or more days of the month (1-31)"
//! (`ScheduledInstanceRecurrenceRequest$OccurrenceDays`), and a named day a shorter month does
//! not have is no slot in that month at all — the schedule then skips to the next month that
//! has that day.
//!
//! The derivation takes the instant it reports about as an argument
//! ([`ec2::state::scheduled_instance_slot_boundaries`], the one the read
//! `DescribeScheduledInstances` serves is derived by), so the rows below drive it at CHOSEN
//! instants rather than at the host's clock: the rule is about particular calendar months, and
//! a test that waited for the host to be in one of them would pass only in some months of the
//! year. The wire path over the same derivation is covered by the sibling suite
//! [`super::scheduled_instances`].

use ::chrono::NaiveDate;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
};

/// The term a purchase covers, in days — [`ec2::state`]'s own
/// `SCHEDULED_INSTANCE_TERM_DURATION_DAYS`, which every row's term end is derived from.
const TERM_DURATION_IN_DAYS: i64 = 365;

/// The hour of the day every row's term starts at, so a slot's reported instant carries the
/// term's own time of day as well as its date.
const TERM_START_HOUR: u32 = 12;

/// The UTC instant of `year-month-day` at `hour`, as the store keeps instants (seconds).
fn at(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| panic!("{year}-{month}-{day} is a date"))
        .and_hms_opt(hour, 0, 0)
        .unwrap_or_else(|| panic!("{hour}:00 is a time of day"))
        .and_utc()
        .timestamp()
}

/// A monthly recurrence repeating every `interval` months, on the days it names — or, where it
/// names none, on the day the term started on.
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One stored purchase whose term starts at `term_start_secs` and repeats on `recurrence`.
fn purchase(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "si-0123456789abcdef0".to_string(),
        term_end_secs: term_start_secs + TERM_DURATION_IN_DAYS * 24 * 60 * 60,
        total_scheduled_instance_hours: 0,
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
            purchased_at_secs: term_start_secs - 24 * 60 * 60,
        },
    }
}

/// A monthly schedule that names no day recurs in every period of its term, on the term's own
/// day of the month clamped to the length of the month the period falls in.
///
/// The rows differ in the day the term started on (the three days a month can lack: the 29th,
/// the 30th and the 31st, plus one every month has), in the month the next slot falls in (a
/// 28-day February, a 29-day February of a leap year, a 30-day month and a 31-day month) and
/// in the interval (every month, and every third month — the shape the sibling suite's
/// quarterly row reads).
#[test]
fn a_monthly_schedule_without_named_days_has_a_slot_in_every_month_of_its_term() {
    // (case, the term's start, the instant the read reports about, the next slot expected)
    let rows: Vec<(&str, i64, i64, i64)> = vec![
        (
            "the 31st read in a 28-day February",
            at(2027, 1, 31, TERM_START_HOUR),
            at(2027, 2, 5, 0),
            at(2027, 2, 28, TERM_START_HOUR),
        ),
        (
            "the 31st read in the 29-day February of a leap year",
            at(2028, 1, 31, TERM_START_HOUR),
            at(2028, 2, 3, 0),
            at(2028, 2, 29, TERM_START_HOUR),
        ),
        (
            "the 31st read in a 30-day month",
            at(2027, 3, 31, TERM_START_HOUR),
            at(2027, 4, 2, 0),
            at(2027, 4, 30, TERM_START_HOUR),
        ),
        (
            "the 30th read in a 28-day February",
            at(2027, 1, 30, TERM_START_HOUR),
            at(2027, 2, 1, 0),
            at(2027, 2, 28, TERM_START_HOUR),
        ),
        (
            "the 29th read in a 28-day February",
            at(2026, 12, 29, TERM_START_HOUR),
            at(2027, 2, 1, 0),
            at(2027, 2, 28, TERM_START_HOUR),
        ),
        (
            "a day every month has, which needs no clamp",
            at(2027, 1, 15, TERM_START_HOUR),
            at(2027, 2, 1, 0),
            at(2027, 2, 15, TERM_START_HOUR),
        ),
        (
            "the 31st read in the month after a clamped one",
            at(2027, 1, 31, TERM_START_HOUR),
            at(2027, 3, 1, 0),
            at(2027, 3, 31, TERM_START_HOUR),
        ),
    ];

    for (case, term_start, now, expected) in rows {
        let record = purchase(term_start, monthly(1, &[]));
        let (next, previous) = scheduled_instance_slot_boundaries(&record, now);
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected} for a term starting at \
             {term_start} read at {now}, got {next:?}"
        );
        assert!(
            previous.is_some_and(|previous| previous > term_start && previous <= now + 6 * 60 * 60),
            "case {case:?}: expected the previous slot to have ended inside the term, got \
             {previous:?}"
        );
    }
}

/// The same rule on a quarterly schedule: every third month holds a slot, and the one whose
/// month is too short for the term's day holds it on that month's last day — so the next slot
/// is never a whole further interval away.
#[test]
fn a_quarterly_schedule_without_named_days_keeps_its_slot_in_a_short_month() {
    // (case, the term's start, the instant the read reports about, the next slot expected)
    let rows: Vec<(&str, i64, i64, i64)> = vec![
        (
            "a quarter landing on a 28-day February",
            at(2026, 11, 29, TERM_START_HOUR),
            at(2026, 12, 7, 0),
            at(2027, 2, 28, TERM_START_HOUR),
        ),
        (
            "a quarter landing on a 30-day month",
            at(2027, 1, 31, TERM_START_HOUR),
            at(2027, 2, 7, 0),
            at(2027, 4, 30, TERM_START_HOUR),
        ),
        (
            "a quarter landing on a month that has the day",
            at(2027, 1, 15, TERM_START_HOUR),
            at(2027, 2, 7, 0),
            at(2027, 4, 15, TERM_START_HOUR),
        ),
    ];

    for (case, term_start, now, expected) in rows {
        let record = purchase(term_start, monthly(3, &[]));
        let (next, _) = scheduled_instance_slot_boundaries(&record, now);
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected} for a term starting at \
             {term_start} read at {now}, got {next:?}"
        );
    }
}

/// The contrast this rule leaves alone: a recurrence that NAMES a day of the month has no slot
/// in a month that does not have that day, so its next slot is in the next month that does.
#[test]
fn a_named_day_a_month_does_not_have_is_no_slot_in_that_month() {
    // (case, the days named, the term's start, the instant read about, the next slot expected)
    let rows: Vec<(&str, Vec<i32>, i64, i64, i64)> = vec![
        (
            "the 31st named, read in a 28-day February",
            vec![31],
            at(2027, 1, 31, TERM_START_HOUR),
            at(2027, 2, 5, 0),
            at(2027, 3, 31, TERM_START_HOUR),
        ),
        (
            "the 30th named, read in a 28-day February",
            vec![30],
            at(2027, 1, 30, TERM_START_HOUR),
            at(2027, 2, 5, 0),
            at(2027, 3, 30, TERM_START_HOUR),
        ),
        (
            "two days named, one of which February has",
            vec![15, 31],
            at(2027, 1, 31, TERM_START_HOUR),
            at(2027, 2, 5, 0),
            at(2027, 2, 15, TERM_START_HOUR),
        ),
    ];

    for (case, days, term_start, now, expected) in rows {
        let record = purchase(term_start, monthly(1, &days));
        let (next, _) = scheduled_instance_slot_boundaries(&record, now);
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {expected} for days {days:?} and a term \
             starting at {term_start} read at {now}, got {next:?}"
        );
    }
}

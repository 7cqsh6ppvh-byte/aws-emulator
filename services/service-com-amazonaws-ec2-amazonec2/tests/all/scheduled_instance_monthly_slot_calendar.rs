// SPDX-License-Identifier: CC0-1.0

//! WHICH DAY a MONTHLY Scheduled Instance schedule puts its slot on, over the calendar rather
//! than over whatever day of the month today happens to be.
//!
//! RULE: a monthly recurrence that NAMES no day comes round in every period its frequency and
//! interval state, on the date the term started — and a month that has no such date (a term
//! started on the 29th, 30th or 31st, read in February or in a 30-day month) holds the slot on
//! its LAST day, because the day is the term's own date carried forward by the calendar rather
//! than a day the schedule states. A recurrence that DOES name its days is the other half of
//! the rule and is unchanged: "for a monthly schedule, this is one or more days of the month
//! (1-31)" (`ScheduledInstanceRecurrenceRequest$OccurrenceDays`), so a month that has no such
//! day holds no slot of that schedule at all.
//!
//! The timeline is derived from the recurrence at the instant of a read
//! (`ScheduledInstance$NextSlotStartTime`, "the time for the next schedule to start"), so this
//! suite reads it at FIXED instants against FIXED term starts: every row names the calendar it
//! is about instead of depending on the day the suite is run. The rows span the months that do
//! and do not have the term's date (February of a common year, February of a LEAP year, a
//! 30-day month, a 31-day month), both forms of the recurrence (naming no day, naming day 31),
//! and an interval above one, whose period lands on a short month.

use ::chrono::NaiveDate;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
};

/// The term AWS sells: "the minimum term. The only possible value is 365 days"
/// (`PurchaseScheduledInstances`), which is what the record's own term end is counted as.
const TERM_DURATION_IN_DAYS: i64 = 365;

/// Seconds in an hour and in a day, for the term and the slot.
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The time of day every term here starts at, which is also the time of day every slot of its
/// schedule starts at.
const HOUR: u32 = 12;

/// The instant `year-month-day` at [`HOUR`] UTC, in seconds since the Unix epoch — written as a
/// calendar date, by the date library this crate already computes months with, so a row says
/// which day it means instead of carrying an epoch number.
fn at(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| panic!("{year}-{month}-{day} is a date"))
        .and_hms_opt(HOUR, 0, 0)
        .expect("noon is a time")
        .and_utc()
        .timestamp()
}

/// The recurrence a row's purchase repeats on.
fn recurrence(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase whose term starts at `term_start` and repeats on `recurrence`, as the store
/// holds one: the record the read derives its timeline from.
fn record(term_start: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-0123456789abcdef0".to_string(),
        spec: ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: 6,
            recurrence,
            term_start_secs: term_start,
            purchased_at_secs: term_start - SECONDS_PER_DAY,
        },
        term_end_secs: term_start + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 0,
    }
}

/// One row: the term's start, the schedule, the instant the timeline is read at, and the date
/// the next slot has to start on.
struct Row {
    case: &'static str,
    term_start: (i32, u32, u32),
    interval: i32,
    days: &'static [i32],
    read_at: (i32, u32, u32),
    next_slot: (i32, u32, u32),
}

const ROWS: &[Row] = &[
    Row {
        case: "a term started on the 31st, read in a February that has no 31st",
        term_start: (2026, 1, 31),
        interval: 1,
        days: &[],
        read_at: (2026, 2, 10),
        next_slot: (2026, 2, 28),
    },
    Row {
        case: "the same schedule in a LEAP February, whose last day is the 29th",
        term_start: (2028, 1, 31),
        interval: 1,
        days: &[],
        read_at: (2028, 2, 10),
        next_slot: (2028, 2, 29),
    },
    Row {
        case: "a term started on the 31st, read in a 30-day month",
        term_start: (2026, 1, 31),
        interval: 1,
        days: &[],
        read_at: (2026, 4, 2),
        next_slot: (2026, 4, 30),
    },
    Row {
        case: "a term started on the 31st, read in a month that HAS a 31st",
        term_start: (2026, 1, 31),
        interval: 1,
        days: &[],
        read_at: (2026, 3, 2),
        next_slot: (2026, 3, 31),
    },
    Row {
        case: "a term started on the 29th, read in a February that ends on the 28th",
        term_start: (2026, 1, 29),
        interval: 1,
        days: &[],
        read_at: (2026, 2, 1),
        next_slot: (2026, 2, 28),
    },
    Row {
        case: "a term started mid-month, where no month is short of its date",
        term_start: (2026, 1, 15),
        interval: 1,
        days: &[],
        read_at: (2026, 2, 1),
        next_slot: (2026, 2, 15),
    },
    Row {
        case: "every third month from a term started on the 31st, whose period lands on a \
               30-day month",
        term_start: (2026, 1, 31),
        interval: 3,
        days: &[],
        read_at: (2026, 2, 10),
        next_slot: (2026, 4, 30),
    },
    Row {
        // The other half of the rule: a schedule that NAMES day 31 holds no slot in a month
        // without one, so the next slot is the one in the next month that has a 31st.
        case: "a schedule naming day 31 holds no slot in a February",
        term_start: (2026, 1, 31),
        interval: 1,
        days: &[31],
        read_at: (2026, 2, 10),
        next_slot: (2026, 3, 31),
    },
    Row {
        case: "a schedule naming day 28, which every month has",
        term_start: (2026, 1, 31),
        interval: 1,
        days: &[28],
        read_at: (2026, 2, 10),
        next_slot: (2026, 2, 28),
    },
];

/// RULE: see the module docs — a monthly schedule naming no day comes round on the term's own
/// date every period, clamped to a shorter month's last day, while one that names its days
/// keeps a day a month does not have out of that month altogether.
#[test]
fn a_monthly_schedule_puts_its_slot_on_the_day_the_calendar_has() {
    for row in ROWS {
        let case = row.case;
        let term_start = at(row.term_start.0, row.term_start.1, row.term_start.2);
        let read_at = at(row.read_at.0, row.read_at.1, row.read_at.2);
        let expected = at(row.next_slot.0, row.next_slot.1, row.next_slot.2);
        let held = record(term_start, recurrence(row.interval, row.days));

        let (next, previous_end) = scheduled_instance_slot_boundaries(&held, read_at);
        let next = next.unwrap_or_else(|| panic!("case {case:?}: expected a next slot start"));
        assert_eq!(
            next, expected,
            "case {case:?}: expected the next slot at {:?} ({expected}), got {next}",
            row.next_slot
        );
        // The slot that HAS started is the one before it, so its end is never after the next
        // slot's start: the two timeline members bracket the instant read at. A term whose
        // first slot is still ahead has no previous one at all, which is the documented
        // `None` — "the time that the previous schedule ended or will end".
        assert!(
            previous_end.is_none_or(|end| end <= expected),
            "case {case:?}: expected the previous slot to end by the next slot's start \
             ({expected}), got {previous_end:?}"
        );
        // The slot ANSWERED starts at the time of day the term started at, whichever day of the
        // month the calendar put it on.
        assert_eq!(
            (next - term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {next} \
             against a term starting at {term_start}"
        );
    }
}

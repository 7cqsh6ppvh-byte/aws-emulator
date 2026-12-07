// SPDX-License-Identifier: CC0-1.0

//! WHICH DAY of a month a Scheduled Instance's MONTHLY schedule comes round on, over the
//! calendar — the one thing a month-long period cannot always honour, because the day a term
//! started on is a day some months do not have.
//!
//! The RULE under test: **a monthly recurrence that names NO occurrence day comes round in
//! every month of its interval, on the day of the month the term started — and, in a month too
//! short to have that day, on that month's LAST day — while a recurrence that NAMES a day of
//! the month ("for a monthly schedule, this is one or more days of the month (1-31)",
//! `ScheduledInstanceRecurrence$OccurrenceDaySet`) has no slot at all in a month that does not
//! have the day it named.** A schedule anchored on the 29th, 30th or 31st otherwise loses
//! every February and every 30-day month, so `NextSlotStartTime` jumps a whole interval past
//! the slot a caller is waiting for.
//!
//! The rows are ABSOLUTE instants rather than offsets from the clock, so each one pins the
//! calendar case it is about whatever day this suite runs on: the anchor day the term started
//! on (28th through 31st), the length of the month the next slot falls in (28, 29 in a leap
//! year, 30 and 31 days), the interval (every month and every third), and the named-day half
//! of the rule, which skips the month instead.
//!
//! The timeline this exercises is also reported end to end over the wire by
//! `scheduled_instances`, whose rows are relative to the clock; this suite is the deterministic
//! half, taken against the one derivation both reads answer from
//! (`state::scheduled_instance_slot_boundaries`).

use ::chrono::{NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
};

/// The term a Scheduled Instance is bought for: "The minimum term. The only possible value is
/// 365 days" (`ScheduledInstanceAvailability$MinTermDurationInDays`).
const TERM_DURATION_IN_DAYS: i64 = 365;

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The instant `date` at `hour`:`minute` UTC, in seconds since the Unix epoch.
fn at(date: (i32, u32, u32), hour: u32, minute: u32) -> i64 {
    let (year, month, day) = date;
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .map(|at: NaiveDateTime| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("{year}-{month}-{day} {hour}:{minute} is a real instant"))
}

/// A monthly recurrence of `interval` months, over the days of the month it names (none for a
/// schedule that comes round on the day the term started).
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
fn record(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-1234567890abcdef0".to_string(),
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
        term_end_secs: term_start_secs + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 72,
    }
}

/// One row: the case, the day and time the term started, the recurrence, the instant the read
/// is taken at, and the next slot the schedule has then reached.
struct Row {
    case: &'static str,
    term_start: ((i32, u32, u32), u32, u32),
    recurrence: ScheduledInstanceRecurrence,
    read_at: ((i32, u32, u32), u32, u32),
    next_slot: Option<((i32, u32, u32), u32, u32)>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term started on the 31st, read in a 28-day February",
            term_start: ((2026, 1, 31), 10, 0),
            recurrence: monthly(1, &[]),
            read_at: ((2026, 2, 10), 0, 0),
            next_slot: Some(((2026, 2, 28), 10, 0)),
        },
        Row {
            case: "a term started on the 31st, read before a 30-day April",
            term_start: ((2026, 1, 31), 10, 0),
            recurrence: monthly(1, &[]),
            read_at: ((2026, 4, 2), 0, 0),
            next_slot: Some(((2026, 4, 30), 10, 0)),
        },
        Row {
            case: "a term started on the 31st, read before a month that has a 31st",
            term_start: ((2026, 1, 31), 10, 0),
            recurrence: monthly(1, &[]),
            read_at: ((2026, 5, 2), 0, 0),
            next_slot: Some(((2026, 5, 31), 10, 0)),
        },
        Row {
            case: "a term started on the 30th, read before a 28-day February",
            term_start: ((2026, 11, 30), 23, 45),
            recurrence: monthly(1, &[]),
            read_at: ((2027, 2, 1), 0, 0),
            next_slot: Some(((2027, 2, 28), 23, 45)),
        },
        Row {
            case: "a term started on the 29th, every third month, read before a February",
            term_start: ((2026, 8, 29), 6, 30),
            recurrence: monthly(3, &[]),
            read_at: ((2026, 12, 7), 0, 0),
            next_slot: Some(((2027, 2, 28), 6, 30)),
        },
        Row {
            case: "a term started on the 29th, read in a LEAP February, which has that day",
            term_start: ((2027, 12, 29), 0, 0),
            recurrence: monthly(1, &[]),
            read_at: ((2028, 2, 1), 0, 0),
            next_slot: Some(((2028, 2, 29), 0, 0)),
        },
        Row {
            case: "a term started on the 28th, which every month has",
            term_start: ((2026, 1, 28), 12, 15),
            recurrence: monthly(1, &[]),
            read_at: ((2026, 2, 1), 0, 0),
            next_slot: Some(((2026, 2, 28), 12, 15)),
        },
        Row {
            case: "a NAMED 31st, which a 28-day February has no slot on at all",
            term_start: ((2026, 1, 15), 8, 0),
            recurrence: monthly(1, &[31]),
            read_at: ((2026, 2, 1), 0, 0),
            next_slot: Some(((2026, 3, 31), 8, 0)),
        },
        Row {
            case: "a term whose last monthly slot is behind the read",
            term_start: ((2026, 1, 31), 10, 0),
            recurrence: monthly(1, &[]),
            read_at: ((2027, 1, 31), 10, 30),
            next_slot: None,
        },
    ]
}

#[test]
fn a_monthly_schedule_comes_round_on_the_last_day_of_a_month_too_short_for_its_anchor() {
    for row in rows() {
        let case = row.case;
        let (date, hour, minute) = row.term_start;
        let term_start = at(date, hour, minute);
        let (date, hour, minute) = row.read_at;
        let read_at = at(date, hour, minute);
        let expected = row
            .next_slot
            .map(|(date, hour, minute)| at(date, hour, minute));

        let stored = record(term_start, row.recurrence);
        let (next, previous) = scheduled_instance_slot_boundaries(&stored, read_at);
        assert_eq!(
            next, expected,
            "case {case:?}: expected the next slot at {expected:?}, got {next:?} (the term \
             started at {term_start}, read at {read_at})"
        );
        if let Some(next) = next {
            assert!(
                next > read_at && next <= stored.term_end_secs,
                "case {case:?}: expected a slot ahead of the read and inside the term, got \
                 {next} against a term ending at {}",
                stored.term_end_secs
            );
        }
        // A slot the schedule has already run is what the previous end reports, so a read
        // taken after the term's first slot always has one — the two members are the same
        // walk, and a next slot that moved must not have lost the one before it.
        assert!(
            previous.is_some(),
            "case {case:?}: expected the end of the slot the schedule has already run, got \
             {previous:?}"
        );
    }
}

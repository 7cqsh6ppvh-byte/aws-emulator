// SPDX-License-Identifier: CC0-1.0

//! WHICH DAY a MONTHLY Scheduled Instance schedule comes round on in a month shorter than the
//! day the term started, read off the timeline a report derives from a stored purchase
//! (`state::scheduled_instance_slot_boundaries`, the one derivation
//! `DescribeScheduledInstances` answers `NextSlotStartTime` and `PreviousSlotEndTime` from).
//!
//! The rule under test:
//!
//! > A monthly schedule that names no occurrence day of its own comes round on the day of the
//! > month the TERM started on, once in every period its interval selects — and in a month
//! > SHORTER than that day it comes round on that month's last day, at the term's own time of
//! > day, rather than skipping the period. The day is counted from the term's own date rather
//! > than from the slot before it, so the day a short month pulled a slot back from is the day
//! > the next long month puts it on again.
//!
//! The rows span what the rule generalises over: the day of the month the term starts on (the
//! 28th, which every month has, the 29th, the 30th and the 31st, which some do not), the length
//! of the month the next period falls in (28, 29 in a leap year, 30 and 31 days — the Gregorian
//! calendar's own month lengths), the interval the periods are selected by (every month and every
//! third month), and whether the period being asked about is the one right after the term started
//! or one further along the term.
//!
//! Every instant here is FIXED rather than read off the clock, so what a row asserts is the
//! calendar and not the day the suite happens to run on: the moment the report is derived at is a
//! parameter of that derivation.

use ::chrono::{Datelike, NaiveDate};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
};

/// The frequency every row is about: "`Monthly`", whose period is one month.
const MONTHLY: &str = "Monthly";

/// The term a Scheduled Instance is bought for, in days: "the minimum term. The only possible
/// value is 365 days" (`ScheduledInstanceAvailability$MinTermDurationInDays`).
const TERM_DURATION_IN_DAYS: i64 = 365;

/// The hours one slot of these purchases runs for, which is what the end of a slot that has
/// started is its start plus.
const SLOT_HOURS: i32 = 6;

const SECONDS_PER_HOUR: i64 = 60 * 60;

/// RULE: every period a monthly schedule's interval selects holds one slot, on the term's own day
/// of the month or — in a month shorter than that day — on that month's last day.
#[test]
fn a_monthly_schedule_comes_round_on_the_last_day_of_a_month_shorter_than_its_own() {
    /// One row: what it exercises, when the term started, the interval its periods are selected
    /// by, the moment the timeline is read at, and the slot that has not started yet.
    struct Row<'a> {
        case: &'a str,
        term_start: (i32, u32, u32),
        interval: i32,
        read_at: (i32, u32, u32),
        next_slot: (i32, u32, u32),
    }
    // The time of day every term below starts at, which is the time of day its slots start at.
    let time_of_day = (3, 15, 0);
    let rows: &[Row] = &[
        Row {
            case: "a term starting on the 31st, read into a 28-day February",
            term_start: (2027, 1, 31),
            interval: 1,
            read_at: (2027, 1, 31),
            next_slot: (2027, 2, 28),
        },
        Row {
            case: "that same term read past that February, into a 31-day March",
            term_start: (2027, 1, 31),
            interval: 1,
            read_at: (2027, 2, 28),
            next_slot: (2027, 3, 31),
        },
        Row {
            case: "a term starting on the 31st, read into a 30-day April",
            term_start: (2027, 3, 31),
            interval: 1,
            read_at: (2027, 3, 31),
            next_slot: (2027, 4, 30),
        },
        Row {
            case: "a term starting on the 30th, read into a 28-day February",
            term_start: (2027, 1, 30),
            interval: 1,
            read_at: (2027, 1, 30),
            next_slot: (2027, 2, 28),
        },
        Row {
            case: "a term starting on the 29th, read into a 29-day February",
            term_start: (2028, 1, 29),
            interval: 1,
            read_at: (2028, 1, 29),
            next_slot: (2028, 2, 29),
        },
        Row {
            case: "a term starting on the 28th, which every month has",
            term_start: (2027, 1, 28),
            interval: 1,
            read_at: (2027, 1, 28),
            next_slot: (2027, 2, 28),
        },
        Row {
            case: "every third month, selecting a 28-day February",
            term_start: (2026, 11, 30),
            interval: 3,
            read_at: (2026, 11, 30),
            next_slot: (2027, 2, 28),
        },
        Row {
            case: "every third month, read past that February",
            term_start: (2026, 11, 30),
            interval: 3,
            read_at: (2027, 2, 28),
            next_slot: (2027, 5, 30),
        },
        Row {
            case: "every third month from a day every month has",
            term_start: (2026, 11, 15),
            interval: 3,
            read_at: (2026, 11, 15),
            next_slot: (2027, 2, 15),
        },
    ];

    for row in rows {
        let case = row.case;
        let term_start = instant(case, row.term_start, time_of_day);
        let record = purchased(term_start, row.interval);
        // Read a second after the slot of the moment started, so what is being asked for is the
        // NEXT period's slot and the one that has started is the previous.
        let read_at = instant(case, row.read_at, time_of_day) + 1;
        let (next, previous) = scheduled_instance_slot_boundaries(&record, read_at);
        assert_eq!(
            next,
            Some(instant(case, row.next_slot, time_of_day)),
            "case {case:?}: expected the next slot on {:?}, got {:?}",
            row.next_slot,
            next.map(|at| utc(case, at))
        );
        // The slot that HAS started ends its own hours after it started, which is the slot the
        // read sits inside.
        let slot_seconds = i64::from(SLOT_HOURS) * SECONDS_PER_HOUR;
        assert_eq!(
            previous,
            Some(instant(case, row.read_at, time_of_day) + slot_seconds),
            "case {case:?}: expected the end of the slot the read sits inside, got {:?}",
            previous.map(|at| utc(case, at))
        );
    }
}

/// RULE: the day a short month pulled a slot back from is not the day the schedule keeps — every
/// month of the term holds exactly one slot, each on the term's own day of the month or on that
/// month's last day where the month is shorter, and each later than the one before it.
#[test]
fn every_month_of_the_term_holds_one_slot_of_a_monthly_schedule() {
    // The days of the month a term can start on that not every month has, and one that every
    // month does, each walked over a whole term.
    let starts = [
        ("the 31st", (2027, 1, 31)),
        ("the 30th", (2027, 1, 30)),
        ("the 29th", (2027, 1, 29)),
        ("the 28th", (2027, 1, 28)),
    ];
    // The months of one term ("the only possible value is 365 days"), which is how many slots a
    // monthly schedule of interval one comes round for after the one its term starts in.
    let months_of_a_term = 12;
    for (case, started) in starts {
        let term_start = instant(case, started, (12, 0, 0));
        let record = purchased(term_start, 1);
        let mut at = term_start;
        let mut walked: Vec<i64> = Vec::new();
        // The walk follows the schedule's own reports and stops as soon as it reports no further
        // slot; it is bounded by the months of a term, so a schedule that never stopped is a
        // failure rather than a hang.
        while let (Some(next), _) = scheduled_instance_slot_boundaries(&record, at) {
            assert!(
                next > at,
                "case {case:?}: expected a slot after {:?}, got {:?}",
                utc(case, at),
                utc(case, next)
            );
            walked.push(next);
            at = next;
            assert!(
                walked.len() <= months_of_a_term,
                "case {case:?}: expected at most one slot per month of the term, got {:?}",
                walked.iter().map(|at| utc(case, *at)).collect::<Vec<_>>()
            );
        }
        assert_eq!(
            walked.len(),
            months_of_a_term,
            "case {case:?}: expected one slot per month of the term, got {:?}",
            walked.iter().map(|at| utc(case, *at)).collect::<Vec<_>>()
        );
        // Each of them is the term's own day of the month, or the last day of a month that is
        // shorter than it, at the term's own time of day.
        for slot in &walked {
            let day = utc(case, *slot);
            let expected = started.2.min(last_day_of(case, day.date()));
            assert_eq!(
                (day.day(), day.time()),
                (expected, utc(case, term_start).time()),
                "case {case:?}: expected the slot of that month on day {expected} at the term's \
                 own time of day, got {day:?}"
            );
        }
    }
}

/// The day of the month the last day of `within`'s month is, read through the calendar's own
/// month arithmetic.
fn last_day_of(case: &str, within: NaiveDate) -> u32 {
    within
        .with_day(1)
        .and_then(|first| first.checked_add_months(::chrono::Months::new(1)))
        .and_then(|next| next.checked_sub_days(::chrono::Days::new(1)))
        .map(|last| last.day())
        .unwrap_or_else(|| panic!("case {case:?}: {within:?} sits in a month of the calendar"))
}

/// The instant `date` at `time` is, in seconds since the Unix epoch.
fn instant(case: &str, date: (i32, u32, u32), time: (u32, u32, u32)) -> i64 {
    NaiveDate::from_ymd_opt(date.0, date.1, date.2)
        .and_then(|day| day.and_hms_opt(time.0, time.1, time.2))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("case {case:?}: {date:?} at {time:?} is a date of the calendar"))
}

/// The UTC day and time one instant falls on, which is what a case reports a slot as.
fn utc(case: &str, secs: i64) -> ::chrono::NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .map(|at| at.naive_utc())
        .unwrap_or_else(|| panic!("case {case:?}: {secs} is an instant of the calendar"))
}

/// One stored purchase on a monthly schedule that names no occurrence day: the terms a buyer made
/// it on, and the two members a read derives from them.
fn purchased(term_start: i64, interval: i32) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "si-0123456789abcdef0".to_string(),
        spec: ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: SLOT_HOURS,
            recurrence: ScheduledInstanceRecurrence {
                frequency: Some(MONTHLY.to_string()),
                interval: Some(interval),
                // "You can't specify this value with a daily schedule" — and a monthly schedule
                // that names none comes round on the day the term started on.
                occurrence_day_set: None,
                occurrence_relative_to_end: Some(false),
                occurrence_unit: None,
            },
            term_start_secs: term_start,
            purchased_at_secs: term_start,
        },
        term_end_secs: term_start + TERM_DURATION_IN_DAYS * 24 * SECONDS_PER_HOUR,
        total_scheduled_instance_hours: SLOT_HOURS * 12,
    }
}

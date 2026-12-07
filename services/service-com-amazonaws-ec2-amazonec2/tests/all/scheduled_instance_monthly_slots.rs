// SPDX-License-Identifier: CC0-1.0

//! WHICH DAY of a short month a MONTHLY Scheduled Instance schedule comes round on,
//! asserted on the one derivation both reports of a purchase share
//! (`ec2::state::scheduled_instance_slot_boundaries`, which
//! `DescribeScheduledInstances` and the purchase's own answer both render from).
//!
//! The rule under test: a monthly schedule that names NO occurrence day comes round
//! "on the same day of the period the term itself started on", and it comes round in
//! every period of the term — so a month too short for that day holds the slot on
//! that month's LAST day rather than holding no slot at all. A schedule that NAMES
//! its days is the other half of the rule, and is unchanged: "for a monthly
//! schedule, this is one or more days of the month (1-31)"
//! (`ScheduledInstanceRecurrence$OccurrenceDaySet`), so a month that does not have a
//! named day holds no slot for it.
//!
//! The rows span what the rule generalises over: the day of the month the term starts
//! on (the 31st, the 30th, the 29th and a day every month has), the interval between
//! the periods that hold slots (every month and every third month), whether the year
//! walked over is a leap year, and whether the schedule names its days at all.
//!
//! The derivation takes the instant of the read as an argument, so every row names
//! its own instants: nothing here depends on the wall clock, and nothing sleeps.

use ::chrono::{DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
    SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

/// Seconds in one day, for walking a term.
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The hours one slot of every row's purchase runs for: "the number of hours in the
/// schedule" (`ScheduledInstance$SlotDurationInHours`).
const SLOT_HOURS: i32 = 6;

/// A monthly recurrence, `interval` months apart, naming `days` as its occurrence
/// days (none for the day the term started on).
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: None,
    }
}

/// The instant `date` at `12:00:00Z`, which is the time of day every row's term
/// starts at, so a slot's own time of day is visible in the assertions.
fn at_noon(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(12, 0, 0).expect("noon is a time of day"))
}

/// A stored purchase whose term starts at `term_start` and repeats on `recurrence`.
fn record(term_start: DateTime<Utc>, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    let term_start_secs = term_start.timestamp();
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-1204b6be-9a63-cafe-1234-aaaaaaaaaaaa".to_string(),
        spec: ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: SLOT_HOURS,
            recurrence,
            term_start_secs,
            purchased_at_secs: term_start_secs,
        },
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 12 * SLOT_HOURS,
    }
}

/// The day `month_start`'s month ends on.
fn last_day_of_month(month_start: NaiveDate) -> u32 {
    month_start
        .with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .expect("every month has a last day")
}

/// The slot a monthly schedule of `interval` months, started on `term_start`, owes in
/// its `period`th month: the term's own day of that month, or that month's last day
/// where the month is too short for it.
fn owed_slot(term_start: DateTime<Utc>, period: u32) -> DateTime<Utc> {
    let start = term_start.date_naive();
    let month = start
        .with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(period)))
        .expect("a month inside the term");
    let day = start.day().min(last_day_of_month(month));
    at_noon(month.with_day(day).expect("a day of that month"))
}

/// The next slot start the derivation reports for `record` at `now`, as an instant.
fn next_slot(case: &str, record: &ScheduledInstanceRecord, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (next, _) = scheduled_instance_slot_boundaries(record, now.timestamp());
    next.map(|secs| {
        Utc.timestamp_opt(secs, 0)
            .single()
            .unwrap_or_else(|| panic!("case {case:?}: {secs} must be an instant"))
    })
}

/// The slot end the derivation reports for `record` at `now`, as an instant.
fn previous_end(record: &ScheduledInstanceRecord, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (_, previous) = scheduled_instance_slot_boundaries(record, now.timestamp());
    previous.and_then(|secs| Utc.timestamp_opt(secs, 0).single())
}

/// One row: the day of the month a term starts on, the interval between the periods
/// that hold its slots, and how many of those periods the row walks.
struct Row {
    case: &'static str,
    term_start: NaiveDateTime,
    interval: i32,
    /// How many of the schedule's own occurrences to walk, counted in periods that
    /// hold a slot.
    occurrences: i32,
}

/// `year-month-day` at noon as a term start.
fn term_start(year: i32, month: u32, day: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(year, month, day)
        .expect("a date of the calendar")
        .and_hms_opt(12, 0, 0)
        .expect("noon is a time of day")
}

/// The table. The rows differ along the day the term starts on — the 31st, which
/// seven months of the year are too short for; the 30th, which February is too short
/// for; the 29th, which February is too short for outside a leap year; and the 15th,
/// which every month has — along the interval between the periods that hold slots,
/// and over a leap year as well as a common one.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term starting on the 31st, every month",
            term_start: term_start(2026, 1, 31),
            interval: 1,
            occurrences: 12,
        },
        Row {
            case: "a term starting on the 30th, every month",
            term_start: term_start(2026, 1, 30),
            interval: 1,
            occurrences: 12,
        },
        Row {
            case: "a term starting on the 29th of a common year, every month",
            term_start: term_start(2026, 1, 29),
            interval: 1,
            occurrences: 12,
        },
        Row {
            case: "a term starting on the 29th of a leap year, every month",
            term_start: term_start(2028, 1, 29),
            interval: 1,
            // The term is 365 days and this one crosses a leap day, so it ends the
            // day before its own anniversary: the twelfth month of the term holds
            // the schedule's last slot inside it.
            occurrences: 11,
        },
        Row {
            case: "a term starting on the 31st, every third month",
            term_start: term_start(2026, 1, 31),
            interval: 3,
            occurrences: 4,
        },
        Row {
            case: "a term starting on the 31st, every second month",
            term_start: term_start(2026, 3, 31),
            interval: 2,
            occurrences: 6,
        },
        Row {
            case: "a term starting on a day every month has, every month",
            term_start: term_start(2026, 1, 15),
            interval: 1,
            occurrences: 12,
        },
    ]
}

#[test]
fn a_monthly_schedule_naming_no_day_comes_round_in_every_period_of_its_term() {
    for row in rows() {
        let case = row.case;
        let started = Utc.from_utc_datetime(&row.term_start);
        let record = record(started, monthly(row.interval, &[]));

        for occurrence in 1..=row.occurrences {
            let period = u32::try_from(occurrence * row.interval)
                .unwrap_or_else(|_| panic!("case {case:?}: {occurrence} names a period of the term"));
            let owed = owed_slot(started, period);
            let before = owed - ::chrono::Duration::seconds(1);

            // The slot the schedule owes in that month is the next one from an
            // instant just before it, whether or not that month has the day the term
            // started on.
            assert_eq!(
                next_slot(case, &record, before),
                Some(owed),
                "case {case:?}: period {period} must start its slot at {owed}"
            );
            // It is the term's own time of day, and a day that month really has.
            assert_eq!(
                (owed.hour(), owed.minute(), owed.second()),
                (
                    started.hour(),
                    started.minute(),
                    started.second()
                ),
                "case {case:?}: period {period} must start at the term's own time of day, got \
                 {owed}"
            );
            assert_eq!(
                owed.day(),
                started.day().min(last_day_of_month(owed.date_naive())),
                "case {case:?}: period {period} must fall on the term's day of the month, or on \
                 that month's last day, got {owed}"
            );
            // The slot before it has ended its own hours after it started, so the
            // timeline the read reports is continuous across a short month.
            let previous = previous_end(&record, before).unwrap_or_else(|| {
                panic!("case {case:?}: period {period} must report the slot before it")
            });
            let earlier = u32::try_from((occurrence - 1) * row.interval)
                .unwrap_or_else(|_| panic!("case {case:?}: {occurrence} names a period of the term"));
            let expected_previous =
                owed_slot(started, earlier) + ::chrono::Duration::hours(i64::from(SLOT_HOURS));
            assert_eq!(
                previous, expected_previous,
                "case {case:?}: the slot before period {period} must end at {expected_previous}"
            );
        }
    }
}

#[test]
fn a_monthly_schedule_that_names_a_day_holds_no_slot_in_a_month_without_it() {
    // The other half of the rule, unchanged: the day a request NAMED is the day the
    // slot falls on, so a month that does not have it holds no slot — the schedule
    // simply does not come round that month.
    let started = Utc.from_utc_datetime(&term_start(2026, 1, 31));
    let record = record(started, monthly(1, &[31]));

    // February, April, June, September and November have no 31st, so the slots run
    // January, March, May, July, August, October, December.
    let expected: Vec<DateTime<Utc>> = [1, 3, 5, 7, 8, 10, 12]
        .into_iter()
        .map(|month| {
            at_noon(
                NaiveDate::from_ymd_opt(2026, month, 31).expect("a month with a 31st"),
            )
        })
        .collect();

    let case = "a named 31st";
    let mut walked: Vec<DateTime<Utc>> = Vec::new();
    let mut at = started - ::chrono::Duration::seconds(1);
    while let Some(next) = next_slot(case, &record, at) {
        if next.year() != 2026 {
            break;
        }
        walked.push(next);
        at = next;
    }
    assert_eq!(
        walked, expected,
        "case {case:?}: a named day of the month is the only day a slot falls on, got {walked:?}"
    );
}

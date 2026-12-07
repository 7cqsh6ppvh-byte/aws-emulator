// SPDX-License-Identifier: CC0-1.0

//! Which day of the month a monthly Scheduled Instance schedule puts its slot on.
//!
//! The rule under test: **a monthly schedule that names no occurrence day is anchored on the
//! day of the month the TERM started on, and a month shorter than that day holds the slot on
//! its last day rather than holding none** — such a schedule comes round once every `interval`
//! months of the term, which is the count the term's
//! `TotalScheduledInstanceHours` is charged on, so a 28-day February can move a slot and never
//! drop one. A day the REQUEST named is the other half of the rule and is unchanged: "for a
//! monthly schedule, this is one or more days of the month (1-31)"
//! (`ScheduledInstanceRecurrence$OccurrenceDays`) is a day the caller chose, so a month that
//! does not have it holds no slot at all.
//!
//! The rows span what the rule generalises over: the anchor day (the 31st, the 30th, the 29th
//! and a day every month has), the length of the month the next slot falls in (28, 29, 30 and
//! 31 days), the interval (every month and every third month) and whether the day was named by
//! the request or taken from the term.
//!
//! Time is an INPUT here, not the host's clock: the timeline seam
//! [`ec2::state::scheduled_instance_slot_boundaries`] takes the instant of the read, so every
//! row names its own term start, its own "now" and the slot it expects — nothing in this suite
//! depends on the date the tests happen to run on, and nothing waits.

use ::chrono::NaiveDate;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
    SCHEDULED_INSTANCE_MONTHS_PER_TERM,
};

/// The term AWS sells: "The minimum term. The only possible value is 365 days"
/// (`ScheduledInstanceAvailability$MinTermDurationInDays`).
const TERM_DURATION_IN_DAYS: i64 = 365;

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The slot every row buys, in hours. Short, so a slot cannot run into the next one.
const SLOT_HOURS: i32 = 6;

/// One UTC date at the time of day every row's term starts at, in seconds since the epoch.
fn at(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(12, 0, 0))
        .expect("a real date at midday")
        .and_utc()
        .timestamp()
}

/// A monthly recurrence: every `interval`th month, on `days` of the month — or, where it names
/// none, on the day the term itself started.
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase, as the store holds it: the terms, the term AWS sells counted from its start,
/// and nothing a read derives.
fn purchase(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-1234567890abcdef0".to_string(),
        term_end_secs: term_start_secs + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY,
        total_scheduled_instance_hours: SLOT_HOURS,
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
    }
}

#[tokio::test]
async fn a_month_shorter_than_the_term_s_own_day_holds_the_slot_on_its_last_day() {
    // (case, the term's start, the recurrence, when the schedule is read, the slot it starts next)
    type Row<'a> = (
        &'a str,
        i64,
        ScheduledInstanceRecurrence,
        i64,
        Option<i64>,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a term started on the 31st, read in a 28-day February",
            at(2026, 1, 31),
            monthly(1, &[]),
            at(2026, 2, 1),
            Some(at(2026, 2, 28)),
        ),
        (
            "a term started on the 31st, read in a 29-day February",
            at(2028, 1, 31),
            monthly(1, &[]),
            at(2028, 2, 1),
            Some(at(2028, 2, 29)),
        ),
        (
            "a term started on the 31st, read in a 30-day month",
            at(2026, 1, 31),
            monthly(1, &[]),
            at(2026, 4, 1),
            Some(at(2026, 4, 30)),
        ),
        (
            "a term started on the 31st, read in a 31-day month",
            at(2026, 1, 31),
            monthly(1, &[]),
            at(2026, 3, 1),
            Some(at(2026, 3, 31)),
        ),
        (
            "a term started on the 30th, read in a 28-day February",
            at(2026, 1, 30),
            monthly(1, &[]),
            at(2026, 2, 1),
            Some(at(2026, 2, 28)),
        ),
        (
            "a term started on the 29th, every third month into a 28-day February",
            at(2026, 8, 29),
            monthly(3, &[]),
            at(2026, 12, 7),
            Some(at(2027, 2, 28)),
        ),
        (
            "a term started on a day every month has",
            at(2026, 1, 15),
            monthly(1, &[]),
            at(2026, 2, 1),
            Some(at(2026, 2, 15)),
        ),
        (
            // The other half of the rule, unchanged: the 31st is a day the REQUEST named, so
            // February holds no slot at all and the next one is in March.
            "a request that named the 31st, read in a 28-day February",
            at(2026, 1, 31),
            monthly(1, &[31]),
            at(2026, 2, 1),
            Some(at(2026, 3, 31)),
        ),
    ];

    for (case, term_start, recurrence, now, expected) in rows {
        let record = purchase(term_start, recurrence);
        let (next, previous_end) = scheduled_instance_slot_boundaries(&record, now);
        assert_eq!(
            next, expected,
            "case {case:?}: expected the next slot at {expected:?}, got {next:?}"
        );
        // The slot before it has already ended or is running: its end is the latest started
        // slot plus the slot's own hours, which is never after the slot that comes next.
        let previous_end = previous_end.unwrap_or_else(|| {
            panic!("case {case:?}: a term that has started has a previous slot end, got none")
        });
        assert!(
            previous_end <= next.unwrap_or(i64::MAX),
            "case {case:?}: expected the previous slot to end no later than the next slot \
             {next:?}, got {previous_end}"
        );
    }
}

#[tokio::test]
async fn a_monthly_schedule_comes_round_once_in_every_interval_month_of_the_term() {
    // The invariant behind the rule: walking the whole term from an anchor day no short month
    // has, the schedule starts a slot in every `interval`th month — never skipping one — so the
    // slots add up to the months the term is charged for. Rows differ along the anchor day and
    // the interval.
    for (case, term_start, interval) in [
        ("the 31st, every month", at(2026, 1, 31), 1),
        ("the 30th, every month", at(2026, 3, 30), 1),
        ("the 29th, every second month", at(2026, 12, 29), 2),
        ("the 31st, every third month", at(2027, 1, 31), 3),
    ] {
        let record = purchase(term_start, monthly(interval, &[]));
        // Walk the term by reading the timeline at each slot: the next slot of one read is the
        // instant the following read looks from, so the walk visits every slot in order.
        let mut starts: Vec<i64> = Vec::new();
        let mut now = term_start;
        while let (Some(next), _) = scheduled_instance_slot_boundaries(&record, now) {
            starts.push(next);
            now = next;
            assert!(
                starts.len() <= 400,
                "case {case:?}: the walk of one term must be bounded, got {} slots",
                starts.len()
            );
        }
        // The term's first slot starts with the term itself, which this walk looks from rather
        // than at, so what it visits is every later slot: the months of a term, every
        // `interval`th of them — the same count the term's hours are charged on.
        let expected = SCHEDULED_INSTANCE_MONTHS_PER_TERM / interval;
        assert_eq!(
            i64::try_from(starts.len()).unwrap_or(-1),
            i64::from(expected),
            "case {case:?}: expected {expected} further slots in the term, got {starts:?}"
        );
        for pair in starts.windows(2) {
            let gap_days = (pair[1] - pair[0]) / SECONDS_PER_DAY;
            assert!(
                gap_days >= i64::from(interval) * 28 && gap_days <= i64::from(interval) * 31,
                "case {case:?}: expected consecutive slots {interval} month(s) apart, got \
                 {gap_days} days between {} and {}",
                pair[0],
                pair[1]
            );
        }
    }
}

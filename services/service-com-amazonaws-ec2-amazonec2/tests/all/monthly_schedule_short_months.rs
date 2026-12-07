// SPDX-License-Identifier: CC0-1.0

//! Where a MONTHLY Scheduled Instance schedule puts its slot in a month that is shorter
//! than the day of the month its term started on.
//!
//! The rule: a monthly recurrence the request named no occurrence day for comes round on the
//! day of the month the term started ("the same day of the period the term itself started
//! on"), held to that month's LAST day where the month has no such day — so every month of
//! the term holds the schedule's slot, and a term that started on a day only the longer
//! months have does not skip the short ones. A day the REQUEST named is the other rule and
//! is unchanged: a month without that day holds no slot at all.
//!
//! Driven on the derivation itself ([`ec2::state::scheduled_instance_slot_boundaries`], the
//! one reader `DescribeScheduledInstances` reports these two members from) with FIXED
//! instants, so the rows are the calendar's and not the day the suite happens to run on —
//! the wire-level cover of the same two members, against the live clock, is in
//! `tests/all/scheduled_instances.rs`.
//!
//! The expected slots are written out from the CALENDAR (the length of each month of 2026, a
//! common year, and of 2024, a leap year), which is what the rule is about; they are not a
//! service fact to read off the service.

use ::chrono::NaiveDate;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
    SCHEDULED_INSTANCE_FREQUENCY_MONTHLY, SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

/// The hours one slot runs for, so the end of the slot that has started can be checked too.
const SLOT_HOURS: i32 = 6;

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The time of day every term below starts at, so a slot's instant is the date plus this.
const TERM_START_HOUR: u32 = 9;

/// One instant, as the date (year, month, day) at [`TERM_START_HOUR`].
fn at(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(TERM_START_HOUR, 0, 0))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("case {year}-{month}-{day}: the row names a real date"))
}

/// One stored purchase on a monthly schedule, as the store holds one: the term starting at
/// `term_start_secs`, repeating every `interval` months on `days` (empty for the day the
/// term itself started on).
fn monthly(term_start_secs: i64, interval: i32, days: &[i32]) -> ScheduledInstanceRecord {
    let recurrence = ScheduledInstanceRecurrence {
        frequency: Some(SCHEDULED_INSTANCE_FREQUENCY_MONTHLY.to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: None,
    };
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
            recurrence,
            term_start_secs,
            purchased_at_secs: term_start_secs,
        },
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 0,
    }
}

/// RULE: a monthly schedule with no occurrence day named has its slot in EVERY month of its
/// term — on the day of the month the term started, or that month's last day where the month
/// is shorter.
///
/// The rows span what the rule generalises over: the day of the month the term starts on
/// (one only the 31-day months have, one February alone is short of, one a leap February
/// holds, and one every month has), the year (a common one and a leap one) and the interval
/// (every month, and every third). Each row is asserted at every slot of its term, from both
/// sides of that instant: one second before it the slot is the NEXT one, and at it the slot
/// has started, so the reader moves on to the one after and reports this one's end.
#[test]
fn a_monthly_schedule_has_a_slot_in_every_month_of_its_term() {
    // (case, the term's start, the interval, the slots of the term in order) — the slots are
    // the calendar's: February 2026 has 28 days, 2024's has 29, and April, June, September
    // and November have 30.
    let rows: Vec<(&str, i64, i32, Vec<i64>)> = vec![
        (
            "a term that starts on the 31st, every month",
            at(2026, 1, 31),
            1,
            vec![
                at(2026, 1, 31),
                at(2026, 2, 28),
                at(2026, 3, 31),
                at(2026, 4, 30),
                at(2026, 5, 31),
                at(2026, 6, 30),
                at(2026, 7, 31),
                at(2026, 8, 31),
                at(2026, 9, 30),
                at(2026, 10, 31),
                at(2026, 11, 30),
                at(2026, 12, 31),
                // The term's own last day, 365 days from its start, which still holds its
                // slot.
                at(2027, 1, 31),
            ],
        ),
        (
            "a term that starts on the 30th, every month",
            at(2026, 1, 30),
            1,
            vec![
                at(2026, 1, 30),
                at(2026, 2, 28),
                at(2026, 3, 30),
                at(2026, 4, 30),
                at(2026, 5, 30),
                at(2026, 6, 30),
                at(2026, 7, 30),
                at(2026, 8, 30),
                at(2026, 9, 30),
                at(2026, 10, 30),
                at(2026, 11, 30),
                at(2026, 12, 30),
                at(2027, 1, 30),
            ],
        ),
        (
            "a term that starts on the 29th of a leap year's January",
            at(2024, 1, 29),
            1,
            vec![
                at(2024, 1, 29),
                at(2024, 2, 29),
                at(2024, 3, 29),
                at(2024, 4, 29),
                at(2024, 5, 29),
                at(2024, 6, 29),
                at(2024, 7, 29),
                at(2024, 8, 29),
                at(2024, 9, 29),
                at(2024, 10, 29),
                at(2024, 11, 29),
                at(2024, 12, 29),
                // 2024's February has 29 days, so the term's 365 days run out on 2025-01-28
                // — a day before the schedule would have come round again, which is why this
                // row holds one slot fewer than the rows of a common year.
            ],
        ),
        (
            "a term that starts on the 31st, every third month",
            at(2026, 1, 31),
            3,
            vec![
                at(2026, 1, 31),
                at(2026, 4, 30),
                at(2026, 7, 31),
                at(2026, 10, 31),
                at(2027, 1, 31),
            ],
        ),
        (
            "a term that starts on a day every month has",
            at(2026, 1, 15),
            1,
            vec![
                at(2026, 1, 15),
                at(2026, 2, 15),
                at(2026, 3, 15),
                at(2026, 4, 15),
                at(2026, 5, 15),
                at(2026, 6, 15),
                at(2026, 7, 15),
                at(2026, 8, 15),
                at(2026, 9, 15),
                at(2026, 10, 15),
                at(2026, 11, 15),
                at(2026, 12, 15),
                at(2027, 1, 15),
            ],
        ),
    ];

    for (case, term_start, interval, slots) in rows {
        let record = monthly(term_start, interval, &[]);
        for (index, slot) in slots.iter().enumerate() {
            // One second before the slot: it is the next one the schedule starts.
            let (next, _previous) = scheduled_instance_slot_boundaries(&record, slot - 1);
            assert_eq!(
                next,
                Some(*slot),
                "case {case:?}, slot {index}: expected the next slot at {slot}, got {next:?}"
            );

            // At the slot: it has started, so the reader reports its end and moves on to the
            // slot after it — the one the next row of the table names.
            let (after, previous) = scheduled_instance_slot_boundaries(&record, *slot);
            assert_eq!(
                previous,
                Some(slot + i64::from(SLOT_HOURS) * SECONDS_PER_HOUR),
                "case {case:?}, slot {index}: expected the end of the slot that has started, \
                 got {previous:?}"
            );
            assert_eq!(
                after,
                slots.get(index + 1).copied(),
                "case {case:?}, slot {index}: expected the slot after it, got {after:?}"
            );
        }
    }
}

/// The CONTRAST, which this rule leaves alone: a day the REQUEST named that a month does not
/// have is no slot in that month at all, so a schedule named on the 31st skips February and
/// every 30-day month — the clamp above is for the term's OWN day of the month only.
#[test]
fn a_named_day_a_month_does_not_have_is_no_slot_in_that_month() {
    let term_start = at(2026, 1, 31);
    let record = monthly(term_start, 1, &[31]);

    // (case, the instant read at, the next slot expected) — the 31sts of 2026 and nothing in
    // between, whichever month the read sits in.
    let rows: Vec<(&str, i64, Option<i64>)> = vec![
        ("inside January", at(2026, 1, 31) - 1, Some(at(2026, 1, 31))),
        (
            "once January's slot has started",
            at(2026, 1, 31),
            Some(at(2026, 3, 31)),
        ),
        (
            "inside February, which has no 31st",
            at(2026, 2, 15),
            Some(at(2026, 3, 31)),
        ),
        (
            "inside April, which has no 31st",
            at(2026, 4, 15),
            Some(at(2026, 5, 31)),
        ),
        (
            "inside November, which has no 31st",
            at(2026, 11, 15),
            Some(at(2026, 12, 31)),
        ),
    ];

    for (case, read_at, expected) in rows {
        let (next, _previous) = scheduled_instance_slot_boundaries(&record, read_at);
        assert_eq!(
            next, expected,
            "case {case:?}: expected the next slot {expected:?}, got {next:?}"
        );
    }
}

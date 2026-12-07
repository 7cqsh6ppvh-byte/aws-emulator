// SPDX-License-Identifier: CC0-1.0

//! Where a MONTHLY Scheduled Instance schedule comes round when the month it reaches is
//! shorter than the day of the month the term started on.
//!
//! RULE: a monthly recurrence that names no `OccurrenceDaySet` comes round once in every
//! `Interval`th month of the term, on the day of the month the term started on — or, where
//! that month does not reach that day, on its LAST day. A month-long period of the term holds
//! one slot whatever the month's length, so the schedule keeps its cadence: the next slot of
//! an every-`n`-months schedule is never more than `n` months away, and a client that reads
//! `NextSlotStartTime` is never sent past a period the recurrence owes it.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: the day of the
//! month the term starts on (15th, 29th, 30th, 31st), the length of the month the period
//! reaches (28, 29, 30 and 31 days), whether that length forces the clamp at all, the
//! `Interval` between periods (1, 2 and 3 months) and whether February falls in a leap year.
//!
//! Driven at the derivation itself ([`ec2::state::scheduled_instance_slot_boundaries`]) with
//! the term's start and the reading instant both named by the row, so every row is a fixed
//! calendar and nothing here depends on the day the suite is run — which is what the
//! clock-relative rows of `tests/all/scheduled_instances.rs` cannot pin.

use ::chrono::{NaiveDate, TimeZone, Utc};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    SCHEDULED_INSTANCE_FREQUENCY_MONTHLY, SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
    ScheduledInstanceRecord, ScheduledInstanceSpec, scheduled_instance_slot_boundaries,
};

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The longest a month can be, which bounds how far away the next slot of an
/// every-`interval`-months schedule may be.
const LONGEST_MONTH_IN_DAYS: i64 = 31;

/// The hours one slot runs for. Any value serves: this suite is about WHEN a slot starts.
const SLOT_HOURS: i32 = 6;

/// One row: the case, the term's start, the months between periods, the instant the report is
/// read at, and the slot the schedule's next one must be.
struct Row {
    case: &'static str,
    /// `(year, month, day, hour)` the term started at, in UTC.
    term_start: (i32, u32, u32, u32),
    /// "The interval quantity" — the months between one period that holds a slot and the next.
    interval: i32,
    /// `(year, month, day, hour)` the report is read at, in UTC.
    read_at: (i32, u32, u32, u32),
    /// `(year, month, day, hour)` the next slot must start at, in UTC.
    next_slot: (i32, u32, u32, u32),
}

/// The rows, spanning the four month lengths and the three intervals.
const ROWS: &[Row] = &[
    // The clamp: a term that started on the 29th, read in a period whose month is February of
    // a common year, which reaches only the 28th.
    Row {
        case: "a term started on the 29th reaching February of a common year",
        term_start: (2026, 8, 29, 1),
        interval: 3,
        read_at: (2026, 12, 7, 0),
        next_slot: (2027, 2, 28, 1),
    },
    // The clamp against a 30-day month, from a term that started on a 31st.
    Row {
        case: "a term started on the 31st reaching a 30-day month",
        term_start: (2026, 3, 31, 12),
        interval: 1,
        read_at: (2026, 4, 1, 0),
        next_slot: (2026, 4, 30, 12),
    },
    // The clamp against a leap February, which reaches the 29th but not the 30th.
    Row {
        case: "a term started on the 30th reaching February of a leap year",
        term_start: (2027, 12, 30, 6),
        interval: 2,
        read_at: (2028, 1, 1, 0),
        next_slot: (2028, 2, 29, 6),
    },
    // No clamp: a leap February DOES reach the 29th, so the day the term started on stands.
    Row {
        case: "a term started on the 29th reaching February of a leap year",
        term_start: (2027, 11, 29, 0),
        interval: 3,
        read_at: (2027, 12, 1, 0),
        next_slot: (2028, 2, 29, 0),
    },
    // No clamp: a day every month reaches, which is the control row for the two above.
    Row {
        case: "a term started on the 15th, a day every month reaches",
        term_start: (2026, 1, 15, 3),
        interval: 1,
        read_at: (2026, 1, 20, 0),
        next_slot: (2026, 2, 15, 3),
    },
    // No clamp, and a 31-day month at the far end of the cadence.
    Row {
        case: "a term started on the 31st reaching a 31-day month",
        term_start: (2026, 1, 31, 9),
        interval: 2,
        read_at: (2026, 2, 1, 0),
        next_slot: (2026, 3, 31, 9),
    },
];

/// `(year, month, day, hour)` in UTC, in seconds since the Unix epoch.
fn at(case: &str, (year, month, day, hour): (i32, u32, u32, u32)) -> i64 {
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| panic!("case {case:?}: {year}-{month}-{day} is a date"));
    let instant = date
        .and_hms_opt(hour, 0, 0)
        .unwrap_or_else(|| panic!("case {case:?}: {hour}:00:00 is a time of day"));
    Utc.from_utc_datetime(&instant).timestamp()
}

/// One stored purchase on a monthly recurrence that names no day of the month.
fn record(index: usize, term_start_secs: i64, interval: i32) -> ScheduledInstanceRecord {
    ScheduledInstanceRecord {
        scheduled_instance_id: format!("sci-{index:04}"),
        spec: ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: SLOT_HOURS,
            recurrence: ScheduledInstanceRecurrence {
                frequency: Some(SCHEDULED_INSTANCE_FREQUENCY_MONTHLY.to_string()),
                interval: Some(interval),
                occurrence_day_set: None,
                occurrence_relative_to_end: Some(false),
                occurrence_unit: None,
            },
            term_start_secs,
            purchased_at_secs: term_start_secs,
        },
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 0,
    }
}

/// RULE: the next slot of a monthly schedule that names no day falls on the day of the month
/// the term started on, clamped to the month's last day where the month is shorter — so it
/// keeps the recurrence's cadence instead of skipping the period.
#[test]
fn a_monthly_slot_falls_on_the_terms_day_or_the_months_last() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let term_start = at(case, row.term_start);
        let read_at = at(case, row.read_at);
        let expected = at(case, row.next_slot);
        let record = record(index, term_start, row.interval);

        let (next, previous) = scheduled_instance_slot_boundaries(&record, read_at);
        let next = next
            .unwrap_or_else(|| panic!("case {case:?}: expected a next slot, got none"));
        assert_eq!(
            next, expected,
            "case {case:?}: expected the slot at {expected}, got {next}"
        );

        // The cadence the recurrence promises: the next slot is no more than `interval`
        // longest-months away, which is what a skipped period would break.
        let bound = i64::from(row.interval) * LONGEST_MONTH_IN_DAYS * SECONDS_PER_DAY;
        assert!(
            next > read_at && next - read_at <= bound,
            "case {case:?}: expected the next slot inside {bound} seconds of {read_at}, got \
             {next}"
        );
        // A slot starts at the time of day the term started at, whether or not the day of the
        // month was clamped.
        assert_eq!(
            (next - term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {next} against a \
             term starting at {term_start}"
        );
        // The slot before it ran its hours, and ended before the one ahead begins.
        let previous = previous
            .unwrap_or_else(|| panic!("case {case:?}: expected the previous slot's end"));
        assert!(
            previous <= next && previous > term_start,
            "case {case:?}: expected the previous slot to have ended by {next}, got {previous}"
        );
    }
}

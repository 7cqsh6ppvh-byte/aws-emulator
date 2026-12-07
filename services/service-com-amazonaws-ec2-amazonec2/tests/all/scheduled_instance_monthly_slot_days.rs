// SPDX-License-Identifier: CC0-1.0

//! Which day of the month a MONTHLY scheduled-instance schedule puts its slot on, for the
//! months that are shorter than the day it would otherwise fall on.
//!
//! The rule under test: **a monthly schedule's slots fall on the days of the month its
//! recurrence names, and a month too short for a day the REQUEST named holds no slot for it;
//! where the recurrence names no day at all, the slot falls on the day of the month the term
//! started on, or on the month's LAST day when that month is shorter — so a schedule that names
//! no day comes round in every period of its term and skips none.**
//!
//! Why it needs a suite of its own: `crate::scheduled_instances` reads the two timeline members
//! against the REAL clock, with each row's term placed a number of days before now, so which
//! month a period lands in — and therefore whether a short month is reached at all — depends on
//! the day the suite happens to run. Here the term's start and the instant the schedule is read
//! at are both FIXED, so every row reaches the month it is about on every day of the year.
//!
//! The rows differ along what the rule generalises over: the day of the month the term starts on
//! (one every month has, and the three only some months have), the length of the month the next
//! period lands in (28, 29, 30 and 31 days, February of a leap year included), the interval
//! between periods, and whether the recurrence NAMES the day or leaves it to the term.

use ::chrono::{NaiveDate, TimeZone, Utc};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec,
};

/// The capacity every row's purchase is on, which nothing here is about.
const ZONE: &str = "us-west-2a";
const PLATFORM: &str = "Linux/UNIX";
const NETWORK_PLATFORM: &str = "EC2-VPC";
const INSTANCE_TYPE: &str = "c4.large";

/// The instant `at` names, in seconds since the Unix epoch.
fn secs(at: NaiveDate, hour: u32, minute: u32) -> i64 {
    Utc.from_utc_datetime(
        &at.and_hms_opt(hour, minute, 0)
            .expect("a time of day inside the day"),
    )
    .timestamp()
}

/// A monthly recurrence of `interval` months, on the days `days` names — or on no day at all,
/// which is the case the term's own day decides.
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase whose term starts at `term_start_secs` and repeats on `recurrence`.
fn purchase(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceSpec {
    ScheduledInstanceSpec {
        availability_zone: ZONE.to_string(),
        instance_type: INSTANCE_TYPE.to_string(),
        platform: PLATFORM.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: 6,
        recurrence,
        term_start_secs,
        purchased_at_secs: term_start_secs - 86_400,
    }
}

/// One row: where the term starts, how the schedule recurs, when the schedule is read, and the
/// slot the read must report as the next one.
struct Row {
    case: &'static str,
    /// The day the term starts on, at 07:30 UTC — the time of day every slot of it falls at.
    term_start: NaiveDate,
    recurrence: ScheduledInstanceRecurrence,
    /// The day the schedule is read on, at 12:00 UTC.
    read_on: NaiveDate,
    /// The day the next slot must start on, at the term's own time of day, or `None` when the
    /// schedule holds no further slot inside its term.
    next_slot_day: Option<NaiveDate>,
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("a day of the calendar")
}

/// The rows. Every date is fixed, so each row reaches the month it is about whenever it runs.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // A quarterly schedule whose term starts on the 29th: the period landing in a
            // 28-day February holds its slot on the 28th rather than holding none, so the next
            // slot is that February's and not the one three months after it.
            case: "every third month from the 29th, the next period in a 28-day February",
            term_start: day(2026, 8, 29),
            recurrence: monthly(3, &[]),
            read_on: day(2026, 12, 7),
            next_slot_day: Some(day(2027, 2, 28)),
        },
        Row {
            // The same term in a LEAP year: February really has the 29th, so the slot is on it.
            case: "every third month from the 29th, the next period in a 29-day February",
            term_start: day(2023, 8, 29),
            recurrence: monthly(3, &[]),
            read_on: day(2023, 12, 7),
            next_slot_day: Some(day(2024, 2, 29)),
        },
        Row {
            // A monthly schedule from the 31st: the next period is a 30-day month.
            case: "every month from the 31st, the next period in a 30-day month",
            term_start: day(2026, 3, 31),
            recurrence: monthly(1, &[]),
            read_on: day(2026, 4, 2),
            next_slot_day: Some(day(2026, 4, 30)),
        },
        Row {
            // And the period after that is a 31-day month, which takes the day itself.
            case: "every month from the 31st, the next period in a 31-day month",
            term_start: day(2026, 3, 31),
            recurrence: monthly(1, &[]),
            read_on: day(2026, 5, 2),
            next_slot_day: Some(day(2026, 5, 31)),
        },
        Row {
            // A day every month has is carried over untouched.
            case: "every month from the 15th",
            term_start: day(2026, 1, 15),
            recurrence: monthly(1, &[]),
            read_on: day(2026, 1, 20),
            next_slot_day: Some(day(2026, 2, 15)),
        },
        Row {
            // The day the REQUEST named: "one or more days of the month (1-31)", and a month
            // without that day holds no slot at all — so a February is skipped and the next
            // slot is March's.
            case: "the 31st named by the request, a February with no 31st",
            term_start: day(2026, 1, 31),
            recurrence: monthly(1, &[31]),
            read_on: day(2026, 2, 2),
            next_slot_day: Some(day(2026, 3, 31)),
        },
        Row {
            // Two named days, one of which February has: that one is the next slot.
            case: "the 28th and the 31st named by the request",
            term_start: day(2026, 1, 31),
            recurrence: monthly(1, &[28, 31]),
            read_on: day(2026, 2, 2),
            next_slot_day: Some(day(2026, 2, 28)),
        },
    ]
}

/// RULE: a monthly schedule naming no day comes round in every period of its term, on the term's
/// own day of the month or on the month's last day when that month is shorter; a day the request
/// named that a month does not have is no slot in that month.
#[test]
fn a_monthly_slot_falls_inside_the_month_its_period_covers() {
    let engine = engine::InMemoryEngine::new();
    let store = engine.state::<Ec2State>();
    for row in rows() {
        let case = row.case;
        let term_start = secs(row.term_start, 7, 30);
        let id = {
            let mut guard = store.lock();
            guard
                .insert_scheduled_instance(purchase(term_start, row.recurrence.clone()))
                .unwrap_or_else(|| panic!("case {case:?}: the store holds the purchase"))
        };
        let guard = store.lock();
        let record = guard
            .scheduled_instances
            .get(&id)
            .unwrap_or_else(|| panic!("case {case:?}: the stored purchase is read back"));
        let (next, previous) = scheduled_instance_slot_boundaries(record, secs(row.read_on, 12, 0));
        let expected = row.next_slot_day.map(|day| secs(day, 7, 30));
        assert_eq!(
            next, expected,
            "case {case:?}: expected the next slot at {expected:?} ({:?}), got {next:?}",
            row.next_slot_day
        );
        // The slot the schedule has already reached is the one before it, so a row that reports
        // a next slot reports an earlier end too: the term started before the read.
        assert!(
            previous.is_some_and(|previous| previous > term_start),
            "case {case:?}: expected the end of the slot the term has already run, got \
             {previous:?}"
        );
    }
}

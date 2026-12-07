// SPDX-License-Identifier: CC0-1.0

//! Where a MONTHLY Scheduled Instance schedule puts its slot in a month shorter than the day
//! it comes round on, at instants this suite chooses rather than at the instant it runs.
//!
//! RULE: a monthly recurrence comes round every `Interval` months — "The interval quantity. The
//! interval unit depends on the value of `frequency`"
//! (`smithy_query(query="doc", shape="ScheduledInstanceRecurrence", member="Interval")`) — and
//! which day of the month it lands on is decided by whether the schedule NAMES one: "for a
//! monthly schedule, this is one or more days of the month (1-31)"
//! (`smithy_query(query="doc", shape="ScheduledInstanceRecurrenceRequest",
//! member="OccurrenceDays")`). A schedule that names its days has a slot only on the days a
//! month really has, so a month without one of them holds no slot for it; a schedule that names
//! none comes round on the day the TERM started on, and a month shorter than that day still
//! holds its period's slot, on that month's last day — the day was the term's and not the
//! schedule's to name, so a period of it is never skipped. Either way a slot starts at the time
//! of day the term started at.
//!
//! The rows are read through the store's own derivation of the two timeline members
//! (`ScheduledInstance$NextSlotStartTime`, `$PreviousSlotEndTime`), given an instant of this
//! suite's choosing: the calendar question is about a February the running clock may be nowhere
//! near, so a row states the term's start, the instant to read at and the slot it must report
//! rather than waiting for the year to come round to it.
//!
//! The rows differ along what the rule generalises over: the day of the month the term starts
//! on (one every month has, the 29th, the 30th and the 31st), the interval (every month and
//! every third), the month the read falls in (one that holds the day and one that does not),
//! and whether the schedule names its days at all.

use ::chrono::{NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec,
};

/// The frequency every row below buys on.
const MONTHLY: &str = "Monthly";

/// The unit a schedule that names days of the month counts them in.
const DAY_OF_MONTH: &str = "DayOfMonth";

/// The platform, network platform, zone, type and price the rows buy on: none of them is what
/// the rule is about, so every row buys the same capacity.
const ZONE: &str = "us-west-2a";
const PLATFORM: &str = "Linux/UNIX";
const NETWORK_PLATFORM: &str = "EC2-VPC";
const INSTANCE_TYPE: &str = "c4.large";
const HOURLY_PRICE: &str = "0.095";

/// How long one slot runs, in hours: short, because what a row reads is where the slot STARTS.
const SLOT_HOURS: i32 = 6;

/// The time of day every term below starts at, so a row can tell a slot at the term's own time
/// of day from one snapped to midnight.
const TERM_HOUR: u32 = 10;
/// See [`TERM_HOUR`].
const TERM_MINUTE: u32 = 30;

/// One row: the term's start, what the schedule names, when the read happens and the slot the
/// report must then name as the next one.
struct Row {
    case: &'static str,
    /// The year, month and day the term starts on.
    term_start: (i32, u32, u32),
    /// `Interval`: how many months apart the schedule comes round.
    interval: i32,
    /// `OccurrenceDays`, or empty for a schedule that names none.
    days: &'static [i32],
    /// The day the read is made on, at the term's own time of day plus an hour so the slot of
    /// that day, if any, has already started.
    read_on: (i32, u32, u32),
    /// The year, month and day the next slot must start on.
    next_slot: (i32, u32, u32),
}

/// The catalog: the days of the month a term can start on crossed with the months a read can
/// fall in, and a schedule that names its own days beside them.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a day every month has",
            term_start: (2026, 1, 15),
            interval: 1,
            days: &[],
            read_on: (2026, 2, 1),
            next_slot: (2026, 2, 15),
        },
        Row {
            case: "the 31st, read in a 28-day February",
            term_start: (2026, 1, 31),
            interval: 1,
            days: &[],
            read_on: (2026, 2, 1),
            next_slot: (2026, 2, 28),
        },
        Row {
            case: "the 31st, read in a month that has one",
            term_start: (2026, 1, 31),
            interval: 1,
            days: &[],
            read_on: (2026, 3, 1),
            next_slot: (2026, 3, 31),
        },
        Row {
            case: "the 31st, read in a 30-day month",
            term_start: (2026, 8, 31),
            interval: 1,
            days: &[],
            read_on: (2026, 9, 1),
            next_slot: (2026, 9, 30),
        },
        Row {
            case: "the 30th, read in a 28-day February",
            term_start: (2026, 1, 30),
            interval: 1,
            days: &[],
            read_on: (2026, 2, 1),
            next_slot: (2026, 2, 28),
        },
        Row {
            case: "the 29th, read in a 29-day February",
            term_start: (2024, 1, 29),
            interval: 1,
            days: &[],
            read_on: (2024, 2, 1),
            next_slot: (2024, 2, 29),
        },
        Row {
            case: "every third month, the quarter landing in a 28-day February",
            term_start: (2026, 8, 29),
            interval: 3,
            days: &[],
            read_on: (2026, 12, 6),
            next_slot: (2027, 2, 28),
        },
        Row {
            case: "every third month, the quarter landing in a month that has the day",
            term_start: (2026, 8, 29),
            interval: 3,
            days: &[],
            read_on: (2027, 3, 1),
            next_slot: (2027, 5, 29),
        },
        // A schedule that NAMES its days keeps the other half of the rule: a month without a
        // named day holds no slot at all for it, so the next one is the next month that has it.
        Row {
            case: "a named 31st skips a February",
            term_start: (2026, 1, 15),
            interval: 1,
            days: &[31],
            read_on: (2026, 2, 1),
            next_slot: (2026, 3, 31),
        },
        Row {
            case: "a named day every month has",
            term_start: (2026, 1, 15),
            interval: 1,
            days: &[20],
            read_on: (2026, 2, 1),
            next_slot: (2026, 2, 20),
        },
    ]
}

/// `(year, month, day)` at the time of day every term below starts at.
fn at(case: &str, (year, month, day): (i32, u32, u32)) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(TERM_HOUR, TERM_MINUTE, 0))
        .unwrap_or_else(|| panic!("case {case:?}: {year}-{month}-{day} is a date"))
}

/// That instant in seconds since the Unix epoch, which is how the store reads one.
fn secs(case: &str, date: (i32, u32, u32)) -> i64 {
    at(case, date).and_utc().timestamp()
}

/// The purchase a row stores: its own term start and recurrence, on the one capacity every row
/// buys.
fn spec(row: &Row) -> ScheduledInstanceSpec {
    let term_start_secs = secs(row.case, row.term_start);
    ScheduledInstanceSpec {
        availability_zone: ZONE.to_string(),
        instance_type: INSTANCE_TYPE.to_string(),
        platform: PLATFORM.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: HOURLY_PRICE.to_string(),
        slot_duration_in_hours: SLOT_HOURS,
        recurrence: ScheduledInstanceRecurrence {
            frequency: Some(MONTHLY.to_string()),
            interval: Some(row.interval),
            occurrence_day_set: (!row.days.is_empty()).then(|| row.days.to_vec()),
            occurrence_relative_to_end: Some(false),
            occurrence_unit: (!row.days.is_empty()).then(|| DAY_OF_MONTH.to_string()),
        },
        term_start_secs,
        purchased_at_secs: term_start_secs,
    }
}

/// RULE: a monthly schedule that names no day comes round on the day the term started on, taken
/// as a shorter month's last day so no period is skipped, while one that names its days has a
/// slot only in a month that really has them — and a slot always starts at the term's own time
/// of day.
#[test]
fn a_monthly_schedule_lands_inside_a_month_shorter_than_the_day_it_comes_round_on() {
    for row in rows() {
        let case = row.case;
        let engine = engine::InMemoryEngine::new();
        let store = engine.state::<Ec2State>();
        let id = {
            let mut guard = store.lock();
            guard
                .insert_scheduled_instance(spec(&row))
                .unwrap_or_else(|| panic!("case {case:?}: the purchase is stored"))
        };
        // An hour past the term's own time of day, so a slot that starts on the day of the read
        // has already started and the NEXT one is what the row is about.
        let read_at = secs(case, row.read_on) + 60 * 60;
        let (next, previous) = {
            let guard = store.lock();
            let record = guard
                .scheduled_instances
                .get(&id)
                .unwrap_or_else(|| panic!("case {case:?}: the stored purchase is readable"));
            scheduled_instance_slot_boundaries(record, read_at)
        };

        let expected = secs(case, row.next_slot);
        assert_eq!(
            next,
            Some(expected),
            "case {case:?}: expected the next slot at {} ({:?}), got {next:?}",
            expected,
            row.next_slot
        );
        let term_start = secs(case, row.term_start);
        assert_eq!(
            (expected - term_start).rem_euclid(24 * 60 * 60),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {expected} \
             against a term starting at {term_start}"
        );
        assert!(
            previous.is_some_and(|previous| previous <= read_at + i64::from(SLOT_HOURS) * 60 * 60),
            "case {case:?}: expected the end of a slot that has already started, got {previous:?}"
        );
    }
}

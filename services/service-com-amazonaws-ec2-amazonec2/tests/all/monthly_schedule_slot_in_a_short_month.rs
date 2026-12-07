// SPDX-License-Identifier: CC0-1.0

//! What a MONTHLY Scheduled Instance schedule that names no day of the month does in a month
//! shorter than the day its term started on — read through the one projection every report of a
//! purchase goes through (`scheduled_instance_slot_boundaries`), at instants this suite fixes
//! rather than at the instant it happens to run.
//!
//! The rule under test: **a monthly schedule that names no `OccurrenceDays` has its slot on the
//! same day of the month the term started on, and a month that is SHORTER than that day holds
//! its slot on that month's LAST day — so the schedule comes round every interval of months the
//! term covers and skips no month. A schedule that NAMES its days keeps the published-day
//! reading instead: "for a monthly schedule, this is one or more days of the month (1-31)", and
//! a named day a shorter month does not have is no slot in that month.**
//!
//! `smithy_query(query="shape", shape="ScheduledInstanceRecurrence")`: `Frequency`
//! ("Daily", "Weekly", or "Monthly"), `Interval` ("the interval quantity. The interval unit
//! depends on the value of `Frequency`"), `OccurrenceDaySet`, `OccurrenceRelativeToEnd` and
//! `OccurrenceUnit`; `ScheduledInstance$NextSlotStartTime` is "the time for the next schedule to
//! start".
//!
//! The rows span what the rule generalises over:
//!
//! * the day of the month the term starts on: the 31st, the 30th, the 29th and the 28th — the
//!   days only some months have, each in a term that covers at least one month too short for it
//!   — beside a day every month has;
//! * the interval, so the rule is not keyed to a schedule that comes round every month: every
//!   month, every second month and every third month (the one whose slots land on February from
//!   a term that started in August);
//! * a term that starts in a leap year's February, so the clamped day is a 29th that does exist;
//! * and the complement, on the same instants: a schedule that NAMES the 31st has no slot in a
//!   30-day month, which is what says the clamping belongs to the schedule that names no day.
//!
//! Nothing here reads the clock: every term start and every instant the schedule is asked about
//! is a fixed UTC date, so the suite answers the same on every host and on every day.

use ::chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ScheduledInstanceRecord, ScheduledInstanceSpec,
    SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

/// The frequency these rows are about.
/// Source: `smithy_query(query="shape", shape="ScheduledInstanceRecurrence")` — `Frequency` is
/// "Daily", "Weekly", or "Monthly".
const MONTHLY: &str = "Monthly";

/// The unit a monthly schedule names its days in, where it names any.
const DAY_OF_MONTH: &str = "DayOfMonth";

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The longest month, in days: the ceiling one interval of months can span.
const LONGEST_MONTH_IN_DAYS: i64 = 31;

/// The instant `date` at noon UTC — the time of day every row's term starts at, so a slot's own
/// date is never the day before or after it through a time-of-day boundary.
fn at_noon(date: NaiveDate) -> NaiveDateTime {
    date.and_hms_opt(12, 0, 0)
        .expect("noon is a time of every day")
}

/// A UTC date, which a row names as `(year, month, day)`.
fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| panic!("{year}-{month}-{day} is a date"))
}

/// Seconds since the Unix epoch of `date` at noon UTC.
fn secs(date: NaiveDate) -> i64 {
    at_noon(date).and_utc().timestamp()
}

/// The recurrence of a monthly schedule coming round every `interval` months, on the days it
/// names (none at all, where `days` is empty).
fn monthly(interval: i32, days: &[u32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some(MONTHLY.to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty())
            .then(|| days.iter().map(|day| i32::try_from(*day).unwrap_or(0)).collect()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| DAY_OF_MONTH.to_string()),
    }
}

/// One stored purchase whose term starts at noon on `term_start` and repeats on `recurrence`.
///
/// Built here rather than bought, because the operation that buys one is still a scaffold: the
/// timeline this suite is about is derived from the stored terms, so the record is what it needs.
fn record(term_start: NaiveDate, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceRecord {
    let term_start_secs = secs(term_start);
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
            term_start_secs,
            purchased_at_secs: term_start_secs - SECONDS_PER_DAY,
        },
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        total_scheduled_instance_hours: 72,
    }
}

/// Every slot of `record`'s term, in order, walked the way a caller reading the purchase over
/// and over sees them: each answer is the next slot that has not started at the instant asked
/// about, and the walk moves on to one second after that slot.
///
/// Bounded by the slots one term can hold, so a schedule that stopped moving cannot loop here.
fn slots_of_term(record: &ScheduledInstanceRecord) -> Vec<NaiveDateTime> {
    let mut walked: Vec<NaiveDateTime> = Vec::new();
    // One second before the term starts, so the term's own first slot is among the answers.
    let mut asked_at = record.spec.term_start_secs - 1;
    while let (Some(next), _) = scheduled_instance_slot_boundaries(record, asked_at) {
        let Some(slot) = ::chrono::DateTime::from_timestamp(next, 0).map(|at| at.naive_utc()) else {
            break;
        };
        walked.push(slot);
        asked_at = next;
        assert!(
            walked.len() <= usize::try_from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS).unwrap_or(365),
            "a term of {SCHEDULED_INSTANCE_TERM_DURATION_DAYS} days cannot hold \
             {} monthly slots",
            walked.len()
        );
    }
    walked
}

/// The day of the month `date`'s month ends on.
fn month_length(date: NaiveDate) -> u32 {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .unwrap_or(28)
}

/// How many months separate two dates.
fn months_between(earlier: NaiveDate, later: NaiveDate) -> i32 {
    (later.year() - earlier.year()) * 12 + (later.month() as i32 - earlier.month() as i32)
}

/// One row: a term start and an interval, with the day of the month the schedule is keyed on.
struct Row {
    case: &'static str,
    term_start: NaiveDate,
    interval: i32,
}

/// The rows, spanning the day of the month a term can start on and the interval of months a
/// schedule can come round on.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term starting on the 31st, every month",
            term_start: date(2026, 1, 31),
            interval: 1,
        },
        Row {
            case: "a term starting on the 30th, every month",
            term_start: date(2026, 1, 30),
            interval: 1,
        },
        Row {
            case: "a term starting on the 29th, every month",
            term_start: date(2026, 1, 29),
            interval: 1,
        },
        Row {
            case: "a term starting on the 28th, every month",
            term_start: date(2026, 1, 28),
            interval: 1,
        },
        Row {
            case: "a term starting on a day every month has, every month",
            term_start: date(2026, 1, 15),
            interval: 1,
        },
        Row {
            case: "a term starting on the 31st, every second month",
            term_start: date(2026, 3, 31),
            interval: 2,
        },
        Row {
            case: "a term starting on the 29th, every third month: its slots reach February",
            term_start: date(2026, 8, 29),
            interval: 3,
        },
        Row {
            case: "a term starting on a leap year's 29th of February, every month",
            term_start: date(2028, 2, 29),
            interval: 1,
        },
    ]
}

/// A monthly schedule that names no day keeps coming round: every slot of the term sits one
/// interval of months after the one before it, on the day the term started on or on the last day
/// of a month too short for it, and no month the schedule covers is skipped.
#[test]
fn a_monthly_schedule_naming_no_day_skips_no_month() {
    for Row {
        case,
        term_start,
        interval,
    } in rows()
    {
        let record = record(term_start, monthly(interval, &[]));
        let slots = slots_of_term(&record);
        assert!(
            slots.len() > 1,
            "case {case:?}: a term of {SCHEDULED_INSTANCE_TERM_DURATION_DAYS} days must hold more \
             than one slot of a schedule coming round every {interval} month(s), got {slots:?}"
        );

        // The term's own start is its first slot.
        assert_eq!(
            slots[0],
            at_noon(term_start),
            "case {case:?}: the term's first slot is the instant the term started, got {:?}",
            slots[0]
        );

        for pair in slots.windows(2) {
            let (earlier, later) = (pair[0], pair[1]);
            // One interval of months on, never more: that is what says no month was skipped.
            assert_eq!(
                months_between(earlier.date(), later.date()),
                interval,
                "case {case:?}: expected the slot after {earlier} one interval of {interval} \
                 month(s) on, got {later}"
            );
            let gap = later.and_utc().timestamp() - earlier.and_utc().timestamp();
            assert!(
                gap <= i64::from(interval) * LONGEST_MONTH_IN_DAYS * SECONDS_PER_DAY,
                "case {case:?}: expected at most {interval} month(s) between {earlier} and \
                 {later}, got {gap} seconds"
            );
        }

        for slot in &slots {
            // The day the term started on, or the last day of a month that does not have it.
            let expected = term_start.day().min(month_length(slot.date()));
            assert_eq!(
                slot.day(),
                expected,
                "case {case:?}: expected the slot in {}-{} on day {expected}, got {slot}",
                slot.year(),
                slot.month()
            );
            // Every slot starts at the time of day the term started at.
            assert_eq!(
                slot.time(),
                at_noon(term_start).time(),
                "case {case:?}: expected a slot at the term's own time of day, got {slot}"
            );
            let start = slot.and_utc().timestamp();
            assert!(
                start >= record.spec.term_start_secs && start <= record.term_end_secs,
                "case {case:?}: expected every slot inside the term, got {slot}"
            );
        }
    }
}

/// The complement, on the same terms: a schedule that NAMES a day of the month keeps the
/// published-day reading, so a month that does not have the named day holds no slot at all —
/// which is what says the clamping above belongs to the schedule that names no day.
#[test]
fn a_monthly_schedule_naming_a_day_has_no_slot_in_a_month_without_it() {
    // (case, the day the schedule names, the months of 2026 that have no such day)
    let rows: [(&str, u32, &[u32]); 2] = [
        (
            "a schedule naming the 31st",
            31,
            &[2, 4, 6, 9, 11],
        ),
        ("a schedule naming the 30th", 30, &[2]),
    ];

    for (case, named, monthless) in rows {
        let record = record(date(2026, 1, 15), monthly(1, &[named]));
        let slots = slots_of_term(&record);
        assert!(
            !slots.is_empty(),
            "case {case:?}: a term must hold the slots of the day the schedule names"
        );
        for slot in &slots {
            assert_eq!(
                slot.day(),
                named,
                "case {case:?}: every slot sits on the day the schedule named, got {slot}"
            );
        }
        for month in monthless {
            assert!(
                !slots
                    .iter()
                    .any(|slot| slot.year() == 2026 && slot.month() == *month),
                "case {case:?}: month {month} of 2026 has no day {named}, so it holds no slot, \
                 got {slots:?}"
            );
        }
    }
}

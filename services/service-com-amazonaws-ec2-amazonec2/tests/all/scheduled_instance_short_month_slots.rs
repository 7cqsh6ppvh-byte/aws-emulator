// SPDX-License-Identifier: CC0-1.0

//! Which day of a SHORT month a monthly Scheduled Instance schedule comes round on.
//!
//! The rule: a monthly schedule that names no occurrence day comes round once in EVERY period
//! it falls in — that is what one term's slots are counted as
//! (`ScheduledInstanceRecurrence$Interval`, "the interval quantity. The interval unit depends
//! on the value of `frequency`", and the hours the term is charged for,
//! `ScheduledInstance$TotalScheduledInstanceHours`) — on the day of the month the term itself
//! started on, or on that month's LAST day where the month does not reach that day. A term
//! that starts on a 29th, a 30th or a 31st therefore has a slot in February and in every
//! 30-day month, rather than losing the whole period; the days a request NAMES keep their own
//! rule, under which a month without the named day holds no slot at all
//! (`$OccurrenceDays`, "for a monthly schedule, this is one or more days of the month
//! (1-31)").
//!
//! Two tables:
//!
//! 1. the rule itself, over the service's own projection of a stored purchase
//!    (`scheduled_instance_slot_boundaries`, which `DescribeScheduledInstances` reports
//!    through), with the clock passed in — so each row is a fixed calendar case: a term
//!    starting on the 31st read in a common February and in a leap one, a quarterly term whose
//!    quarter lands in February, a 31st in a 30-day month, a two-month interval across a year
//!    boundary, a day every month has, and the two rows that pin the UNCHANGED rules for the
//!    days a request names and for a day counted from the month's end;
//! 2. the same rule end to end over the wire the service speaks, with the schedule read back
//!    through `DescribeScheduledInstances` at the clock the handler reads, for a term that
//!    started on a 31st at both an interval of one month and of three.
//!
//! The rows differ along what the rule generalises over: the day of the month the term starts
//! on (the 15th, the 29th, the 30th, the 31st), the length of the month the slot falls in (28,
//! 29, 30 and 31 days), the interval (one, two and three months) and whether the schedule
//! names its days at all.

use ::chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec,
};

use super::ec2_query::{call, element, emulator};

/// The operation the wire table calls.
const ACTION: &str = "DescribeScheduledInstances";

/// The Region the wire table signs for.
const REGION: &str = "us-west-2";

/// The platform and network platform a stored purchase carries — "The platform (`Linux/UNIX`
/// or `Windows`)" (`ScheduledInstance$Platform`).
const LINUX: &str = "Linux/UNIX";
const NETWORK_PLATFORM: &str = "EC2-VPC";

/// One of the types a Scheduled Instance runs: "You can specify one of the C3, C4, M4, or R3
/// instance types" (`ScheduledInstanceAvailability$InstanceType`).
const C4_LARGE: &str = "c4.large";

/// The slot every row buys, in hours, and the same in seconds — long enough to be told from
/// the slot's start in the `previousSlotEndTime` assertions.
const SLOT_HOURS: i32 = 6;
const SLOT_SECONDS: i64 = 6 * 3600;

const SECONDS_PER_DAY: i64 = 24 * 3600;

/// The term AWS sells: "The minimum term. The only possible value is 365 days"
/// (`ScheduledInstanceAvailability$MinTermDurationInDays`).
const TERM_DURATION_IN_DAYS: i64 = 365;

/// A UTC calendar instant as seconds since the Unix epoch — how every row states a term's
/// start, the clock it is read at, and the slot it must report.
fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("{year}-{month}-{day} {hour}:{minute} is a calendar instant"))
}

/// The UTC instant `secs` names, for the day-of-month assertions.
fn utc(secs: i64) -> NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .expect("an instant inside the representable range")
        .naive_utc()
}

/// How many days the month `at` falls in has.
fn month_length(at: NaiveDateTime) -> u32 {
    at.date()
        .with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .expect("a month has a last day")
}

/// The recurrence a row buys on.
fn recurrence(interval: i32, days: &[i32], relative_to_end: bool) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(relative_to_end),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase to store, on the schedule a row names.
fn purchase(term_start_secs: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceSpec {
    ScheduledInstanceSpec {
        availability_zone: format!("{REGION}a"),
        instance_type: C4_LARGE.to_string(),
        platform: LINUX.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: SLOT_HOURS,
        recurrence,
        term_start_secs,
        purchased_at_secs: term_start_secs - SECONDS_PER_DAY,
    }
}

/// Store `spec` through the store's own writer — the one path a purchase is recorded by — and
/// answer the id it was minted.
///
/// `PurchaseScheduledInstances` is the operation that buys one and is still a scaffold under
/// its own issue, so a suite that needs an inventory writes one the way the sibling suites do.
fn seed(engine: &engine::InMemoryEngine, spec: ScheduledInstanceSpec) -> String {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    guard
        .insert_scheduled_instance(spec)
        .expect("the store holds far fewer purchases than its ceiling")
}

/// What the service reports for the stored purchase `id` at `now_secs`: the start of the next
/// slot and the end of the previous one, read through the projection
/// `DescribeScheduledInstances` answers from.
fn boundaries(engine: &engine::InMemoryEngine, id: &str, now_secs: i64) -> (Option<i64>, Option<i64>) {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    let record = guard
        .scheduled_instances
        .get(id)
        .expect("the purchase just stored");
    scheduled_instance_slot_boundaries(record, now_secs)
}

/// The slots a monthly schedule of `interval` months, naming no day, puts in the term that
/// started at `term_start_secs` — derived here from the calendar alone: the term's own day of
/// the month, held to the month each period is.
fn expected_monthly_slots(term_start_secs: i64, interval: u32) -> Vec<i64> {
    let term_start = utc(term_start_secs);
    let term_end = term_start_secs + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY;
    (0..)
        .map(|period: u32| term_start.checked_add_months(Months::new(period * interval)))
        .take_while(Option::is_some)
        .flatten()
        .map(|slot| slot.and_utc().timestamp())
        .take_while(|slot| *slot <= term_end)
        .collect()
}

#[test]
fn a_month_shorter_than_the_day_the_term_started_on_holds_its_slot_on_its_last_day() {
    /// A row: the case, the term's start, the interval, the days it names, whether those are
    /// counted from the end of the month, the clock it is read at, and the two instants the
    /// schedule must report.
    struct Row {
        case: &'static str,
        term_start: i64,
        interval: i32,
        days: Vec<i32>,
        relative_to_end: bool,
        now: i64,
        next_slot: i64,
        previous_slot: i64,
    }

    let rows = vec![
        Row {
            case: "a term that started on the 31st, read in a February of 28 days",
            term_start: at(2026, 1, 31, 5, 0),
            interval: 1,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2026, 2, 10, 0, 0),
            next_slot: at(2026, 2, 28, 5, 0),
            previous_slot: at(2026, 1, 31, 5, 0),
        },
        Row {
            case: "the same term read in a leap February",
            term_start: at(2024, 1, 31, 5, 0),
            interval: 1,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2024, 2, 10, 0, 0),
            next_slot: at(2024, 2, 29, 5, 0),
            previous_slot: at(2024, 1, 31, 5, 0),
        },
        Row {
            case: "a term that started on the 29th, every third month, the quarter in February",
            term_start: at(2026, 8, 29, 0, 20),
            interval: 3,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2026, 12, 7, 12, 0),
            next_slot: at(2027, 2, 28, 0, 20),
            previous_slot: at(2026, 11, 29, 0, 20),
        },
        Row {
            case: "a term that started on the 31st, read in a month of 30 days",
            term_start: at(2026, 3, 31, 9, 0),
            interval: 1,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2026, 4, 15, 0, 0),
            next_slot: at(2026, 4, 30, 9, 0),
            previous_slot: at(2026, 3, 31, 9, 0),
        },
        Row {
            case: "a term that started on the 30th, every second month, across a year boundary",
            term_start: at(2026, 12, 30, 0, 0),
            interval: 2,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2027, 1, 20, 0, 0),
            next_slot: at(2027, 2, 28, 0, 0),
            previous_slot: at(2026, 12, 30, 0, 0),
        },
        Row {
            case: "a term that started on a day every month has",
            term_start: at(2026, 1, 15, 7, 0),
            interval: 1,
            days: Vec::new(),
            relative_to_end: false,
            now: at(2026, 2, 1, 0, 0),
            next_slot: at(2026, 2, 15, 7, 0),
            previous_slot: at(2026, 1, 15, 7, 0),
        },
        Row {
            // The unchanged rule for the days a REQUEST names: February has no 31st, so that
            // month holds no slot at all and the schedule's next slot is March's.
            case: "a schedule that names the 31st, in a month without one",
            term_start: at(2026, 1, 5, 8, 0),
            interval: 1,
            days: vec![31],
            relative_to_end: false,
            now: at(2026, 2, 1, 0, 0),
            next_slot: at(2026, 3, 31, 8, 0),
            previous_slot: at(2026, 1, 31, 8, 0),
        },
        Row {
            // And the unchanged rule for a day counted from the end of the month, which every
            // month has: the month's own last day, whatever its length.
            case: "a schedule counted from the end of the month",
            term_start: at(2026, 1, 10, 0, 0),
            interval: 1,
            days: vec![1],
            relative_to_end: true,
            now: at(2026, 2, 5, 0, 0),
            next_slot: at(2026, 2, 28, 0, 0),
            previous_slot: at(2026, 1, 31, 0, 0),
        },
    ];

    for row in rows {
        let case = row.case;
        let (_router, engine) = emulator();
        let id = seed(
            &engine,
            purchase(
                row.term_start,
                recurrence(row.interval, &row.days, row.relative_to_end),
            ),
        );
        let (next, previous_end) = boundaries(&engine, &id, row.now);

        assert_eq!(
            next,
            Some(row.next_slot),
            "case {case:?}: expected the next slot at {} ({}), got {:?} ({:?})",
            row.next_slot,
            utc(row.next_slot),
            next,
            next.map(utc)
        );
        assert_eq!(
            previous_end,
            Some(row.previous_slot + SLOT_SECONDS),
            "case {case:?}: expected the previous slot's end at {} ({}), got {:?} ({:?})",
            row.previous_slot + SLOT_SECONDS,
            utc(row.previous_slot + SLOT_SECONDS),
            previous_end,
            previous_end.map(utc)
        );
        // Every slot starts at the time of day the term started at, whichever day of the month
        // it lands on.
        assert_eq!(
            (row.next_slot - row.term_start).rem_euclid(SECONDS_PER_DAY),
            0,
            "case {case:?}: expected a slot at the term's own time of day, got {} against a \
             term starting at {}",
            utc(row.next_slot),
            utc(row.term_start)
        );
    }
}

#[tokio::test]
async fn the_wire_reports_a_slot_in_every_period_of_a_term_that_started_on_a_31st() {
    for interval in [1_u32, 3] {
        let case = format!("a term that started on a 31st, every {interval} month(s)");
        let (router, engine) = emulator();

        // The latest 31st at least 40 days back, so the term is well under way and its next
        // slot is months rather than seconds away from the read below. A month without a 31st
        // can stand between the two, so the walk looks back far enough to cross one.
        let now_at_setup = ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
            .unwrap_or(0);
        let mut start = utc(now_at_setup - 40 * SECONDS_PER_DAY)
            .date()
            .and_hms_opt(0, 0, 0)
            .expect("midnight is a time of day");
        for _ in 0..70 {
            if start.day() == 31 {
                break;
            }
            start = start
                .checked_sub_days(Days::new(1))
                .expect("a day inside the representable range");
        }
        assert_eq!(
            start.day(),
            31,
            "case {case:?}: the row's term must start on a 31st, got {start}"
        );
        let term_start = start.and_utc().timestamp();

        let id = seed(
            &engine,
            purchase(
                term_start,
                recurrence(i32::try_from(interval).unwrap_or(1), &[], false),
            ),
        );
        let candidates = expected_monthly_slots(term_start, interval);
        assert!(
            candidates.len() > 1,
            "case {case:?}: a term of {TERM_DURATION_IN_DAYS} days holds more than one slot of \
             a {interval}-month schedule, got {candidates:?}"
        );

        let before = ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
            .unwrap_or(0);
        let (status, body) = call(&router, REGION, ACTION, &Vec::new()).await;
        let after = ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
            .unwrap_or(0);
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "scheduledInstanceId").as_deref(),
            Some(id.as_str()),
            "case {case:?}: expected the stored purchase reported, got {body}"
        );
        let reported = element(&body, "nextSlotStartTime")
            .and_then(|value| {
                ::aws_smithy_types::DateTime::from_str(
                    &value,
                    ::aws_smithy_types::date_time::Format::DateTime,
                )
                .ok()
            })
            .map(|at| at.secs())
            .unwrap_or_else(|| panic!("case {case:?}: expected a next slot start: {body}"));

        // The reported slot is one the calendar rule puts in the term — not a month later,
        // which is what skipping a short month would report.
        assert!(
            candidates.contains(&reported),
            "case {case:?}: expected one of the schedule's own slots {:?}, got {reported} ({})",
            candidates.iter().map(|slot| utc(*slot)).collect::<Vec<_>>(),
            utc(reported)
        );
        assert!(
            reported > before,
            "case {case:?}: expected a slot that has not started yet, got {} against a read at \
             {}",
            utc(reported),
            utc(before)
        );
        assert!(
            !candidates
                .iter()
                .any(|slot| *slot > after && *slot < reported),
            "case {case:?}: expected the FIRST slot after the read, got {} while {:?} comes \
             first",
            utc(reported),
            candidates
                .iter()
                .filter(|slot| **slot > after && **slot < reported)
                .map(|slot| utc(*slot))
                .collect::<Vec<_>>()
        );
        // And it is on the day the term started on, or on its month's last day where that
        // month is shorter.
        let day = utc(reported);
        assert_eq!(
            day.day(),
            31_u32.min(month_length(day)),
            "case {case:?}: expected the slot on the 31st or on its month's last day, got {day}"
        );
    }
}

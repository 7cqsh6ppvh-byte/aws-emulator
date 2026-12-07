// SPDX-License-Identifier: CC0-1.0

//! What a MONTHLY Scheduled Instance schedule that names no day comes round on, in a month too
//! short for the day the term started on.
//!
//! RULE under test: **a monthly recurrence carrying no `OccurrenceDaySet` comes round on the day
//! of the month the term started on, and what says WHICH months hold a slot is the interval
//! ("the interval quantity. The interval unit depends on the value of `frequency`. For example,
//! every 2 weeks or every 2 months") — so every month the interval counts holds that schedule's
//! slot, on the month's last day where the month is too short for the term's day.** A day the
//! request NAMES is a different thing — "one or more days of the month (1-31)" — and a month
//! that has no such day holds no slot for it; this suite is about the day no request named.
//!
//! Without it a term that started on the 29th, 30th or 31st silently loses the slot of every
//! shorter month: `DescribeScheduledInstances` then reports a `nextSlotStartTime` a whole
//! interval late, so a client scheduling work around the next slot — or billing against the
//! slots of a term — misses the one February, April, June, September or November really holds.
//!
//! The rows differ along what the rule generalises over: the day of the month the term started
//! on (the 31st, the 30th, the 29th and a day every month has, as the control), and the interval
//! the schedule is counted in (every month, every second, every third). The month walk is driven
//! from a FIXED term start through the service's own slot reader, so the calendar it crosses —
//! February and the four 30-day months — is the same whatever day the suite runs on, and one
//! case drives the same rule end to end over the ec2Query wire.

use ::aws_smithy_types::date_time::Format;
use ::aws_smithy_types::DateTime;
use ::chrono::{Datelike, Days, Months, NaiveDate};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceRecord, ScheduledInstanceSpec, SCHEDULED_INSTANCE_FREQUENCY_MONTHLY,
    SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

use super::ec2_query::{call, emulator};
use super::wire::{child_text, document, set_items};

/// The Region the wire case is signed for.
const REGION: &str = "us-west-2";

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The longest month there is, which is the widest a one-interval step can be — the bound the
/// wire case holds the next slot inside.
const LONGEST_MONTH_IN_DAYS: i64 = 31;

/// A monthly recurrence counted in `interval` months, naming no day: "you can't specify this
/// value with a daily schedule" is the only case `OccurrenceDaySet` is barred in, so a monthly
/// schedule that names none has left the day to the term it was bought on.
fn every_nth_month(interval: i32) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some(SCHEDULED_INSTANCE_FREQUENCY_MONTHLY.to_string()),
        interval: Some(interval),
        occurrence_day_set: None,
        occurrence_relative_to_end: Some(false),
        occurrence_unit: None,
    }
}

/// One purchase on that schedule, whose term starts at `term_start_secs`.
fn purchase(term_start_secs: i64, interval: i32) -> ScheduledInstanceSpec {
    ScheduledInstanceSpec {
        availability_zone: format!("{REGION}a"),
        instance_type: "c4.large".to_string(),
        platform: "Linux/UNIX".to_string(),
        network_platform: "EC2-VPC".to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: 6,
        recurrence: every_nth_month(interval),
        term_start_secs,
        purchased_at_secs: term_start_secs - SECONDS_PER_DAY,
    }
}

/// The last day of the month `date` is in, which is the day a month too short for the term's own
/// day comes round on — and the longest day of the month any term can start on.
fn last_day_of_the_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .expect("a month inside the representable range has a last day")
}

/// The day of the month a schedule whose term started on `term_day` comes round on in the month
/// `month` begins: the term's own day, or that month's last where it is shorter.
fn expected_day(month: NaiveDate, term_day: u32) -> u32 {
    term_day.min(last_day_of_the_month(month).day())
}

/// One row of the month walk: the term's start, the interval the schedule is counted in, and how
/// many steps of it the walk takes.
struct Row {
    case: &'static str,
    /// The term's first day, written out so the calendar the walk crosses is fixed.
    term_start: (i32, u32, u32),
    interval: i32,
    /// How many further slots the walk asks for. Each is one interval on from the one before, so
    /// the product stays inside the term's own twelve months.
    steps: u32,
}

/// The rows: a term starting on each day of the month a shorter month can lack (the 31st, the
/// 30th, the 29th), against a day every month has, over the intervals a monthly schedule is
/// counted in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a term that started on the 31st, counted every month",
            term_start: (2026, 1, 31),
            interval: 1,
            steps: 11,
        },
        Row {
            case: "a term that started on the 31st, counted every second month",
            term_start: (2026, 1, 31),
            interval: 2,
            steps: 5,
        },
        Row {
            case: "a term that started on the 30th, counted every month",
            term_start: (2026, 3, 30),
            interval: 1,
            steps: 11,
        },
        Row {
            case: "a term that started on the 29th, counted every third month",
            term_start: (2026, 11, 29),
            interval: 3,
            steps: 3,
        },
        Row {
            case: "a term that started on a day every month has, counted every month",
            term_start: (2026, 1, 15),
            interval: 1,
            steps: 11,
        },
    ]
}

/// RULE: see the module header — every month the interval counts holds a slot, on the term's own
/// day or the month's last where the month is shorter.
#[test]
fn every_counted_month_holds_a_slot_whatever_day_the_term_started_on() {
    for row in rows() {
        let Row {
            case,
            term_start,
            interval,
            steps,
        } = row;
        let (year, month, day) = term_start;
        let first_day = NaiveDate::from_ymd_opt(year, month, day)
            .unwrap_or_else(|| panic!("case {case:?}: the row names a real date"));
        let term_start_secs = first_day
            .and_hms_opt(7, 30, 0)
            .expect("a time of day inside the representable range")
            .and_utc()
            .timestamp();
        let record = ScheduledInstanceRecord {
            scheduled_instance_id: "si-0000000000000000".to_string(),
            spec: purchase(term_start_secs, interval),
            term_end_secs: term_start_secs
                + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
            total_scheduled_instance_hours: 0,
        };

        // The walk: each slot is asked for from the one before, so the answer is the next slot of
        // the schedule rather than the first one of the term.
        let mut asked_from = term_start_secs;
        for step in 1..=steps {
            let (next, _previous) = scheduled_instance_slot_boundaries(&record, asked_from);
            let next = next.unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a slot {step} interval(s) into the term, got none \
                     from {asked_from}"
                )
            });
            let slot = ::chrono::DateTime::from_timestamp(next, 0)
                .unwrap_or_else(|| panic!("case {case:?}: the slot is a real instant"))
                .naive_utc();
            // The month that slot belongs to is the term's month that many intervals on...
            let counted_month = first_day
                .with_day(1)
                .and_then(|first| {
                    first.checked_add_months(Months::new(step * u32::try_from(interval).ok()?))
                })
                .unwrap_or_else(|| panic!("case {case:?}: the counted month is representable"));
            assert_eq!(
                (slot.date().year(), slot.date().month()),
                (counted_month.year(), counted_month.month()),
                "case {case:?}: expected slot {step} in {counted_month}, got {slot}"
            );
            // ...on the term's own day, or that month's last where the month is shorter...
            assert_eq!(
                slot.date().day(),
                expected_day(counted_month, day),
                "case {case:?}: expected slot {step} on day {}, got {slot}",
                expected_day(counted_month, day)
            );
            // ...at the time of day the term started at.
            assert_eq!(
                (next - term_start_secs).rem_euclid(SECONDS_PER_DAY),
                0,
                "case {case:?}: expected slot {step} at the term's own time of day, got {slot}"
            );
            asked_from = next;
        }
    }
}

/// RULE: see the module header, over the ec2Query wire — the report of a purchase whose term
/// started on the last day of a month names the next slot of the month the interval counts,
/// whatever that month's length.
///
/// The term's start is read off the clock the service reads, so the case holds on every calendar
/// day: a term that started on the last day of the month four months ago is counted in threes,
/// which puts its next slot two months ahead — inside one interval of months whether the month
/// it lands in is February or a 31-day month.
#[tokio::test]
async fn a_report_names_the_next_slot_of_the_month_the_interval_counts() {
    let case = "a term started on the last day of a month, counted every third month";
    let (router, engine) = emulator();
    let now_secs = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
        .unwrap_or(0);
    let today = ::chrono::DateTime::from_timestamp(now_secs, 0)
        .expect("the clock reads a representable instant")
        .naive_utc()
        .date();
    let interval = 3;
    // The month the term started in: four months back, so the period before this one is already
    // past and the next one the interval counts is two months ahead.
    let term_month = today
        .with_day(1)
        .and_then(|first| first.checked_sub_months(Months::new(4)))
        .expect("four months back is representable");
    let term_first_day = last_day_of_the_month(term_month);
    let term_start_secs = term_first_day
        .and_hms_opt(0, 0, 1)
        .expect("a time of day inside the representable range")
        .and_utc()
        .timestamp();

    let id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard
            .insert_scheduled_instance(purchase(term_start_secs, interval))
            .expect("the store holds far fewer purchases than its ceiling")
    };

    let (status, body) = call(
        &router,
        REGION,
        "DescribeScheduledInstances",
        &[("ScheduledInstanceId.1".to_string(), id.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the report to be served, got {status} {body}"
    );
    let parsed = document(case, &body);
    let reported = set_items(parsed.root_element(), "scheduledInstanceSet")
        .into_iter()
        .find(|item| child_text(*item, "scheduledInstanceId").as_deref() == Some(id.as_str()))
        .unwrap_or_else(|| panic!("case {case:?}: expected the purchase reported: {body}"));
    let next = child_text(reported, "nextSlotStartTime")
        .and_then(|text| DateTime::from_str(&text, Format::DateTime).ok())
        .map(|at| at.secs())
        .unwrap_or_else(|| panic!("case {case:?}: expected a next slot start: {body}"));

    // The month the interval counts next, and the day that month can hold.
    let counted_month = term_month
        .checked_add_months(Months::new(6))
        .expect("six months on is representable");
    let slot = ::chrono::DateTime::from_timestamp(next, 0)
        .unwrap_or_else(|| panic!("case {case:?}: the slot is a real instant"))
        .naive_utc();
    assert_eq!(
        (slot.date().year(), slot.date().month(), slot.date().day()),
        (
            counted_month.year(),
            counted_month.month(),
            expected_day(counted_month, term_first_day.day()),
        ),
        "case {case:?}: expected the next slot in {counted_month} on the day that month holds, \
         got {slot}"
    );
    assert!(
        next > now_secs
            && next <= now_secs + i64::from(interval) * LONGEST_MONTH_IN_DAYS * SECONDS_PER_DAY,
        "case {case:?}: expected the next slot inside one interval of months from {now_secs}, \
         got {next}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! Which day of the month a MONTHLY Scheduled Instance schedule that names no occurrence day
//! puts its slot on, as `DescribeScheduledInstances` reports it.
//!
//! RULE under test: a schedule that names no occurrence day "comes round once per period"
//! (`ScheduledInstanceRecurrence$OccurrenceDaySet` carries none, and
//! `crate::state::scheduled_instance_occurrences_per_year` is what the term's hours and its
//! smallest slot are computed from), so EVERY period the interval selects holds exactly one slot,
//! at the time of day the term started: on the term's own day of the month, and on the month's
//! LAST day where that month is too short to hold it. No period is skipped, so the slots a term
//! really has are the ones the service counted and priced it for, whichever day of the month its
//! term began on.
//!
//! A day the request NAMES is a different question and is not touched here: "for a monthly
//! schedule, this is one or more days of the month (1-31)" is an explicit list, and a month that
//! has no such day holds no slot of that schedule — the rule
//! `tests/all/scheduled_instances.rs` covers with its named-day rows.
//!
//! Two suites, because the rule has a date-independent half and an end-to-end half:
//!
//! * the first drives the operation over the wire (`ec2Query`, through the crate's shared
//!   [`super::ec2_query`] harness) for a term that started on each day of the month a short month
//!   can drop, and pins the reported `nextSlotStartTime` to the instant the rule names, with the
//!   interval's own period as the longest a caller can wait for it;
//!
//! * the second reads the same derivation at a FIXED instant, so the months whose length decides
//!   the answer are the rows' own rather than whichever ones today happens to be between — a
//!   common February, a leap February, and a 30-day month, at three intervals.
//!
//! Nothing here sleeps or asserts on elapsed time: the first suite's rows are computed from the
//! clock it reads once, and the second states both ends of every row.

use ::aws_smithy_types::DateTime;
use ::aws_smithy_types::date_time::Format;
use ::chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, ScheduledInstanceRecord, ScheduledInstanceSpec,
    scheduled_instance_slot_boundaries,
};

use super::ec2_query::{call, emulator};
use super::wire::{child_text, document, set_items};

/// The operation every row of the first suite calls, and the envelope member it reports in.
const ACTION: &str = "DescribeScheduledInstances";
const INSTANCE_SET: &str = "scheduledInstanceSet";

/// The Region the calls are signed for, and the capacity a purchase draws on: "You can specify
/// one of the C3, C4, M4, or R3 instance types" (`ScheduledInstanceAvailability$InstanceType`).
const REGION: &str = "us-west-2";
const ZONE: &str = "us-west-2a";
const INSTANCE_TYPE: &str = "c4.large";
const PLATFORM: &str = "Linux/UNIX";
const NETWORK_PLATFORM: &str = "EC2-VPC";

/// "The minimum term. The only possible value is 365 days"
/// (`ScheduledInstanceAvailability$MinTermDurationInDays`).
const TERM_DURATION_IN_DAYS: i64 = 365;

const SECONDS_PER_HOUR: i64 = 60 * 60;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// The longest month, which is the longest one period of a monthly schedule can be: the bound a
/// caller waits for the next slot of an every-`interval`-month schedule inside.
const LONGEST_MONTH_IN_DAYS: i64 = 31;

/// Now, in seconds since the Unix epoch, read the way the service reads the clock.
fn now_secs() -> i64 {
    ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(0))
        .unwrap_or(0)
}

/// An ISO 8601 member as the instant it names, or `None` when it is absent or unreadable.
fn instant(value: Option<String>) -> Option<i64> {
    let value = value.filter(|text| !text.is_empty())?;
    DateTime::from_str(&value, Format::DateTime)
        .ok()
        .map(|at| at.secs())
}

/// The recurrence a monthly schedule that names no occurrence day repeats on, every `interval`
/// months.
fn every_months(interval: i32) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: None,
        occurrence_relative_to_end: Some(false),
        occurrence_unit: None,
    }
}

/// One purchase to store: the schedule `recurrence` names, whose term started at `term_start`.
fn purchase(term_start: i64, recurrence: ScheduledInstanceRecurrence) -> ScheduledInstanceSpec {
    ScheduledInstanceSpec {
        availability_zone: ZONE.to_string(),
        instance_type: INSTANCE_TYPE.to_string(),
        platform: PLATFORM.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: 6,
        recurrence,
        term_start_secs: term_start,
        purchased_at_secs: term_start - SECONDS_PER_DAY,
    }
}

/// The UTC instant `secs` falls at.
fn at(secs: i64) -> NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .expect("an instant inside the representable range")
        .naive_utc()
}

/// How many days the month `date` falls in has.
fn month_length(date: NaiveDate) -> u32 {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .expect("a month inside the representable range")
}

/// The instant the rule names for the FIRST slot of `term_start`'s schedule that starts after
/// `now`: the term's own day of each `interval`th month, held to that month's last day, at the
/// time of day the term started.
///
/// Stated here, independently of the service, as the rule the suites below judge it by.
fn next_slot_by_the_rule(term_start: NaiveDateTime, interval: u32, now: i64) -> i64 {
    let first_of_month = term_start
        .date()
        .with_day(1)
        .expect("the first of a month inside the representable range");
    let term_day = term_start.date().day();
    (0..)
        .map(|period| {
            let month_start = first_of_month
                .checked_add_months(Months::new(period * interval.max(1)))
                .expect("a month inside the representable range");
            month_start
                .with_day(term_day.min(month_length(month_start)))
                .expect("a day the month holds")
                .and_time(term_start.time())
                .and_utc()
                .timestamp()
        })
        .find(|slot| *slot > now)
        .expect("a schedule comes round again")
}

/// Store `spec` and answer the id it was minted.
///
/// `PurchaseScheduledInstances` is still a scaffold under its own issue, so a suite that needs an
/// inventory writes one through the store's own writer, exactly as `tests/all/scheduled_instances.rs`
/// does.
fn seed(engine: &engine::InMemoryEngine, spec: ScheduledInstanceSpec) -> String {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    guard
        .insert_scheduled_instance(spec)
        .expect("the store holds far fewer purchases than its ceiling")
}

/// The `nextSlotStartTime` the report carries for the purchase `id` names.
async fn reported_next_slot(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    id: &str,
) -> Option<i64> {
    let params = vec![("ScheduledInstanceId.1".to_string(), id.to_string())];
    let (status, body) = call(router, REGION, ACTION, &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let item = set_items(parsed.root_element(), INSTANCE_SET)
        .into_iter()
        .find(|item| child_text(*item, "scheduledInstanceId").as_deref() == Some(id))
        .unwrap_or_else(|| panic!("case {case:?}: expected the purchase reported: {body}"));
    instant(child_text(item, "nextSlotStartTime"))
}

/// The term start a row asks for: the latest instant at or before `months_back` months ago whose
/// day of the month is `day`, at 09:00 UTC.
///
/// A month too short for `day` is stepped back past, so the TERM's own day is the one the row
/// names rather than one this helper chose — that is the input the rule is about. Every answer is
/// well inside the 365 days a term runs for.
fn term_started_on(day: u32, months_back: u32) -> NaiveDateTime {
    let today = at(now_secs()).date();
    let first_of_month = today
        .with_day(1)
        .and_then(|first| first.checked_sub_months(Months::new(months_back)))
        .expect("a month inside the representable range");
    (0..6)
        .filter_map(|step| {
            let month_start = first_of_month.checked_sub_months(Months::new(step))?;
            month_start.with_day(day)
        })
        .find_map(|date| date.and_hms_opt(9, 0, 0))
        .expect("a month inside the half-year before the term that holds the day")
}

/// RULE, over the wire: the next slot an every-`interval`-month schedule that names no occurrence
/// day reports is the term's own day of the month in the next period the interval selects — the
/// month's last day where it is too short to hold that day — and never further off than one such
/// period, because no period is skipped.
///
/// The rows span what the rule generalises over: the days of the month a short month can drop (the
/// 31st, 30th and 29th) beside one every month has, each at an interval of one and of several
/// months, from terms that began a different number of months ago.
#[tokio::test]
async fn a_monthly_schedule_naming_no_day_keeps_one_slot_in_every_period() {
    let (router, engine) = emulator();
    let now = now_secs();

    // (case, the day of the month the term started on, how long ago it started, the interval)
    let rows: &[(&str, u32, u32, u32)] = &[
        ("a term that started on the 31st, every month", 31, 2, 1),
        (
            "a term that started on the 31st, every second month",
            31,
            4,
            2,
        ),
        (
            "a term that started on the 31st, every third month",
            31,
            3,
            3,
        ),
        ("a term that started on the 30th, every month", 30, 2, 1),
        (
            "a term that started on the 30th, every third month",
            30,
            3,
            3,
        ),
        ("a term that started on the 29th, every month", 29, 2, 1),
        (
            "a term that started on the 29th, every second month",
            29,
            4,
            2,
        ),
        (
            "a term that started on the 29th, every third month",
            29,
            3,
            3,
        ),
        (
            "a term that started on the 28th, which every month has",
            28,
            3,
            3,
        ),
        ("a term that started on the 1st", 1, 3, 3),
    ];

    for (case, day, months_back, interval) in rows {
        let term_start = term_started_on(*day, *months_back);
        let term_start_secs = term_start.and_utc().timestamp();
        let id = seed(
            &engine,
            purchase(
                term_start_secs,
                every_months(i32::try_from(*interval).unwrap_or(1)),
            ),
        );
        let reported = reported_next_slot(&router, case, &id).await;
        let expected = next_slot_by_the_rule(term_start, *interval, now);

        assert_eq!(
            reported,
            Some(expected),
            "case {case:?}: expected the next slot at {} ({}), got {reported:?} for a term that \
             started at {term_start}",
            expected,
            at(expected)
        );
        // No period is skipped, so the wait for the next slot is one period of the schedule and
        // never a multiple of it.
        let longest_wait = i64::from(*interval) * LONGEST_MONTH_IN_DAYS * SECONDS_PER_DAY;
        assert!(
            expected > now && expected <= now + longest_wait,
            "case {case:?}: expected the next slot inside {longest_wait} seconds of {now}, got \
             {expected} ({})",
            at(expected)
        );
        assert!(
            expected <= term_start_secs + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY,
            "case {case:?}: expected the next slot inside the term, got {expected} ({})",
            at(expected)
        );
    }
}

/// RULE, at a FIXED instant: the same reading, with the months whose length decides the answer
/// named by the rows themselves rather than left to whichever months today falls between.
///
/// The rows span the months a term's day can be dropped by — a common February (28 days), a leap
/// February (29) and a 30-day month — at an interval of one, two and three months, each paired
/// with the day of the month that the period's month cannot hold, plus the control rows whose day
/// every month has.
#[test]
fn a_period_whose_month_is_too_short_holds_its_slot_on_that_months_last_day() {
    // (case, the term's start, the interval, the instant the read is made at, the slot the rule
    //  names)
    let rows: &[(&str, &str, i32, &str, &str)] = &[
        (
            "a common February, from a term that started on the 31st",
            "2027-01-31T09:00:00",
            1,
            "2027-02-01T09:00:00",
            "2027-02-28T09:00:00",
        ),
        (
            "a leap February, from a term that started on the 31st",
            "2028-01-31T09:00:00",
            1,
            "2028-02-01T09:00:00",
            "2028-02-29T09:00:00",
        ),
        (
            "a 30-day month, from a term that started on the 31st",
            "2027-03-31T09:00:00",
            1,
            "2027-04-01T09:00:00",
            "2027-04-30T09:00:00",
        ),
        (
            "a 30-day month, every second month from the 31st",
            "2027-03-31T09:00:00",
            2,
            "2027-08-01T09:00:00",
            "2027-09-30T09:00:00",
        ),
        (
            "a common February, every third month from the 30th",
            "2026-11-30T09:00:00",
            3,
            "2026-12-01T09:00:00",
            "2027-02-28T09:00:00",
        ),
        (
            "a common February, every third month from the 29th",
            "2026-11-29T09:00:00",
            3,
            "2026-12-01T09:00:00",
            "2027-02-28T09:00:00",
        ),
        (
            "a leap February, every second month from the 31st",
            "2027-12-31T09:00:00",
            2,
            "2028-01-01T09:00:00",
            "2028-02-29T09:00:00",
        ),
        (
            "a month that holds the term's day",
            "2027-01-15T09:00:00",
            1,
            "2027-01-16T09:00:00",
            "2027-02-15T09:00:00",
        ),
        (
            "the 28th, which every month has, every third month",
            "2026-11-28T09:00:00",
            3,
            "2026-12-01T09:00:00",
            "2027-02-28T09:00:00",
        ),
        (
            "the first of the month, every month",
            "2027-01-01T09:00:00",
            1,
            "2027-01-02T09:00:00",
            "2027-02-01T09:00:00",
        ),
    ];

    for (case, term_start, interval, read_at, slot) in rows {
        let term_start_secs = fixed(term_start);
        let spec = purchase(term_start_secs, every_months(*interval));
        let record = ScheduledInstanceRecord {
            scheduled_instance_id: "si-00000000000000000".to_string(),
            term_end_secs: term_start_secs + TERM_DURATION_IN_DAYS * SECONDS_PER_DAY,
            total_scheduled_instance_hours: 1_200,
            spec,
        };
        let (next, _previous) = scheduled_instance_slot_boundaries(&record, fixed(read_at));
        assert_eq!(
            next,
            Some(fixed(slot)),
            "case {case:?}: expected the next slot at {slot}, got {:?}",
            next.map(|secs| at(secs).to_string())
        );
        // The same instant the rule, stated here on its own, names for that read.
        assert_eq!(
            next,
            Some(next_slot_by_the_rule(
                at(term_start_secs),
                u32::try_from(*interval).unwrap_or(1),
                fixed(read_at),
            )),
            "case {case:?}: expected the slot the rule names, got {:?}",
            next.map(|secs| at(secs).to_string())
        );
    }
}

/// One of the second suite's written instants, in seconds since the Unix epoch.
fn fixed(stated: &str) -> i64 {
    NaiveDateTime::parse_from_str(stated, "%Y-%m-%dT%H:%M:%S")
        .unwrap_or_else(|error| panic!("{stated:?} is a written instant: {error}"))
        .and_utc()
        .timestamp()
}

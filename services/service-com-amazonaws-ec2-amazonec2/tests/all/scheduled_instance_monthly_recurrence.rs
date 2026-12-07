// SPDX-License-Identifier: CC0-1.0

//! Where a MONTHLY Scheduled Instance schedule that names no day of the month puts its slots.
//!
//! The rule: such a schedule comes round in every period its `Interval` selects — "the interval
//! quantity. The interval unit depends on the value of `frequency`" — on the day of the month the
//! term itself started, so the term holds one slot per selected month and a month too short for
//! that day holds its slot on that month's last day rather than holding none. The occurrence count
//! is what `$TotalScheduledInstanceHours` is computed from, so a dropped month would make the
//! purchase's own hours disagree with the slots it reports.
//!
//! Every case is decided on a FIXED calendar and a FIXED instant, read through the one derivation
//! `DescribeScheduledInstances` reports its two timeline members from
//! ([`scheduled_instance_slot_boundaries`]), so nothing here depends on the day the suite runs.

use ::chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, Timelike};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec, SCHEDULED_INSTANCE_MONTHS_PER_TERM,
};

/// The zone every purchase in this suite is bought in, as `us-west-2`'s own zones are named.
const ZONE: &str = "us-west-2a";

/// The platform every purchase in this suite is bought on.
const PLATFORM: &str = "Linux/UNIX";

/// The network platform a Scheduled Instance purchase carries.
const NETWORK_PLATFORM: &str = "EC2-VPC";

/// The instance type every purchase in this suite is bought for.
const INSTANCE_TYPE: &str = "c4.large";

/// One UTC instant, from its calendar parts.
fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .expect("a representable calendar instant")
        .and_utc()
        .timestamp()
}

/// One instant as its UTC calendar parts.
fn parts(secs: i64) -> NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .expect("a representable instant")
        .naive_utc()
}

/// How many days the month `date` falls in has.
fn month_length(date: NaiveDate) -> u32 {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map_or(31, |last| last.day())
}

/// How many whole calendar months separate two instants.
fn months_between(earlier: NaiveDateTime, later: NaiveDateTime) -> i32 {
    (later.year() - earlier.year()) * 12
        + i32::try_from(later.month()).unwrap_or(0)
        - i32::try_from(earlier.month()).unwrap_or(0)
}

/// The schedule a row repeats on: monthly, every `interval`th month, naming no day of the month.
fn monthly(interval: i32) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: None,
        occurrence_relative_to_end: Some(false),
        occurrence_unit: None,
    }
}

/// Every slot of `record`'s term, walked through the same derivation a report reads: each call
/// answers the first slot that has not started at the instant it is given, so handing it the slot
/// it just answered walks the term forward one slot at a time.
fn slots(engine: &engine::InMemoryEngine, id: &str, term_start_secs: i64) -> Vec<i64> {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    let record = guard
        .scheduled_instances
        .get(id)
        .expect("the purchase that was just stored");
    let mut walked: Vec<i64> = Vec::new();
    // One second before the term starts, so the term's own first slot is the first answer.
    let mut reached = term_start_secs - 1;
    while let (Some(next), _) = scheduled_instance_slot_boundaries(record, reached) {
        walked.push(next);
        reached = next;
        assert!(
            walked.len() <= 400,
            "a term of {SCHEDULED_INSTANCE_MONTHS_PER_TERM} months cannot hold {} monthly slots",
            walked.len()
        );
    }
    walked
}

/// RULE: a monthly schedule naming no day of the month holds a slot in EVERY month its `Interval`
/// selects, on the term's own day of the month, clamped to that month's last day where the month is
/// too short for it — so no selected month is skipped, consecutive slots sit exactly `Interval`
/// months apart, and every slot keeps the term's time of day.
///
/// The rows differ along what the rule generalises over: the term's day of the month (a day every
/// month has, the 29th, the 30th and the 31st — the days a shorter month lacks), the interval (one
/// month, two, three and six), and whether the February a term reaches is a leap one, which is what
/// decides whether a 29th exists at all.
#[tokio::test]
async fn a_monthly_schedule_naming_no_day_holds_a_slot_in_every_month_it_selects() {
    // (case, the term's start, the interval in months, whether some month the interval selects is
    // too short for the term's own day of the month)
    let rows: &[(&str, i64, i32, bool)] = &[
        ("the 15th, every month", at(2027, 1, 15, 8, 30), 1, false),
        ("the 31st, every month", at(2027, 1, 31, 8, 30), 1, true),
        ("the 31st, every second month", at(2027, 1, 31, 0, 0), 2, true),
        ("the 31st, every third month", at(2026, 8, 31, 23, 45), 3, true),
        ("the 30th, every month", at(2027, 1, 30, 6, 0), 1, true),
        (
            "the 29th, every month, into a common February",
            at(2026, 12, 29, 12, 0),
            1,
            true,
        ),
        (
            "the 29th, every month, into a leap February",
            at(2027, 12, 29, 12, 0),
            1,
            false,
        ),
        ("the 31st, every sixth month", at(2027, 3, 31, 4, 20), 6, true),
    ];

    for (case, term_start_secs, interval, lacking) in rows {
        let engine = engine::InMemoryEngine::new();
        let spec = ScheduledInstanceSpec {
            availability_zone: ZONE.to_string(),
            instance_type: INSTANCE_TYPE.to_string(),
            platform: PLATFORM.to_string(),
            network_platform: NETWORK_PLATFORM.to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: 6,
            recurrence: monthly(*interval),
            term_start_secs: *term_start_secs,
            purchased_at_secs: *term_start_secs - 86_400,
        };
        let id = {
            let store = engine.state::<Ec2State>();
            let mut guard = store.lock();
            guard
                .insert_scheduled_instance(spec)
                .expect("the store holds far fewer purchases than its ceiling")
        };
        let walked = slots(&engine, &id, *term_start_secs);

        let term_start = parts(*term_start_secs);
        let term_day = term_start.day();
        // A term of twelve months holds one slot per selected month; the slot a year after the
        // term started falls on the last day of the term itself, so the count is never below it.
        let expected_slots = i64::from(SCHEDULED_INSTANCE_MONTHS_PER_TERM / *interval);
        let held = i64::try_from(walked.len()).unwrap_or(0);
        assert!(
            held >= expected_slots,
            "case {case:?}: expected at least {expected_slots} slots in the term, got {held}: \
             {walked:?}"
        );
        assert_eq!(
            walked.first().copied(),
            Some(*term_start_secs),
            "case {case:?}: expected the term's first slot at the term's start, got {walked:?}"
        );

        let mut clamped = 0;
        for (index, slot_secs) in walked.iter().enumerate() {
            let slot = parts(*slot_secs);
            let length = month_length(slot.date());
            let expected_day = term_day.min(length);
            assert_eq!(
                slot.day(),
                expected_day,
                "case {case:?}: slot {index} must fall on day {expected_day} of its month \
                 (length {length}), got {slot}"
            );
            if expected_day < term_day {
                clamped += 1;
            }
            assert_eq!(
                (slot.hour(), slot.minute(), slot.second()),
                (term_start.hour(), term_start.minute(), term_start.second()),
                "case {case:?}: slot {index} must keep the term's time of day {term_start}, got \
                 {slot}"
            );
            if index > 0 {
                let previous = parts(walked[index - 1]);
                let apart = months_between(previous, slot);
                assert_eq!(
                    apart, *interval,
                    "case {case:?}: slot {index} must sit {interval} month(s) after {previous}, \
                     got {slot} ({apart} month(s) apart)"
                );
            }
        }

        // A term whose own day of the month some selected month lacks must still hold that
        // month's slot: the clamp is the behaviour under test, so a row designed for it has to
        // have exercised it.
        assert_eq!(
            clamped > 0,
            *lacking,
            "case {case:?}: expected a clamped slot: {lacking}, got {clamped} of {walked:?}"
        );
    }
}

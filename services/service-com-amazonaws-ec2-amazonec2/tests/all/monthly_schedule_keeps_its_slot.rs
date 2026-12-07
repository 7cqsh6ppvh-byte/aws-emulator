// SPDX-License-Identifier: CC0-1.0

//! A MONTHLY schedule that names no day of the month keeps one slot in every period of its
//! term, including the months that are shorter than the one the term started in.
//!
//! RULE: `ScheduledInstanceRecurrence$Interval` is "the interval quantity. The interval unit
//! depends on the value of `frequency`" and `$OccurrenceDaySet` is, "for a monthly schedule,
//! one or more days of the month (1-31)"
//! (`smithy_query(query="shape", shape="ScheduledInstanceRecurrence")`), so a monthly
//! recurrence that names NO day recurs on the day of the month its own term started on, once
//! per `Interval` months. Every such period therefore holds a slot: a month that ends before
//! the term's own day of the month — a February for a term that started on the 29th, a
//! 30-day month for one that started on the 31st — holds it on the last day that month has,
//! rather than losing the period altogether and reporting the schedule's next slot a whole
//! interval late. A day a REQUEST named is a different matter and is left where the published
//! range puts it: that is the neighbouring suite `scheduled_instances`'s subject.
//!
//! The rows differ along what the rule generalises over: the day of the month the term
//! started on (one every month has, the 29th, the 30th and the 31st), the month it started
//! in, the interval between periods, and a term that runs through a leap February and one
//! that runs through a 28-day February.
//!
//! Nothing here reads the wall clock: each row names the instant its term started and the
//! schedule is walked forward from it, so the slots asserted are the schedule's and not the
//! day the suite happens to run on.

use ::chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceSpec,
};

/// The capacity every row's purchase is bought on: the members this suite is not about.
const ZONE: &str = "us-west-2a";
/// See [`ZONE`].
const PLATFORM: &str = "Linux/UNIX";
/// See [`ZONE`].
const INSTANCE_TYPE: &str = "c4.large";
/// See [`ZONE`].
const NETWORK_PLATFORM: &str = "EC2-VPC";

/// How long one slot of every row's schedule runs, in hours.
const SLOT_HOURS: i32 = 6;

/// How many periods of a term each row walks: enough for every row to cross a month that
/// ends before the day its own term started on, inside the one year a term lasts, and
/// bounded so the walk cannot run away.
const PERIODS_WALKED: usize = 4;

/// One monthly schedule to walk: the instant its term started and the months between its
/// periods.
struct Monthly {
    case: &'static str,
    /// `(year, month, day, hour)` the term started at, in UTC.
    term_start: (i32, u32, u32, u32),
    interval: i32,
}

const MONTHLY: &[Monthly] = &[
    Monthly {
        case: "a term that started on a day every month has",
        term_start: (2026, 3, 15, 9),
        interval: 1,
    },
    Monthly {
        case: "a term that started on the 31st, every month",
        term_start: (2026, 1, 31, 5),
        interval: 1,
    },
    Monthly {
        case: "a term that started on the 30th, every second month",
        term_start: (2026, 12, 30, 23),
        interval: 2,
    },
    Monthly {
        case: "a term that started on the 29th, every third month",
        term_start: (2026, 8, 29, 12),
        interval: 3,
    },
    Monthly {
        case: "a term that started on the 31st and runs through a leap February",
        term_start: (2024, 1, 31, 0),
        interval: 1,
    },
];

/// The instant `(year, month, day, hour)` names, in epoch seconds.
fn instant(at: (i32, u32, u32, u32)) -> i64 {
    let (year, month, day, hour) = at;
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, 0, 0))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("the row names a real instant: {year}-{month}-{day} {hour}h"))
}

/// The epoch seconds `secs` as a UTC date and time.
fn date_time(secs: i64) -> NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .map(|at| at.naive_utc())
        .unwrap_or_else(|| panic!("a slot instant is a real instant: {secs}"))
}

/// The last day of the month `date` is in.
fn month_length(date: NaiveDate) -> u32 {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .unwrap_or_else(|| panic!("the month holding {date} has a last day"))
}

/// One purchase of a monthly schedule with no named day, as the store holds one.
fn purchase(row: &Monthly) -> ScheduledInstanceSpec {
    let term_start_secs = instant(row.term_start);
    ScheduledInstanceSpec {
        availability_zone: ZONE.to_string(),
        instance_type: INSTANCE_TYPE.to_string(),
        platform: PLATFORM.to_string(),
        network_platform: NETWORK_PLATFORM.to_string(),
        instance_count: 1,
        hourly_price: "0.095".to_string(),
        slot_duration_in_hours: SLOT_HOURS,
        recurrence: ScheduledInstanceRecurrence {
            frequency: Some("Monthly".to_string()),
            interval: Some(row.interval),
            // The case under test: a schedule that names no day of the month at all.
            occurrence_day_set: None,
            occurrence_relative_to_end: Some(false),
            occurrence_unit: None,
        },
        term_start_secs,
        purchased_at_secs: term_start_secs - 24 * 60 * 60,
    }
}

/// RULE: walking a monthly schedule that names no day forward through its term reaches one
/// slot per period — at the term's own time of day, on the term's own day of the month or on
/// the last day of a month that ends before it — so no period of the term is skipped.
#[test]
fn a_monthly_schedule_keeps_its_slot_in_a_month_shorter_than_its_own_day() {
    let engine = engine::InMemoryEngine::new();

    for row in MONTHLY {
        let case = row.case;
        let spec = purchase(row);
        let term_start_secs = spec.term_start_secs;
        let store = engine.state::<Ec2State>();
        let id = {
            let mut guard = store.lock();
            guard
                .insert_scheduled_instance(spec)
                .unwrap_or_else(|| panic!("case {case:?}: the store holds the purchase"))
        };

        // The slots the schedule reaches, read one at a time: each walk asks where the
        // schedule stands an instant after the slot before it, which is how a caller polling
        // the report sees them.
        let mut reached: Vec<i64> = Vec::with_capacity(PERIODS_WALKED);
        let mut asked_at = term_start_secs - 1;
        for _ in 0..PERIODS_WALKED {
            let next = {
                let guard = store.lock();
                let record = guard.scheduled_instances.get(&id).unwrap_or_else(|| {
                    panic!("case {case:?}: the store still holds the purchase")
                });
                scheduled_instance_slot_boundaries(record, asked_at).0
            };
            let Some(next) = next else {
                break;
            };
            reached.push(next);
            asked_at = next;
        }

        assert_eq!(
            reached.len(),
            PERIODS_WALKED,
            "case {case:?}: every period of the term holds a slot, got {:?}",
            reached
                .iter()
                .map(|secs| date_time(*secs).to_string())
                .collect::<Vec<String>>()
        );

        // Each slot is where the recurrence puts it: `interval` months after the one before,
        // at the term's own time of day, on the term's own day of the month unless that month
        // ends before it — then on the month's last day.
        let term_start = date_time(term_start_secs);
        for (period, slot_secs) in reached.iter().enumerate() {
            let slot = date_time(*slot_secs);
            let months = u32::try_from(period * usize::try_from(row.interval).unwrap_or(1))
                .unwrap_or(0);
            let month = term_start
                .date()
                .with_day(1)
                .and_then(|first| first.checked_add_months(Months::new(months)))
                .unwrap_or_else(|| panic!("case {case:?}: period {period} names a real month"));
            let expected_day = term_start.day().min(month_length(month));
            let expected = month
                .with_day(expected_day)
                .map(|date| date.and_time(term_start.time()))
                .unwrap_or_else(|| panic!("case {case:?}: period {period} names a real day"));
            assert_eq!(
                slot, expected,
                "case {case:?}: period {period} must hold its slot on {expected}, got {slot}"
            );
        }
    }
}

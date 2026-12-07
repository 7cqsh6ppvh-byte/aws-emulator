// SPDX-License-Identifier: CC0-1.0

//! What a MONTHLY Scheduled Instance schedule puts in each period of its term.
//!
//! Two rules, each asserted over a set of terms rather than one:
//!
//! 1. a schedule that names no occurrence day repeats on the day its own term started, and
//!    holds its slot in EVERY period: a month too short for that day holds it on its last day.
//!    That is what the occurrence count a purchase's hours are sold on counts — a schedule
//!    naming no day "comes round once per period"
//!    (`state::scheduled_instance_occurrences_per_year`, the count behind
//!    `ScheduledInstance$TotalScheduledInstanceHours`) — so no period of the recurrence the
//!    request asked for is dropped for a February;
//! 2. a day the REQUEST names is that day or no slot at all, so a month that does not have it
//!    holds none — `ScheduledInstanceRecurrence$OccurrenceDaySet` is "one or more days of the
//!    month (1-31)", and a month shorter than the day named has no such day to fall on.
//!
//! The timeline is derived from the stored purchase at the instant of a read
//! (`state::scheduled_instance_slot_boundaries`), never stored, so every case below walks it
//! from instants it states itself and depends on no clock.

use chrono::{Datelike, Days, Months, NaiveDate};
use service_com_amazonaws_ec2_amazonec2::ops::types::ScheduledInstanceRecurrence;
use service_com_amazonaws_ec2_amazonec2::state::{
    scheduled_instance_occurrences_per_year, scheduled_instance_slot_boundaries,
    ScheduledInstanceRecord, ScheduledInstanceSpec, SCHEDULED_INSTANCE_FREQUENCY_MONTHLY,
    SCHEDULED_INSTANCE_TERM_DURATION_DAYS,
};

/// Seconds in one day.
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The hours one slot of the purchases below lasts; the timeline reads it only to end a slot.
const SLOT_HOURS: i32 = 6;

/// A ceiling on the walk below, so a term that somehow never ran out cannot loop: a term holds
/// at most one slot per day of it.
fn most_slots() -> usize {
    usize::try_from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS).unwrap_or(0) + 1
}

/// A stored monthly purchase: a term starting at `term_start_secs` and repeating every
/// `interval` months, on `days` of the month, or — where `days` is empty — on the day the term
/// itself started on.
fn monthly(term_start_secs: i64, interval: i32, days: &[i32]) -> ScheduledInstanceRecord {
    let spec = ScheduledInstanceSpec {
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
            occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
            occurrence_relative_to_end: Some(false),
            occurrence_unit: Some("DayOfMonth".to_string()),
        },
        term_start_secs,
        purchased_at_secs: term_start_secs,
    };
    ScheduledInstanceRecord {
        scheduled_instance_id: "sci-1234567890abcdef".to_string(),
        term_end_secs: term_start_secs
            + i64::from(SCHEDULED_INSTANCE_TERM_DURATION_DAYS) * SECONDS_PER_DAY,
        // Derived by the purchase from the recurrence; the timeline reads neither it nor the id.
        total_scheduled_instance_hours: 0,
        spec,
    }
}

/// Every slot of `record`'s term, in order: what a caller reads by asking for the next slot and
/// asking again from the instant it was given.
fn walked_slots(case: &str, record: &ScheduledInstanceRecord) -> Vec<i64> {
    let mut slots: Vec<i64> = Vec::new();
    let mut asked_at = record.spec.term_start_secs - 1;
    while let (Some(next), _) = scheduled_instance_slot_boundaries(record, asked_at) {
        slots.push(next);
        asked_at = next;
        assert!(
            slots.len() <= most_slots(),
            "case {case:?}: a term holds at most {} slots, got {slots:?}",
            most_slots()
        );
    }
    slots
}

/// The instant `day` of `month` `year` at `hour`:30 UTC, in seconds since the epoch: a time of
/// day that is neither midnight nor the top of the hour, so a slot kept at the term's own time
/// of day is visible.
fn at(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, 30, 0))
        .map(|at| at.and_utc().timestamp())
        .unwrap_or_else(|| panic!("{year}-{month}-{day} {hour}:30 is a UTC instant"))
}

/// The UTC day `secs` falls on.
fn day_of(secs: i64) -> NaiveDate {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_else(|| panic!("{secs} is an instant"))
        .naive_utc()
        .date()
}

/// How many days the month `date` falls in has.
fn month_length(date: NaiveDate) -> u32 {
    date.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.checked_sub_days(Days::new(1)))
        .map(|last| last.day())
        .unwrap_or_else(|| panic!("{date} falls in a month of some length"))
}

/// The month `date` falls in, counted in months, so two of them can be subtracted.
fn month_index(date: NaiveDate) -> i32 {
    date.year() * 12 + i32::try_from(date.month()).unwrap_or(0) - 1
}

/// RULE 1: a monthly schedule naming no occurrence day holds one slot in EVERY period of its
/// term — on the term's own day of the month, or on that month's last day where the month is
/// shorter — so the slots a caller is served come round as often as the purchase's hours were
/// sold for.
///
/// The rows span what the rule generalises over: a day every month has and each of the three
/// days some months do not (29, 30, 31), the last day of a 31-day and of a 30-day month, an
/// interval of one month and of three, a term crossing a February of 28 days and one crossing a
/// leap February of 29, and a term starting in the last days of a year.
#[test]
fn a_monthly_schedule_naming_no_day_holds_a_slot_in_every_period() {
    // (case, the term's start, the interval in months)
    let rows: [(&str, i64, i32); 9] = [
        ("the 15th, a day every month has", at(2026, 6, 15, 9), 1),
        ("the 28th, the shortest month's last day", at(2026, 1, 28, 0), 1),
        ("the 29th, which February 2027 does not have", at(2026, 8, 29, 1), 1),
        ("the 30th, which no February has", at(2026, 3, 30, 12), 1),
        ("the 31st, which four other months do not have", at(2026, 1, 31, 5), 1),
        (
            "the 29th every third month, a period landing on a February",
            at(2026, 8, 29, 1),
            3,
        ),
        ("the 31st every third month", at(2026, 1, 31, 5), 3),
        (
            "the 29th across a leap February, which has one",
            at(2027, 11, 29, 23),
            1,
        ),
        ("the 31st of a December", at(2026, 12, 31, 20), 1),
    ];

    for (case, term_start, interval) in rows {
        let record = monthly(term_start, interval, &[]);
        let slots = walked_slots(case, &record);
        let term_day = day_of(term_start).day();
        let first_month = month_index(day_of(term_start));

        assert_eq!(
            slots.first().copied(),
            Some(term_start),
            "case {case:?}: expected the term's start {term_start} as its first slot, got {:?}",
            slots.first()
        );

        // Every period of the recurrence inside the term holds its slot: the months the slots
        // fall in are the term's own month and every `interval`th one after it, with none
        // skipped.
        for (period, slot) in slots.iter().copied().enumerate() {
            let day = day_of(slot);
            let expected_month = first_month
                + i32::try_from(period).unwrap_or(i32::MAX) * interval;
            assert_eq!(
                month_index(day),
                expected_month,
                "case {case:?}: expected slot {period} in the month {expected_month} periods \
                 from the term's, got {day}"
            );
            let expected_day = term_day.min(month_length(day));
            assert_eq!(
                day.day(),
                expected_day,
                "case {case:?}: expected the term's day {term_day} held inside a month of \
                 {} days, so day {expected_day}, got {day}",
                month_length(day)
            );
            assert_eq!(
                (slot - term_start).rem_euclid(SECONDS_PER_DAY),
                0,
                "case {case:?}: expected a slot at the term's own time of day, got {slot} \
                 against a term starting at {term_start}"
            );
            assert!(
                slot >= term_start && slot <= record.term_end_secs,
                "case {case:?}: expected the slot inside the term \
                 {term_start}..{}, got {slot}",
                record.term_end_secs
            );
        }

        // And there are at least as many of them as the hours of the term were sold on.
        let sold = scheduled_instance_occurrences_per_year(
            SCHEDULED_INSTANCE_FREQUENCY_MONTHLY,
            interval,
            0,
        )
        .unwrap_or_else(|| panic!("case {case:?}: a monthly schedule comes round inside a term"));
        let served = i32::try_from(slots.len()).unwrap_or(i32::MAX);
        assert!(
            served >= sold,
            "case {case:?}: expected at least the {sold} slots the term's hours are sold on, \
             got {served}"
        );
    }
}

/// RULE 2, and the contrast that says rule 1 is about the day a term INHERITS: a day the
/// request NAMES is that day or no slot at all, so a month that does not have it holds none —
/// while the same term naming no day holds its slot in that month, on its last day.
///
/// The rows are the three days of the month some months do not have
/// (`OccurrenceDaySet` is "one or more days of the month (1-31)"), each over a term that
/// crosses a February.
#[test]
fn a_named_day_a_month_does_not_have_holds_no_slot() {
    for named in [29_i32, 30, 31] {
        let case = format!("a monthly schedule naming day {named}");
        let day = u32::try_from(named).expect("a day of the month is a positive number");
        let term_start = at(2026, 1, day, 7);
        let named_slots = walked_slots(&case, &monthly(term_start, 1, &[named]));
        let inherited_slots = walked_slots(&case, &monthly(term_start, 1, &[]));

        assert!(
            !named_slots.is_empty(),
            "case {case:?}: the months that do have the day hold their slots"
        );
        for slot in named_slots.iter().copied() {
            let at_day = day_of(slot);
            assert_eq!(
                at_day.day(),
                day,
                "case {case:?}: expected every slot on the day the request named, got {at_day}"
            );
            assert!(
                month_length(at_day) >= day,
                "case {case:?}: expected no slot in a month shorter than the day named, got \
                 {at_day}"
            );
        }

        // February is the month none of these days falls in, so the named schedule holds no
        // slot there and the inherited one holds exactly one.
        let february = |slots: &[i64]| -> usize {
            slots
                .iter()
                .copied()
                .filter(|slot| day_of(*slot).month() == 2)
                .count()
        };
        assert_eq!(
            february(&named_slots),
            0,
            "case {case:?}: expected no slot in a February, got {:?}",
            named_slots
                .iter()
                .copied()
                .map(day_of)
                .collect::<Vec<NaiveDate>>()
        );
        assert_eq!(
            february(&inherited_slots),
            1,
            "case {case:?}: expected the same term naming no day to hold its February slot, \
             got {:?}",
            inherited_slots
                .iter()
                .copied()
                .map(day_of)
                .collect::<Vec<NaiveDate>>()
        );
        assert!(
            named_slots.len() < inherited_slots.len(),
            "case {case:?}: expected the named day to hold fewer slots than the day the term \
             inherits, got {} against {}",
            named_slots.len(),
            inherited_slots.len()
        );
    }
}

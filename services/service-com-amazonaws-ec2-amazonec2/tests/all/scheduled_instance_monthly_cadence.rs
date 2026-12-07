// SPDX-License-Identifier: CC0-1.0

//! The cadence a MONTHLY Scheduled Instance schedule that names no occurrence day comes
//! round on, read off a stored purchase at a FIXED clock so the rows are the same on every
//! host and on every day they run.
//!
//! RULE: a schedule that names no occurrence day "comes round once per period"
//! (`ScheduledInstanceRecurrence$OccurrenceDays`: "you can't specify this value with a daily
//! schedule"; the term's own hours are counted from that one-slot-per-period reading, see
//! `scheduled_instance_occurrences_per_year`), and for a monthly one the period is a month
//! and the day is "the day the term started". So every `interval`-th month of the term holds
//! exactly one slot, at the term's own time of day, on the day the term started on — or, in
//! a month shorter than that day, on that month's LAST day. A term bought on the 29th, 30th
//! or 31st keeps the cadence it was bought for instead of silently losing its occurrence in
//! February and the other short months, which is a gap a client reading
//! `nextSlotStartTime` sees as a schedule that skipped a quarter.
//!
//! A NAMED day is the other case and is unchanged: "for a monthly schedule, this is one or
//! more days of the month (1-31)" names a day, and a month that does not have that day holds
//! no slot at all — the last row below pins that, so the rule above cannot be read as
//! clamping a day a request asked for.
//!
//! The rows span what the rule generalises over: the day of the month the term starts on
//! (an ordinary day, the 29th, the 30th, the 31st, the last day of a February), the month it
//! starts in, whether the year the term runs through is a leap year, and the interval (every
//! month, every second month, every third month). The slots are enumerated through the
//! service's own reader at a fixed clock, so nothing here depends on when the suite runs.

use ::chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::ops::types::ScheduledInstanceRecurrence;
use ec2::state::{
    scheduled_instance_slot_boundaries, ComAmazonawsEc2Amazonec2State as Ec2State,
    ScheduledInstanceRecord, ScheduledInstanceSpec,
};

/// The term AWS sells a Scheduled Instance for: "the only possible value is 365 days".
const TERM_DURATION_IN_DAYS: i64 = 365;

/// The time of day every term below starts at — deliberately not midnight, so a slot that
/// lost the term's own time of day shows up.
const TERM_HOUR: u32 = 14;
const TERM_MINUTE: u32 = 37;
const TERM_SECOND: u32 = 5;

/// A term start, in seconds since the Unix epoch: `year-month-day` at the time of day above.
fn term_start(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(TERM_HOUR, TERM_MINUTE, TERM_SECOND))
        .expect("a term start inside the representable range")
        .and_utc()
        .timestamp()
}

/// `secs` as the UTC date and time it names.
fn at(secs: i64) -> NaiveDateTime {
    ::chrono::DateTime::from_timestamp(secs, 0)
        .expect("an instant inside the representable range")
        .naive_utc()
}

/// How many days the month `date` falls in has.
fn month_length(date: NaiveDate) -> u32 {
    let (next_year, next_month) = if date.month() == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|first| first.pred_opt())
        .map_or(31, |last| last.day())
}

/// The month `date` falls in, counted from year zero, so two slots' distance in MONTHS is a
/// subtraction rather than a calendar walk.
fn month_index(date: NaiveDate) -> i32 {
    date.year() * 12 + i32::try_from(date.month()).unwrap_or(1) - 1
}

/// A monthly recurrence every `interval` months, on `days` (empty for "the day the term
/// started").
fn monthly(interval: i32, days: &[i32]) -> ScheduledInstanceRecurrence {
    ScheduledInstanceRecurrence {
        frequency: Some("Monthly".to_string()),
        interval: Some(interval),
        occurrence_day_set: (!days.is_empty()).then(|| days.to_vec()),
        occurrence_relative_to_end: Some(false),
        occurrence_unit: (!days.is_empty()).then(|| "DayOfMonth".to_string()),
    }
}

/// One purchase stored on `recurrence`, with a term starting at `term_start_secs`, read back
/// as the record a report is derived from.
fn stored(recurrence: ScheduledInstanceRecurrence, term_start_secs: i64) -> ScheduledInstanceRecord {
    let engine = engine::InMemoryEngine::new();
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let id = guard
        .insert_scheduled_instance(ScheduledInstanceSpec {
            availability_zone: "us-west-2a".to_string(),
            instance_type: "c4.large".to_string(),
            platform: "Linux/UNIX".to_string(),
            network_platform: "EC2-VPC".to_string(),
            instance_count: 1,
            hourly_price: "0.095".to_string(),
            slot_duration_in_hours: 100,
            recurrence,
            term_start_secs,
            purchased_at_secs: term_start_secs - 86_400,
        })
        .expect("the store holds far fewer purchases than its ceiling");
    guard
        .scheduled_instances
        .get(&id)
        .cloned()
        .expect("the purchase just stored")
}

/// Every slot of `record`'s term, in order, enumerated through the service's own reader: each
/// step asks what the next slot after the last one found is, which is exactly what a client
/// polling `nextSlotStartTime` sees.
fn slots(case: &str, record: &ScheduledInstanceRecord) -> Vec<i64> {
    let mut found: Vec<i64> = Vec::new();
    let mut now = record.spec.term_start_secs - 1;
    // One term holds at most one slot a day, so the walk is bounded by the term's days; a
    // reader that answered the same slot forever fails here instead of looping.
    for _ in 0..=TERM_DURATION_IN_DAYS {
        let (next, _) = scheduled_instance_slot_boundaries(record, now);
        let Some(next) = next else {
            return found;
        };
        assert!(
            next > now,
            "case {case:?}: the next slot must start after {now}, got {next}"
        );
        found.push(next);
        now = next;
    }
    panic!(
        "case {case:?}: a term of {TERM_DURATION_IN_DAYS} days holds at most one slot a day, \
         got {} and still counting",
        found.len()
    )
}

#[test]
fn a_monthly_schedule_naming_no_day_comes_round_every_interval_month() {
    // (case, term start, interval) — the rows differ along the day of the month the term
    // starts on, the month it starts in, whether its year is a leap year, and the interval.
    let rows: [(&str, i64, i32); 10] = [
        ("an ordinary day, every month", term_start(2026, 6, 15), 1),
        ("the 29th, every month", term_start(2026, 1, 29), 1),
        ("the 30th, every month", term_start(2026, 1, 30), 1),
        ("the 31st, every month", term_start(2026, 1, 31), 1),
        ("the 29th, every third month", term_start(2026, 8, 29), 3),
        ("the 31st, every third month", term_start(2026, 3, 31), 3),
        ("the 30th, every second month", term_start(2026, 12, 30), 2),
        (
            "the last day of a short February, every month",
            term_start(2027, 2, 28),
            1,
        ),
        (
            "the 29th of a leap February, every month",
            term_start(2028, 2, 29),
            1,
        ),
        ("the 31st, every month, through a leap year", term_start(2027, 12, 31), 1),
    ];

    for (case, start_secs, interval) in rows {
        let record = stored(monthly(interval, &[]), start_secs);
        let found = slots(case, &record);
        let start = at(start_secs);

        // The term's first slot is the term's own start: that is the day and the time the
        // schedule was bought to come round on.
        assert_eq!(
            found.first().copied(),
            Some(start_secs),
            "case {case:?}: the first slot of the term starts the term, got {found:?}"
        );
        // Every `interval`-th month of the term holds one: at least the twelve months of the
        // term divided by the interval.
        let least = 12 / i64::from(interval);
        assert!(
            i64::try_from(found.len()).unwrap_or(0) >= least,
            "case {case:?}: a schedule that comes round every {interval} month(s) holds at \
             least {least} slots in a 365-day term, got {}",
            found.len()
        );

        let mut previous: Option<NaiveDateTime> = None;
        for slot in &found {
            let slot_at = at(*slot);
            // The time of day the term started at, on every slot.
            assert_eq!(
                (slot_at.hour(), slot_at.minute(), slot_at.second()),
                (start.hour(), start.minute(), start.second()),
                "case {case:?}: every slot starts at the term's own time of day, got {slot_at}"
            );
            // The day the term started on, or the month's last day where the month is
            // shorter than that.
            let wanted = start.day().min(month_length(slot_at.date()));
            assert_eq!(
                slot_at.day(),
                wanted,
                "case {case:?}: a slot falls on day {wanted} of its own month, got {slot_at}"
            );
            // …and the months between two slots are the interval, with none skipped.
            if let Some(previous) = previous {
                assert_eq!(
                    month_index(slot_at.date()) - month_index(previous.date()),
                    interval,
                    "case {case:?}: consecutive slots are {interval} month(s) apart, got \
                     {previous} then {slot_at}"
                );
            }
            previous = Some(slot_at);
            // Every slot sits inside the term it was bought for.
            assert!(
                *slot >= record.spec.term_start_secs && *slot <= record.term_end_secs,
                "case {case:?}: a slot sits inside the term \
                 {}..{}, got {slot}",
                record.spec.term_start_secs,
                record.term_end_secs
            );
        }
    }
}

#[test]
fn a_monthly_schedule_naming_a_day_holds_no_slot_in_a_month_without_it() {
    // (case, term start, the day named, how many of the term's months have it) — the day a
    // request NAMES is the day the slot falls on, so a month that does not have that day
    // holds no slot: seven months of a year have a 31st and twelve have a 28th.
    let rows: [(&str, i64, i32, usize); 3] = [
        ("the 31st named", term_start(2026, 1, 31), 31, 7),
        ("the 30th named", term_start(2026, 1, 30), 30, 11),
        ("the 28th named", term_start(2026, 1, 28), 28, 12),
    ];

    for (case, start_secs, day, months_with_the_day) in rows {
        let record = stored(monthly(1, &[day]), start_secs);
        let found = slots(case, &record);
        let wanted = u32::try_from(day).unwrap_or(1);
        for slot in &found {
            let slot_at = at(*slot);
            assert_eq!(
                slot_at.day(),
                wanted,
                "case {case:?}: a named day is the day the slot falls on, got {slot_at}"
            );
        }
        // The term spans twelve whole months from its start plus the start month's tail, so
        // the months that HAVE the named day are the slots the term holds — within one, for
        // the month the term's own end falls in.
        assert!(
            found.len() >= months_with_the_day && found.len() <= months_with_the_day + 1,
            "case {case:?}: the slots of the term are the months that have day {day} \
             ({months_with_the_day} of them), got {}",
            found.len()
        );
    }
}

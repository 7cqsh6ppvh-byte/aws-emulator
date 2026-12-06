// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of the CALENDAR a six-field `cron(...)` expression names, including the
//! wildcards AWS's cron dialect states on top of the ordinary cron grammar.
//!
//! Several services of this emulator take a schedule as a `cron(fields)` expression in the
//! form their own references publish — "[Minutes] [Hours] [Day_of_Month] [Month]
//! [Day_of_Week] [Year]" ([`super::CRON_FIELD_LAYOUT`]) — and the wildcard tables of those
//! references state more than the evaluated grammar ([`::cron::Schedule`]) reads. Those
//! statements are read HERE, once, rather than per service crate:
//!
//! * `L` and `W` in the day-of-month field: the last day of the month (`L`), its last WEEKDAY
//!   (`LW`) and the weekday nearest a day of it (`15W`);
//! * `L` and `#` in the day-of-week field: the last such weekday of the month (`6L`) and the
//!   nth one (`6#3`);
//! * where a service's own reference states it ([`Dialect`]): a bare `L` in the day-of-week
//!   field, which names the last day of the WEEK; a step written with no start value (`/8`),
//!   which steps from the start of the field's own range; and a range whose ends are the wrong
//!   way round (`22-2`), which runs from its start through the end of the field's own values
//!   and on from their start.
//!
//! An expression carrying one of them still names its occurrences on the calendar the
//! evaluated grammar reads: the minute, the hour, the month and the year restrict it exactly
//! as they do in any other expression. So a wrap-around range is rewritten into the values it
//! names, which that grammar reads, and a day statement is read by WIDENING its field to every
//! day the rest of the expression admits and keeping only the days the statement itself names
//! ([`Calendar::next_after`]) — one calendar rather than two evaluators, so an expression a
//! service accepts on this reading is one its own clock can make due.
//!
//! The work is bounded by the expression: each field is read once, a wrap-around range names
//! at most the values of its own field, and the day scan looks a fixed number of days ahead
//! ([`DAYS_LOOKED_AHEAD`]). The expression itself is a modelled member whose `@length` bound
//! the validating walk enforces before a handler reads it.
//!
//! The calendar is evaluated at UTC for a service that states no zone of its own
//! ([`Calendar::next_after`]) and in the zone a service states its schedules in where it does
//! ([`Calendar::next_after_in`]) — one walk, so the day a statement names is read the same way
//! wherever the day is counted.

use std::time::SystemTime;

use ::chrono::{DateTime, Datelike, NaiveDate, TimeDelta, TimeZone, Timelike, Utc, Weekday};
use ::cron::TimeUnitSpec;

use super::CRON_FIELDS;

/// Seconds in a day, for counting the span from an occurrence to the end of the day it stands
/// in ([`Calendar::next_after_in`]).
const SECONDS_PER_DAY: i64 = 86_400;

/// Minutes in an hour, for reading the starts the minute and the hour fields state together as
/// one span ([`Calendar::shortest_minutes_between_starts`]).
pub const MINUTES_PER_HOUR: u64 = 60;

/// The index of the day-of-month field, the place `L` and `W` are statements in.
const DAY_OF_MONTH: usize = 2;

/// The index of the day-of-week field, the place `L` and `#` are statements in.
const DAY_OF_WEEK: usize = 4;

/// The field value stating "no specific value", which is the statement `*` makes in the
/// evaluated grammar. It is a statement in the two day fields alone.
const NO_SPECIFIC_VALUE: &str = "?";

/// The same statement as one character, for reading what a field is spelled with.
const NO_SPECIFIC_VALUE_CHAR: char = '?';

/// The field value stating every value of the field's own range.
const EVERY_VALUE: &str = "*";

/// The seconds field the evaluated grammar carries and the documented six-field form does
/// not: an occurrence the documented form names falls on the minute.
const ON_THE_MINUTE: &str = "0";

/// The letter a last-of statement is spelled with, in the capitals the references publish.
const LAST: char = 'L';

/// A bare last-of statement, which is what the day-of-week field of a dialect that states one
/// carries for the last day of the WEEK.
const LAST_ALONE: &str = "L";

/// The day of the week a bare `L` names in the day-of-week field of a dialect that states one:
/// the last day of the week is Saturday.
const LAST_DAY_OF_THE_WEEK: &str = "SAT";

/// The highest day of the month any month can hold, which bounds the day a `W` statement
/// names.
const LAST_POSSIBLE_DAY: u32 = 31;

/// How many whole weeks of one weekday a month can hold, which bounds the `n` of an `#n`
/// statement: a 31-day month holds five of some weekday.
const WEEKDAYS_IN_A_MONTH: u32 = 5;

/// How many days this reading looks ahead for the first day a calendar's own day statements
/// name before it reports no occurrence at all.
///
/// A day statement names a day in every month, so one lands within a month of any instant, and
/// a calendar that also restricts the month lands within a few years of one. Past that the
/// expression names occurrences too far out for a schedule to be driven on, and the calendar
/// is reported as naming none rather than scanned without end.
const DAYS_LOOKED_AHEAD: usize = 4 * 366;

/// The months by the names a cron field admits for them, in the order of the values they stand
/// for: "Month […] 1-12 or JAN-DEC" (the wildcards-and-values tables of these services'
/// schedule-expression references).
const MONTH_NAMES: &[&str] = &[
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// The days of the week by the names a cron field admits for them, in the order of the values
/// they stand for: "Day-of-week […] 1-7 or SUN-SAT" (the same tables).
const WEEKDAY_NAMES: &[&str] = &["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

/// The VALUES one documented field admits: the numbers it is written with, and the names that
/// stand for them where it has any.
struct FieldValues {
    /// The lowest value the field admits.
    low: u32,
    /// The highest value the field admits.
    high: u32,
    /// The names the field admits, standing for `low`, `low + 1` and so on.
    names: &'static [&'static str],
}

/// Each documented field's own values, in the order the format declares the fields — the
/// wildcards-and-values tables of these services' schedule-expression references: "Minutes
/// 0-59", "Hours 0-23", "Day-of-month 1-31", "Month 1-12 or JAN-DEC", "Day-of-week 1-7 or
/// SUN-SAT", "Year 1970-2199".
///
/// What a WRAP-AROUND range in that field runs through ([`wrapped_values`]); the values
/// themselves are judged by the evaluated grammar, which reads every field in its own place.
const CRON_FIELD_VALUES: [FieldValues; CRON_FIELDS] = [
    FieldValues { low: 0, high: 59, names: &[] },
    FieldValues { low: 0, high: 23, names: &[] },
    FieldValues { low: 1, high: 31, names: &[] },
    FieldValues { low: 1, high: 12, names: MONTH_NAMES },
    FieldValues { low: 1, high: 7, names: WEEKDAY_NAMES },
    FieldValues { low: 1970, high: 2199, names: &[] },
];

/// WHICH statements beyond the shared ones a service's own reference publishes for its
/// `cron(...)` expressions.
///
/// The statements every reading admits are the ones every one of these references states —
/// `L`, `LW` and `<day>W` in the day-of-month field, `<weekday>L` and `<weekday>#<n>` in the
/// day-of-week field. The three below are stated by SOME of those references and not others,
/// so each service names the ones its own API publishes rather than inheriting a grammar wider
/// than the one it documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialect {
    /// A step with no start value (`/8`) steps from the start of the field's own range, which
    /// is the same statement `*/8` makes.
    pub step_from_the_start: bool,
    /// A range whose ends are the wrong way round (`22-2`) runs through the end of the field's
    /// own values and on from their start.
    pub wrap_around_ranges: bool,
    /// A bare `L` in the day-of-week field names the last day of the WEEK, which is Saturday.
    pub last_day_of_the_week: bool,
}

/// The calendar a `cron(...)` body names: the occurrences the evaluated grammar reads, and the
/// day statements of the dialect that narrow them.
#[derive(Debug, Clone)]
pub struct Calendar {
    /// Every occurrence the body names once its day statements are widened.
    occurrences: ::cron::Schedule,
    /// The day-of-month statement the widened field stood for, where it carried one.
    day_of_month: Option<DayOfMonth>,
    /// The day-of-week statement the narrowed field stood for, where it carried one.
    day_of_week: Option<DayOfWeek>,
}

/// A day-of-month statement the evaluated grammar does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DayOfMonth {
    /// `L`: the last day of the month.
    Last,
    /// `LW`: the last weekday — Monday to Friday — of the month.
    LastWeekday,
    /// `<day>W`: the weekday nearest that day of the month, which never crosses into another
    /// month.
    NearestWeekdayTo(u32),
}

/// A day-of-week statement the evaluated grammar does not read. The weekday itself is left in
/// the field, so that grammar still reads which weekday it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DayOfWeek {
    /// `<weekday>#<n>`: the nth such weekday of the month.
    Nth(u32),
    /// `<weekday>L`: the last such weekday of the month.
    Last,
}

impl Calendar {
    /// The first occurrence this calendar names after `anchor`, read in UTC and so independent
    /// of where this emulator runs.
    ///
    /// `None` when it names none ahead of `anchor`: a body whose year field is already behind
    /// it names no further occurrence, and so does one whose day statement no day within
    /// [`DAYS_LOOKED_AHEAD`] satisfies.
    #[must_use]
    pub fn next_after(&self, anchor: SystemTime) -> Option<SystemTime> {
        self.next_after_in(anchor, &Utc)
    }

    /// The same occurrence read in `zone` rather than in UTC: the calendar a service states its
    /// schedules in a time zone of its own evaluates THERE, so the time of day an expression
    /// names falls at that time of day in that zone and the day a statement of the dialect names
    /// is the day it is there.
    ///
    /// [`Calendar::next_after`] is this reading at UTC, which is what a service that states no
    /// zone evaluates in — one walk for both, so the two cannot answer differently about the
    /// same expression.
    #[must_use]
    pub fn next_after_in<Z: TimeZone>(&self, anchor: SystemTime, zone: &Z) -> Option<SystemTime> {
        let mut cursor: DateTime<Z> = DateTime::<Utc>::from(anchor).with_timezone(zone);
        for _ in 0..DAYS_LOOKED_AHEAD {
            let candidate = self.occurrences.after(&cursor).next()?;
            if self.states_the_day_of(candidate.date_naive()) {
                return Some(SystemTime::from(candidate.with_timezone(&Utc)));
            }
            // Every occurrence that candidate's day holds falls on a day this calendar does
            // not state, so the scan resumes at the end of that day. The documented form names
            // instants on the minute, so the last second of the day is past every occurrence
            // that day could hold. The span to it is counted on the CLOCK the candidate stands
            // at rather than resolved as a local time, so a zone that skips that second — or
            // holds it twice — moves the scan on all the same.
            let into_the_day = i64::from(candidate.time().num_seconds_from_midnight());
            cursor = candidate + TimeDelta::try_seconds(SECONDS_PER_DAY - 1 - into_the_day)?;
        }
        None
    }

    /// Whether `day` is one this calendar's own day statements name. A field that carried no
    /// such statement states every day the evaluated grammar already admitted.
    ///
    /// The statements are about the DAY — which day of its month it is — so the day is read on
    /// its own, at the start of it, wherever the occurrence standing on it falls.
    fn states_the_day_of(&self, day: NaiveDate) -> bool {
        let Some(at) = day.and_hms_opt(0, 0, 0).map(|start| start.and_utc()) else {
            return false;
        };
        self.day_of_month.is_none_or(|stated| stated.names(at))
            && self.day_of_week.is_none_or(|stated| stated.names(at))
    }

    /// The LATEST hour of a UTC day this calendar opens an occurrence at, which is where a
    /// window of a given length reaches furthest into the day.
    ///
    /// The hour field alone states it: the day, the month and the year restrict WHICH days hold
    /// an occurrence, never the hour one falls at, so the highest hour the field names is the
    /// latest start any day of this calendar has. `None` for a calendar whose hour field names
    /// none at all.
    #[must_use]
    pub fn latest_start_hour(&self) -> Option<u64> {
        self.occurrences.hours().iter().map(u64::from).max()
    }

    /// The SHORTEST span, in MINUTES, between two starts this calendar opens in one UTC day,
    /// which is how OFTEN it comes round within a day.
    ///
    /// The minute and the hour fields state those starts: every minute the minute field names
    /// falls in every hour the hour field names, so the starts of a day are that product and
    /// the smallest step between two of them is the tightest gap any day of this calendar has.
    /// The day, the month and the year restrict WHICH days hold a start, never the time of day
    /// one falls at, so the answer is the same for every day this calendar names. `None` for a
    /// calendar naming ONE start a day — there the next start falls in another day, so the day
    /// is what spaces them.
    #[must_use]
    pub fn shortest_minutes_between_starts(&self) -> Option<u64> {
        let mut starts: Vec<u64> = Vec::new();
        for hour in self.occurrences.hours().iter() {
            for minute in self.occurrences.minutes().iter() {
                starts.push(u64::from(hour) * MINUTES_PER_HOUR + u64::from(minute));
            }
        }
        starts.sort_unstable();
        starts
            .windows(2)
            .filter_map(|pair| pair[1].checked_sub(pair[0]))
            .min()
    }

    /// The SHORTEST span, in whole hours, between two starts this calendar opens in one UTC
    /// day ([`Calendar::shortest_minutes_between_starts`]). `None` for a calendar opening one
    /// start a day — there the next start falls in the NEXT UTC day, so the day bounds them
    /// instead.
    #[must_use]
    pub fn shortest_hours_between_starts(&self) -> Option<u64> {
        Some(self.shortest_minutes_between_starts()? / MINUTES_PER_HOUR)
    }

    /// Whether this calendar names MORE THAN ONE occurrence in the UTC day `at` falls in, which
    /// is what makes the expression a schedule in hours rather than one in days.
    #[must_use]
    pub fn names_several_in_the_day_of(&self, at: SystemTime) -> bool {
        let day: DateTime<Utc> = at.into();
        let Some(midnight) = day
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .map(|start| SystemTime::from(start.and_utc()))
        else {
            return false;
        };
        // The scan starts just BEFORE midnight, so an occurrence at midnight is the first one
        // it finds rather than one it steps over.
        let mut cursor = midnight
            .checked_sub(::std::time::Duration::from_secs(1))
            .unwrap_or(midnight);
        let mut found = 0_u8;
        while let Some(occurrence) = self.next_after(cursor) {
            let occurrence: DateTime<Utc> = occurrence.into();
            if occurrence.date_naive() != day.date_naive() {
                return false;
            }
            found += 1;
            if found > 1 {
                return true;
            }
            cursor = occurrence.into();
        }
        false
    }
}

/// The calendar the six documented cron `fields` name on `dialect`, or `None` when they name
/// none — which is what a service refuses the expression for, in its own wording.
///
/// The occurrences fall on the whole MINUTE, which is what the documented six-field form names;
/// [`read_with_seconds`] is the same reading for an expression stating its seconds itself.
pub fn read(fields: &[&str], dialect: Dialect) -> Option<Calendar> {
    read_with_seconds(ON_THE_MINUTE, fields, dialect)
}

/// The same calendar for an expression that states the SECONDS its occurrences fall at itself,
/// in front of the six documented fields — a layout some of these services' schedule
/// expressions carry.
///
/// `seconds` is read by the evaluated grammar in its own place, exactly as the six fields are:
/// a seconds field that grammar does not read names no calendar.
///
/// Each field is first read on the DIALECT, which rewrites it into what the evaluated grammar
/// reads and records the statement it stood for; the expression as a whole is then read on that
/// grammar, so a field outside the values its place admits is still refused — a statement of
/// the dialect beside it does not make the fields a calendar.
///
/// The two day fields are read TOGETHER first ([`one_day_field_states_the_day`]): the day of an
/// occurrence is stated in one of them, never in both, so fields that state it in both name no
/// calendar this form admits however well each of them reads.
pub fn read_with_seconds(seconds: &str, fields: &[&str], dialect: Dialect) -> Option<Calendar> {
    if fields.len() != CRON_FIELDS {
        return None;
    }
    if !one_day_field_states_the_day(fields) {
        return None;
    }
    let mut day_of_month = None;
    let mut day_of_week = None;
    let mut evaluated: Vec<String> = Vec::with_capacity(CRON_FIELDS + 1);
    evaluated.push(seconds.to_string());
    for (index, field) in fields.iter().enumerate() {
        let mut read = if dialect.step_from_the_start {
            stepped_from_the_start(field)
        } else {
            (*field).to_string()
        };
        if index == DAY_OF_MONTH {
            if let Some((stated, widened)) = day_of_month_statement(&read) {
                day_of_month = Some(stated);
                read = widened;
            }
        }
        if index == DAY_OF_WEEK {
            if dialect.last_day_of_the_week && read.eq_ignore_ascii_case(LAST_ALONE) {
                read = LAST_DAY_OF_THE_WEEK.to_string();
            } else if let Some((stated, weekday)) = day_of_week_statement(&read) {
                day_of_week = Some(stated);
                read = weekday;
            }
        }
        if read == NO_SPECIFIC_VALUE && (index == DAY_OF_MONTH || index == DAY_OF_WEEK) {
            read = EVERY_VALUE.to_string();
        }
        if dialect.wrap_around_ranges {
            read = unwrapped_ranges(index, &read);
        }
        evaluated.push(read);
    }
    let occurrences: ::cron::Schedule = evaluated.join(" ").parse().ok()?;
    Some(Calendar {
        occurrences,
        day_of_month,
        day_of_week,
    })
}

/// Whether exactly ONE of the two day fields states the day of an occurrence, which is what
/// the documented form requires of them: the other field states "no specific value"
/// ([`NO_SPECIFIC_VALUE`]).
///
/// The schedule-expression references state the rule of those two places: the day-of-month and
/// the day-of-week field cannot both be specified in one expression — a field naming a value,
/// or every value, in one of them requires `?` in the other. So an expression naming a day in
/// both places — two days for one occurrence — is no schedule, and neither is one naming it in
/// neither, which states no day at all.
fn one_day_field_states_the_day(fields: &[&str]) -> bool {
    let states_no_value = |index: usize| {
        fields
            .get(index)
            .is_some_and(|field| *field == NO_SPECIFIC_VALUE)
    };
    states_no_value(DAY_OF_MONTH) != states_no_value(DAY_OF_WEEK)
}

/// `field` with the start of a stepped field it leaves out put back: `/8` steps from the start
/// of the field's own range, which is the same statement `*/8` makes.
fn stepped_from_the_start(field: &str) -> String {
    match field.strip_prefix('/') {
        Some(step) => format!("{EVERY_VALUE}/{step}"),
        None => field.to_string(),
    }
}

/// The day-of-month statement `field` carries and the field the evaluated grammar reads in its
/// place — every day, since the statement is what narrows them — or `None` for a field
/// carrying none of them, which is left exactly as it was.
fn day_of_month_statement(field: &str) -> Option<(DayOfMonth, String)> {
    // The dialect's letters are published in capitals, and a field is the same statement
    // however it is cased.
    let stated = field.to_ascii_uppercase();
    let statement = if stated == LAST_ALONE {
        DayOfMonth::Last
    } else if stated == "LW" {
        DayOfMonth::LastWeekday
    } else {
        let day: u32 = stated.strip_suffix('W')?.parse().ok()?;
        if !(1..=LAST_POSSIBLE_DAY).contains(&day) {
            return None;
        }
        DayOfMonth::NearestWeekdayTo(day)
    };
    Some((statement, EVERY_VALUE.to_string()))
}

/// The day-of-week statement `field` carries and the field the evaluated grammar reads in its
/// place — the weekday itself, which that grammar reads by number or by name — or `None` for a
/// field carrying none of them.
///
/// Both statements are about ONE weekday of the month, so the weekday they follow has to name
/// one ([`names_one_weekday`]): a list, a range, a step or a wildcard in that place states
/// nothing either grammar reads, and is left as it stands to be refused with the expression.
fn day_of_week_statement(field: &str) -> Option<(DayOfWeek, String)> {
    if let Some((weekday, nth)) = field.split_once('#') {
        let nth: u32 = nth.parse().ok()?;
        if !(1..=WEEKDAYS_IN_A_MONTH).contains(&nth) || !names_one_weekday(weekday) {
            return None;
        }
        return Some((DayOfWeek::Nth(nth), weekday.to_string()));
    }
    let stated = field.to_ascii_uppercase();
    let weekday = stated.strip_suffix(LAST)?;
    // No weekday either grammar reads is spelled with a trailing `L`, so what the `L` follows
    // is the weekday it is the last of; an `L` following nothing names no weekday at all.
    if !names_one_weekday(weekday) {
        return None;
    }
    Some((DayOfWeek::Last, weekday.to_string()))
}

/// Whether `stated` names ONE weekday rather than a set of them, which is what the nth and the
/// last of a weekday in a month are stated of.
fn names_one_weekday(stated: &str) -> bool {
    !stated.is_empty() && !stated.contains([',', '-', '/', '*', NO_SPECIFIC_VALUE_CHAR])
}

/// `field` with every wrap-around range in it rewritten into the values it names.
///
/// A field is a list of elements, each read on its own: the one that wraps is rewritten and the
/// others are left exactly as they were, so a field the evaluated grammar already reads reaches
/// it unchanged.
fn unwrapped_ranges(index: usize, field: &str) -> String {
    field
        .split(',')
        .map(|element| match wrapped_values(index, element) {
            Some(values) => values
                .iter()
                .map(u32::to_string)
                .collect::<Vec<String>>()
                .join(","),
            None => element.to_string(),
        })
        .collect::<Vec<String>>()
        .join(",")
}

/// The values the element `element` of the field at `index` names when its ends are the WRONG
/// WAY ROUND, or `None` when it states no such range — which is every element the evaluated
/// grammar reads as it stands.
///
/// Such a range runs from its start through the end of the field's own values
/// ([`CRON_FIELD_VALUES`]) and on from their start to its end, and a step it carries keeps
/// stepping across that turn: the values are `start`, `start + step`, … counted round the
/// field's range until the end is passed.
fn wrapped_values(index: usize, element: &str) -> Option<Vec<u32>> {
    let values = CRON_FIELD_VALUES.get(index)?;
    let (range, step) = match element.split_once('/') {
        Some((range, step)) => (range, step.parse::<u32>().ok().filter(|step| *step > 0)?),
        None => (element, 1),
    };
    let (start, end) = range.split_once('-')?;
    let start = ordinal(values, start)?;
    let end = ordinal(values, end)?;
    if start <= end {
        return None;
    }
    let span = values.high - values.low + 1;
    // How far past its start the range reaches, counting round the field's values: the end,
    // one whole range on. Every value this element names lies that far along from the start.
    let reaches = end + span - start;
    let mut named = Vec::new();
    let mut along = 0;
    while along <= reaches {
        named.push((start + along - values.low) % span + values.low);
        // A step no count can be moved by has moved past the end of the range, so the values
        // named are the ones already counted: the arithmetic is checked rather than left to
        // overflow on a figure a caller chose.
        let Some(next) = along.checked_add(step) else {
            break;
        };
        along = next;
    }
    Some(named)
}

/// The value `token` states in a field admitting `values`: the number it is written as, or the
/// value the name it is written as stands for — matched without regard to case, as the
/// evaluated grammar matches those names.
fn ordinal(values: &FieldValues, token: &str) -> Option<u32> {
    if let Ok(number) = token.parse::<u32>() {
        return (values.low..=values.high).contains(&number).then_some(number);
    }
    let position = values
        .names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(token))?;
    u32::try_from(position).ok().map(|place| values.low + place)
}

impl DayOfMonth {
    /// Whether the day `at` falls on is the one this statement names in that month.
    fn names(self, at: DateTime<Utc>) -> bool {
        match self {
            Self::Last => at.day() == last_day_of_month(at),
            Self::LastWeekday => at.day() == last_weekday_of_month(at),
            Self::NearestWeekdayTo(stated) => at.day() == nearest_weekday_to(at, stated),
        }
    }
}

impl DayOfWeek {
    /// Whether the day `at` falls on is the one this statement names, given that the evaluated
    /// grammar has already kept only that weekday.
    fn names(self, at: DateTime<Utc>) -> bool {
        match self {
            // The nth of one weekday in a month is the one in the nth run of seven days: the
            // first falls on days 1 to 7, the second on 8 to 14.
            Self::Nth(stated) => (at.day() - 1) / 7 + 1 == stated,
            // The last of one weekday in a month is the one with no further seven days left in
            // it.
            Self::Last => at.day() + 7 > last_day_of_month(at),
        }
    }
}

/// The last day of the month `at` falls in, which is the highest day that month holds — what
/// `L` names in the day-of-month field.
#[must_use]
pub fn last_day_of_month(at: DateTime<Utc>) -> u32 {
    (28..=LAST_POSSIBLE_DAY)
        .rev()
        .find(|day| NaiveDate::from_ymd_opt(at.year(), at.month(), *day).is_some())
        .unwrap_or(28)
}

/// The last day of that month that is a weekday, which is what `LW` names.
#[must_use]
pub fn last_weekday_of_month(at: DateTime<Utc>) -> u32 {
    let last = last_day_of_month(at);
    (1..=last)
        .rev()
        .find(|day| is_weekday(at, *day))
        .unwrap_or(last)
}

/// The weekday nearest `stated` within the month `at` falls in, which is what `<day>W` names.
///
/// A stated day that is itself a weekday is the day. One that is not moves to the nearer
/// weekday — the Friday before a Saturday, the Monday after a Sunday — and to the other side
/// when the nearer one would leave the month, since the statement names a day of THAT month.
fn nearest_weekday_to(at: DateTime<Utc>, stated: u32) -> u32 {
    let last = last_day_of_month(at);
    let target = stated.min(last);
    if is_weekday(at, target) {
        return target;
    }
    let sides = if falls_on(at, target, Weekday::Sat) {
        [target.checked_sub(1), Some(target + 2)]
    } else {
        [Some(target + 1), target.checked_sub(2)]
    };
    sides
        .into_iter()
        .flatten()
        .find(|day| (1..=last).contains(day))
        .unwrap_or(target)
}

/// Whether that day of `at`'s month is a weekday — Monday to Friday — which is the day a `W`
/// statement names.
fn is_weekday(at: DateTime<Utc>, day: u32) -> bool {
    NaiveDate::from_ymd_opt(at.year(), at.month(), day)
        .is_some_and(|date| !matches!(date.weekday(), Weekday::Sat | Weekday::Sun))
}

/// Whether that day of `at`'s month falls on `weekday`.
fn falls_on(at: DateTime<Utc>, day: u32, weekday: Weekday) -> bool {
    NaiveDate::from_ymd_opt(at.year(), at.month(), day)
        .is_some_and(|date| date.weekday() == weekday)
}

#[cfg(test)]
mod tests {
    //! The dialect, over the statements it adds to the ordinary cron grammar: which fields name
    //! a calendar, and which instant each one names next.

    use std::time::Duration;

    use ::chrono::Timelike;

    use super::*;

    /// The statements every one of these references states, and nothing beyond them.
    const PUBLISHED: Dialect = Dialect {
        step_from_the_start: false,
        wrap_around_ranges: false,
        last_day_of_the_week: false,
    };

    /// Every statement this reading knows, which is the widest dialect a service can name.
    const EVERY_STATEMENT: Dialect = Dialect {
        step_from_the_start: true,
        wrap_around_ranges: true,
        last_day_of_the_week: true,
    };

    /// An instant a fixed number of seconds past the epoch, so every row is read on a calendar
    /// the test states rather than on the host's clock.
    fn instant(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The calendar a body names on `dialect`.
    fn calendar(body: &str, dialect: Dialect) -> Option<Calendar> {
        let fields: Vec<&str> = body.split_whitespace().collect();
        read(&fields, dialect)
    }

    /// The first occurrence `body` names after `anchor` on `dialect`, as a UTC instant.
    fn next(body: &str, dialect: Dialect, anchor: SystemTime) -> Option<DateTime<Utc>> {
        calendar(body, dialect)
            .unwrap_or_else(|| panic!("{body:?} names no calendar"))
            .next_after(anchor)
            .map(DateTime::<Utc>::from)
    }

    /// One row of the dialect table: the case, the body, and what the instant it names has to
    /// be.
    type DayRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool);

    /// RULE: every statement of the dialect names the day the schedule-expression references
    /// document for it, and the rest of the body restricts that day's occurrences as it does in
    /// any other body.
    ///
    /// The rows differ along which statement the body carries and which field carries it, and
    /// each is asserted on the calendar fields of the instant rather than on one recorded
    /// value.
    #[test]
    fn each_statement_of_the_dialect_names_the_day_it_documents() {
        // 2024-02-29T12:00:00Z, a Thursday in a leap year.
        let anchor = instant(1_709_208_000);
        let rows: Vec<DayRow> = vec![
            (
                "the last day of the month",
                "0 17 L * ? *",
                |at| at.day() == last_day_of_month(at) && at.hour() == 17,
            ),
            (
                "the last weekday of the month",
                "0 8 LW * ? *",
                |at| {
                    at.day() == last_weekday_of_month(at)
                        && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                },
            ),
            (
                "the weekday nearest a day of the month",
                "0 8 15W * ? *",
                |at| {
                    (14..=16).contains(&at.day())
                        && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                },
            ),
            (
                "the weekday nearest the first of the month",
                "0 8 1W * ? *",
                |at| {
                    (1..=3).contains(&at.day())
                        && !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                },
            ),
            (
                "the first Sunday of the month, by name",
                "0 0 ? * SUN#1 *",
                |at| at.weekday() == Weekday::Sun && at.day() <= 7,
            ),
            (
                "the third Friday of the month, by number",
                "0 10 ? * 6#3 *",
                |at| at.weekday() == Weekday::Fri && (15..=21).contains(&at.day()),
            ),
            (
                "the last Friday of the month",
                "0 10 ? * 6L *",
                |at| at.weekday() == Weekday::Fri && at.day() + 7 > last_day_of_month(at),
            ),
        ];

        for (case, body, names) in rows {
            for dialect in [PUBLISHED, EVERY_STATEMENT] {
                let at = next(body, dialect, anchor)
                    .unwrap_or_else(|| panic!("case {case:?}: {body:?} named no occurrence"));
                assert!(
                    at > DateTime::<Utc>::from(anchor),
                    "case {case:?}: expected an occurrence past the anchor, got {at}"
                );
                assert!(
                    names(at),
                    "case {case:?}: expected the day {body:?} names, got {at}"
                );
            }
        }
    }

    /// RULE: a statement a service's own reference adds is read only for the dialect that names
    /// it: a bare `L` in the day-of-week field, and a step with no start value.
    #[test]
    fn a_statement_is_read_only_for_the_dialect_that_names_it() {
        /// One row: the case, the body, what the instant it names has to be, and the dialect
        /// whose own reference states the statement that body carries.
        type OptionRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool, Dialect);

        // 2024-02-29T12:00:00Z, a Thursday.
        let anchor = instant(1_709_208_000);
        let rows: &[OptionRow] = &[
            (
                "the last day of the week",
                "0 10 ? * L *",
                |at| at.weekday() == Weekday::Sat,
                Dialect { last_day_of_the_week: true, ..PUBLISHED },
            ),
            (
                "a step over the hours with no start value",
                "0 /8 ? * SAT *",
                |at| at.weekday() == Weekday::Sat && at.hour() % 8 == 0 && at.minute() == 0,
                Dialect { step_from_the_start: true, ..PUBLISHED },
            ),
        ];
        for (case, body, names, dialect) in rows {
            let at = next(body, *dialect, anchor)
                .unwrap_or_else(|| panic!("case {case:?}: {body:?} named no occurrence"));
            assert!(
                names(at),
                "case {case:?}: expected the day {body:?} names, got {at}"
            );
            let withheld = calendar(body, PUBLISHED);
            assert!(
                withheld.is_none(),
                "case {case:?}: expected {body:?} to name no calendar for a dialect that does \
                 not state it, got {withheld:?}"
            );
        }
    }

    /// RULE: for the dialect that states it, a range whose ends are the wrong way round runs
    /// through the end of its field's own values and on from their start, in whichever field it
    /// stands and however it is written — and names no calendar for a dialect that does not.
    ///
    /// The rows differ along the field the range stands in, whether its ends are numbers or
    /// names, and whether it carries a step; each states the values the field must then name,
    /// which is what the instants ahead are checked against.
    #[test]
    fn a_range_whose_ends_are_the_wrong_way_round_wraps_through_the_fields_values() {
        /// What a row reads off an occurrence: the value its wrapping field states.
        type Stated = fn(DateTime<Utc>) -> u32;

        let wrapping = Dialect { wrap_around_ranges: true, ..PUBLISHED };
        let hour: Stated = |at| at.hour();
        let minute: Stated = |at| at.minute();
        let month: Stated = |at| at.month();
        // (case, the body, the values its wrapping field names, where to read one off)
        let rows: &[(&str, &str, &[u32], Stated)] = &[
            ("an hour range past midnight", "0 22-2 * * ? *", &[22, 23, 0, 1, 2], hour),
            ("a minute range past the hour", "58-2 * * * ? *", &[58, 59, 0, 1, 2], minute),
            ("an hour range with a step", "0 22-3/2 * * ? *", &[22, 0, 2], hour),
            // A step no count can be moved by names nothing beyond the range's start, and is
            // counted rather than overflowed.
            ("an hour range with a step past the field", "0 22-2/4294967295 * * ? *", &[22], hour),
            (
                "a month range past the year, by name",
                "0 12 1 NOV-FEB ? *",
                &[11, 12, 1, 2],
                month,
            ),
            (
                "a month range past the year, by number",
                "0 12 1 11-2 ? *",
                &[11, 12, 1, 2],
                month,
            ),
            ("a weekday range past the week", "0 12 ? * FRI-MON *", &[6, 7, 1, 2], |at| {
                at.weekday().number_from_sunday()
            }),
        ];
        // 2030-03-04T09:17:23Z, a Monday.
        let anchor = instant(1_898_241_443);
        for (case, body, named, stated) in rows {
            // Every occurrence over a stretch ahead falls in the values the wrapping field
            // names, and every one of those values is reached: a wrap that dropped the turn
            // would name only one side of it.
            let mut cursor = anchor;
            let mut seen: Vec<u32> = Vec::new();
            for _ in 0..(named.len() * 16) {
                let at = next(body, wrapping, cursor)
                    .unwrap_or_else(|| panic!("case {case:?}: {body:?} named no occurrence"));
                let value = stated(at);
                assert!(
                    named.contains(&value),
                    "case {case:?}: expected an occurrence in {named:?}, got {value} ({at})"
                );
                if !seen.contains(&value) {
                    seen.push(value);
                }
                cursor = at.into();
            }
            seen.sort_unstable();
            let mut expected: Vec<u32> = named.to_vec();
            expected.sort_unstable();
            assert_eq!(
                seen, expected,
                "case {case:?}: expected every value of {expected:?} to be named, got {seen:?}"
            );
            let withheld = calendar(body, PUBLISHED);
            assert!(
                withheld.is_none(),
                "case {case:?}: expected {body:?} to name no calendar for a dialect that does \
                 not state a wrap-around range, got {withheld:?}"
            );
        }
    }

    /// RULE: fields no grammar reads in the place they stand name no calendar, whether or not a
    /// statement of the dialect stands beside them — and the statements themselves hold only
    /// where the references document them.
    #[test]
    fn fields_no_grammar_reads_name_no_calendar() {
        for (case, body) in [
            ("an hour past the end of the day", "0 24 1 * ? *"),
            ("an hour past the end of the day beside a statement", "0 24 L * ? *"),
            ("a month that is not one of the twelve", "0 8 1 13 ? *"),
            ("a day of the month past the longest one", "0 8 32W * ? *"),
            ("an nth weekday no month holds", "0 8 ? * 6#9 *"),
            ("an nth weekday over a list of weekdays", "0 8 ? * 1,2#3 *"),
            ("an nth weekday over a range of weekdays", "0 8 ? * MON-FRI#2 *"),
            ("the last of a range of weekdays", "0 8 ? * MON-FRIL *"),
            ("the last day of the month as a minute", "L 8 * * ? *"),
            ("the nearest weekday as an hour", "0 15W * * ? *"),
            ("the nth weekday as a month", "0 8 1 6#3 ? *"),
            ("a statement in both day fields", "0 20 L * 6#3 *"),
            ("neither day field stating a day", "0 20 ? * ? *"),
            ("fewer fields than the format declares", "0 20 * * ?"),
            ("more fields than the format declares", "0 20 * * ? * *"),
        ] {
            // Refused on the widest dialect, so no statement of any service's own reference
            // makes these fields a calendar either.
            let read = calendar(body, EVERY_STATEMENT);
            assert!(
                read.is_none(),
                "case {case:?}: expected {body:?} to name no calendar, got {read:?}"
            );
        }
    }

    /// RULE: a statement of the dialect names a day in every month, so the occurrences it names
    /// run on without end — the next one is never more than a month and a week past the one
    /// before it, whatever the lengths of the months between.
    #[test]
    fn the_dialect_names_an_occurrence_in_every_month() {
        /// The widest gap two consecutive occurrences of one statement can leave: the nth
        /// weekday of a long month can fall on its first day and the next month's on its
        /// seventh.
        const WIDEST_GAP_IN_DAYS: i64 = 31 + 7;

        for body in ["0 17 L * ? *", "0 8 LW * ? *", "0 8 1W * ? *", "0 0 ? * SUN#1 *"] {
            // 2023-12-31T00:00:00Z, so the year stepped over is the leap year 2024.
            let mut cursor = instant(1_703_980_800);
            for step in 0..13 {
                let at = next(body, PUBLISHED, cursor)
                    .unwrap_or_else(|| panic!("case {body:?}: no occurrence {step} months in"));
                let moved = at
                    .signed_duration_since(DateTime::<Utc>::from(cursor))
                    .num_days();
                assert!(
                    moved <= WIDEST_GAP_IN_DAYS,
                    "case {body:?}: expected the next occurrence within {WIDEST_GAP_IN_DAYS} \
                     days, got {at} ({moved} days on)"
                );
                cursor = at.into();
            }
        }
    }

    /// RULE: the starts a calendar opens inside one UTC day are stated by its minute and hour
    /// fields alone, whichever days its other fields admit.
    #[test]
    fn the_starts_inside_a_day_are_stated_by_the_minute_and_hour_fields() {
        /// One row: the case, the body, the latest hour it opens a start at, the shortest gap
        /// between two starts in minutes, and whether it names several starts in a day.
        type StartsRow = (&'static str, &'static str, Option<u64>, Option<u64>, bool);

        let rows: &[StartsRow] = &[
            ("one start a day", "0 17 L * ? *", Some(17), None, false),
            ("two starts a day", "0 8,20 L * ? *", Some(20), Some(720), true),
            ("a start every eight hours", "0 */8 ? * SAT *", Some(16), Some(480), true),
            ("two starts in one hour", "0,30 8 1 * ? *", Some(8), Some(30), true),
        ];
        // 2024-02-29T12:00:00Z, a Thursday and the last day of its month.
        let anchor = instant(1_709_208_000);
        for (case, body, latest, gap, several) in rows {
            let read = calendar(body, PUBLISHED)
                .unwrap_or_else(|| panic!("case {case:?}: {body:?} names no calendar"));
            assert_eq!(
                read.latest_start_hour(),
                *latest,
                "case {case:?}: expected the latest start hour {latest:?}"
            );
            assert_eq!(
                read.shortest_minutes_between_starts(),
                *gap,
                "case {case:?}: expected the shortest gap {gap:?} minutes"
            );
            assert_eq!(
                read.shortest_hours_between_starts(),
                gap.map(|gap| gap / MINUTES_PER_HOUR),
                "case {case:?}: expected the gap in whole hours"
            );
            let occurrence = read
                .next_after(anchor)
                .unwrap_or_else(|| panic!("case {case:?}: {body:?} named no occurrence"));
            assert_eq!(
                read.names_several_in_the_day_of(occurrence),
                *several,
                "case {case:?}: expected several starts in the day: {several}"
            );
        }
    }
}

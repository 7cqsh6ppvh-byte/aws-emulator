// SPDX-License-Identifier: CC0-1.0

//! The `cron()` half of a rotation schedule expression: the calendar its six fields
//! name, including the wildcards the service's schedule-expression reference documents
//! on top of the ordinary cron fields.
//!
//! "You can use a cron() expression to create a rotation schedule that is more detailed
//! than a rotation interval" (`RotationRulesType$ScheduleExpression`, this service's
//! Smithy model), in the six-field form `cron(minutes hours day-of-month month
//! day-of-week year)`, read in UTC. The evaluated grammar ([`::cron::Schedule`]) reads
//! most of that form itself; three statements it does not read at all, and reading
//! those is what this module is:
//!
//! * a STEP with no start value (`/8`), which steps from the start of the field's own
//!   range — the same occurrences `*/8` names;
//! * `L` and `W` in the day-of-month field: the last day of the month (`L`), the last
//!   WEEKDAY of the month (`LW`), and the weekday nearest a day of the month (`15W`);
//! * `L` and `#` in the day-of-week field: the last such weekday of the month (`6L`)
//!   and the nth one (`6#3`).
//!
//! `ScheduleExpressionType` is declared `@pattern
//! "^[0-9A-Za-z\\(\\)#\\?\\*\\-\\/, ]+$"` (this service's Smithy model), which admits
//! `#`, `/` and `?` precisely because statements spelled with them are part of the
//! accepted grammar — so an expression carrying one names a next rotation like any
//! other expression does.
//!
//! An expression whose day field carries such a statement still names occurrences on
//! the calendar the evaluated grammar reads: the minute, the hour, the month and the
//! year restrict it exactly as they do in every other expression. So the day field is
//! read by WIDENING it to every day the rest of the expression admits and keeping only
//! the days the statement itself names ([`Calendar::next_after`]), which is one
//! calendar rather than two evaluators.

use std::time::SystemTime;

use ::chrono::{DateTime, Datelike, NaiveDate, Utc, Weekday};
use ::cron::TimeUnitSpec;

/// How many fields the documented cron form carries: "A cron() or rate() expression
/// that defines the schedule for rotating your secret", in the six-field form
/// `cron(minutes hours day-of-month month day-of-week year)`
/// (`RotationRulesType$ScheduleExpression`, this service's Smithy model).
pub const CRON_FIELDS: usize = 6;

/// Minutes in an hour, for reading the starts the minute and the hour fields state
/// together as one span ([`Calendar::shortest_minutes_between_starts`]).
pub const MINUTES_PER_HOUR: u64 = 60;

/// The index of the day-of-month field, the place `L` and `W` are statements in.
const DAY_OF_MONTH: usize = 2;

/// The index of the day-of-week field, the place `#` and a trailing `L` are
/// statements in.
const DAY_OF_WEEK: usize = 4;

/// The field value stating "no specific value", which is the same statement `*` makes
/// in the grammar the occurrences are evaluated on. It is a statement in the two day
/// fields alone.
const NO_SPECIFIC_VALUE: &str = "?";

/// The same statement as one character, for reading what a field is spelled with.
const NO_SPECIFIC_VALUE_CHAR: char = '?';

/// The field value stating every value of the field's own range.
const EVERY_VALUE: &str = "*";

/// The seconds field the evaluated grammar carries and the documented six-field form
/// does not: an occurrence the documented form names falls on the minute.
const ON_THE_MINUTE: &str = "0";

/// The highest day of the month any month can hold, which bounds the day a `W`
/// statement names.
const LAST_POSSIBLE_DAY: u32 = 31;

/// How many whole weeks of one weekday a month can hold, which bounds the `n` of an
/// `#n` statement: a 31-day month holds five of some weekday.
const WEEKDAYS_IN_A_MONTH: u32 = 5;

/// How many days this service looks ahead for the first day a calendar states before
/// it reports no occurrence at all.
///
/// A day statement of the dialect lands within a month of any instant, and a calendar
/// that also restricts the month or the weekday lands within a few years of one; past
/// that the expression names occurrences too far out to be a rotation schedule, and
/// the schedule is reported as naming none rather than scanned without end.
const DAYS_LOOKED_AHEAD: usize = 4 * 366;

/// The calendar a `cron()` expression names: the occurrences the evaluated grammar
/// reads, and the day statements of the service's own dialect that narrow them.
#[derive(Debug, Clone)]
pub struct Calendar {
    /// Every occurrence the expression names once its day statements are widened.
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
    /// `<day>W`: the weekday nearest that day of the month, which never crosses into
    /// another month.
    NearestWeekdayTo(u32),
}

/// A day-of-week statement the evaluated grammar does not read. The weekday itself is
/// left in the field, so the evaluated grammar still reads which weekday it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DayOfWeek {
    /// `<weekday>#<n>`: the nth such weekday of the month.
    Nth(u32),
    /// `<weekday>L`: the last such weekday of the month.
    Last,
}

impl Calendar {
    /// The first occurrence this calendar names after `anchor`, read in UTC and so
    /// independent of where this emulator runs.
    ///
    /// `None` when it names none ahead of `anchor`: an expression whose year field is
    /// already behind it names no further occurrence, and so does one whose day
    /// statement no day within [`DAYS_LOOKED_AHEAD`] satisfies.
    #[must_use]
    pub fn next_after(&self, anchor: SystemTime) -> Option<SystemTime> {
        let mut cursor: DateTime<Utc> = anchor.into();
        for _ in 0..DAYS_LOOKED_AHEAD {
            let candidate = self.occurrences.after(&cursor).next()?;
            if self.states_the_day_of(candidate) {
                return Some(SystemTime::from(candidate));
            }
            // Every occurrence that candidate's day holds falls on a day this
            // calendar does not state, so the scan resumes at the end of it. The
            // documented form names instants on the minute, so the last second of
            // the day is past every occurrence that day could hold.
            let end_of_day = candidate.date_naive().and_hms_opt(23, 59, 59)?;
            cursor = end_of_day.and_utc();
        }
        None
    }

    /// Whether the day `at` falls on is one this calendar's own day statements name. A
    /// field that carried no such statement states every day the evaluated grammar
    /// already admitted.
    fn states_the_day_of(&self, at: DateTime<Utc>) -> bool {
        self.day_of_month.is_none_or(|stated| stated.names(at))
            && self.day_of_week.is_none_or(|stated| stated.names(at))
    }

    /// The LATEST hour of a UTC day this calendar opens an occurrence at, which is where
    /// a rotation window of a given length reaches furthest into the day.
    ///
    /// The hour field alone states it: the day, the month and the year restrict WHICH days
    /// hold an occurrence, never the hour one falls at, so the highest hour the field names
    /// is the latest start any day of this calendar has. `None` for a calendar whose hour
    /// field names none at all.
    #[must_use]
    pub fn latest_start_hour(&self) -> Option<u64> {
        self.occurrences.hours().iter().map(u64::from).max()
    }

    /// The SHORTEST span, in MINUTES, between two starts this calendar opens in one UTC
    /// day, which is how OFTEN it rotates the secret within a day.
    ///
    /// The minute and the hour fields state those starts together: every minute the
    /// minute field names falls in every hour the hour field names, so the starts of a
    /// day are that product and the smallest step between two of them is the tightest
    /// gap any day of this calendar has. The day, the month and the year restrict WHICH
    /// days hold a start, never the time of day one falls at, so the answer is the same
    /// for every day this calendar names. `None` for a calendar naming ONE start a day
    /// — there the next start falls in another day, so the day is what spaces them.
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

    /// The SHORTEST span, in hours, between two starts this calendar opens in one UTC day,
    /// which is how soon the rotation window one of them opens has to have closed.
    ///
    /// The minute and the hour fields state those starts
    /// ([`Calendar::shortest_minutes_between_starts`]), and a window is stated in whole
    /// hours, so the gap is read in whole hours too. `None` for a calendar opening one
    /// start a day — there the next start falls in the NEXT UTC day, so the day is what
    /// bounds the window instead.
    #[must_use]
    pub fn shortest_hours_between_starts(&self) -> Option<u64> {
        Some(self.shortest_minutes_between_starts()? / MINUTES_PER_HOUR)
    }

    /// Whether this calendar names MORE THAN ONE occurrence in the UTC day `at` falls
    /// in, which is what makes the expression a schedule in hours rather than one in
    /// days — and so what decides the rotation window it opens by default
    /// (`RotationRulesType$Duration`, this service's Smithy model).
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
        // The scan starts just BEFORE midnight, so an occurrence at midnight is the
        // first one it finds rather than one it steps over.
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

/// The calendar the documented six cron `fields` name, or the refusal for fields that
/// name none ([`super::INVALID_SCHEDULE_EXPRESSION_MESSAGE`]).
///
/// Each field is first read on the SERVICE's own dialect, which rewrites it into what
/// the evaluated grammar reads and records the statement it stood for; the expression
/// as a whole is then read on that grammar, so a field outside the range its place
/// allows is still refused — a statement of the dialect beside it does not make the
/// expression a calendar.
///
/// The two day fields are read TOGETHER first ([`one_day_field_states_the_day`]): the
/// day of an occurrence is stated in one of them, never in both, so fields that state
/// it in both name no calendar this form admits however well each of them reads.
pub fn occurrences(fields: &[&str]) -> Result<Calendar, String> {
    if !one_day_field_states_the_day(fields) {
        return Err(super::INVALID_SCHEDULE_EXPRESSION_MESSAGE.to_string());
    }
    let mut evaluated: Vec<String> = Vec::with_capacity(CRON_FIELDS + 1);
    evaluated.push(ON_THE_MINUTE.to_string());
    let mut day_of_month = None;
    let mut day_of_week = None;
    for (index, field) in fields.iter().enumerate() {
        let mut read = stepped_from_the_start(field);
        if index == DAY_OF_MONTH {
            if let Some((stated, widened)) = day_of_month_statement(&read) {
                day_of_month = Some(stated);
                read = widened;
            }
        }
        if index == DAY_OF_WEEK {
            if let Some((stated, weekday)) = day_of_week_statement(&read) {
                day_of_week = Some(stated);
                read = weekday;
            }
        }
        if read == NO_SPECIFIC_VALUE && (index == DAY_OF_MONTH || index == DAY_OF_WEEK) {
            read = EVERY_VALUE.to_string();
        }
        evaluated.push(read);
    }
    let occurrences: ::cron::Schedule = evaluated
        .join(" ")
        .parse()
        .map_err(|_| super::INVALID_SCHEDULE_EXPRESSION_MESSAGE.to_string())?;
    Ok(Calendar {
        occurrences,
        day_of_month,
        day_of_week,
    })
}

/// Whether exactly ONE of the two day fields states the day of an occurrence, which is
/// what the documented form requires of them: the other field states "no specific
/// value" ([`NO_SPECIFIC_VALUE`]).
///
/// The schedule-expression reference states the rule of those two places: the
/// day-of-month and the day-of-week field cannot both be specified in one expression —
/// a field naming a value, or every value, in one of them requires `?` in the other. So
/// an expression naming a day in both places — two days for one occurrence — is no
/// schedule, and neither is one naming it in neither, which states no day at all.
fn one_day_field_states_the_day(fields: &[&str]) -> bool {
    let states_no_value = |index: usize| {
        fields
            .get(index)
            .is_some_and(|field| *field == NO_SPECIFIC_VALUE)
    };
    states_no_value(DAY_OF_MONTH) != states_no_value(DAY_OF_WEEK)
}

/// `field` with the start of a stepped field it leaves out put back: `/8` steps from
/// the start of the field's own range, which is the same statement `*/8` makes.
fn stepped_from_the_start(field: &str) -> String {
    match field.strip_prefix('/') {
        Some(step) => format!("{EVERY_VALUE}/{step}"),
        None => field.to_string(),
    }
}

/// The day-of-month statement `field` carries and the field the evaluated grammar
/// reads in its place — every day, since the statement is what narrows them — or
/// `None` for a field carrying none of them, which is left exactly as it was.
fn day_of_month_statement(field: &str) -> Option<(DayOfMonth, String)> {
    // The dialect's letters are documented in capitals, and a field is the same
    // statement however it is cased.
    let stated = field.to_ascii_uppercase();
    let statement = if stated == "L" {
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

/// The day-of-week statement `field` carries and the field the evaluated grammar reads
/// in its place — the weekday itself, which that grammar reads by number or by name —
/// or `None` for a field carrying none of them.
///
/// Both statements are about ONE weekday of the month, so the weekday they follow has to
/// name one ([`names_one_weekday`]): a list, a range, a step or a wildcard in that place
/// states nothing either grammar reads, and is left as it stands to be refused with the
/// expression.
fn day_of_week_statement(field: &str) -> Option<(DayOfWeek, String)> {
    if let Some((weekday, nth)) = field.split_once('#') {
        let nth: u32 = nth.parse().ok()?;
        if !(1..=WEEKDAYS_IN_A_MONTH).contains(&nth) || !names_one_weekday(weekday) {
            return None;
        }
        return Some((DayOfWeek::Nth(nth), weekday.to_string()));
    }
    let stated = field.to_ascii_uppercase();
    let weekday = stated.strip_suffix('L')?;
    // No weekday this grammar reads is spelled with a trailing `L`, so what the `L`
    // follows is the weekday; an `L` following nothing names no weekday at all.
    if !names_one_weekday(weekday) {
        return None;
    }
    Some((DayOfWeek::Last, weekday.to_string()))
}

/// Whether `stated` names ONE weekday rather than a set of them, which is what the nth and
/// the last of a weekday in a month are stated of.
fn names_one_weekday(stated: &str) -> bool {
    !stated.is_empty() && !stated.contains([',', '-', '/', '*', NO_SPECIFIC_VALUE_CHAR])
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
    /// Whether the day `at` falls on is the one this statement names, given that the
    /// evaluated grammar has already kept only that weekday.
    fn names(self, at: DateTime<Utc>) -> bool {
        match self {
            // The nth of one weekday in a month is the one in the nth run of seven
            // days: the first falls on days 1 to 7, the second on 8 to 14.
            Self::Nth(stated) => (at.day() - 1) / 7 + 1 == stated,
            // The last of one weekday in a month is the one with no further seven
            // days left in it.
            Self::Last => at.day() + 7 > last_day_of_month(at),
        }
    }
}

/// The last day of the month `at` falls in, which is the highest day that month holds.
fn last_day_of_month(at: DateTime<Utc>) -> u32 {
    (28..=LAST_POSSIBLE_DAY)
        .rev()
        .find(|day| NaiveDate::from_ymd_opt(at.year(), at.month(), *day).is_some())
        .unwrap_or(28)
}

/// The last day of that month that is a weekday, which is what `LW` names.
fn last_weekday_of_month(at: DateTime<Utc>) -> u32 {
    let last = last_day_of_month(at);
    (1..=last)
        .rev()
        .find(|day| is_weekday(at, *day))
        .unwrap_or(last)
}

/// The weekday nearest `stated` within the month `at` falls in, which is what
/// `<day>W` names.
///
/// A stated day that is itself a weekday is the day. One that is not moves to the
/// nearer weekday — the Friday before a Saturday, the Monday after a Sunday — and to
/// the other side when the nearer one would leave the month, since the statement names
/// a day of THIS month.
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

/// Whether that day of `at`'s month is a weekday — Monday to Friday — which is the
/// day a `W` statement names.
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
    use std::time::Duration;

    use ::chrono::Timelike;

    use super::*;

    /// An instant a fixed number of seconds past the epoch, so every row runs on a
    /// calendar the test states rather than on the host's clock.
    fn instant(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The calendar an expression's six fields name.
    fn calendar(expression: &str) -> Result<Calendar, String> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        occurrences(&fields)
    }

    /// The first occurrence `expression` names after `anchor`, as a UTC instant.
    fn next(expression: &str, anchor: SystemTime) -> Option<DateTime<Utc>> {
        calendar(expression)
            .unwrap_or_else(|refusal| panic!("{expression} states no calendar: {refusal}"))
            .next_after(anchor)
            .map(DateTime::<Utc>::from)
    }

    /// One row of the dialect table: a label for the case, the expression, and what
    /// the day it names has to be.
    type DayRow = (&'static str, &'static str, fn(DateTime<Utc>) -> bool);

    /// RULE: every statement of the service's own dialect names the day of the month
    /// the schedule-expression reference documents for it, and the rest of the
    /// expression restricts that day's occurrences as it does in any other expression.
    ///
    /// The rows differ along which statement the expression carries and which field
    /// carries it, and each is asserted on the calendar fields of the instant rather
    /// than on one recorded value.
    #[test]
    fn each_statement_of_the_dialect_names_the_day_it_documents() {
        // 2024-02-29T12:00:00Z, a Thursday in a leap year.
        let anchor = instant(1_709_208_000);
        // (case, the expression, what the day it names has to be)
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
                "the first Sunday of the month",
                "0 0 ? * SUN#1 *",
                |at| at.weekday() == Weekday::Sun && at.day() <= 7,
            ),
            (
                "the third Friday of the month",
                "0 10 ? * 6#3 *",
                |at| at.weekday() == Weekday::Fri && (15..=21).contains(&at.day()),
            ),
            (
                "the last Friday of the month",
                "0 10 ? * 6L *",
                |at| at.weekday() == Weekday::Fri && at.day() + 7 > last_day_of_month(at),
            ),
            (
                "a step over the hours with no start value",
                "0 /8 ? * SAT *",
                |at| at.weekday() == Weekday::Sat && at.hour() % 8 == 0 && at.minute() == 0,
            ),
        ];

        for (case, expression, names) in rows {
            let at = next(expression, anchor)
                .unwrap_or_else(|| panic!("case {case:?}: {expression} named no occurrence"));
            assert!(
                at > DateTime::<Utc>::from(anchor),
                "case {case:?}: expected an occurrence past the anchor, got {at}"
            );
            assert!(
                names(at),
                "case {case:?}: expected the day {expression} names, got {at}"
            );
        }
    }

    /// RULE: a statement of the dialect names a day in every month, so the occurrences
    /// it names run on without end — the next one is never more than a month and a
    /// week past the one before it, whatever the lengths of the months between.
    ///
    /// The rows differ along the statement, and each is stepped over a whole year so
    /// the months of different lengths (and a leap February) are all crossed.
    #[test]
    fn the_dialect_names_an_occurrence_in_every_month() {
        // The widest gap two consecutive occurrences of one statement can leave: the
        // nth weekday of a long month can fall on its first day and the next month's
        // on its seventh.
        const WIDEST_GAP_IN_DAYS: i64 = 31 + 7;
        for expression in ["0 17 L * ? *", "0 8 LW * ? *", "0 8 1W * ? *", "0 0 ? * SUN#1 *"] {
            // 2023-12-31T00:00:00Z, so the year stepped over is the leap year 2024.
            let mut cursor = instant(1_703_980_800);
            for step in 0..13 {
                let at = next(expression, cursor).unwrap_or_else(|| {
                    panic!("case {expression:?}: no occurrence {step} months in")
                });
                let moved = at
                    .signed_duration_since(DateTime::<Utc>::from(cursor))
                    .num_days();
                assert!(
                    moved <= WIDEST_GAP_IN_DAYS,
                    "case {expression:?}: expected the next occurrence within \
                     {WIDEST_GAP_IN_DAYS} days, got {at} ({moved} days on)"
                );
                cursor = at.into();
            }
        }
    }

    /// RULE: a field no grammar reads in the place it stands is refused, whether or not
    /// a statement of the dialect stands beside it.
    #[test]
    fn a_field_no_grammar_reads_is_refused() {
        for (case, expression) in [
            ("an hour past the end of the day", "0 24 1 * ? *"),
            ("an hour past the end of the day beside a statement", "0 24 L * ? *"),
            ("a month that is not one of the twelve", "0 8 1 13 ? *"),
            ("a day of the month no month has", "0 8 32W * ? *"),
            ("an nth weekday no month holds", "0 8 ? * 6#9 *"),
            ("an nth weekday over a list of weekdays", "0 8 ? * 1,2#3 *"),
            ("an nth weekday over a range of weekdays", "0 8 ? * MON-FRI#2 *"),
            ("the last of a range of weekdays", "0 8 ? * MON-FRIL *"),
            ("a last weekday following no weekday", "0 8 ? * L *"),
        ] {
            assert!(
                calendar(expression).is_err(),
                "case {case:?}: expected {expression} to be refused"
            );
        }
    }
}

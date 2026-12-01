// SPDX-License-Identifier: CC0-1.0

//! The CALENDAR readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of: the instant a query runs at, the arithmetic that moves a date/time value
//! along the calendar, and the fields one such value is made of.
//!
//! Athena's SQL is Trino's, whose date and time functions chapter carries `now()` (and the
//! `current_timestamp`, `current_date` and `localtimestamp` the same chapter gives it beside),
//! `date_add`, `date_diff`, `date_trunc`, `at_timezone`, `with_timezone`, `to_unixtime`,
//! `last_day_of_month` and the field readings `year`, `quarter`, `month`, `week`, `day`,
//! `day_of_month`, `day_of_week`, `day_of_year`, `hour`, `minute`, `second`, `millisecond` and
//! `year_of_week`. The engine under [`super`] (SQLite) carries none of those names — its own
//! date readings are `date()`, `time()`, `datetime()` and `strftime()` — so a statement AWS
//! answers, the plainest arithmetic on today's date, was refused as naming a function that does
//! not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the collection readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_collections`]): a statement that writes the
//! call is planned and run by the engine like any other call, and nothing rewrites or matches
//! on the submitted text. The three the engine's own grammar takes as KEYWORDS rather than as
//! calls (`current_timestamp`, `current_date`, `localtimestamp`) are the one exception: those
//! are named where the grammar has a production for them, by the rewriting in
//! [`super::trino_syntax`], and answered by the readings here.
//!
//! The INSTANT a query runs at is "the start of the query" ([`RunClock`]): one instant for the
//! whole run, read once before the statement executes, so two readings of it inside one
//! statement answer the same value — which is what makes `now() = current_timestamp` true. The
//! clock is the process clock; nothing here reaches outside this engine.
//!
//! Every value a reading here is handed is read as the date/time value its calendar text names
//! ([`super::temporal_values`]), and what it answers is a value of the type Trino's own
//! signature gives that reading: a field is a 64-bit integer, an arithmetic answer is a value
//! of the argument's own type, and a zone conversion is a zoned instant.

use ::std::sync::atomic::{AtomicI64, Ordering};
use ::std::sync::Arc;
use ::std::time::{SystemTime, UNIX_EPOCH};

use ::chrono::{Datelike, Months, NaiveDateTime, NaiveTime, TimeDelta, Timelike};
use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};

use super::temporal_values::{self, Kind, Moment, Zone, DEFAULT_FRACTIONAL_DIGITS};

/// `now()`: "the current timestamp with time zone", under the name Athena's own SQL calls it.
pub(super) const NOW: &str = "now";

/// The reading `current_date` names: the calendar day the query runs on.
///
/// It carries the prefix every name this crate puts in a statement of its own carries (see
/// `super::table_functions`), because the engine's grammar takes `current_date` as a keyword
/// and not as a call — so the call the rewriting writes has to be a name of its own.
pub(super) const CURRENT_DATE: &str = "__athena_current_date";

/// The reading `localtimestamp` names: the instant the query runs at, without a zone; see
/// [`CURRENT_DATE`].
pub(super) const LOCALTIMESTAMP: &str = "__athena_localtimestamp";

/// `at_timezone(timestamp, zone)`: "the timestamp with time zone value in zone", which is what
/// the `AT TIME ZONE` form of Athena's grammar names.
pub(super) const AT_TIMEZONE: &str = "at_timezone";

/// What Athena's message for an argument a calendar reading cannot take opens with: the class
/// of a value that is no date/time value, or of a unit that names no field of the calendar.
const INVALID_ARGUMENT: &str = "INVALID_FUNCTION_ARGUMENT";

/// How many months a QUARTER spans, and how many a YEAR spans: the two units the calendar
/// counts in months.
const MONTHS_IN_QUARTER: i64 = 3;
/// See [`MONTHS_IN_QUARTER`].
const MONTHS_IN_YEAR: i64 = 12;

/// How many quarters a year holds, which is what counts a difference in quarters.
const QUARTERS_IN_YEAR: i64 = 4;

/// The instant the RUN in flight started at, shared between the engine connection and the
/// readings registered on it.
///
/// Trino's own chapter words `now()` as the timestamp "at the start of the query", so the
/// instant is read once per run rather than once per call: [`Self::start`] is what the run
/// records it with, and every reading of it inside that statement answers the same value.
#[derive(Debug, Clone, Default)]
pub(super) struct RunClock {
    /// The recorded instant, as a count of nanoseconds since the epoch.
    instant: Arc<AtomicI64>,
}

impl RunClock {
    /// Record the instant a run starts at, which is the one its readings of the current time
    /// answer.
    pub(super) fn start(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_nanos()).ok())
            .unwrap_or_default();
        self.instant.store(now, Ordering::SeqCst);
    }

    /// The instant this run started at, as a count of nanoseconds since the epoch.
    fn instant(&self) -> i64 {
        self.instant.load(Ordering::SeqCst)
    }
}

/// Register every calendar reading of this module on `connection`, so a statement that calls
/// one is planned and run by the engine like any other call.
pub(super) fn register_trino_calendar(
    connection: &::rusqlite::Connection,
    clock: &RunClock,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // The three readings of the CURRENT instant, each answering a value of the type Trino's own
    // chapter gives it: `now()` a zoned instant, `current_date` a calendar day and
    // `localtimestamp` an instant carrying no zone.
    for (named, kind) in [
        (NOW, Kind::ZonedTimestamp),
        (CURRENT_DATE, Kind::Date),
        (LOCALTIMESTAMP, Kind::Timestamp),
    ] {
        let clock = clock.clone();
        connection.create_scalar_function(named, 0, flags, move |_| {
            let zone = match kind {
                Kind::ZonedTimestamp => Zone::read(Zone::UTC_NAME),
                _ => None,
            };
            Ok(Value::Text(
                temporal_values::moment_of(
                    clock.instant(),
                    zone,
                    kind,
                    DEFAULT_FRACTIONAL_DIGITS,
                )
                .rendered(None),
            ))
        })?;
    }
    // `date_add(unit, value, timestamp)`: "adds an interval value of type unit to timestamp",
    // which answers a value of the timestamp's own type.
    connection.create_scalar_function("date_add", 3, flags, added)?;
    // `date_diff(unit, timestamp1, timestamp2)`: "timestamp2 - timestamp1 expressed in terms of
    // unit", which is a whole count.
    connection.create_scalar_function("date_diff", 3, flags, difference)?;
    // `date_trunc(unit, x)`: "x truncated to unit", again a value of x's own type.
    connection.create_scalar_function("date_trunc", 2, flags, truncated)?;
    // `at_timezone(timestamp, zone)` and `with_timezone(timestamp, zone)`: the same instant
    // written as the calendar fields `zone` writes it with.
    for named in [AT_TIMEZONE, "with_timezone"] {
        connection.create_scalar_function(named, 2, flags, in_zone)?;
    }
    // `to_unixtime(timestamp)`: "timestamp as a UNIX timestamp", which is a count of seconds and
    // the fraction of one the value carries.
    connection.create_scalar_function("to_unixtime", 1, flags, |context| {
        let Some(moment) = moment(context, 0)? else {
            return Ok(Value::Null);
        };
        let nanos = moment.instant().ok_or_else(|| not_a_moment("to_unixtime"))?;
        #[allow(clippy::cast_precision_loss)]
        Ok(Value::Real(nanos as f64 / 1e9))
    })?;
    // `last_day_of_month(x)`: "the last day of the month", which is a calendar day.
    connection.create_scalar_function("last_day_of_month", 1, flags, |context| {
        let Some(moment) = moment(context, 0)? else {
            return Ok(Value::Null);
        };
        let first = truncated_to(moment.at, Unit::Month)
            .checked_add_months(Months::new(1))
            .ok_or_else(|| not_a_moment("last_day_of_month"))?;
        let last = first
            .checked_sub_signed(TimeDelta::days(1))
            .ok_or_else(|| not_a_moment("last_day_of_month"))?;
        Ok(Value::Text(
            moment.with_fields(last).with_kind(Kind::Date).rendered(None),
        ))
    })?;
    // The FIELD readings, each the field of the calendar its own name states.
    for (named, field) in EVERY_FIELD {
        connection.create_scalar_function(named, 1, flags, move |context| {
            let Some(moment) = moment(context, 0)? else {
                return Ok(Value::Null);
            };
            Ok(Value::Integer(field.of(moment.at)))
        })?;
    }
    Ok(())
}

/// Every field reading, under each name Trino's own chapter gives it.
///
/// Source: that chapter's own list — `day_of_month` is "the day of the month" (the `day` alias
/// beside it), `day_of_week` "the day of the week" (`dow`), `day_of_year` "the day of the year"
/// (`doy`), `week` "the ISO week of the year" (`week_of_year`), and `year_of_week` "the year of
/// the ISO week" (`yow`).
const EVERY_FIELD: [(&str, Field); 17] = [
    ("year", Field::Year),
    ("quarter", Field::Quarter),
    ("month", Field::Month),
    ("week", Field::Week),
    ("week_of_year", Field::Week),
    ("year_of_week", Field::YearOfWeek),
    ("yow", Field::YearOfWeek),
    ("day", Field::Day),
    ("day_of_month", Field::Day),
    ("day_of_week", Field::DayOfWeek),
    ("dow", Field::DayOfWeek),
    ("day_of_year", Field::DayOfYear),
    ("doy", Field::DayOfYear),
    ("hour", Field::Hour),
    ("minute", Field::Minute),
    ("second", Field::Second),
    ("millisecond", Field::Millisecond),
];

/// ONE field of the calendar a date/time value is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// The year.
    Year,
    /// The quarter of the year, counted from one.
    Quarter,
    /// The month of the year, counted from one.
    Month,
    /// The ISO week of the year.
    Week,
    /// The year the ISO week belongs to, which at a year's turn is not always the calendar
    /// year.
    YearOfWeek,
    /// The day of the month.
    Day,
    /// The day of the week, Monday first.
    DayOfWeek,
    /// The day of the year.
    DayOfYear,
    /// The hour of the day.
    Hour,
    /// The minute of the hour.
    Minute,
    /// The second of the minute.
    Second,
    /// The millisecond of the second.
    Millisecond,
}

impl Field {
    /// This field of the calendar fields `at`.
    fn of(self, at: NaiveDateTime) -> i64 {
        match self {
            Self::Year => i64::from(at.year()),
            Self::Quarter => i64::from((at.month() - 1) / 3 + 1),
            Self::Month => i64::from(at.month()),
            Self::Week => i64::from(at.iso_week().week()),
            Self::YearOfWeek => i64::from(at.iso_week().year()),
            Self::Day => i64::from(at.day()),
            // "1 = Monday, …, 7 = Sunday", which is the ISO count of the weekday.
            Self::DayOfWeek => i64::from(at.weekday().number_from_monday()),
            Self::DayOfYear => i64::from(at.ordinal()),
            Self::Hour => i64::from(at.hour()),
            Self::Minute => i64::from(at.minute()),
            Self::Second => i64::from(at.second()),
            Self::Millisecond => i64::from(at.nanosecond() / 1_000_000),
        }
    }
}

/// ONE unit the calendar arithmetic counts in.
///
/// Source: Trino's own list of the units `date_add`, `date_diff` and `date_trunc` take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// A thousandth of a second.
    Millisecond,
    /// A second.
    Second,
    /// A minute.
    Minute,
    /// An hour.
    Hour,
    /// A calendar day.
    Day,
    /// A week, which the calendar starts on a Monday.
    Week,
    /// A calendar month.
    Month,
    /// A quarter of a year.
    Quarter,
    /// A calendar year.
    Year,
}

impl Unit {
    /// The unit `named` names, read without regard to case, and `None` for a name that names
    /// no unit of the calendar.
    fn by_name(named: &str) -> Option<Self> {
        match named.trim().to_ascii_lowercase().as_str() {
            "millisecond" => Some(Self::Millisecond),
            "second" => Some(Self::Second),
            "minute" => Some(Self::Minute),
            "hour" => Some(Self::Hour),
            "day" => Some(Self::Day),
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            "quarter" => Some(Self::Quarter),
            "year" => Some(Self::Year),
            _ => None,
        }
    }

    /// How long one of this unit lasts, for the units that last the same however the calendar
    /// stands — and `None` for the ones that do not (a month, a quarter and a year, whose
    /// length depends on which one it is).
    fn span(self) -> Option<TimeDelta> {
        match self {
            Self::Millisecond => Some(TimeDelta::milliseconds(1)),
            Self::Second => Some(TimeDelta::seconds(1)),
            Self::Minute => Some(TimeDelta::minutes(1)),
            Self::Hour => Some(TimeDelta::hours(1)),
            Self::Day => Some(TimeDelta::days(1)),
            Self::Week => Some(TimeDelta::weeks(1)),
            Self::Month | Self::Quarter | Self::Year => None,
        }
    }

    /// How many MONTHS one of this unit spans, for the units the calendar counts in months.
    fn months(self) -> Option<i64> {
        match self {
            Self::Month => Some(1),
            Self::Quarter => Some(MONTHS_IN_QUARTER),
            Self::Year => Some(MONTHS_IN_YEAR),
            _ => None,
        }
    }
}

/// `date_add(unit, value, timestamp)`: the value moved `value` units along the calendar,
/// answered as a value of its own type.
///
/// A month, a quarter and a year are moved by MONTHS, which is what keeps the day of the month
/// where it was — and, where the month the value lands in is too short for that day, brings it
/// back to that month's last day, as adding a month to the last day of January does.
fn added(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(unit) = unit(context, 0)? else {
        return Ok(Value::Null);
    };
    let count = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Integer(count) => count,
        #[allow(clippy::cast_possible_truncation)]
        ValueRef::Real(count) => count as i64,
        _ => return Err(refused("date_add moves a value by a whole count of units")),
    };
    let Some(moment) = moment(context, 2)? else {
        return Ok(Value::Null);
    };
    let moved = moved_by(moment.at, unit, count).ok_or_else(|| not_a_moment("date_add"))?;
    Ok(Value::Text(moment.with_fields(moved).rendered(None)))
}

/// The calendar fields `at` moved `count` units along.
fn moved_by(at: NaiveDateTime, unit: Unit, count: i64) -> Option<NaiveDateTime> {
    if let Some(span) = unit.span() {
        return at.checked_add_signed(span.checked_mul(i32::try_from(count).ok()?)?);
    }
    let months = unit.months()?.checked_mul(count)?;
    let moved = u32::try_from(months.abs()).ok()?;
    if months < 0 {
        return at.checked_sub_months(Months::new(moved));
    }
    at.checked_add_months(Months::new(moved))
}

/// `date_diff(unit, timestamp1, timestamp2)`: how many whole units the second value stands
/// after the first.
///
/// The units of a FIXED length are counted off the instants the two values name, truncated
/// toward zero; the ones the calendar counts in months or years are counted off the calendar
/// FIELDS, because the length of one of those depends on which one it is.
fn difference(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(unit) = unit(context, 0)? else {
        return Ok(Value::Null);
    };
    let (Some(from), Some(to)) = (moment(context, 1)?, moment(context, 2)?) else {
        return Ok(Value::Null);
    };
    if let Some(span) = unit.span() {
        let (from, to) = (
            from.instant().ok_or_else(|| not_a_moment("date_diff"))?,
            to.instant().ok_or_else(|| not_a_moment("date_diff"))?,
        );
        let nanos = span.num_nanoseconds().unwrap_or(1).max(1);
        return Ok(Value::Integer(to.saturating_sub(from) / nanos));
    }
    let months = |at: NaiveDateTime| i64::from(at.year()) * MONTHS_IN_YEAR + i64::from(at.month());
    let quarters =
        |at: NaiveDateTime| i64::from(at.year()) * QUARTERS_IN_YEAR + i64::from((at.month() - 1) / 3);
    Ok(Value::Integer(match unit {
        Unit::Month => months(to.at) - months(from.at),
        Unit::Quarter => quarters(to.at) - quarters(from.at),
        _ => i64::from(to.at.year()) - i64::from(from.at.year()),
    }))
}

/// `date_trunc(unit, x)`: the value with every field below `unit` brought back to the start of
/// that unit, answered as a value of its own type.
fn truncated(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(unit) = unit(context, 0)? else {
        return Ok(Value::Null);
    };
    let Some(moment) = moment(context, 1)? else {
        return Ok(Value::Null);
    };
    let at = truncated_to(moment.at, unit);
    Ok(Value::Text(moment.with_fields(at).rendered(None)))
}

/// The calendar fields `at` with every field below `unit` brought back to the start of it.
fn truncated_to(at: NaiveDateTime, unit: Unit) -> NaiveDateTime {
    let day = at.date();
    let time = at.time();
    let whole = |hour, minute, second, nanos| {
        NaiveTime::from_hms_nano_opt(hour, minute, second, nanos).unwrap_or(NaiveTime::MIN)
    };
    match unit {
        Unit::Millisecond => day.and_time(whole(
            time.hour(),
            time.minute(),
            time.second(),
            time.nanosecond() / 1_000_000 * 1_000_000,
        )),
        Unit::Second => day.and_time(whole(time.hour(), time.minute(), time.second(), 0)),
        Unit::Minute => day.and_time(whole(time.hour(), time.minute(), 0, 0)),
        Unit::Hour => day.and_time(whole(time.hour(), 0, 0, 0)),
        Unit::Day => day.and_time(NaiveTime::MIN),
        // The calendar's week starts on a Monday, so a value is brought back to the Monday of
        // the week it stands in.
        Unit::Week => {
            let back = i64::from(day.weekday().num_days_from_monday());
            day.checked_sub_signed(TimeDelta::days(back))
                .unwrap_or(day)
                .and_time(NaiveTime::MIN)
        }
        Unit::Month => day
            .with_day(1)
            .unwrap_or(day)
            .and_time(NaiveTime::MIN),
        Unit::Quarter => {
            let first = (day.month() - 1) / 3 * 3 + 1;
            day.with_day(1)
                .and_then(|day| day.with_month(first))
                .unwrap_or(day)
                .and_time(NaiveTime::MIN)
        }
        Unit::Year => day
            .with_day(1)
            .and_then(|day| day.with_month(1))
            .unwrap_or(day)
            .and_time(NaiveTime::MIN),
    }
}

/// `at_timezone(timestamp, zone)`: the SAME instant, written as the calendar fields `zone`
/// writes it with — which is what the `AT TIME ZONE` form of Athena's grammar names.
///
/// A value carrying no zone of its own stands in UTC, the zone every unzoned date/time value in
/// this engine stands in, so the conversion reads it there and re-states it in the zone named.
fn in_zone(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(moment) = moment(context, 0)? else {
        return Ok(Value::Null);
    };
    let named = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return Err(refused("a time zone is named by its name or its offset")),
    };
    let zone = Zone::read(&named).ok_or_else(|| {
        refused(format!("{INVALID_ARGUMENT}: Time zone not found: {named}"))
    })?;
    let moved = moment
        .at_zone(zone)
        .ok_or_else(|| not_a_moment(AT_TIMEZONE))?;
    Ok(Value::Text(moved.rendered(None)))
}

/// The UNIT one argument names, or `None` for a NULL argument — a calendar reading over NULL
/// answers NULL, as every reading here does.
fn unit(context: &Context<'_>, index: usize) -> ::rusqlite::Result<Option<Unit>> {
    let named = match context.get_raw(index) {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return Err(refused("a calendar unit is named by its name")),
    };
    Unit::by_name(&named).map(Some).ok_or_else(|| {
        refused(format!("{INVALID_ARGUMENT}: '{named}' is not a valid date unit"))
    })
}

/// The date/time VALUE one argument carries, read off the calendar text it is carried as — or
/// `None` for a NULL argument.
///
/// A value that is no date/time value at all is refused rather than read as some other instant:
/// a calendar reading over a text that names none has no answer.
fn moment(context: &Context<'_>, index: usize) -> ::rusqlite::Result<Option<Moment>> {
    let text = match context.get_raw(index) {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
    };
    temporal_values::read_any(&text).map(Some).ok_or_else(|| {
        refused(format!(
            "{INVALID_ARGUMENT}: '{text}' is not a valid date or timestamp"
        ))
    })
}

/// The refusal a value the calendar cannot place carries: an instant outside the calendar this
/// engine computes on.
fn not_a_moment(named: &str) -> ::rusqlite::Error {
    refused(format!(
        "{INVALID_ARGUMENT}: {named} answered no instant on the calendar"
    ))
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: impl Into<String>) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine with the calendar readings registered on it, and the clock of a run already
    /// started.
    fn engine() -> ::rusqlite::Connection {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        let clock = RunClock::default();
        clock.start();
        register_trino_calendar(&connection, &clock).expect("the readings must register");
        connection
    }

    /// What the engine answers for one expression, as the text it carries.
    fn answered(connection: &::rusqlite::Connection, expression: &str) -> Option<String> {
        connection
            .query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                row.get(0)
            })
            .unwrap_or_else(|error| panic!("case {expression:?}: the engine refused: {error}"))
    }

    /// RULE: calendar arithmetic moves a date/time value along the calendar and answers a value
    /// of its own type, and a field reading answers the field of the calendar its name states.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement calling the
    /// reading computes. The rows differ along the unit counted in, the direction moved, the
    /// type of the value moved, and the field read.
    #[test]
    fn the_calendar_readings_answer_over_the_value_they_are_handed() {
        let connection = engine();

        // (the expression, the text the engine answers for it)
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("date_add('day', 3, '2024-01-29')", Some("2024-02-01")),
            ("date_add('day', -3, '2024-02-01')", Some("2024-01-29")),
            // Adding a month to the last day of a month lands on the last day of the next.
            ("date_add('month', 1, '2024-01-31')", Some("2024-02-29")),
            ("date_add('year', 1, '2024-02-29')", Some("2025-02-28")),
            ("date_add('quarter', 1, '2024-01-15')", Some("2024-04-15")),
            (
                "date_add('hour', 5, '2024-01-01 20:00:00')",
                Some("2024-01-02 01:00:00"),
            ),
            (
                "date_add('millisecond', 1500, '2024-01-01 00:00:00.000')",
                Some("2024-01-01 00:00:01.500"),
            ),
            ("date_diff('day', '2024-01-01', '2024-01-04')", Some("3")),
            ("date_diff('day', '2024-01-04', '2024-01-01')", Some("-3")),
            ("date_diff('month', '2024-01-31', '2024-03-01')", Some("2")),
            ("date_diff('year', '2024-01-01', '2026-01-01')", Some("2")),
            ("date_diff('quarter', '2024-01-01', '2024-07-01')", Some("2")),
            (
                "date_diff('second', '2024-01-01 00:00:00', '2024-01-01 00:01:30')",
                Some("90"),
            ),
            ("date_trunc('month', '2024-03-05')", Some("2024-03-01")),
            ("date_trunc('year', '2024-03-05')", Some("2024-01-01")),
            ("date_trunc('quarter', '2024-05-05')", Some("2024-04-01")),
            // The week the calendar truncates to starts on a Monday; 2024-03-05 is a Tuesday.
            ("date_trunc('week', '2024-03-05')", Some("2024-03-04")),
            (
                "date_trunc('hour', '2024-03-05 06:07:08')",
                Some("2024-03-05 06:00:00"),
            ),
            ("day(date_trunc('month', '2024-03-05'))", Some("1")),
            ("year('2024-03-05')", Some("2024")),
            ("quarter('2024-05-05')", Some("2")),
            ("month('2024-03-05')", Some("3")),
            ("day_of_month('2024-03-05')", Some("5")),
            // 2024-03-05 is a Tuesday, the second day of the ISO week.
            ("day_of_week('2024-03-05')", Some("2")),
            ("day_of_year('2024-03-05')", Some("65")),
            ("week('2024-03-05')", Some("10")),
            ("hour('2024-03-05 06:07:08')", Some("6")),
            ("minute('2024-03-05 06:07:08')", Some("7")),
            ("second('2024-03-05 06:07:08')", Some("8")),
            ("millisecond('2024-03-05 06:07:08.123')", Some("123")),
            ("last_day_of_month('2024-02-05')", Some("2024-02-29")),
            ("to_unixtime('1970-01-02 00:00:00')", Some("86400.0")),
            (
                "at_timezone('2012-10-31 01:00:00.000 UTC', 'America/Los_Angeles')",
                Some("2012-10-30 18:00:00.000 America/Los_Angeles"),
            ),
            (
                "at_timezone('2012-10-31 01:00:00', 'America/Los_Angeles')",
                Some("2012-10-30 18:00:00 America/Los_Angeles"),
            ),
            ("date_add('day', 1, NULL)", None),
            ("year(NULL)", None),
        ];

        for (expression, expected) in &cases {
            let got = answered(&connection, expression);
            assert_eq!(
                got.as_deref(),
                *expected,
                "case {expression:?}: expected {expected:?}, got {got:?}"
            );
        }
    }

    /// RULE: the current instant is ONE instant for the whole run, so two readings of it in one
    /// statement answer the same value — and it is a zoned instant to the millisecond.
    #[test]
    fn the_current_instant_is_one_instant_for_the_whole_run() {
        let connection = engine();

        let same = answered(&connection, &format!("{NOW}() = {NOW}()"));
        assert_eq!(
            same.as_deref(),
            Some("1"),
            "case two readings in one statement: expected the same instant, got {same:?}"
        );

        let instant = answered(&connection, &format!("{NOW}()")).unwrap_or_default();
        let zoned = Kind::ZonedTimestamp.read(&instant);
        assert!(
            zoned.is_some(),
            "case the current instant: expected a zoned instant, got {instant:?}"
        );
        assert_eq!(
            zoned.map(|moment| moment.rendered(None)).as_deref(),
            Some(instant.as_str()),
            "case the current instant: it must read back as the value it renders, got {instant:?}"
        );

        let today = answered(&connection, &format!("{CURRENT_DATE}()")).unwrap_or_default();
        assert!(
            Kind::Date.read(&today).is_some(),
            "case the current day: expected a calendar day, got {today:?}"
        );
        let local = answered(&connection, &format!("{LOCALTIMESTAMP}()")).unwrap_or_default();
        assert!(
            Kind::Timestamp.read(&local).is_some(),
            "case the current instant without a zone: expected an unzoned instant, got {local:?}"
        );
    }

    /// RULE: a unit that names no field of the calendar, and a value that is no date/time value,
    /// are refused in the words of their class rather than answered over some other instant.
    #[test]
    fn a_unit_or_a_value_the_calendar_cannot_take_is_refused() {
        let connection = engine();

        for expression in [
            "date_add('fortnight', 1, '2024-01-01')",
            "date_trunc('fortnight', '2024-01-01')",
            "year('yesterday')",
            "date_diff('day', 'yesterday', '2024-01-01')",
            "at_timezone('2024-01-01 00:00:00', 'Mars/Olympus')",
        ] {
            let got: Result<Option<String>, _> =
                connection.query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                });
            assert!(
                got.is_err(),
                "case {expression:?}: the call must be refused, got {got:?}"
            );
        }
    }
}

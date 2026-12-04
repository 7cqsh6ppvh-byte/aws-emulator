// SPDX-License-Identifier: CC0-1.0

//! `EXTRACT(<field> FROM <source>)` on the PostgreSQL wire: one field of a timestamp or of an
//! interval, as a number.
//!
//! PostgreSQL defines the form in "Date/Time Functions and Operators": "the `extract` function
//! retrieves subfields such as year or hour from date/time values … `field` is an identifier
//! … `source` must be a value expression of type `timestamp`, `date`, `time`, or `interval`",
//! and it answers "a value of type `numeric`". It is the form an application reads an elapsed
//! time out of a timestamp difference with (`EXTRACT(EPOCH FROM (now() - <instant>))`), so an
//! endpoint that refused it could not serve ordinary application SQL.
//!
//! The embedded engine has neither the grammar nor the fields, so the form is rewritten into a
//! call of [`EXTRACT_FUNCTION`] ([`rewritten`]) and the field is read off the value the engine
//! computes for the source — a timestamp with the offset its text carries, or an interval in
//! the text form this server writes one in ([`super::interval`]).
//!
//! What each field is, is PostgreSQL's own table of them: the fields of the calendar for a
//! timestamp, and the fields of the span for an interval, with the `epoch` of an interval
//! counted at the fixed conversions the type documents ("the number of seconds in the
//! interval", a month being 30 days). A field the table does not carry is no field of the
//! type, which is what the refusal says.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use sqlparser::ast::Expr;

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::interval::{instant_fields, span_fields};
use super::{call, failed, text_literal};

/// The function one extracted field is computed by: `pg_extract('<field>', <source>)`.
pub const EXTRACT_FUNCTION: &str = "pg_extract";

/// Whether `function` is it.
#[must_use]
pub fn is_extract_function(function: &str) -> bool {
    function.eq_ignore_ascii_case(EXTRACT_FUNCTION)
}

/// The type the wire reports for a column it produced: "the `extract` function … returns values
/// of type `numeric`".
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    is_extract_function(function).then_some("numeric")
}

/// `EXTRACT(<field> FROM <source>)` as the call this server computes it by, or `None` for every
/// other expression.
///
/// The field is carried as the word the statement wrote it as, and the SOURCE as the
/// expression the client wrote: what it evaluates to is the engine's to compute, so a column,
/// a parameter, a function call and a nested arithmetic expression all reach the function as
/// their own value.
#[must_use]
pub fn rewritten(expr: &Expr) -> Option<Expr> {
    let Expr::Extract { field, expr, .. } = expr else {
        return None;
    };
    call(
        EXTRACT_FUNCTION,
        &[text_literal(&field.to_string()), expr.to_string()],
    )
}

/// Register it on `conn`.
pub fn register_extract_function(conn: &Connection) -> Result<(), EngineError> {
    conn.create_scalar_function(
        EXTRACT_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |context| {
            let field = match context.get_raw(0) {
                ValueRef::Null => return Ok(None),
                other => text_of(other),
            };
            let source = match context.get_raw(1) {
                ValueRef::Null => return Ok(None),
                other => text_of(other),
            };
            extracted(&field, &source).map(Some)
        },
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// The field `field` of the value `source` names, which is a timestamp where its text is one
/// and an interval where it is one of those.
fn extracted(field: &str, source: &str) -> rusqlite::Result<f64> {
    let named = field.trim().trim_matches('\'').to_ascii_lowercase();
    if let Some((at, offset)) = instant_fields(source) {
        return of_timestamp(&named, at, &offset);
    }
    if let Some(span) = span_fields(source) {
        return of_interval(&named, span);
    }
    Err(failed(format!(
        "invalid input syntax for type timestamp with time zone: \"{source}\""
    )))
}

/// Seconds in a minute, an hour and a day, and the microseconds in each — the conversions both
/// readings below count in.
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const MICROS_PER_SECOND: f64 = 1_000_000.0;

/// Months in a year, and the days a FRACTION of a month is taken as: "the conversion uses 30
/// days per month", which is what an interval's `epoch` counts a month as.
const MONTHS_PER_YEAR: i64 = 12;
const DAYS_PER_MONTH: i64 = 30;

/// One field of the TIMESTAMP whose calendar value is `at` and whose text carried the UTC
/// offset `offset`.
///
/// The calendar fields are the LOCAL ones — the wall clock the value is written at, which for a
/// value this server rendered is the session's own zone — and `epoch` is "the number of seconds
/// since 1970-01-01 00:00:00 UTC", so it is the one field the offset is applied to.
fn of_timestamp(
    field: &str,
    at: ::chrono::NaiveDateTime,
    offset: &str,
) -> rusqlite::Result<f64> {
    use ::chrono::{Datelike, Timelike};
    let micros = f64::from(at.and_utc().timestamp_subsec_micros());
    let fraction = micros / MICROS_PER_SECOND;
    let year = i64::from(at.year());
    Ok(match field {
        "epoch" => {
            let offset = i64::from(::service_common::sql_dialect_time::zone_offset_seconds(
                offset, 0.0,
            ));
            (at.and_utc().timestamp() - offset) as f64 + fraction
        }
        "millennium" => (year.div_euclid(1_000) + i64::from(year.rem_euclid(1_000) != 0)) as f64,
        "century" => (year.div_euclid(100) + i64::from(year.rem_euclid(100) != 0)) as f64,
        "decade" => year.div_euclid(10) as f64,
        "year" => year as f64,
        "isoyear" => f64::from(at.iso_week().year()),
        "quarter" => f64::from((at.month() - 1) / 3 + 1),
        "month" => f64::from(at.month()),
        "week" => f64::from(at.iso_week().week()),
        "day" => f64::from(at.day()),
        "doy" => f64::from(at.ordinal()),
        // "the day of the week as Sunday (0) to Saturday (6)" for `dow`, and "Monday (1) to
        // Sunday (7)" for `isodow`.
        "dow" => f64::from(at.weekday().num_days_from_sunday()),
        "isodow" => f64::from(at.weekday().number_from_monday()),
        "hour" => f64::from(at.hour()),
        "minute" => f64::from(at.minute()),
        "second" => f64::from(at.second()) + fraction,
        "milliseconds" | "millisecond" => (f64::from(at.second()) + fraction) * 1_000.0,
        "microseconds" | "microsecond" => (f64::from(at.second()) + fraction) * MICROS_PER_SECOND,
        // The zone itself, which PostgreSQL reports as the offset from UTC in seconds and in
        // its hours and minutes.
        "timezone" => f64::from(::service_common::sql_dialect_time::zone_offset_seconds(
            offset, 0.0,
        )),
        "timezone_hour" => f64::from(
            ::service_common::sql_dialect_time::zone_offset_seconds(offset, 0.0)
                / SECONDS_PER_HOUR as i32,
        ),
        "timezone_minute" => f64::from(
            (::service_common::sql_dialect_time::zone_offset_seconds(offset, 0.0)
                % SECONDS_PER_HOUR as i32)
                / SECONDS_PER_MINUTE as i32,
        ),
        other => {
            return Err(failed(format!(
                "unit \"{other}\" not recognized for type timestamp with time zone"
            )))
        }
    })
}

/// One field of the INTERVAL whose three fields are `(months, days, micros)`.
///
/// Each field answers the part of the span that field holds, as PostgreSQL does for an interval
/// — the years and months out of the month count, the days out of the day count, the time out
/// of the microseconds — and `epoch` is the whole span in seconds, counted at the fixed
/// conversions the type documents.
fn of_interval(field: &str, (months, days, micros): (i64, i64, i64)) -> rusqlite::Result<f64> {
    let seconds = micros as f64 / MICROS_PER_SECOND;
    let whole_seconds = micros.div_euclid(1_000_000);
    let fraction = (micros - whole_seconds * 1_000_000) as f64 / MICROS_PER_SECOND;
    Ok(match field {
        // Counted in the width the three fields cannot overflow: each of them is held inside a
        // 32-bit or 64-bit count, so their product in the next width up is exact whatever the
        // span carries.
        "epoch" => {
            let calendar = i128::from(months) * i128::from(DAYS_PER_MONTH * SECONDS_PER_DAY)
                + i128::from(days) * i128::from(SECONDS_PER_DAY);
            calendar as f64 + seconds
        }
        "millennium" => (months / (MONTHS_PER_YEAR * 1_000)) as f64,
        "century" => (months / (MONTHS_PER_YEAR * 100)) as f64,
        "decade" => (months / (MONTHS_PER_YEAR * 10)) as f64,
        "year" => (months / MONTHS_PER_YEAR) as f64,
        "quarter" => (months % MONTHS_PER_YEAR / 3 + 1) as f64,
        "month" => (months % MONTHS_PER_YEAR) as f64,
        "day" => days as f64,
        "hour" => (whole_seconds / SECONDS_PER_HOUR) as f64,
        "minute" => (whole_seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE) as f64,
        "second" => (whole_seconds % SECONDS_PER_MINUTE) as f64 + fraction,
        "milliseconds" | "millisecond" => {
            ((whole_seconds % SECONDS_PER_MINUTE) as f64 + fraction) * 1_000.0
        }
        "microseconds" | "microsecond" => {
            ((whole_seconds % SECONDS_PER_MINUTE) as f64 + fraction) * MICROS_PER_SECOND
        }
        other => {
            return Err(failed(format!(
                "unit \"{other}\" not recognized for type interval"
            )))
        }
    })
}

/// One value as the text it carries, as the interval functions beside this read one.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).trim().to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the field table: the case, the field named, the source value, and the number
    /// the field carries.
    type FieldRow<'a> = (&'a str, &'a str, &'a str, Option<f64>);

    /// RULE: the field named is read off the value the source carries — the calendar fields of
    /// a timestamp, the fields of the span of an interval — and a word that is no field of the
    /// type is refused.
    ///
    /// The rows span what the rule generalises over: which field it is (the published list, in
    /// both directions of the calendar), which kind of value the source is (a timestamp with an
    /// offset, one without, a date, an interval of months, one of days and time), and a field
    /// the type has not got. Source: PostgreSQL's "Date/Time Functions and Operators" field
    /// table, read for `epoch`, `year`, `month`, `day`, `hour`, `minute`, `second`, `dow`,
    /// `doy`, `quarter`, `week` and `isodow`.
    #[test]
    fn each_field_is_read_off_the_value_the_source_carries() {
        let rows: &[FieldRow<'_>] = &[
            (
                "the epoch of an instant at UTC",
                "epoch",
                "2024-06-01 19:00:00+00",
                Some(1_717_268_400.0),
            ),
            (
                "the epoch of the same instant written at another offset",
                "epoch",
                "2024-06-01 12:00:00-07",
                Some(1_717_268_400.0),
            ),
            ("the year of an instant", "year", "2024-06-01 19:00:00+00", Some(2024.0)),
            ("the month of an instant", "month", "2024-06-01 19:00:00+00", Some(6.0)),
            ("the day of an instant", "day", "2024-06-01 19:00:00+00", Some(1.0)),
            ("the hour of an instant", "hour", "2024-06-01 19:00:00+00", Some(19.0)),
            ("the minute of an instant", "minute", "2024-06-01 19:30:00+00", Some(30.0)),
            (
                "the second of an instant, fraction included",
                "second",
                "2024-06-01 19:30:02.5+00",
                Some(2.5),
            ),
            ("the quarter of an instant", "quarter", "2024-06-01 19:00:00+00", Some(2.0)),
            // 2024-06-01 was a Saturday.
            ("the day of the week", "dow", "2024-06-01 19:00:00+00", Some(6.0)),
            ("the ISO day of the week", "isodow", "2024-06-01 19:00:00+00", Some(6.0)),
            ("the day of the year", "doy", "2024-06-01 19:00:00+00", Some(153.0)),
            ("the ISO week", "week", "2024-06-01 19:00:00+00", Some(22.0)),
            ("the century of an instant", "century", "2024-06-01 19:00:00+00", Some(21.0)),
            ("a date alone, read as its midnight", "hour", "2024-06-01", Some(0.0)),
            // An interval's own fields: a month count, and a span of days and time.
            ("the epoch of a month", "epoch", "1 mon", Some(2_592_000.0)),
            ("the year of a span of months", "year", "14 mons", Some(1.0)),
            ("the months left over", "month", "14 mons", Some(2.0)),
            ("the epoch of a time span", "epoch", "00:05:00", Some(300.0)),
            ("the minutes of a time span", "minute", "01:05:30", Some(5.0)),
            ("the seconds of a time span", "second", "01:05:30", Some(30.0)),
            ("the days of a span", "day", "3 days 04:00:00", Some(3.0)),
            ("the hours of that span", "hour", "3 days 04:00:00", Some(4.0)),
            ("the epoch of that span", "epoch", "3 days 04:00:00", Some(273_600.0)),
            ("a negative span's epoch", "epoch", "-00:00:30", Some(-30.0)),
            // A field neither type has.
            ("a field the type has not got", "fortnight", "00:05:00", None),
            ("a field of a timestamp the type has not got", "fortnight", "2024-06-01", None),
        ];
        for (case, field, source, expected) in rows {
            let found = extracted(field, source).ok();
            assert_eq!(
                found, *expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    /// RULE: a source that is neither a timestamp nor an interval is no value to read a field
    /// off at all, which is the refusal PostgreSQL answers one with.
    #[test]
    fn a_source_that_is_no_date_time_value_is_refused() {
        for source in ["not a timestamp", "", "???"] {
            let found = extracted("epoch", source);
            assert!(
                found.is_err(),
                "case {source:?}: expected a refusal, got {found:?}"
            );
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The MySQL BUILT-IN FUNCTIONS the embedded engine does not define, registered on the
//! engine's own connections so a statement that calls one is planned and run like any other.
//!
//! A MySQL client writes ordinary application SQL with the functions its own manual publishes,
//! and the two families spell the same work differently: MySQL's control-flow function is
//! `IF(<condition>, <then>, <else>)` ("Flow Control Functions") where the SQL standard's is
//! `CASE`, and MySQL formats a date with `DATE_FORMAT(<date>, <format>)` and its own specifiers
//! ("Date and Time Functions") where PostgreSQL has `to_char`. Neither is a function the
//! embedded engine has, so each is computed here, over the values the engine hands the call —
//! nothing is read out of the statement's text.
//!
//! A function the embedded engine happens to have under the SAME NAME but with OTHER semantics
//! belongs here too, and is registered over it: `TIMEDIFF(<expr1>, <expr2>)` is MySQL's
//! difference of two temporal values "expressed as a time value", which the manual renders as a
//! `TIME` (`46:58:57.999999`), while the embedded engine's own two-argument `timediff()` answers
//! a signed calendar interval (`+0000-00-00 05:00:00.000`). What a client of this endpoint reads
//! is the MySQL function, because the engine a session runs on is a MySQL server.
//!
//! A function belongs to a DIALECT: `DATE_FORMAT` is the MySQL family's and no PostgreSQL
//! server defines it, so a PostgreSQL session that calls it is answered as the undefined
//! function it is ([`super::dialect::dialect_refusal`], which reads
//! [`is_mysql_only_function`]) rather than being served by an engine that happens to have both
//! families' functions registered.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::rusqlite::Connection;

use super::sql_engine::{EngineError, EngineErrorKind};

/// MySQL's control-flow function: `IF(<condition>, <then>, <else>)`.
const IF_FUNCTION: &str = "if";

/// MySQL's date formatter: `DATE_FORMAT(<date>, <format>)`.
const DATE_FORMAT_FUNCTION: &str = "date_format";

/// MySQL's difference of two temporal values: `TIMEDIFF(<expr1>, <expr2>)`.
const TIMEDIFF_FUNCTION: &str = "timediff";

/// The functions this module registers, each with how many arguments it takes.
const FUNCTIONS: [(&str, i32); 3] = [
    (IF_FUNCTION, 3),
    (DATE_FORMAT_FUNCTION, 2),
    (TIMEDIFF_FUNCTION, 2),
];

/// The ones only the MySQL family defines, which is what a session on the other wire has not
/// got.
///
/// `IF` is absent: it is a KEYWORD of both families' grammars (`DROP TABLE IF EXISTS`, and
/// PostgreSQL's procedural `IF … THEN`), so the word followed by a parenthesis is not by
/// itself a call of the MySQL function, and a session is never refused for writing it.
const MYSQL_ONLY_FUNCTIONS: [&str; 2] = [DATE_FORMAT_FUNCTION, TIMEDIFF_FUNCTION];

/// Whether `function` is one of the functions registered here, which is what admits it on the
/// engine's connection ([`super::sql_engine`]'s authorizer).
#[must_use]
pub fn is_engine_function(function: &str) -> bool {
    FUNCTIONS
        .iter()
        .any(|(known, _)| known.eq_ignore_ascii_case(function))
}

/// Whether `function` is one only the MySQL family defines; see [`MYSQL_ONLY_FUNCTIONS`].
#[must_use]
pub fn is_mysql_only_function(function: &str) -> bool {
    MYSQL_ONLY_FUNCTIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(function))
}

/// The TYPE the value of one of these functions has, which is the type the wire reports for a
/// column produced by calling it ([`super::sql_engine`]'s column reading) — what lets a client
/// decode the value with its own decoder for that type.
///
/// `TIMEDIFF` "returns expr1 − expr2 expressed as a time value", so a column of it is a `TIME`.
/// `None` for a name that is not one of these functions and for one whose value takes the type
/// of the operand it chose, which is what `IF` answers with.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    function
        .eq_ignore_ascii_case(TIMEDIFF_FUNCTION)
        .then_some("time")
}

/// How many bytes of FORMAT one call may carry.
///
/// The emulator's own bound on the work one call does: a format is written in a few dozen
/// characters, and this is far above that and far below where rendering one would cost
/// anything.
const MAX_FORMAT_BYTES: usize = 1_024;

/// Register the functions above on `conn`.
pub fn register_mysql_functions(conn: &Connection) -> Result<(), EngineError> {
    // `IF(expr1, expr2, expr3)` — "if expr1 is TRUE … IF() returns expr2. Otherwise, it
    // returns expr3", where the condition is false when it is zero, the empty string or NULL.
    conn.create_scalar_function(
        IF_FUNCTION,
        3,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let taken = if truth_of(context.get_raw(0)) { 1 } else { 2 };
            Ok(owned(context.get_raw(taken)))
        },
    )
    .map_err(unavailable)?;

    // `DATE_FORMAT(date, format)` — "formats the date value according to the format string";
    // a value that is no date at all is NULL, which is what MySQL answers for one.
    conn.create_scalar_function(
        DATE_FORMAT_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| Ok(formatted_date(context)),
    )
    .map_err(unavailable)?;

    // `TIMEDIFF(expr1, expr2)` — "returns expr1 − expr2 expressed as a time value". Registered
    // over the embedded engine's own two-argument function of that name, whose value is a
    // calendar interval rather than a MySQL `TIME` (see this module's notes).
    conn.create_scalar_function(
        TIMEDIFF_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| Ok(time_difference(context)),
    )
    .map_err(unavailable)?;
    Ok(())
}

/// The value of the argument at `at`, owned, so the call can hand back the operand it chose.
fn owned(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::Integer(number),
        ValueRef::Real(number) => Value::Real(number),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

/// Whether a value is TRUE as MySQL reads a condition: a number other than zero, or text whose
/// own leading number is other than zero. NULL is not true.
fn truth_of(value: ValueRef<'_>) -> bool {
    match value {
        ValueRef::Null => false,
        ValueRef::Integer(number) => number != 0,
        ValueRef::Real(number) => number != 0.0,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            let digits: String = text
                .trim_start()
                .chars()
                .take_while(|character| {
                    character.is_ascii_digit() || matches!(character, '+' | '-' | '.')
                })
                .collect();
            digits.parse::<f64>().is_ok_and(|number| number != 0.0)
        }
    }
}

/// `DATE_FORMAT(<date>, <format>)`: the date rendered under the format's own specifiers, or
/// NULL where either argument is NULL and where the value is no date.
fn formatted_date(context: &Context<'_>) -> Option<String> {
    let value = match context.get_raw(0) {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Null => return None,
    };
    let format = match context.get_raw(1) {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return None,
    };
    if format.len() > MAX_FORMAT_BYTES {
        return None;
    }
    let at = read_date_and_time(&value)?;
    Some(rendered(&at, &format))
}

/// A TEMPORAL value one argument of [`time_difference`] names: MySQL converts the two
/// arguments of `TIMEDIFF` "to TIME or DATETIME expressions", and "these must be of the same
/// type" — so which of the two a value became is carried beside it, and a call mixing them
/// answers NULL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Temporal {
    /// A date and time, as microseconds from the calendar's own epoch.
    DateTime(i64),
    /// A time of day or a duration, as microseconds; negative where the value is written so.
    Time(i64),
}

/// How many bytes of one temporal ARGUMENT a call reads; the same kind of bound as
/// [`MAX_FORMAT_BYTES`], far above any date, time or duration a client writes.
const MAX_TEMPORAL_BYTES: usize = 128;

/// The widest fractional-seconds precision a MySQL temporal value carries: "the fractional
/// part … up to microseconds (6 digits) precision".
const MAX_FRACTIONAL_DIGITS: usize = 6;

/// The seconds of the largest `TIME` MySQL holds — `838:59:59`, the end of the range "TIME
/// values may range from '-838:59:59' to '838:59:59'" — which is what a difference beyond the
/// range is reported as, since "the result returned by TIMEDIFF() is limited to the range
/// allowed for TIME values".
const MAX_TIME_SECONDS: i64 = 838 * 3_600 + 59 * 60 + 59;

/// `TIMEDIFF(<expr1>, <expr2>)`: the first value less the second, "expressed as a time value",
/// or NULL where either argument is NULL, where either names no temporal value at all, or
/// where the two are not of the same type.
///
/// The precision of the answer is the wider of the two arguments' own, which is what MySQL
/// renders a difference of two values carrying fractional seconds with
/// (`TIMEDIFF('2008-12-31 23:59:59.000001', '2008-12-30 01:01:01.000002')` is
/// `46:58:57.999999`).
fn time_difference(context: &Context<'_>) -> Option<String> {
    let (left, left_digits) = temporal_argument(context.get_raw(0))?;
    let (right, right_digits) = temporal_argument(context.get_raw(1))?;
    let difference = match (left, right) {
        (Temporal::DateTime(left), Temporal::DateTime(right))
        | (Temporal::Time(left), Temporal::Time(right)) => left.checked_sub(right)?,
        // "These must be of the same type": a date and time against a time of day is a
        // difference MySQL does not take.
        _ => return None,
    };
    Some(rendered_time(difference, left_digits.max(right_digits)))
}

/// The temporal value one argument names, with the fractional-seconds digits it was written
/// with; `None` for NULL and for a value that names no date, time or duration.
///
/// A NUMBER is read as the text of that number, which is how a client writes a temporal value
/// in a statement. The COMPACT numeric forms of a date and time MySQL also converts
/// (`20240506140000`, `20240506`) are NOT read as dates here: a run of digits is read as the
/// `TIME` its own `HHMMSS` form denotes, because the two readings are told apart only by how
/// many digits the run has and reading six of them as a date would take `121212` — a `TIME`
/// MySQL's own documentation writes — for the year 1212.
fn temporal_argument(value: ValueRef<'_>) -> Option<(Temporal, usize)> {
    let written = match value {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Null => return None,
    };
    let written = written.trim();
    if written.len() > MAX_TEMPORAL_BYTES {
        return None;
    }
    let digits = fractional_digits(written);
    // A DATE or DATETIME first — a date on its own is midnight of that day, which is how
    // MySQL converts one — and a time of day or duration otherwise.
    if let Some(at) = read_date_and_time(written) {
        return Some((
            Temporal::DateTime(at.and_utc().timestamp_micros()),
            digits,
        ));
    }
    read_time_of_day(written).map(|micros| (Temporal::Time(micros), digits))
}

/// How many FRACTIONAL-SECONDS digits `written` carries, capped at the precision MySQL holds
/// ([`MAX_FRACTIONAL_DIGITS`]); zero for a value written with no fractional part.
///
/// Read off the SECONDS field — what follows the last `:` of the value, which is the only field
/// a fractional part belongs to — so a `.` anywhere else in the text is no precision of the
/// value's.
fn fractional_digits(written: &str) -> usize {
    written
        .rsplit_once(':')
        .map_or(written, |(_, seconds)| seconds)
        .split_once('.')
        .map(|(_, fraction)| {
            fraction
                .chars()
                .take_while(char::is_ascii_digit)
                .count()
                .min(MAX_FRACTIONAL_DIGITS)
        })
        .unwrap_or_default()
}

/// The MICROSECONDS the time of day or duration `written` names, or `None` for text that names
/// none.
///
/// The forms MySQL reads a `TIME` in: `[-]HH:MM:SS[.fraction]`, `[-]HH:MM`, and the same value
/// written without colons, which is read from the right as `[[HH]MM]SS` ("a 'HHMMSS' format
/// … is understood"). The hours field takes more than two digits, because a `TIME` "may be
/// used … to represent elapsed time" of up to 838 hours.
///
/// Not the same reading as the PostgreSQL INTERVAL literal's time field
/// ([`super::pg_expressions::interval`]'s own `time_of_day`), and deliberately not shared with
/// it: that grammar is the other engine's — it requires the minutes field, has no `HHMMSS`
/// form, admits no value outside a day as a field of its own, and counts in floating-point
/// seconds — while a MySQL `TIME` is an exact signed count of microseconds whose fields this
/// engine refuses outside their own range. One reader for both would have to drop a rule of
/// one of the two dialects.
fn read_time_of_day(written: &str) -> Option<i64> {
    let (negative, rest) = match written.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, written.strip_prefix('+').unwrap_or(written)),
    };
    let rest = rest.trim();
    let (fields, fraction) = rest.split_once('.').unwrap_or((rest, ""));
    if fields.is_empty() || !fraction.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    let written_fields: Vec<&str> = fields.split(':').collect();
    if written_fields
        .iter()
        .any(|field| field.is_empty() || !field.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let read = |field: &str| field.parse::<i64>().ok();
    let (hours, minutes, seconds) = match written_fields.as_slice() {
        [hours, minutes, seconds] => (read(hours)?, read(minutes)?, read(seconds)?),
        [hours, minutes] => (read(hours)?, read(minutes)?, 0),
        // No colon at all: the digits are read from the right, two at a time.
        [digits] => {
            let split = |from: usize, to: usize| -> i64 {
                let length = digits.len();
                let begin = length.saturating_sub(to);
                let end = length.saturating_sub(from);
                digits
                    .get(begin..end)
                    .and_then(|field| field.parse::<i64>().ok())
                    .unwrap_or_default()
            };
            (split(4, digits.len()), split(2, 4), split(0, 2))
        }
        _ => return None,
    };
    // A field past what it counts is no time at all, which is what MySQL answers NULL for.
    if minutes > 59 || seconds > 59 {
        return None;
    }
    let whole = hours
        .checked_mul(3_600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?;
    let micros = whole
        .checked_mul(1_000_000)?
        .checked_add(fractional_micros(fraction))?;
    Some(if negative { -micros } else { micros })
}

/// The MICROSECONDS the fractional-seconds digits `fraction` name: the digits read as a
/// fraction of a second, so `5` is half a second and `000001` one microsecond.
fn fractional_micros(fraction: &str) -> i64 {
    let mut digits: String = fraction
        .chars()
        .take(MAX_FRACTIONAL_DIGITS)
        .collect();
    while digits.len() < MAX_FRACTIONAL_DIGITS {
        digits.push('0');
    }
    digits.parse().unwrap_or_default()
}

/// `micros` rendered as MySQL renders a `TIME`: the sign, the hours in at least two digits,
/// the minutes and the seconds, and `digits` fractional-seconds digits after them where the
/// arguments carried any.
///
/// A magnitude past the range a `TIME` holds is reported at the end of that range
/// ([`MAX_TIME_SECONDS`]), which is what MySQL answers for a difference beyond it.
fn rendered_time(micros: i64, digits: usize) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let magnitude = micros
        .unsigned_abs()
        .min(MAX_TIME_SECONDS.unsigned_abs().saturating_mul(1_000_000));
    let seconds = magnitude / 1_000_000;
    let fraction = magnitude % 1_000_000;
    let mut rendered = format!(
        "{sign}{:02}:{:02}:{:02}",
        seconds / 3_600,
        (seconds / 60) % 60,
        seconds % 60
    );
    if digits > 0 {
        let written = format!("{fraction:06}");
        rendered.push('.');
        rendered.push_str(written.get(..digits.min(MAX_FRACTIONAL_DIGITS)).unwrap_or(&written));
    }
    rendered
}

/// The calendar value `written` names, or `None` where it is no date at all.
///
/// The forms a MySQL client writes a date and time in: the date on its own, which is midnight
/// of that day, and the date with a time of day after it.
fn read_date_and_time(written: &str) -> Option<::chrono::NaiveDateTime> {
    /// The forms read, in the order they are tried.
    const FORMS: [&str; 5] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
    ];

    let written = written.trim();
    for form in FORMS {
        if let Ok(at) = ::chrono::NaiveDateTime::parse_from_str(written, form) {
            return Some(at);
        }
    }
    ::chrono::NaiveDate::parse_from_str(written, "%Y-%m-%d")
        .ok()
        .map(|day| day.and_time(::chrono::NaiveTime::MIN))
}

/// `at` rendered under `format`, one specifier at a time.
///
/// Source: the Reference Manual's `DATE_FORMAT()` specifier table. What each specifier NAMES
/// is the calendar crate's ([`::chrono`]) wherever the two spell the same thing — the month and
/// weekday names, which it already renders — so only the specifiers that are MySQL's own are
/// written out here. A specifier the manual does not publish is rendered as the character
/// itself, which is what MySQL does with one.
fn rendered(at: &::chrono::NaiveDateTime, format: &str) -> String {
    use ::chrono::{Datelike, Timelike};

    let hour12 = match at.hour() % 12 {
        0 => 12,
        other => other,
    };
    let mut out = String::new();
    let mut characters = format.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let Some(specifier) = characters.next() else {
            // A trailing `%` is the character itself.
            out.push('%');
            break;
        };
        match specifier {
            'Y' => out.push_str(&format!("{:04}", at.year())),
            'y' => out.push_str(&format!("{:02}", at.year().rem_euclid(100))),
            'm' => out.push_str(&format!("{:02}", at.month())),
            'c' => out.push_str(&at.month().to_string()),
            'd' => out.push_str(&format!("{:02}", at.day())),
            'e' => out.push_str(&at.day().to_string()),
            'j' => out.push_str(&format!("{:03}", at.ordinal())),
            'H' => out.push_str(&format!("{:02}", at.hour())),
            'k' => out.push_str(&at.hour().to_string()),
            'h' | 'I' => out.push_str(&format!("{hour12:02}")),
            'l' => out.push_str(&hour12.to_string()),
            'i' => out.push_str(&format!("{:02}", at.minute())),
            'S' | 's' => out.push_str(&format!("{:02}", at.second())),
            'f' => out.push_str(&format!("{:06}", at.nanosecond() / 1_000)),
            'p' => out.push_str(if at.hour() < 12 { "AM" } else { "PM" }),
            // The month and weekday NAMES, which both families spell the same way and the
            // calendar crate already renders.
            'M' => out.push_str(&at.format("%B").to_string()),
            'b' => out.push_str(&at.format("%b").to_string()),
            'W' => out.push_str(&at.format("%A").to_string()),
            'a' => out.push_str(&at.format("%a").to_string()),
            'w' => out.push_str(&at.weekday().num_days_from_sunday().to_string()),
            // `%T` is `%H:%i:%s` and `%r` is `%h:%i:%s %p`, as the manual defines them.
            'T' => out.push_str(&rendered(at, "%H:%i:%S")),
            'r' => out.push_str(&rendered(at, "%h:%i:%S %p")),
            '%' => out.push('%'),
            other => out.push(other),
        }
    }
    out
}

/// What a connection the engine will not register a function on is reported as; the same
/// refusal every other registration here answers with.
fn unavailable(error: ::rusqlite::Error) -> EngineError {
    EngineError::new(EngineErrorKind::Internal, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a date is rendered under the format's own specifiers, each one as the Reference
    /// Manual's `DATE_FORMAT()` table publishes it.
    ///
    /// The rows span what the rule generalises over: which specifiers the format names, a
    /// value with a time of day and one without, a morning and an afternoon instant, and text
    /// that is not a specifier at all.
    #[test]
    fn a_date_is_rendered_under_each_specifier_the_manual_publishes() {
        let rows: &[(&str, &str, &str, &str)] = &[
            ("the year and the month", "2024-05-06", "%Y/%m", "2024/05"),
            ("the two-digit year", "2024-05-06", "%y", "24"),
            ("the numeric month and day", "2024-05-06", "%c-%e", "5-6"),
            ("the month's name", "2024-05-06", "%M %b", "May May"),
            ("the weekday's name", "2024-05-06", "%W %a", "Monday Mon"),
            ("the day of the year", "2024-05-06", "%j", "127"),
            (
                "a time of day, 24-hour and 12-hour",
                "2024-05-06 14:03:09",
                "%H:%i:%S %h %p",
                "14:03:09 02 PM",
            ),
            ("the compound time specifiers", "2024-05-06 14:03:09", "%T|%r", "14:03:09|02:03:09 PM"),
            (
                "a morning instant",
                "2024-05-06 00:30:00",
                "%h:%i %p",
                "12:30 AM",
            ),
            ("a date with no time of day", "2024-05-06", "%H:%i:%S", "00:00:00"),
            ("fractional seconds", "2024-05-06 01:02:03.456", "%f", "456000"),
            ("a literal percent", "2024-05-06", "100%%", "100%"),
            ("text that is no specifier", "2024-05-06", "year %Y!", "year 2024!"),
            ("an unpublished specifier", "2024-05-06", "%Q", "Q"),
        ];
        for (case, value, format, expected) in rows {
            let at = read_date_and_time(value)
                .unwrap_or_else(|| panic!("case {case:?}: {value:?} must read as a date"));
            let actual = rendered(&at, format);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a value that is no date at all is read as none, so the call answers NULL rather
    /// than something rendered from text that names no instant.
    #[test]
    fn a_value_that_is_no_date_reads_as_none() {
        for (case, value) in [
            ("plain text", "not a date"),
            ("an empty value", ""),
            ("a date with no day", "2024-05"),
            ("a month past the calendar", "2024-13-01"),
        ] {
            let read = read_date_and_time(value);
            assert!(
                read.is_none(),
                "case {case:?}: expected no date, got {read:?}"
            );
        }
    }

    /// RULE: `IF` takes its second operand when the condition is true and its third otherwise,
    /// where a condition is false when it is zero, text whose number is zero, or NULL.
    #[test]
    fn a_condition_is_true_exactly_when_it_is_a_non_zero_value() {
        for (case, value, expected) in [
            ("a non-zero integer", ValueRef::Integer(1), true),
            ("zero", ValueRef::Integer(0), false),
            ("a non-zero real", ValueRef::Real(0.5), true),
            ("NULL", ValueRef::Null, false),
            ("text naming a non-zero number", ValueRef::Text(b"3"), true),
            ("text naming zero", ValueRef::Text(b"0"), false),
            ("text naming no number", ValueRef::Text(b"yes"), false),
        ] {
            let actual = truth_of(value);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// RULE: `TIMEDIFF` answers the first argument less the second "expressed as a time
    /// value" — a MySQL `TIME`, rendered `[-]HH:MM:SS[.fraction]` at the wider of the two
    /// arguments' own precision — and NULL where the two are not of one type.
    ///
    /// The rows span what the rule generalises over: which type the arguments converted to
    /// (date and time, date alone, time of day), the sign of the difference, the precision it
    /// carries, a magnitude past the range a `TIME` holds, and the values that answer NULL.
    /// The two rows naming fractional seconds are the Reference Manual's own `TIMEDIFF()`
    /// examples, with its date delimiter written as the hyphen it also admits.
    #[test]
    fn a_time_difference_is_the_two_values_apart_as_a_time() {
        // (case, expr1, expr2, the value the call answers with)
        let rows: &[(&str, ValueRef<'_>, ValueRef<'_>, Option<&str>)] = &[
            (
                "two instants a whole number of hours apart",
                ValueRef::Text(b"2024-05-06 14:00:00"),
                ValueRef::Text(b"2024-05-06 09:00:00"),
                Some("05:00:00"),
            ),
            (
                "the same pair the other way round, which is negative",
                ValueRef::Text(b"2024-05-06 09:00:00"),
                ValueRef::Text(b"2024-05-06 14:00:00"),
                Some("-05:00:00"),
            ),
            (
                "an offset that is not a whole number of hours",
                ValueRef::Text(b"2024-05-06 14:45:00"),
                ValueRef::Text(b"2024-05-06 09:00:00"),
                Some("05:45:00"),
            ),
            (
                "the manual's example carrying microseconds",
                ValueRef::Text(b"2008-12-31 23:59:59.000001"),
                ValueRef::Text(b"2008-12-30 01:01:01.000002"),
                Some("46:58:57.999999"),
            ),
            (
                "the manual's example of a one-microsecond difference",
                ValueRef::Text(b"2000-01-01 00:00:00"),
                ValueRef::Text(b"2000-01-01 00:00:00.000001"),
                Some("-00:00:00.000001"),
            ),
            (
                "two dates, which are midnight of each day",
                ValueRef::Text(b"2024-05-07"),
                ValueRef::Text(b"2024-05-06"),
                Some("24:00:00"),
            ),
            (
                "two times of day",
                ValueRef::Text(b"23:59:59"),
                ValueRef::Text(b"01:00:00"),
                Some("22:59:59"),
            ),
            (
                "two times of day, the later one second",
                ValueRef::Text(b"10:00:00"),
                ValueRef::Text(b"12:00:00"),
                Some("-02:00:00"),
            ),
            (
                "a difference past the range a TIME holds",
                ValueRef::Text(b"3000-01-01 00:00:00"),
                ValueRef::Text(b"2000-01-01 00:00:00"),
                Some("838:59:59"),
            ),
            (
                // The compact run of digits is a TIME's own `HHMMSS` form; see
                // [`temporal_argument`] for why a run of digits is not read as a date.
                "numbers, which are the compact form of a time",
                ValueRef::Integer(121_212),
                ValueRef::Integer(0),
                Some("12:12:12"),
            ),
            (
                "a time of day against a date and time, which are not of one type",
                ValueRef::Text(b"2024-05-06 14:00:00"),
                ValueRef::Text(b"09:00:00"),
                None,
            ),
            (
                "a NULL argument",
                ValueRef::Null,
                ValueRef::Text(b"09:00:00"),
                None,
            ),
            (
                "a value naming no temporal value at all",
                ValueRef::Text(b"not a time"),
                ValueRef::Text(b"09:00:00"),
                None,
            ),
        ];
        let conn = Connection::open_in_memory().expect("the engine starts");
        register_mysql_functions(&conn).expect("the functions are registered");
        for (case, left, right, expected) in rows {
            let actual: Option<String> = conn
                .query_row(
                    "SELECT TIMEDIFF(?1, ?2)",
                    ::rusqlite::params![owned(*left), owned(*right)],
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("case {case:?}: the call must run, got {error}"));
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a value no `TIME` form admits — malformed, truncated, empty, or longer than one a
    /// client writes — names no temporal value, so the call answers NULL rather than reading
    /// something out of text that is not one.
    #[test]
    fn a_value_no_time_form_admits_answers_null() {
        let conn = Connection::open_in_memory().expect("the engine starts");
        register_mysql_functions(&conn).expect("the functions are registered");
        let oversized = format!("{}:00:00", "1".repeat(MAX_TEMPORAL_BYTES));
        let rows: &[(&str, &str)] = &[
            ("a field past what it counts", "10:70:00"),
            ("a truncated time", "12:"),
            ("a truncated date and time", "2024-05-"),
            ("an empty value", ""),
            ("separators with no digits at all", "::"),
            ("a fractional part that is not digits", "01:00:00.xy"),
            ("more fields than a time has", "1:2:3:4"),
            ("a value longer than any a client writes", oversized.as_str()),
        ];
        for (case, value) in rows {
            let actual: Option<String> = conn
                .query_row(
                    "SELECT TIMEDIFF(?1, ?2)",
                    ::rusqlite::params![*value, "01:00:00"],
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("case {case:?}: the call must run, got {error}"));
            assert!(
                actual.is_none(),
                "case {case:?}: expected NULL, got {actual:?}"
            );
        }
    }

    /// RULE: the engine PLANS and RUNS a call of each function registered here, so a client's
    /// own statement that calls one is answered by the engine rather than refused.
    #[test]
    fn the_engine_runs_a_call_of_each_function_it_was_given() {
        let conn = Connection::open_in_memory().expect("the engine starts");
        register_mysql_functions(&conn).expect("the functions are registered");
        // (case, statement, the value it answers with)
        let rows: &[(&str, &str, &str)] = &[
            (
                "the control-flow function, taking its second operand",
                "SELECT IF(2 > 1, 'yes', 'no')",
                "yes",
            ),
            (
                "the same, taking its third",
                "SELECT IF(1 > 2, 'yes', 'no')",
                "no",
            ),
            (
                "the date formatter",
                "SELECT DATE_FORMAT('2024-05-06', '%Y/%m')",
                "2024/05",
            ),
            // The integer-division operator, as the pass beside this one writes it
            // ([`super::super::mysql_forms`]): the engine's division, truncated toward zero.
            (
                "the integer-division operator",
                "SELECT CAST((7) / (2) AS INTEGER)",
                "3",
            ),
            (
                "it over a real operand",
                "SELECT CAST((7.5) / (2) AS INTEGER)",
                "3",
            ),
            (
                "it over a negative operand",
                "SELECT CAST((-7) / (2) AS INTEGER)",
                "-3",
            ),
        ];
        for (case, sql, expected) in rows {
            let answered = conn
                .query_row(sql, [], |row| row.get::<_, ::rusqlite::types::Value>(0))
                .unwrap_or_else(|error| panic!("case {case:?}: {sql:?} must run, got {error}"));
            let answered = match answered {
                ::rusqlite::types::Value::Text(text) => text,
                ::rusqlite::types::Value::Integer(number) => number.to_string(),
                ::rusqlite::types::Value::Real(number) => number.to_string(),
                other => panic!("case {case:?}: unexpected value {other:?}"),
            };
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}

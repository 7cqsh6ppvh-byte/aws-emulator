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

/// The functions this module registers, each with how many arguments it takes.
const FUNCTIONS: [(&str, i32); 2] = [(IF_FUNCTION, 3), (DATE_FORMAT_FUNCTION, 2)];

/// The ones only the MySQL family defines, which is what a session on the other wire has not
/// got.
///
/// `IF` is absent: it is a KEYWORD of both families' grammars (`DROP TABLE IF EXISTS`, and
/// PostgreSQL's procedural `IF … THEN`), so the word followed by a parenthesis is not by
/// itself a call of the MySQL function, and a session is never refused for writing it.
const MYSQL_ONLY_FUNCTIONS: [&str; 1] = [DATE_FORMAT_FUNCTION];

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

// SPDX-License-Identifier: CC0-1.0

//! DATE arithmetic on the PostgreSQL wire: `<date> + <integer>` and `<date> - <integer>`, the
//! date shifted by that many DAYS.
//!
//! PostgreSQL resolves those operators by the TYPES of their operands: "`date` `+` `integer` →
//! `date`" ("Date/Time Functions and Operators"), so `'2024-01-01'::date + 31` is the date
//! 2024-02-01 and not the number 2024 plus 31. The embedded engine has no date type and
//! resolves the same operator as arithmetic over whatever its operands coerce to, which is why
//! the form is rewritten here into a call that shifts a date on the calendar
//! ([`SHIFT_FUNCTION`]).
//!
//! Only an operand whose type the STATEMENT STATES is read as a date — a cast to `date` and a
//! typed literal (`DATE '2024-01-01'`) — exactly as the interval arithmetic beside this reads
//! the instant it shifts ([`super::interval`]): nothing here reads the database's own column
//! declarations, so an expression whose type the statement does not state is left for the
//! engine to answer as the expression it is.
//!
//! The calendar is [`::chrono`]'s, as every other date this server computes is.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::ValueRef;
use ::rusqlite::Connection;
use ::sqlparser::ast::{BinaryOperator, DataType, Expr};

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::call;

/// The function a date shifted by a number of days is computed by:
/// `pg_date_shift(<date>, <days>, <sign>)`, where the sign is `1` for the `+` of the two and
/// `-1` for the `-`.
pub const SHIFT_FUNCTION: &str = "pg_date_shift";

/// The function the DAYS BETWEEN TWO DATES are computed by:
/// `pg_date_difference(<date>, <date>)`, which is what the `-` of two dates is — "`date` `-`
/// `date` → `integer`", the number of days from the second to the first.
pub const DIFFERENCE_FUNCTION: &str = "pg_date_difference";

/// Whether `function` is one of them.
#[must_use]
pub fn is_date_function(function: &str) -> bool {
    [SHIFT_FUNCTION, DIFFERENCE_FUNCTION]
        .iter()
        .any(|known| known.eq_ignore_ascii_case(function))
}

/// The PostgreSQL type the wire reports for a column one of them produced: shifting a date by
/// days answers a `date`, which is what makes that operator's result a date rather than a
/// number, and the days BETWEEN two dates are an `integer`.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    if function.eq_ignore_ascii_case(SHIFT_FUNCTION) {
        return Some("date");
    }
    function
        .eq_ignore_ascii_case(DIFFERENCE_FUNCTION)
        .then_some("integer")
}

/// The form `expr` is rewritten into, or `None` where it is not one of this module's forms.
///
/// `<date> + <integer>` and `<integer> + <date>` — PostgreSQL defines the operator both ways
/// round — `<date> - <integer>`, and `<date> - <date>`, which is the number of DAYS between
/// them. `<integer> - <date>` is no operator of PostgreSQL's at all, so it is left exactly as
/// the client wrote it.
#[must_use]
pub(super) fn rewritten(expr: &Expr) -> Option<Expr> {
    let (left, op, right) = match expr {
        Expr::BinaryOp { left, op, right } => (left.as_ref(), op, right.as_ref()),
        _ => return None,
    };
    match op {
        BinaryOperator::Plus => {
            if is_date_valued(left) && is_whole_number(right) {
                return shift(left, right, 1);
            }
            if is_date_valued(right) && is_whole_number(left) {
                return shift(right, left, 1);
            }
            None
        }
        BinaryOperator::Minus if is_date_valued(left) && is_whole_number(right) => {
            shift(left, right, -1)
        }
        // A date taken from a date is the DAYS between them, which is what that operator
        // answers rather than a span of its own.
        BinaryOperator::Minus if is_date_valued(left) && is_date_valued(right) => call(
            DIFFERENCE_FUNCTION,
            &[written_date(left), written_date(right)],
        ),
        _ => None,
    }
}

/// `date` shifted by `days` in the direction `sign`, as the call the engine computes it with.
fn shift(date: &Expr, days: &Expr, sign: i8) -> Option<Expr> {
    call(
        SHIFT_FUNCTION,
        &[written_date(date), days.to_string(), sign.to_string()],
    )
}

/// The date operand as the CALL carries it: its own text.
///
/// A TYPED LITERAL (`DATE '2024-01-01'`) is a form of PostgreSQL's grammar and not of the
/// engine's, so what goes into the call is the value it names rather than the literal as the
/// client wrote it; every other operand is carried exactly as it was written, and the dialect
/// pass renders the casts in it as the engine's own ([`super::super::dialect`]).
fn written_date(expr: &Expr) -> String {
    match expr {
        Expr::Nested(inner) => written_date(inner),
        Expr::TypedString(typed) => typed.value.to_string(),
        other => other.to_string(),
    }
}

/// Whether `expr` is an expression whose value is a DATE, read where the STATEMENT states it:
/// a cast to `date`, a typed literal of that type, and a call of the shift above — whose value
/// is the date it answered.
fn is_date_valued(expr: &Expr) -> bool {
    match expr {
        Expr::Nested(inner) => is_date_valued(inner),
        Expr::Cast { data_type, .. } => matches!(data_type, DataType::Date),
        Expr::TypedString(typed) => matches!(typed.data_type, DataType::Date),
        Expr::Function(function) => is_date_function(&function.name.to_string()),
        _ => false,
    }
}

/// Whether `expr` is a WHOLE NUMBER, which is the operand type that makes the operator a date
/// shift: a number the statement carries with no fractional part, or one cast to an integer
/// type. An expression whose type the statement does not state is not one.
fn is_whole_number(expr: &Expr) -> bool {
    match expr {
        Expr::Nested(inner) => is_whole_number(inner),
        Expr::UnaryOp { expr, .. } => is_whole_number(expr),
        Expr::Value(value) => match &value.value {
            ::sqlparser::ast::Value::Number(number, _) => !number.contains('.'),
            _ => false,
        },
        Expr::Cast { data_type, .. } => matches!(
            data_type,
            DataType::SmallInt(_)
                | DataType::Int(_)
                | DataType::Integer(_)
                | DataType::BigInt(_)
                | DataType::Int2(_)
                | DataType::Int4(_)
                | DataType::Int8(_)
        ),
        _ => false,
    }
}

/// Register the shift on `conn`.
pub fn register_date_functions(conn: &Connection) -> Result<(), EngineError> {
    let failed = |error: ::rusqlite::Error| {
        EngineError::new(EngineErrorKind::Internal, error.to_string())
    };
    conn.create_scalar_function(
        SHIFT_FUNCTION,
        3,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| Ok(shifted(context)),
    )
    .map_err(failed)?;
    conn.create_scalar_function(
        DIFFERENCE_FUNCTION,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| Ok(days_between(context)),
    )
    .map_err(failed)
}

/// The days from the second date to the first, or NULL where either is no date.
fn days_between(context: &Context<'_>) -> Option<i64> {
    let later = read_date(context.get_raw(0))?;
    let earlier = read_date(context.get_raw(1))?;
    Some(later.signed_duration_since(earlier).num_days())
}

/// The date a value's text names, or `None` where it is no date.
fn read_date(value: ValueRef<'_>) -> Option<::chrono::NaiveDate> {
    let written = match value {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return None,
    };
    ::chrono::NaiveDate::parse_from_str(written.trim(), "%Y-%m-%d").ok()
}

/// The date the call shifted, or NULL where either operand is NULL and where the first is no
/// date — which is what PostgreSQL answers for an operand of no date value.
fn shifted(context: &Context<'_>) -> Option<String> {
    let written = match context.get_raw(0) {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return None,
    };
    let days = match context.get_raw(1) {
        ValueRef::Integer(days) => days,
        ValueRef::Real(days) => days as i64,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).trim().parse::<i64>().ok()?
        }
        ValueRef::Null => return None,
    };
    let sign = match context.get_raw(2) {
        ValueRef::Integer(sign) if sign < 0 => -1i64,
        _ => 1i64,
    };
    let day = ::chrono::NaiveDate::parse_from_str(written.trim(), "%Y-%m-%d").ok()?;
    // The number of days a statement can carry is the client's, so the direction is applied
    // with a CHECKED multiplication: a count no calendar can represent shifts nothing rather
    // than failing the thread running the statement.
    let moved = days.checked_mul(sign)?;
    let shifted = day.checked_add_signed(::chrono::TimeDelta::try_days(moved)?)?;
    Some(shifted.format("%Y-%m-%d").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expression `sql` spells, read in the dialect the rewriting runs over.
    fn expression(sql: &str) -> Expr {
        ::sqlparser::parser::Parser::new(&::sqlparser::dialect::GenericDialect {})
            .try_with_sql(sql)
            .expect("the expression tokenizes")
            .parse_expr()
            .expect("the expression parses")
    }

    /// RULE: `date + integer` and `date - integer` are rewritten into the shift, whichever way
    /// round the operands are written, and every other expression is left as it was.
    ///
    /// The rows span what the rule generalises over: which operator it is, which side the date
    /// is on, how the statement states the date's type, and the expressions that are NOT this
    /// form (an interval, two numbers, a number minus a date).
    #[test]
    fn a_stated_date_and_a_whole_number_resolve_to_the_date_shift() {
        let rows: &[(&str, &str, bool)] = &[
            ("a cast date plus a number", "'2024-01-01'::date + 31", true),
            ("a cast date minus a number", "'2024-01-01'::date - 31", true),
            ("a number plus a cast date", "31 + '2024-01-01'::date", true),
            ("a typed date literal", "DATE '2024-01-01' + 1", true),
            ("a parenthesised date", "('2024-01-01'::date) + 1", true),
            ("a negative number of days", "'2024-01-01'::date + -1", true),
            ("a number cast to an integer type", "'2024-01-01'::date + '7'::int", true),
            ("two numbers", "2024 + 31", false),
            ("an interval added to a date", "'2024-01-01'::date + interval '1 day'", false),
            ("a fractional number of days", "'2024-01-01'::date + 1.5", false),
            ("a number minus a date", "31 - '2024-01-01'::date", false),
            ("a date minus a date", "'2024-02-01'::date - '2024-01-01'::date", true),
            ("a column the statement states no type for", "d + 31", false),
        ];
        for (case, sql, expected) in rows {
            let written = rewritten(&expression(sql));
            assert_eq!(
                written.is_some(),
                *expected,
                "case {case:?}: expected rewritten={expected}, got {written:?}"
            );
            if let Some(written) = written {
                assert!(
                    written.to_string().contains(SHIFT_FUNCTION)
                        || written.to_string().contains(DIFFERENCE_FUNCTION),
                    "case {case:?}: the rewriting must be one of this module's calls, got \
                     {written}"
                );
            }
        }
    }

    /// RULE: the value the shift answers is the date moved by that many days on the calendar,
    /// and a value that is no date answers nothing — driven through the engine, which is where
    /// the call runs.
    ///
    /// The rows span what the rule generalises over: a shift inside a month, across a month,
    /// across a leap day, across a year, backwards, and by nothing at all.
    #[test]
    fn the_shift_moves_a_date_by_that_many_days_on_the_calendar() {
        let conn = Connection::open_in_memory().expect("the engine starts");
        register_date_functions(&conn).expect("the functions are registered");
        // (case, the date, the days, the sign, the date the call answers)
        let rows: &[(&str, &str, i64, i64, Option<&str>)] = &[
            ("inside the month", "2024-01-01", 5, 1, Some("2024-01-06")),
            ("across a month", "2024-01-01", 31, 1, Some("2024-02-01")),
            ("across two months", "2024-01-01", 60, 1, Some("2024-03-01")),
            ("across the leap day", "2024-02-28", 2, 1, Some("2024-03-01")),
            ("across a non-leap February", "2023-02-28", 2, 1, Some("2023-03-02")),
            ("across the year", "2024-12-31", 1, 1, Some("2025-01-01")),
            ("backwards", "2024-03-01", 60, -1, Some("2024-01-01")),
            ("by nothing at all", "2024-01-01", 0, 1, Some("2024-01-01")),
            ("a negative number of days forward", "2024-01-10", -9, 1, Some("2024-01-01")),
            ("a value that is no date", "not a date", 1, 1, None),
            (
                "a timestamp, which is not this operator's operand",
                "2024-01-01 10:00:00",
                1,
                1,
                None,
            ),
            (
                "a count no calendar can represent",
                "2024-01-01",
                i64::MAX,
                1,
                None,
            ),
        ];
        for (case, written, days, sign, expected) in rows {
            let actual: Option<String> = conn
                .query_row(
                    &format!("SELECT {SHIFT_FUNCTION}(?1, ?2, ?3)"),
                    (written, days, sign),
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

    /// RULE: the difference of two dates is the number of DAYS from the second to the first,
    /// which is what that operator answers; a value that is no date answers nothing.
    ///
    /// The rows span what the rule generalises over: which way round the two dates are, a
    /// difference inside a month, across a month and across a year, and two equal dates.
    #[test]
    fn the_difference_of_two_dates_is_the_days_between_them() {
        let conn = Connection::open_in_memory().expect("the engine starts");
        register_date_functions(&conn).expect("the functions are registered");
        // (case, the later date, the earlier date, the days between them)
        let rows: &[(&str, &str, &str, Option<i64>)] = &[
            ("across a month", "2024-02-01", "2024-01-03", Some(29)),
            ("the same pair the other way round", "2024-01-03", "2024-02-01", Some(-29)),
            ("inside a month", "2024-01-06", "2024-01-01", Some(5)),
            ("across the leap day", "2024-03-01", "2024-02-28", Some(2)),
            ("across a year", "2025-01-01", "2024-01-01", Some(366)),
            ("two equal dates", "2024-01-01", "2024-01-01", Some(0)),
            ("a value that is no date", "not a date", "2024-01-01", None),
        ];
        for (case, later, earlier, expected) in rows {
            let actual: Option<i64> = conn
                .query_row(
                    &format!("SELECT {DIFFERENCE_FUNCTION}(?1, ?2)"),
                    (later, earlier),
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("case {case:?}: the call must run, got {error}"));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

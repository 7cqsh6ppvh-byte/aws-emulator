// SPDX-License-Identifier: CC0-1.0

//! What a CAST to a DATE/TIME type does with the value it reads.
//!
//! Athena's SQL is Trino's, in which casting a character value to `DATE`, `TIME` or `TIMESTAMP`
//! reads the whole value: `CAST('2024-01-02' AS date)` is the second of January and
//! `CAST('2024-01-01 10:00:00' AS timestamp)` that instant, rendered `2024-01-02` and
//! `2024-01-01 10:00:00.000`. The engine under [`super`] (SQLite) has no date/time type at all:
//! a cast to one of those names falls to its NUMERIC affinity, under which the leading digits of
//! the text are the value — so `CAST('2024-01-02' AS date)` came back as `2024`, a
//! plausible-looking value with the month, the day and the time of day silently discarded.
//!
//! What this module does is put the reading where the engine has none, in the two halves the
//! readings beside it are built from ([`super::strict_casts`], [`super::typed_literals`]):
//!
//! * the engine functions this registers on every connection ([`register_temporal_casts`]): one
//!   that answers the date/time value the cast reads and refuses in Athena's own words when the
//!   value is none, and one that answers NULL instead of refusing, which is what the `TRY_CAST`
//!   form of the same cast asks for;
//! * the rewriting that puts it in the cast's place ([`as_readings`]): a cast to one of those
//!   types becomes a call of that function over the SAME value, at the type's own precision.
//!
//! The rewrite is on the PARSE — the statement is re-rendered from the tree it changed, so
//! nothing is spliced into the submitted text — and the column the call leaves behind is typed
//! by it ([`super::projection`]), so a result set reports `date`, `time` or `timestamp` for such
//! a column rather than the type of the storage class the value came back in.
//!
//! The PRECISION is the type's own: a `timestamp` and a `time` carry three digits after the
//! point unless the cast declares another (Trino's `timestamp` is `timestamp(3)`), and a `date`
//! carries none — which is why a cast renders `10:00:00.000` where the literal of the same
//! instant renders the digits its own text was written with ([`super::typed_literals`]).

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::sqlparser::ast::{
    CastKind, DataType, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList,
    FunctionArguments, Ident, ObjectName, ObjectNamePart, TimezoneInfo, Value as SqlValue,
};
use std::ops::ControlFlow;

use super::temporal_values::{self, Kind, DEFAULT_FRACTIONAL_DIGITS};
use super::ColumnType;
use crate::state::catalog_sql::statement::parse_statements;

/// The name the engine function that REFUSES an unreadable value is registered and called
/// under.
///
/// It carries the prefix every name this crate puts in a statement of its own carries (see
/// `super::table_functions`), so it is no name of Athena's own SQL.
pub(super) const TEMPORAL_CAST_FUNCTION: &str = "__athena_temporal_cast";

/// The name of the one that answers NULL instead, which is what `TRY_CAST` asks for; see
/// [`TEMPORAL_CAST_FUNCTION`].
pub(super) const TEMPORAL_TRY_CAST_FUNCTION: &str = "__athena_temporal_try_cast";

/// How many arguments either function takes: the type the cast names, the digits it carries
/// after the point, and the value.
const TEMPORAL_CAST_ARGUMENTS: i32 = 3;

/// What Athena's message for a cast it cannot perform opens with: the class of a value that is
/// not a value of the type the cast names — the same class the checked numeric cast beside this
/// one reports ([`super::strict_casts`]).
const INVALID_CAST_ARGUMENT: &str = "INVALID_CAST_ARGUMENT";

/// Register both readings on `connection`, so a statement the rewriting below has put one in is
/// planned and run by the engine like any other call.
pub(super) fn register_temporal_casts(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function(
        TEMPORAL_CAST_FUNCTION,
        TEMPORAL_CAST_ARGUMENTS,
        flags,
        |context| temporal_value(context, Unreadable::Refuse),
    )?;
    connection.create_scalar_function(
        TEMPORAL_TRY_CAST_FUNCTION,
        TEMPORAL_CAST_ARGUMENTS,
        flags,
        |context| temporal_value(context, Unreadable::Null),
    )
}

/// What a cast does with a value that is no value of the type it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unreadable {
    /// Fail the query, which is what a cast does.
    Refuse,
    /// Answer NULL, which is what `TRY_CAST` is for.
    Null,
}

/// The date/time value one cast reads, answered as the calendar text Athena renders it as.
fn temporal_value(
    context: &Context<'_>,
    unreadable: Unreadable,
) -> ::rusqlite::Result<Value> {
    let named = context.get::<String>(0).unwrap_or_default();
    let Some(target) = Kind::by_name(&named) else {
        return Err(refused(format!(
            "a cast to {named:?} names no date/time type this engine reads"
        )));
    };
    // The digits are the PRECISION a value of the type carries, which no value of these types
    // has more of: the rewriting names the type's own, and a statement that calls this reading
    // by name is held to the same bound rather than to the number it wrote.
    let digits = usize::try_from(context.get::<i64>(1).unwrap_or_default())
        .unwrap_or_default()
        .min(temporal_values::MAX_FRACTIONAL_DIGITS);
    let text = match context.get_raw(2) {
        // NULL is a value of every type, and no cast turns it into one.
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
    };
    match read_as(&text, target, digits) {
        Some(value) => Ok(Value::Text(value)),
        None => match unreadable {
            Unreadable::Null => Ok(Value::Null),
            Unreadable::Refuse => Err(refused(cannot_cast(&text, target))),
        },
    }
}

/// `text` read as a value of `target` at `digits` digits after the point, and `None` where it
/// names no date/time value at all.
///
/// The text is read as whichever date/time value its own form names, and then converted to the
/// type the cast asked for: a day read as an instant stands at the start of that day, an instant
/// read as a day is that day, and an instant that carries a zone, read as one that carries none,
/// is its own instant in UTC — the zone every unzoned date/time value in this engine stands in.
fn read_as(text: &str, target: Kind, digits: usize) -> Option<String> {
    let read = temporal_values::read_any(text)?;
    let converted = match (read.kind, target) {
        (held, wanted) if held == wanted => read,
        // Into the zoned type: the value's own instant, stated in UTC where it stated no zone.
        (_, Kind::ZonedTimestamp) => read.at_zone(temporal_values::Zone::read(
            temporal_values::Zone::UTC_NAME,
        )?)?,
        // Out of the zoned type: the same instant, read on the UTC calendar.
        (Kind::ZonedTimestamp, wanted) => {
            let utc = read.at_zone(temporal_values::Zone::read(
                temporal_values::Zone::UTC_NAME,
            )?)?;
            utc.with_kind(wanted)
        }
        (_, wanted) => read.with_kind(wanted),
    };
    Some(converted.rendered(Some(digits)))
}

/// Athena's message for a value that is no value of the date/time type a cast names: the class
/// it belongs to, then fixed text naming the type and the value as it reads.
fn cannot_cast(text: &str, target: Kind) -> String {
    format!(
        "{INVALID_CAST_ARGUMENT}: Value cannot be cast to {}: {text}",
        target.named()
    )
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

/// The date/time type `data_type` names and the digits a value of it carries after the point,
/// and `None` for every other type — which is left to the engine's own cast.
///
/// A `timestamp` and a `time` carry three digits unless the declaration names a precision of
/// its own, which is the precision Trino's own types have; a `date` carries none. A zoned
/// `time` is not here: a time of day standing in a zone is a value this engine holds no
/// standing time for.
pub(super) fn temporal_target(data_type: &DataType) -> Option<(Kind, usize)> {
    let zoned = |zone: &TimezoneInfo| matches!(zone, TimezoneInfo::Tz | TimezoneInfo::WithTimeZone);
    let digits = |declared: &Option<u64>| {
        declared.map_or(DEFAULT_FRACTIONAL_DIGITS, |precision| {
            usize::try_from(precision)
                .unwrap_or(DEFAULT_FRACTIONAL_DIGITS)
                .min(temporal_values::MAX_FRACTIONAL_DIGITS)
        })
    };
    match data_type {
        DataType::Date => Some((Kind::Date, 0)),
        DataType::Time(precision, zone) if !zoned(zone) => Some((Kind::Time, digits(precision))),
        DataType::Timestamp(precision, zone) => {
            let kind = if zoned(zone) {
                Kind::ZonedTimestamp
            } else {
                Kind::Timestamp
            };
            Some((kind, digits(precision)))
        }
        _ => None,
    }
}

/// The call that reads `argument` as a value of `target` at `digits` digits after the point,
/// refusing or answering NULL for a value that is none as `unreadable` states.
pub(super) fn call_of(
    target: Kind,
    digits: usize,
    argument: Expr,
    unreadable: Unreadable,
) -> Expr {
    let named = match unreadable {
        Unreadable::Refuse => TEMPORAL_CAST_FUNCTION,
        Unreadable::Null => TEMPORAL_TRY_CAST_FUNCTION,
    };
    let unnamed = |expression: Expr| FunctionArg::Unnamed(FunctionArgExpr::Expr(expression));
    Expr::Function(Function {
        name: ObjectName(vec![ObjectNamePart::Identifier(Ident::new(named))]),
        uses_odbc_syntax: false,
        parameters: FunctionArguments::None,
        args: FunctionArguments::List(FunctionArgumentList {
            duplicate_treatment: None,
            args: vec![
                unnamed(Expr::Value(
                    SqlValue::SingleQuotedString(target.named().to_string()).with_empty_span(),
                )),
                unnamed(Expr::Value(
                    SqlValue::Number(digits.to_string(), false).with_empty_span(),
                )),
                unnamed(argument),
            ],
            clauses: Vec::new(),
        }),
        filter: None,
        null_treatment: None,
        over: None,
        within_group: Vec::new(),
    })
}

/// `sql` with every cast to a date/time type read as the value that cast names, or `None` when
/// it carries none — in which case the submitted text is what the engine runs.
pub(super) fn as_readings(sql: &str) -> Option<String> {
    // Nothing to read where the text names no cast at all: the check is on the submitted text,
    // so a statement carrying none is not parsed again here.
    if !sql.to_ascii_uppercase().contains("CAST") {
        return None;
    }
    // Parsed through the one reader this crate reads a submitted statement with, so the bounds
    // it holds a parse to (the token count, the recursion limit) hold here too.
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    let mut statement = statements.remove(0);
    let mut rewritten = false;
    let _ = ::sqlparser::ast::visit_expressions_mut(&mut statement, |expression: &mut Expr| {
        if let Some(reading) = reading_of(expression) {
            *expression = reading;
            rewritten = true;
        }
        ControlFlow::<()>::Continue(())
    });
    rewritten.then(|| statement.to_string())
}

/// The reading that replaces `expression` where it is a cast to a date/time type, and `None`
/// for every other expression — which is left exactly as it was written.
///
/// Only the form that FAILS on a value it cannot read is replaced here; the forms that answer
/// NULL are the business of the rewriting that reads those ([`super::try_casts`]).
fn reading_of(expression: &Expr) -> Option<Expr> {
    let Expr::Cast {
        kind,
        expr,
        data_type,
        ..
    } = expression
    else {
        return None;
    };
    if !matches!(kind, CastKind::Cast | CastKind::DoubleColon) {
        return None;
    }
    let (target, digits) = temporal_target(data_type)?;
    Some(call_of(
        target,
        digits,
        expr.as_ref().clone(),
        Unreadable::Refuse,
    ))
}

/// The type a column one of these readings produced reports: the type the call names, read back
/// off the call the rewriting left behind.
pub(super) fn projected_type(function: &Function) -> Option<ColumnType> {
    let called = function
        .name
        .0
        .last()?
        .to_string()
        .trim_matches('"')
        .to_ascii_lowercase();
    if called != TEMPORAL_CAST_FUNCTION && called != TEMPORAL_TRY_CAST_FUNCTION {
        return None;
    }
    let FunctionArguments::List(FunctionArgumentList { args, .. }) = &function.args else {
        return None;
    };
    let [FunctionArg::Unnamed(FunctionArgExpr::Expr(named)), ..] = &args[..] else {
        return None;
    };
    let Expr::Value(value) = named else {
        return None;
    };
    let SqlValue::SingleQuotedString(named) = &value.value else {
        return None;
    };
    Kind::by_name(named).map(Kind::reported)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cast to a date/time type is read as the value that cast names, and every other
    /// statement is handed on as written. The rows differ along the type the cast names, where
    /// in the statement it stands, the form of the cast, and whether there is such a cast at
    /// all.
    #[test]
    fn a_cast_to_a_date_or_time_type_is_read_where_the_engine_has_no_reading_for_it() {
        // (case, the statement submitted, the fragments the rewrite must carry: `None` for the
        // text as written)
        let cases: Vec<(&str, &str, Option<Vec<&str>>)> = vec![
            ("no cast at all", "SELECT 1 AS one", None),
            (
                "a cast to a character type, which this engine reads as Athena does",
                "SELECT CAST(day AS varchar) FROM \"t\"",
                None,
            ),
            (
                "a cast to a calendar day",
                "SELECT CAST(label AS date) AS d FROM \"t\"",
                Some(vec!["__athena_temporal_cast('date', 0, label)"]),
            ),
            (
                "a cast to an instant, which carries three digits after the point",
                "SELECT CAST(label AS timestamp) AS ts FROM \"t\"",
                Some(vec!["__athena_temporal_cast('timestamp', 3, label)"]),
            ),
            (
                "a cast to an instant at a precision of its own",
                "SELECT CAST(label AS timestamp(6)) AS ts FROM \"t\"",
                Some(vec!["__athena_temporal_cast('timestamp', 6, label)"]),
            ),
            (
                "a cast to a time of day",
                "SELECT CAST(label AS time) AS t FROM \"t\"",
                Some(vec!["__athena_temporal_cast('time', 3, label)"]),
            ),
            (
                "a cast to a zoned instant",
                "SELECT CAST(label AS timestamp with time zone) AS ts FROM \"t\"",
                Some(vec![
                    "__athena_temporal_cast('timestamp with time zone', 3, label)",
                ]),
            ),
            (
                "a cast in a predicate rather than in the select list",
                "SELECT id FROM \"t\" WHERE CAST(label AS date) > CAST('2024-01-01' AS date)",
                Some(vec!["__athena_temporal_cast('date', 0, label)"]),
            ),
            (
                "a form that answers NULL rather than failing",
                "SELECT TRY_CAST(label AS date) FROM \"t\"",
                None,
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = as_readings(sql);
            match expected {
                None => assert!(
                    actual.is_none(),
                    "case {case:?}: expected the statement to be handed on as written, got \
                     {actual:?}"
                ),
                Some(fragments) => {
                    let rewritten = actual.unwrap_or_else(|| {
                        panic!("case {case:?}: expected the statement to be rewritten, got none")
                    });
                    for fragment in fragments {
                        assert!(
                            rewritten.contains(fragment),
                            "case {case:?}: expected the rewrite to carry {fragment:?}, got \
                             {rewritten:?}"
                        );
                    }
                }
            }
        }
    }

    /// RULE: a cast to a date/time type keeps the WHOLE value the text names, rendered at the
    /// type's own precision; a text that names no such value is refused naming the type and the
    /// value.
    ///
    /// The rows span the four types, the forms a text may be written in, the conversions between
    /// those types, and the texts that name no date/time value at all.
    #[test]
    fn a_cast_to_a_date_or_time_type_keeps_the_whole_value_the_text_names() {
        // (the type name, the digits, the text, the value the cast reads)
        let cases: Vec<(&str, usize, &str, Option<&str>)> = vec![
            ("date", 0, "2024-01-02", Some("2024-01-02")),
            // The whole value is kept: not the year alone.
            ("date", 0, "2024-01-02 10:00:00", Some("2024-01-02")),
            (
                "timestamp",
                3,
                "2024-01-01 10:00:00",
                Some("2024-01-01 10:00:00.000"),
            ),
            (
                "timestamp",
                3,
                "2024-01-01 10:00:00.123456",
                Some("2024-01-01 10:00:00.123"),
            ),
            (
                "timestamp",
                6,
                "2024-01-01 10:00:00.123456",
                Some("2024-01-01 10:00:00.123456"),
            ),
            // A calendar day read as an instant stands at the start of that day.
            (
                "timestamp",
                3,
                "2024-01-02",
                Some("2024-01-02 00:00:00.000"),
            ),
            ("time", 3, "10:00:00", Some("10:00:00.000")),
            ("time", 0, "2024-01-01 10:00:00", Some("10:00:00")),
            (
                "timestamp with time zone",
                3,
                "2024-01-01 10:00:00",
                Some("2024-01-01 10:00:00.000 UTC"),
            ),
            // A zoned instant read as an unzoned one is the same instant on the UTC calendar.
            (
                "timestamp",
                3,
                "2024-01-01 10:00:00 America/Los_Angeles",
                Some("2024-01-01 18:00:00.000"),
            ),
            ("date", 0, "abc", None),
            ("timestamp", 3, "2024-13-01", None),
            ("timestamp", 3, "", None),
        ];

        for (named, digits, text, expected) in &cases {
            let target = Kind::by_name(named)
                .unwrap_or_else(|| panic!("case {named:?}: the type must be one read here"));
            let actual = read_as(text, target, *digits);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case ({named:?}, {text:?}): expected {expected:?}, got {actual:?}"
            );
            if expected.is_none() {
                let message = cannot_cast(text, target);
                assert_eq!(
                    message,
                    format!("INVALID_CAST_ARGUMENT: Value cannot be cast to {named}: {text}"),
                    "case ({named:?}, {text:?}): unexpected refusal {message:?}"
                );
            }
        }
    }
}

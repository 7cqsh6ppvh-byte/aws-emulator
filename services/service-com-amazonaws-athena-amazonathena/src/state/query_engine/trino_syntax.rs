// SPDX-License-Identifier: CC0-1.0

//! The SYNTAX FORMS of Athena's own SQL that the engine under [`super`] has no production for.
//!
//! Athena's query language is Trino's, which writes several expressions in forms the engine
//! under [`super`] (SQLite) cannot parse at all, or parses as something else entirely:
//!
//! * an ARRAY written out, `ARRAY[1, 2, 3]` — the engine reads the bracket after a name as a
//!   syntax error;
//! * the CURRENT instant, written as the keywords `current_timestamp`, `current_date` and
//!   `localtimestamp` — which the engine has keywords of its own for, under its own value and
//!   its own rendering, and no call at all;
//! * a time span, `date '2024-01-31' + interval '1' month` — the engine has no interval literal;
//! * a zone conversion, `timestamp '…' AT TIME ZONE 'America/Los_Angeles'` — the engine has no
//!   such production;
//! * a position, `position('l' IN 'hello')` — which the engine parses as a membership test
//!   against a TABLE called `hello`, and then refuses as naming no such table.
//!
//! What this module does is name each of those in a production the engine does have: a call of
//! a function Athena's own SQL already carries, over the same operands, so what the engine
//! computes is what Athena computes. The array becomes the document this engine carries a
//! collection as ([`super::trino_collections`]); the current instant, the time span and the
//! zone conversion become the calendar readings of Athena's own library
//! ([`super::trino_calendar`]); and the position becomes `strpos`, the reading Trino's own
//! chapter gives that form ([`super::trino_strings`]).
//!
//! The rewrite is on the PARSE — the statement is re-rendered from the tree it changed, so
//! nothing is spliced into the submitted text — and it runs in TWO passes, because of where
//! each belongs in the chain: the forms that carry a date/time literal are named before those
//! literals are read ([`as_calls`]), and the array constructor after the table functions that
//! read their ROWS from one have been expanded ([`as_documents`]), so `UNNEST(ARRAY[…])` still
//! names its own rows.

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::serde_json::Value as Json;
use ::sqlparser::ast::{
    DateTimeField, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList,
    FunctionArguments, Ident, ObjectName, ObjectNamePart, UnaryOperator, Value as SqlValue,
};
use std::ops::ControlFlow;

use super::trino_calendar::{AT_TIMEZONE, CURRENT_DATE, LOCALTIMESTAMP, NOW};
use super::ColumnType;
use crate::state::catalog_sql::statement::parse_statements;

/// The name the engine function that builds an ARRAY from the elements written out is
/// registered and called under.
///
/// It carries the prefix every name this crate puts in a statement of its own carries (see
/// `super::table_functions`), so it is no name of Athena's own SQL.
pub(super) const ARRAY_FUNCTION: &str = "__athena_array";

/// The reading the `position(x IN y)` form names: Trino's own chapter words that form as
/// "returns the position of the first occurrence of x in y", which is `strpos(y, x)`.
const STRING_POSITION: &str = "strpos";

/// The reading `date_add` is called under, which is what a time span added to a date/time value
/// names ([`super::trino_calendar`]).
const DATE_ADD: &str = "date_add";

/// Register the array constructor on `connection`, so a statement the rewriting below has put
/// it in is planned and run by the engine like any other call.
pub(super) fn register_trino_syntax(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    // VARIADIC: an array is written out with as many elements as the statement lists, and the
    // engine's own cap on how many arguments a call takes is what bounds that.
    connection.create_scalar_function(
        ARRAY_FUNCTION,
        -1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        elements_of,
    )
}

/// The ARRAY the elements of one call make up, as the JSON document this engine carries a
/// collection as.
///
/// An element the engine holds as text that READS as a document of its own is carried as that
/// document, which is what makes an array of arrays, and of the arrays another reading answered,
/// one document the collection readings then address ([`super::trino_collections`]).
fn elements_of(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let mut elements = Vec::with_capacity(context.len());
    for index in 0..context.len() {
        elements.push(match context.get_raw(index) {
            ValueRef::Null => Json::Null,
            ValueRef::Integer(number) => Json::from(number),
            ValueRef::Real(number) => Json::from(number),
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                let text = String::from_utf8_lossy(bytes).into_owned();
                match ::serde_json::from_str::<Json>(&text) {
                    Ok(held @ (Json::Array(..) | Json::Object(..))) => held,
                    _ => Json::String(text),
                }
            }
        });
    }
    Ok(Value::Text(Json::Array(elements).to_string()))
}

/// The type a column one of the calls this rewriting writes produced reports, where the call
/// itself fixes one.
pub(super) fn projected_type(function: &Function) -> Option<ColumnType> {
    let named = function
        .name
        .0
        .last()?
        .to_string()
        .trim_matches('"')
        .to_ascii_lowercase();
    (named == ARRAY_FUNCTION).then_some(ColumnType::Array)
}

/// `sql` with the current instant, a time span, a zone conversion and a position each named
/// where the engine has a production for it — or `None` when the statement carries none of
/// them, in which case the submitted text is what the engine runs.
///
/// This pass runs BEFORE the date/time literals are read, so a literal standing in one of these
/// forms is still the literal the statement wrote when the reading of it comes round.
pub(super) fn as_calls(sql: &str) -> Option<String> {
    // Parsed through the one reader this crate reads a submitted statement with, so the bounds
    // it holds a parse to (the token count, the recursion limit) hold here too.
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    let mut statement = statements.remove(0);
    let mut rewritten = false;
    let _ = ::sqlparser::ast::visit_expressions_mut(&mut statement, |expression: &mut Expr| {
        if let Some(call) = call_for(expression) {
            *expression = call;
            rewritten = true;
        }
        ControlFlow::<()>::Continue(())
    });
    rewritten.then(|| statement.to_string())
}

/// `sql` with every array written out named as the document this engine carries a collection
/// as, or `None` when the statement writes none out.
///
/// This pass runs AFTER the table functions are expanded, so an array a statement reads its
/// ROWS from is still the array that expansion names rows for
/// ([`super::table_functions`]).
pub(super) fn as_documents(sql: &str) -> Option<String> {
    if !sql.to_ascii_uppercase().contains("ARRAY") {
        return None;
    }
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    let mut statement = statements.remove(0);
    let mut rewritten = false;
    let _ = ::sqlparser::ast::visit_expressions_mut(&mut statement, |expression: &mut Expr| {
        if let Expr::Array(array) = expression {
            *expression = call(ARRAY_FUNCTION, array.elem.clone());
            rewritten = true;
        }
        ControlFlow::<()>::Continue(())
    });
    rewritten.then(|| statement.to_string())
}

/// The call that names `expression` where the engine has a production for it, and `None` for
/// every other expression — which is left exactly as it was written.
fn call_for(expression: &Expr) -> Option<Expr> {
    match expression {
        // `position(x IN y)`: where x first stands inside y.
        Expr::Position { expr, r#in } => Some(call(
            STRING_POSITION,
            vec![r#in.as_ref().clone(), expr.as_ref().clone()],
        )),
        // `x AT TIME ZONE z`: the same instant, written as the calendar fields z writes it
        // with.
        Expr::AtTimeZone {
            timestamp,
            time_zone,
        } => Some(call(
            AT_TIMEZONE,
            vec![timestamp.as_ref().clone(), time_zone.as_ref().clone()],
        )),
        // `x + interval 'n' unit` and `x - interval 'n' unit`: the value moved that many units
        // along the calendar, which is what `date_add` answers.
        Expr::BinaryOp { left, op, right } => {
            let forward = match op {
                ::sqlparser::ast::BinaryOperator::Plus => true,
                ::sqlparser::ast::BinaryOperator::Minus => false,
                _ => return None,
            };
            // The span may be written on either side of a sum, and only on the right of a
            // difference: taking a value away from a span names nothing.
            if let Some(moved) = span_of(right).and_then(|(unit, count)| {
                moved_by(left.as_ref().clone(), unit, count, forward)
            }) {
                return Some(moved);
            }
            if !forward {
                return None;
            }
            span_of(left)
                .and_then(|(unit, count)| moved_by(right.as_ref().clone(), unit, count, true))
        }
        // The keywords the engine has its own reading of, each named as the call of Athena's
        // own reading instead.
        Expr::Function(function) => {
            let named = current_reading(&folded(&function.name)?)?;
            // A statement that already writes the call is handed on as it stands: only the
            // KEYWORD form, which carries no argument list at all, is named here.
            matches!(function.args, FunctionArguments::None)
                .then(|| call(named, Vec::new()))
        }
        Expr::Identifier(ident) => {
            let named = current_reading(&ident.value.to_ascii_lowercase())?;
            Some(call(named, Vec::new()))
        }
        _ => None,
    }
}

/// The reading the keyword `named` stands for, and `None` for every other name.
///
/// Source: Trino's date and time functions chapter, which gives `current_timestamp` and `now()`
/// the same reading — "the current timestamp with time zone" — `current_date` the current
/// calendar day, and `localtimestamp` the current instant without a zone.
fn current_reading(named: &str) -> Option<&'static str> {
    match named {
        "current_timestamp" => Some(NOW),
        "current_date" => Some(CURRENT_DATE),
        "localtimestamp" => Some(LOCALTIMESTAMP),
        _ => None,
    }
}

/// The name of `object` as a call is matched by: its LAST part, read without its quoting and
/// folded, because a function name is matched without regard to case.
fn folded(object: &ObjectName) -> Option<String> {
    Some(
        object
            .0
            .last()?
            .to_string()
            .trim_matches('"')
            .to_ascii_lowercase(),
    )
}

/// The TIME SPAN `expression` is written as — the unit it counts in and how many of them — and
/// `None` for every other expression.
///
/// Only a span of a whole count is one: a count the statement computes is no literal of
/// Athena's interval grammar, and a unit this calendar does not count in is left as written.
fn span_of(expression: &Expr) -> Option<(&'static str, i64)> {
    let Expr::Interval(interval) = expression else {
        return None;
    };
    let unit = match interval.leading_field.as_ref()? {
        DateTimeField::Year => "year",
        DateTimeField::Quarter => "quarter",
        DateTimeField::Month => "month",
        DateTimeField::Week(..) => "week",
        DateTimeField::Day => "day",
        DateTimeField::Hour => "hour",
        DateTimeField::Minute => "minute",
        DateTimeField::Second => "second",
        DateTimeField::Millisecond | DateTimeField::Milliseconds => "millisecond",
        _ => return None,
    };
    Some((unit, whole_count(&interval.value)?))
}

/// The whole count `expression` is written as — a number, or the text of one, either of which
/// Athena's interval grammar writes a span's count as — and `None` for everything else.
fn whole_count(expression: &Expr) -> Option<i64> {
    match expression {
        Expr::Value(value) => match &value.value {
            SqlValue::Number(digits, _) => digits.trim().parse::<i64>().ok(),
            SqlValue::SingleQuotedString(text) | SqlValue::DoubleQuotedString(text) => {
                text.trim().parse::<i64>().ok()
            }
            _ => None,
        },
        Expr::UnaryOp {
            op: UnaryOperator::Minus,
            expr,
        } => whole_count(expr).and_then(i64::checked_neg),
        Expr::UnaryOp {
            op: UnaryOperator::Plus,
            expr,
        } => whole_count(expr),
        Expr::Nested(inner) => whole_count(inner),
        _ => None,
    }
}

/// The call that moves `moved` by `count` units of `unit`, forward or back as `forward` states.
fn moved_by(moved: Expr, unit: &str, count: i64, forward: bool) -> Option<Expr> {
    let signed = if forward { count } else { count.checked_neg()? };
    Some(call(
        DATE_ADD,
        vec![
            Expr::Value(SqlValue::SingleQuotedString(unit.to_string()).with_empty_span()),
            Expr::Value(SqlValue::Number(signed.to_string(), false).with_empty_span()),
            moved,
        ],
    ))
}

/// One call of `named` over `arguments`, built as the tree the statement is re-rendered from.
fn call(named: &str, arguments: Vec<Expr>) -> Expr {
    Expr::Function(Function {
        name: ObjectName(vec![ObjectNamePart::Identifier(Ident::new(named))]),
        uses_odbc_syntax: false,
        parameters: FunctionArguments::None,
        args: FunctionArguments::List(FunctionArgumentList {
            duplicate_treatment: None,
            args: arguments
                .into_iter()
                .map(|argument| FunctionArg::Unnamed(FunctionArgExpr::Expr(argument)))
                .collect(),
            clauses: Vec::new(),
        }),
        filter: None,
        null_treatment: None,
        over: None,
        within_group: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: each syntax form the engine has no production for is named as the call of the
    /// reading Athena's own library gives it, over the same operands; every other statement is
    /// handed on as written.
    ///
    /// The rows differ along the form named, the unit and the sign of a time span, which side of
    /// a sum the span stands on, and whether the statement carries such a form at all.
    #[test]
    fn each_syntax_form_is_named_as_the_call_of_the_reading_it_stands_for() {
        // (case, the statement submitted, the fragments the rewrite must carry: `None` for the
        // text as written)
        let cases: Vec<(&str, &str, Option<Vec<&str>>)> = vec![
            ("no form of its own", "SELECT 1 AS one", None),
            (
                "a position inside a string",
                "SELECT position('l' IN 'hello') AS pos",
                Some(vec!["strpos('hello', 'l')"]),
            ),
            (
                "the current instant",
                "SELECT current_timestamp AS ts",
                Some(vec!["now()"]),
            ),
            (
                "the current day",
                "SELECT current_date AS today",
                Some(vec!["__athena_current_date()"]),
            ),
            (
                "the current instant without a zone",
                "SELECT localtimestamp AS ts",
                Some(vec!["__athena_localtimestamp()"]),
            ),
            (
                "a reading a statement already writes as a call",
                "SELECT now() AS ts",
                None,
            ),
            (
                "a month added to a date",
                "SELECT date '2024-01-31' + interval '1' month AS next_month",
                Some(vec!["date_add('month', 1, DATE '2024-01-31')"]),
            ),
            (
                "a day taken off a date",
                "SELECT date '2024-01-31' - interval '1' day AS before",
                Some(vec!["date_add('day', -1, DATE '2024-01-31')"]),
            ),
            (
                "a span written in front of the value it moves",
                "SELECT interval '2' hour + timestamp '2024-01-31 00:00:00' AS later",
                Some(vec![
                    "date_add('hour', 2, TIMESTAMP '2024-01-31 00:00:00')",
                ]),
            ),
            (
                "a zone conversion",
                "SELECT timestamp '2012-10-31 01:00 UTC' AT TIME ZONE 'America/Los_Angeles' AS t",
                Some(vec![
                    "at_timezone(TIMESTAMP '2012-10-31 01:00 UTC', 'America/Los_Angeles')",
                ]),
            ),
            (
                "an ordinary sum, which the engine computes as it stands",
                "SELECT 1 + 2 AS three",
                None,
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = as_calls(sql);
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

    /// RULE: an array written out is named as the document this engine carries a collection as,
    /// wherever it stands.
    #[test]
    fn an_array_written_out_is_named_as_the_document_it_is_carried_as() {
        // (case, the statement submitted, what the engine must be handed)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            ("no array at all", "SELECT 1 AS one", None),
            (
                "an array of numbers",
                "SELECT cardinality(ARRAY[1, 2, 3]) AS n",
                Some("SELECT cardinality(__athena_array(1, 2, 3)) AS n"),
            ),
            (
                "an array of strings",
                "SELECT array_join(ARRAY['x', 'y'], '-') AS j",
                Some("SELECT array_join(__athena_array('x', 'y'), '-') AS j"),
            ),
            (
                "an array of arrays",
                "SELECT cardinality(ARRAY[ARRAY[1], ARRAY[2]]) AS n",
                Some(
                    "SELECT cardinality(__athena_array(__athena_array(1), __athena_array(2))) \
                     AS n",
                ),
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = as_documents(sql);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the elements written out make up the document a collection reading then addresses,
    /// and an element that is itself a document is carried as that document.
    #[test]
    fn the_elements_written_out_make_up_the_document_the_collection_is_carried_as() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_syntax(&connection).expect("the constructor must register");

        // (the call, the document it builds)
        let cases: Vec<(&str, &str)> = vec![
            ("__athena_array(1, 2, 3)", "[1,2,3]"),
            ("__athena_array('a', 'b')", r#"["a","b"]"#),
            ("__athena_array()", "[]"),
            ("__athena_array(1, NULL)", "[1,null]"),
            ("__athena_array(__athena_array(1))", "[[1]]"),
            ("__athena_array(1.5)", "[1.5]"),
        ];

        for (expression, expected) in &cases {
            let answered: Option<String> = connection
                .query_row(&format!("SELECT {expression}"), [], |row| row.get(0))
                .unwrap_or_else(|error| panic!("case {expression:?}: the engine refused: {error}"));
            assert_eq!(
                answered.as_deref(),
                Some(*expected),
                "case {expression:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}

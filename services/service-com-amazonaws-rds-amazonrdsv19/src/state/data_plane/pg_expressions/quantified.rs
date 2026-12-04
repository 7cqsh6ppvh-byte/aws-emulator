// SPDX-License-Identifier: CC0-1.0

//! A comparison QUANTIFIED over an array: `<value> <operator> ANY (<array>)`, its `SOME`
//! spelling, and `<value> <operator> ALL (<array>)`.
//!
//! PostgreSQL defines the form in "Row and Array Comparisons": "the right-hand side is a
//! parenthesized expression, which must yield an array value … the result is 'true' if any
//! true result is obtained" for `ANY`/`SOME`, and for `ALL` "the result is 'true' if all
//! comparisons yield true". It is the form every driver binds a LIST of values to one
//! placeholder with (`WHERE name = ANY($1)`), so an endpoint that refused it could not serve
//! an ordinary parameterised statement.
//!
//! The embedded engine has no array type and no such predicate, so the comparison is applied
//! to the array's ELEMENTS by a function of this server's own
//! ([`register_quantified_functions`]), which the rewriting puts in the predicate's place
//! ([`rewritten`]). Two functions, because the array reaches the engine in one of two ways:
//!
//! * [`ARRAY_FUNCTION`] takes the array as ONE value — a bound parameter, a column, anything
//!   the engine computes — and reads its elements out of the text PostgreSQL writes an array
//!   in (`{a,b}`, "Array Input and Output Syntax");
//! * [`VALUES_FUNCTION`] takes the elements THEMSELVES, which is how an array the statement
//!   CONSTRUCTS (`ARRAY[...]`) reaches it: the engine can evaluate each element, having no
//!   constructor to evaluate as a whole.
//!
//! The `= ANY (<subquery>)` form is not one of these: PostgreSQL defines it as `IN
//! (<subquery>)` ("`x = ANY (<subquery>)` … is equivalent to `x IN (<subquery>)`"), and the
//! embedded engine has that predicate, so the statement is written with it and the engine
//! plans the subquery itself.
//!
//! The three-valued logic is PostgreSQL's own: a comparison against SQL NULL is unknown, so
//! `ANY` answers NULL where nothing matched but an element was NULL, and `ALL` answers NULL
//! where nothing failed but an element was NULL.

use std::cmp::Ordering;

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use sqlparser::ast::{BinaryOperator, Expr};

use super::super::sql_engine::{EngineError, EngineErrorKind};
use super::{call, failed, parsed, text_literal};

/// The function the comparison over an array given as ONE value is applied by:
/// `pg_quantified_array(<value>, <operator>, <quantifier>, <array>)`.
pub const ARRAY_FUNCTION: &str = "pg_quantified_array";

/// The function the comparison over the elements themselves is applied by:
/// `pg_quantified_values(<value>, <operator>, <quantifier>, <element>, …)`.
pub const VALUES_FUNCTION: &str = "pg_quantified_values";

/// Whether `function` is one of the two.
#[must_use]
pub fn is_quantified_function(function: &str) -> bool {
    [ARRAY_FUNCTION, VALUES_FUNCTION]
        .iter()
        .any(|known| known.eq_ignore_ascii_case(function))
}

/// WHICH comparisons hold for a quantified predicate to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quantifier {
    /// `ANY`, and its `SOME` spelling: one comparison holding is enough.
    Any,
    /// `ALL`: every comparison has to hold.
    All,
}

impl Quantifier {
    /// The word the statement carries it as, which is what the engine function reads.
    fn written(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
        }
    }

    /// The quantifier `written` names, or `None` for a word that is neither.
    fn read(written: &str) -> Option<Self> {
        match written.trim().to_ascii_lowercase().as_str() {
            "any" => Some(Self::Any),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// The COMPARISON operators a quantified predicate is written with: the six the SQL standard
/// defines for it, which is what PostgreSQL's own grammar takes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Comparison {
    /// The comparison `op` is, or `None` for an operator this does not serve — which leaves
    /// the predicate as the client wrote it, for the engine to answer.
    fn of(op: &BinaryOperator) -> Option<Self> {
        match op {
            BinaryOperator::Eq => Some(Self::Equal),
            BinaryOperator::NotEq => Some(Self::NotEqual),
            BinaryOperator::Lt => Some(Self::Less),
            BinaryOperator::LtEq => Some(Self::LessOrEqual),
            BinaryOperator::Gt => Some(Self::Greater),
            BinaryOperator::GtEq => Some(Self::GreaterOrEqual),
            _ => None,
        }
    }

    /// The operator as the statement carries it to the engine function.
    fn written(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
        }
    }

    /// The comparison `written` names, or `None` for text that names none.
    fn read(written: &str) -> Option<Self> {
        match written.trim() {
            "=" => Some(Self::Equal),
            "<>" | "!=" => Some(Self::NotEqual),
            "<" => Some(Self::Less),
            "<=" => Some(Self::LessOrEqual),
            ">" => Some(Self::Greater),
            ">=" => Some(Self::GreaterOrEqual),
            _ => None,
        }
    }

    /// Whether this comparison holds for two values in the order `ordering`.
    fn holds(self, ordering: Ordering) -> bool {
        match self {
            Self::Equal => ordering == Ordering::Equal,
            Self::NotEqual => ordering != Ordering::Equal,
            Self::Less => ordering == Ordering::Less,
            Self::LessOrEqual => ordering != Ordering::Greater,
            Self::Greater => ordering == Ordering::Greater,
            Self::GreaterOrEqual => ordering != Ordering::Less,
        }
    }
}

/// The statement's own expression for the quantified predicate `expr` is, or `None` where
/// `expr` is not one — or is one this does not serve, which is left for the engine to answer.
#[must_use]
pub(super) fn rewritten(expr: &Expr) -> Option<Expr> {
    let (left, op, right, quantifier) = match expr {
        Expr::AnyOp {
            left,
            compare_op,
            right,
            ..
        } => (left, compare_op, right, Quantifier::Any),
        Expr::AllOp {
            left,
            compare_op,
            right,
            ..
        } => (left, compare_op, right, Quantifier::All),
        _ => return None,
    };
    let comparison = Comparison::of(op)?;
    // A SUBQUERY on the right is the membership predicate the embedded engine has: `= ANY`
    // is `IN` and `<> ALL` is `NOT IN`, both of which PostgreSQL documents as the same
    // question. Every other operator over a subquery is left as the client wrote it.
    if matches!(**right, Expr::Subquery(_)) {
        return match (quantifier, comparison) {
            (Quantifier::Any, Comparison::Equal) => parsed(&format!("{left} IN {right}")),
            (Quantifier::All, Comparison::NotEqual) => {
                parsed(&format!("{left} NOT IN {right}"))
            }
            _ => None,
        };
    }
    let operator = text_literal(comparison.written());
    let quantified = text_literal(quantifier.written());
    // An array the statement CONSTRUCTS has no value of its own for the engine to compute,
    // so its elements are passed as the arguments they are.
    if let Expr::Array(array) = &**right {
        let mut arguments = vec![left.to_string(), operator, quantified];
        arguments.extend(array.elem.iter().map(ToString::to_string));
        return call(VALUES_FUNCTION, &arguments);
    }
    call(
        ARRAY_FUNCTION,
        &[left.to_string(), operator, quantified, right.to_string()],
    )
}

/// Register both functions on `conn`.
pub fn register_quantified_functions(conn: &Connection) -> Result<(), EngineError> {
    // Over an array given as one value: its elements are the ones its text carries.
    scalar(conn, ARRAY_FUNCTION, 4, |context| {
        let elements = match context.get_raw(3) {
            ValueRef::Null => return Ok(None),
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                elements_of(&String::from_utf8_lossy(bytes))
            }
            // A value that is no array at all is one element, which is what PostgreSQL
            // reports for a right-hand side that yields a scalar.
            other => vec![Some(text_of(other))],
        };
        quantified(context, &elements.iter().map(Option::as_deref).collect::<Vec<_>>())
    })?;
    // Over the elements themselves, as the arguments the call carries.
    scalar(conn, VALUES_FUNCTION, -1, |context| {
        let elements: Vec<Option<String>> = (3..context.len())
            .map(|index| match context.get_raw(index) {
                ValueRef::Null => None,
                other => Some(text_of(other)),
            })
            .collect();
        quantified(context, &elements.iter().map(Option::as_deref).collect::<Vec<_>>())
    })
}

/// Define one function of this module on `conn`.
fn scalar<F>(
    conn: &Connection,
    name: &str,
    arguments: i32,
    body: F,
) -> Result<(), EngineError>
where
    F: Fn(&Context<'_>) -> rusqlite::Result<Option<i64>> + Send + 'static,
{
    conn.create_scalar_function(
        name,
        arguments,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        body,
    )
    .map_err(|error| EngineError::new(EngineErrorKind::Internal, error.to_string()))
}

/// The predicate's truth: `Some(1)` true, `Some(0)` false and `None` SQL NULL — which is
/// what a comparison whose answer is unknown yields.
///
/// `elements` are the array's own elements, `None` for one that is SQL NULL. The value, the
/// operator and the quantifier are the call's first three arguments, which is what both
/// functions share.
fn quantified(context: &Context<'_>, elements: &[Option<&str>]) -> rusqlite::Result<Option<i64>> {
    if context.len() < 3 {
        return Err(failed(format!(
            "this function takes a value, a comparison operator and a quantifier, and was \
             called with {} argument(s)",
            context.len()
        )));
    }
    let written = text_argument(context, 1);
    let Some(comparison) = Comparison::read(&written) else {
        return Err(failed(format!(
            "unsupported quantified comparison operator \"{written}\""
        )));
    };
    let quantifier = text_argument(context, 2);
    let Some(quantifier) = Quantifier::read(&quantifier) else {
        return Err(failed(format!(
            "unsupported quantifier \"{quantifier}\""
        )));
    };
    // "If the left-hand expression yields null … the result of ANY is ordinarily null":
    // nothing can be compared against it.
    let left = match context.get_raw(0) {
        ValueRef::Null => return Ok(None),
        other => text_of(other),
    };
    let mut unknown = false;
    for element in elements {
        let Some(element) = element else {
            unknown = true;
            continue;
        };
        let Some(ordering) = ordering_of(&left, element) else {
            unknown = true;
            continue;
        };
        let holds = comparison.holds(ordering);
        // One answer settles the predicate: a comparison that holds settles `ANY`, and one
        // that does not settles `ALL` — whatever the elements after it are.
        match (quantifier, holds) {
            (Quantifier::Any, true) => return Ok(Some(1)),
            (Quantifier::All, false) => return Ok(Some(0)),
            _ => {}
        }
    }
    if unknown {
        // Nothing settled it and an element was unknown, so the predicate is unknown.
        return Ok(None);
    }
    Ok(Some(match quantifier {
        // An empty array, and one nothing matched in: `ANY` is false and `ALL` is true, which
        // is what PostgreSQL answers for each.
        Quantifier::Any => 0,
        Quantifier::All => 1,
    }))
}

/// The argument at `index` as the text it carries, empty for SQL NULL and for an argument the
/// call does not have.
fn text_argument(context: &Context<'_>, index: usize) -> String {
    if index >= context.len() {
        return String::new();
    }
    match context.get_raw(index) {
        ValueRef::Null => String::new(),
        other => text_of(other),
    }
}

/// One value as the text it carries, which is the form both sides of a comparison are read
/// from.
fn text_of(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

/// How `left` and `right` order, or `None` where they cannot be compared at all.
///
/// Two values that are both NUMBERS are compared as numbers and everything else as text,
/// which is the comparison the embedded engine applies to the same two values: an array of
/// integers bound as text would otherwise order `10` before `9`.
fn ordering_of(left: &str, right: &str) -> Option<Ordering> {
    if let (Ok(left), Ok(right)) = (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        return left.partial_cmp(&right);
    }
    Some(left.cmp(right))
}

/// [`elements_of`] for the modules beside this one, so the ONE reading of the text form
/// PostgreSQL writes an array in is shared by every form that carries one — the quantified
/// comparison here, and the JSON path a client writes as a text array
/// ([`super::jsonb`]).
#[must_use]
pub fn array_elements(written: &str) -> Vec<Option<String>> {
    elements_of(written)
}

/// The elements of the array `written` carries, in the text form PostgreSQL writes an array
/// in — `None` for an element that is SQL NULL.
///
/// Source: PostgreSQL's "Array Input and Output Syntax" — the elements are separated by
/// commas inside braces; an element may be double-quoted, inside which a backslash escapes
/// the next character and the separators and braces are ordinary text; an unquoted element
/// spelling `NULL` in any case is the null element, and the whitespace around an unquoted
/// element is not part of it. An element that is itself braced (a dimension of a
/// multidimensional array) is kept as the text it is, which is what comparing against it
/// compares.
///
/// The reading is ONE PASS over the text, with no recursion and one allocation per element, so
/// the work it does is linear in a value the engine already bounds (the bytes one parameter
/// binds and the bytes one value holds, both capped by [`super::super::sql_engine`]). Text
/// that is not an array's — one brace missing, a quote left open — is read as the ONE element
/// it is, which is what PostgreSQL compares a scalar right-hand side as.
fn elements_of(written: &str) -> Vec<Option<String>> {
    let body = written.trim();
    let Some(body) = body
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        // Not an array's text at all: the value is one element, as a scalar right-hand side
        // is.
        return vec![Some(written.to_string())];
    };
    let mut elements: Vec<Option<String>> = Vec::new();
    let mut item = String::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut was_quoted = false;
    let mut depth = 0usize;
    for character in body.chars() {
        if escaped {
            item.push(character);
            escaped = false;
            continue;
        }
        match character {
            '\\' if quoted => escaped = true,
            '"' => {
                quoted = !quoted;
                was_quoted = true;
            }
            '{' if !quoted => {
                depth += 1;
                item.push(character);
            }
            '}' if !quoted => {
                depth = depth.saturating_sub(1);
                item.push(character);
            }
            ',' if !quoted && depth == 0 => {
                elements.push(element(&item, was_quoted));
                item.clear();
                was_quoted = false;
            }
            other => item.push(other),
        }
    }
    if !item.trim().is_empty() || was_quoted || !elements.is_empty() {
        elements.push(element(&item, was_quoted));
    }
    elements
}

/// One element read out of an array's text: its own value, or `None` for the null element.
fn element(item: &str, was_quoted: bool) -> Option<String> {
    if was_quoted {
        return Some(item.to_string());
    }
    let trimmed = item.trim();
    if trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the elements of an array are the ones the text PostgreSQL writes it in carries,
    /// with a quoted element kept exactly and an unquoted `NULL` read as the null element.
    ///
    /// The rows span what the syntax generalises over: the element count (none, one, several),
    /// the quoting, a separator and a brace inside a quoted element, an escaped quote, the
    /// null element, the whitespace around an unquoted element, a nested dimension, and a
    /// value that is no array text at all.
    #[test]
    fn an_arrays_elements_are_the_ones_its_text_carries() {
        let rows: &[(&str, &str, Vec<Option<&str>>)] = &[
            ("an empty array", "{}", vec![]),
            ("one element", "{alice}", vec![Some("alice")]),
            (
                "several elements",
                "{alice,bob,carol}",
                vec![Some("alice"), Some("bob"), Some("carol")],
            ),
            (
                "a quoted element carrying the separator",
                "{\"a,b\",c}",
                vec![Some("a,b"), Some("c")],
            ),
            (
                "a quoted element carrying a brace",
                "{\"{x}\",y}",
                vec![Some("{x}"), Some("y")],
            ),
            (
                "an escaped quote inside an element",
                "{\"say \\\"hi\\\"\"}",
                vec![Some("say \"hi\"")],
            ),
            (
                "the null element beside a value",
                "{alice,NULL}",
                vec![Some("alice"), None],
            ),
            (
                "the null element spelled as a quoted value",
                "{\"NULL\"}",
                vec![Some("NULL")],
            ),
            (
                "whitespace around unquoted elements",
                "{ 1 , 2 }",
                vec![Some("1"), Some("2")],
            ),
            (
                "an empty unquoted element beside a value",
                "{alice,}",
                vec![Some("alice"), Some("")],
            ),
            (
                "a nested dimension",
                "{{1,2},{3,4}}",
                vec![Some("{1,2}"), Some("{3,4}")],
            ),
            (
                "a value that is no array text",
                "alice",
                vec![Some("alice")],
            ),
            // Malformed array text: read as the one element it is, rather than as an array.
            (
                "a brace left unclosed",
                "{alice,bob",
                vec![Some("{alice,bob")],
            ),
            (
                "a quote left open",
                "{\"alice,bob}",
                vec![Some("alice,bob")],
            ),
            ("an empty value", "", vec![Some("")]),
        ];
        for (case, written, expected) in rows {
            let read = elements_of(written);
            let read: Vec<Option<&str>> = read.iter().map(Option::as_deref).collect();
            assert_eq!(
                &read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: a quantified predicate is rewritten into the engine call that applies the
    /// comparison to the array's elements — and the subquery form into the membership
    /// predicate PostgreSQL defines it as.
    ///
    /// The rows span what the rule generalises over: the quantifier (`ANY`, its `SOME`
    /// spelling, `ALL`), the comparison operator, and the three shapes the right-hand side
    /// takes (a bound parameter, a constructed array, a subquery).
    #[test]
    fn a_quantified_predicate_becomes_the_comparison_over_its_elements() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "equality over a bound array",
                "SELECT 1 WHERE rolname = ANY($1)",
                Some("SELECT 1 WHERE pg_quantified_array(rolname, '=', 'any', $1)"),
            ),
            (
                "the SOME spelling",
                "SELECT 1 WHERE rolname = SOME($1)",
                Some("SELECT 1 WHERE pg_quantified_array(rolname, '=', 'any', $1)"),
            ),
            (
                "inequality over every element",
                "SELECT 1 WHERE rolname <> ALL($1)",
                Some("SELECT 1 WHERE pg_quantified_array(rolname, '<>', 'all', $1)"),
            ),
            (
                "an ordering comparison",
                "SELECT 1 WHERE n > ANY($1)",
                Some("SELECT 1 WHERE pg_quantified_array(n, '>', 'any', $1)"),
            ),
            (
                "a constructed array",
                "SELECT 1 WHERE n = ANY(ARRAY[1, 2, 3])",
                Some("SELECT 1 WHERE pg_quantified_values(n, '=', 'any', 1, 2, 3)"),
            ),
            (
                "the subquery form, which is the membership predicate",
                "SELECT 1 WHERE n = ANY(SELECT id FROM t)",
                Some("SELECT 1 WHERE n IN (SELECT id FROM t)"),
            ),
            (
                "the negated subquery form",
                "SELECT 1 WHERE n <> ALL(SELECT id FROM t)",
                Some("SELECT 1 WHERE n NOT IN (SELECT id FROM t)"),
            ),
            // An ordering comparison against a subquery is left for the engine: this server
            // puts no predicate of its own in its place.
            ("an ordering comparison over a subquery", "SELECT 1 WHERE n > ANY(SELECT id FROM t)", None),
            // And a statement carrying no quantified predicate at all.
            ("a plain comparison", "SELECT 1 WHERE n = 2", None),
        ];
        for (case, sql, expected) in rows {
            let rewritten = super::super::postgres_expressions(
                super::super::super::EngineWire::Postgres,
                sql,
            );
            assert_eq!(
                rewritten.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {rewritten:?}"
            );
        }
    }

    /// One row of the table below: the case, the value on the left, the comparison operator,
    /// the quantifier, the array's elements (`None` for the null element) and the truth the
    /// predicate carries (`None` for SQL NULL).
    type TruthRow<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Vec<Option<&'a str>>,
        Option<i64>,
    );

    /// RULE: the predicate's truth is PostgreSQL's three-valued logic over the elements —
    /// `ANY` holds where one comparison does, `ALL` where every one does, and the answer is
    /// unknown where nothing settled it and an element was unknown.
    ///
    /// The rows span what the rule generalises over: the quantifier, the operator, a match at
    /// each position, no match at all, the empty array, a null element with and without a
    /// settling comparison, and numbers given as text (which order as numbers, not as digits).
    #[test]
    fn the_predicates_truth_is_the_three_valued_logic_over_the_elements() {
        let rows: &[TruthRow<'_>] = &[
            ("a match", "bob", "=", "any", vec![Some("alice"), Some("bob")], Some(1)),
            ("no match", "carol", "=", "any", vec![Some("alice"), Some("bob")], Some(0)),
            ("an empty array under ANY", "bob", "=", "any", vec![], Some(0)),
            ("an empty array under ALL", "bob", "<>", "all", vec![], Some(1)),
            (
                "every element differs",
                "carol",
                "<>",
                "all",
                vec![Some("alice"), Some("bob")],
                Some(1),
            ),
            (
                "one element matches, so not all differ",
                "bob",
                "<>",
                "all",
                vec![Some("alice"), Some("bob")],
                Some(0),
            ),
            (
                "a null element with a match is still a match",
                "bob",
                "=",
                "any",
                vec![None, Some("bob")],
                Some(1),
            ),
            (
                "a null element with no match is unknown",
                "carol",
                "=",
                "any",
                vec![None, Some("bob")],
                None,
            ),
            (
                "a null element under ALL with a failing comparison",
                "bob",
                "<>",
                "all",
                vec![None, Some("bob")],
                Some(0),
            ),
            (
                "numbers given as text order as numbers",
                "9",
                "<",
                "any",
                vec![Some("10")],
                Some(1),
            ),
            (
                "an ordering comparison that holds for every element",
                "100",
                ">",
                "all",
                vec![Some("9"), Some("10")],
                Some(1),
            ),
        ];
        // The predicate is computed by the engine itself, so the table is driven through a
        // statement the engine plans: the rows the elements make up are the call's arguments.
        let conn = Connection::open_in_memory().expect("an in-memory engine opens");
        register_quantified_functions(&conn).expect("the functions register");
        for (case, left, operator, quantifier, elements, expected) in rows {
            let written: String = elements
                .iter()
                .map(|element| match element {
                    Some(value) => format!("\"{value}\""),
                    None => "NULL".to_string(),
                })
                .collect::<Vec<String>>()
                .join(",");
            let answered: Option<i64> = conn
                .query_row(
                    &format!(
                        "SELECT {ARRAY_FUNCTION}(?1, ?2, ?3, ?4)"
                    ),
                    (left, operator, quantifier, format!("{{{written}}}")),
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("case {case:?}: must answer, got {error}"));
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
            // The same table over the ELEMENTS as arguments, which is the other way an array
            // reaches the engine: one rule, two shapes.
            let placeholders: String = (0..elements.len())
                .map(|index| format!(", ?{}", index + 4))
                .collect();
            let mut arguments: Vec<Option<String>> = vec![
                Some((*left).to_string()),
                Some((*operator).to_string()),
                Some((*quantifier).to_string()),
            ];
            arguments.extend(elements.iter().map(|element| element.map(str::to_string)));
            let as_values: Option<i64> = conn
                .query_row(
                    &format!("SELECT {VALUES_FUNCTION}(?1, ?2, ?3{placeholders})"),
                    rusqlite::params_from_iter(arguments),
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("case {case:?}: must answer, got {error}"));
            assert_eq!(
                as_values, *expected,
                "case {case:?}: over the elements themselves, expected {expected:?}, got \
                 {as_values:?}"
            );
        }
    }
}

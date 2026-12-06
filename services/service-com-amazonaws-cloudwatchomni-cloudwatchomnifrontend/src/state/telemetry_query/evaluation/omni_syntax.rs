// SPDX-License-Identifier: CC0-1.0

//! The FORMS of the telemetry query language that the engine under [`super`] has no
//! production for, and the ARITHMETIC fault that engine has no answer for.
//!
//! The language a `queryString` is written in carries expressions the engine under [`super`]
//! (SQLite) cannot run as written:
//!
//! * an ARRAY written out, `make_array(<v1>, …, <vn>)` — the engine's own library has no
//!   function of that name, so the run failed on a projection the service answers rows for;
//! * that array expanded into ROWS from a select list, `SELECT unnest(<array>) AS v FROM …` —
//!   one row per element, which the engine has no scalar reading of at all;
//! * a relative window, `now() - INTERVAL '1' HOUR` — the engine's grammar has no interval
//!   literal, so the whole statement failed to parse.
//!
//! What this module does is name each of those in a production the engine DOES have, over the
//! same operands, so what the engine computes is what the language asks for: the array becomes
//! the document this engine carries a collection as, its expansion becomes the rows the
//! engine's own table function reads out of that document — one row per element, in the same
//! order, under the column name the select list's own alias gives it — and the interval
//! becomes the count of nanoseconds it is, which is the unit the instant field a window is
//! bounded on carries ([`super::TELEMETRY_INSTANT_FIELD`]).
//!
//! It also puts back the one arithmetic FAULT the engine absorbs: a division or a remainder
//! whose divisor is zero is no value at all, and the engine answers NULL for it, which is
//! indistinguishable from a value the statement computed. The divisor is wrapped in a check
//! that FAILS the run instead, so a statement that faults while it runs is reported as the
//! failure it is rather than as a clean success.
//!
//! The rewrite is on the PARSE — the statement is re-rendered from the tree it changed, so
//! nothing is spliced into the submitted text, and a statement carrying none of these forms is
//! handed to the engine exactly as it was admitted.
//!
//! Nothing here bounds the rows an expansion names, and nothing needs to: a statement can
//! already ask the engine to count rows out for itself — a recursive common table expression is
//! a statement of both languages — so those rows are counted under exactly the bounds that hold
//! every other run ([`super::MAX_RESULT_ROWS`], [`super::MAX_RESULT_BYTES`], the deadline and
//! the step budget [`super::projected_rows`] arms, and the heap and page limits the database is
//! opened with). The two engine names the rewriting needs admitted are a pure computation over
//! the values they are handed: neither reaches a file, a host or anything but this run's own
//! database, which is what lets the authorizer stay default-deny around them.

use std::ops::ControlFlow;

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::rusqlite::Connection;
use ::sqlparser::ast::{
    BinaryOperator, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList,
    FunctionArguments, Ident, Interval, ObjectName, ObjectNamePart, Query, Select, SelectItem,
    SetExpr, Statement, TableWithJoins, Value as SqlValue, VisitMut, VisitorMut,
};

/// How the query language writes an ARRAY out: the constructor over the elements it holds.
const ARRAY_CONSTRUCTOR: &str = "make_array";

/// How the same language expands one array into ROWS, one row per element.
const ROW_EXPANSION: &str = "unnest";

/// The engine's own constructor of the document it carries a collection as, which is what an
/// array written out becomes.
const ARRAY_DOCUMENT: &str = "json_array";

/// The engine's own table function over that document, which is what reads one row per element.
const ARRAY_ELEMENTS: &str = "json_each";

/// The column that table function carries one element in.
const ELEMENT_COLUMN: &str = "value";

/// The name the check on a divisor is registered and called under.
///
/// It carries the prefix every name this module puts in a statement of its own carries, so it
/// is no name of the query language itself.
const NONZERO_DIVISOR: &str = "__omni_nonzero_divisor";

/// What one expanded array is named as a relation of the statement, with the ordinal that tells
/// one expansion from the next appended.
const EXPANSION_RELATION: &str = "__omni_unnest_";

/// The functions this module needs the engine to admit: the check it registers, and the
/// engine's own readings of the document an array is carried as that the rewriting below names.
///
/// `json_array` is already one of the functions `services/common` names as permitted, so only
/// the two names that list does not carry are here.
pub(super) const ENGINE_FUNCTIONS: &[&str] = &[NONZERO_DIVISOR, ARRAY_ELEMENTS];

/// What a run that divided by zero records.
///
/// Nothing of it reaches a caller — `GetTelemetryQueryResults` reports a failed run as its
/// `status` and carries no message — so this is what the run is logged as.
const DIVISION_BY_ZERO: &str = "a division by zero is no value";

/// How many nanoseconds each unit of a relative window counts in.
///
/// Every unit here is a FIXED count of nanoseconds, which is what an interval can be read as at
/// all: a unit of calendar length (a month, a year) is not one, so an interval written in it is
/// left exactly as the statement wrote it.
const UNIT_NANOS: &[(&str, i64)] = &[
    ("nanosecond", 1),
    ("microsecond", 1_000),
    ("millisecond", 1_000_000),
    ("second", 1_000_000_000),
    ("minute", 60 * 1_000_000_000),
    ("hour", 60 * 60 * 1_000_000_000),
    ("day", 24 * 60 * 60 * 1_000_000_000),
    ("week", 7 * 24 * 60 * 60 * 1_000_000_000),
];

/// Register what the rewriting below needs the engine to have of its own: the check that makes
/// a zero divisor fail the run.
///
/// INNOCUOUS, in the engine's own terms — it reaches nothing but the value it is handed — which
/// is what lets a stored view's definition carry it under the untrusted schema a run confines a
/// view's body to.
pub(super) fn register_omni_syntax(connection: &Connection) -> ::rusqlite::Result<()> {
    connection.create_scalar_function(
        NONZERO_DIVISOR,
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_INNOCUOUS,
        divisor_of,
    )
}

/// `statement` with every form of the query language the engine has no production for named
/// where it has one, and every divisor checked.
///
/// The passes run in this order because the second reads what the first wrote: an array is
/// named as the engine's own document BEFORE its expansion is named as the rows the engine
/// reads out of that document.
pub(super) fn as_engine_productions(statement: &mut Statement) {
    let _ = ::sqlparser::ast::visit_expressions_mut(statement, |expression: &mut Expr| {
        if let Some(production) = production_for(expression) {
            *expression = production;
        }
        ControlFlow::<()>::Continue(())
    });
    let mut expansion = RowExpansion { expanded: 0 };
    let _ = VisitMut::visit(statement, &mut expansion);
}

/// The production that names `expression` where the engine has one, and `None` for every other
/// expression — which is left exactly as it was written.
fn production_for(expression: &Expr) -> Option<Expr> {
    match expression {
        // `interval '<n>' <unit>`: the count of nanoseconds it is, which is the unit the field
        // a window is bounded on carries.
        Expr::Interval(interval) => interval_nanos(interval).map(whole_number),
        // `make_array(<v1>, …, <vn>)`: the document this engine carries a collection as, over
        // the same elements.
        Expr::Function(function) if call_named(function, ARRAY_CONSTRUCTOR) => {
            Some(renamed(function, ARRAY_DOCUMENT))
        }
        // `x / y` and `x % y`: the same operator over the same operands, with the divisor
        // checked, so a zero divisor fails the run instead of answering NULL.
        Expr::BinaryOp { left, op, right }
            if divides(op) && !matches!(right.as_ref(), Expr::Function(called) if call_named(called, NONZERO_DIVISOR)) =>
        {
            Some(Expr::BinaryOp {
                left: left.clone(),
                op: op.clone(),
                right: Box::new(call(NONZERO_DIVISOR, vec![right.as_ref().clone()])),
            })
        }
        _ => None,
    }
}

/// Whether a divisor of zero makes `op` no value at all.
fn divides(op: &BinaryOperator) -> bool {
    matches!(op, BinaryOperator::Divide | BinaryOperator::Modulo)
}

/// Replaces each expansion of an array in a select list with a read of the rows the engine's
/// own table function answers for it.
///
/// The expansion is a relation of the statement rather than a value of its select list, which
/// is what makes it ROWS: the elements are crossed with whatever the statement already reads,
/// so a select list that expands an array over a grouping-free sub-select answers one row per
/// element.
#[derive(Debug)]
struct RowExpansion {
    /// How many expansions have been named, so each is one relation of its own.
    expanded: usize,
}

impl VisitorMut for RowExpansion {
    /// The walk never stops early: every select list of the statement is read.
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<Self::Break> {
        self.expand_in(&mut query.body);
        ControlFlow::Continue(())
    }
}

impl RowExpansion {
    /// Expand every select list `body` is built from: each branch of a set operation carries a
    /// select list of its own, and a sub-query is reached by the walk itself.
    fn expand_in(&mut self, body: &mut SetExpr) {
        match body {
            SetExpr::Select(select) => self.expand_select(select),
            SetExpr::SetOperation { left, right, .. } => {
                self.expand_in(left);
                self.expand_in(right);
            }
            _ => {}
        }
    }

    /// Expand every array one select list expands, reading each as one relation of that select.
    fn expand_select(&mut self, select: &mut Select) {
        let mut relations: Vec<TableWithJoins> = Vec::new();
        for item in &mut select.projection {
            let projected = match item {
                SelectItem::UnnamedExpr(expression)
                | SelectItem::ExprWithAlias {
                    expr: expression, ..
                } => expression,
                // A wildcard projects what the relations carry; it expands nothing itself.
                _ => continue,
            };
            let mut replacing = Expansion {
                relations: &mut relations,
                expanded: &mut self.expanded,
            };
            let _ = VisitMut::visit(projected, &mut replacing);
        }
        // Crossed with whatever the select already reads, which is what one row per element of
        // the array means for a statement that also reads a relation.
        select.from.extend(relations);
    }
}

/// Replaces each expansion call it walks with the column the rows of that expansion carry,
/// recording the relation those rows are read from.
struct Expansion<'a> {
    /// The relations the select this expression belongs to then reads.
    relations: &'a mut Vec<TableWithJoins>,
    /// How many expansions have been named in the whole statement.
    expanded: &'a mut usize,
}

impl VisitorMut for Expansion<'_> {
    /// The walk never stops early: every expansion of the expression is named.
    type Break = ();

    fn pre_visit_expr(&mut self, expression: &mut Expr) -> ControlFlow<Self::Break> {
        let Expr::Function(function) = expression else {
            return ControlFlow::Continue(());
        };
        if !call_named(function, ROW_EXPANSION) {
            return ControlFlow::Continue(());
        }
        // One array, read as rows on its own. A call of any other shape is left as the
        // statement wrote it, so the run reports the failure rather than reading other rows.
        let Some(array) = sole_argument(function) else {
            return ControlFlow::Continue(());
        };
        let named = format!("{EXPANSION_RELATION}{}", *self.expanded);
        // The relation is built FIRST: nothing of the select list is replaced unless the rows
        // it would then read are a relation the engine can be handed.
        let Some(relation) = elements_relation(&array, &named) else {
            return ControlFlow::Continue(());
        };
        self.relations.push(relation);
        *self.expanded = self.expanded.saturating_add(1);
        *expression = Expr::CompoundIdentifier(vec![
            Ident::with_quote('"', named),
            Ident::new(ELEMENT_COLUMN),
        ]);
        ControlFlow::Continue(())
    }
}

/// The relation the elements of `array` are read as, named `named`, or `None` when that
/// relation does not read as one.
///
/// Built by READING the relation back, so nothing here depends on how the parser spells a
/// table function's own parts: the engine is handed the tree that reading produced, rendered
/// out with the rest of the statement.
fn elements_relation(array: &Expr, named: &str) -> Option<TableWithJoins> {
    let read = format!(
        "SELECT 1 FROM {ARRAY_ELEMENTS}({array}) AS {}",
        super::quoted(named)
    );
    let Statement::Query(query) = crate::state::one_query_of(&read)? else {
        return None;
    };
    let SetExpr::Select(select) = *query.body else {
        return None;
    };
    select.from.into_iter().next()
}

/// The count of nanoseconds `interval` is, or `None` for an interval that is no fixed count of
/// them — which is left exactly as the statement wrote it.
fn interval_nanos(interval: &Interval) -> Option<i64> {
    // A span written between two units (`'1-2' YEAR TO MONTH`) is a pair of counts rather than
    // one, and both of its units are of calendar length anyway.
    if interval.last_field.is_some() {
        return None;
    }
    let written = written_value(&interval.value)?;
    match &interval.leading_field {
        // `interval '<n>' <unit>`: the count, in the unit the statement named.
        Some(field) => counted_nanos(&written, &field.to_string()),
        // `interval '<n> <unit> …'`: the units are written inside the literal, and a literal
        // may carry several of them.
        None => written_nanos(&written),
    }
}

/// The nanoseconds `count` units of `unit` are, or `None` when either is no such thing.
fn counted_nanos(count: &str, unit: &str) -> Option<i64> {
    let nanos = unit_nanos(unit)?;
    let counted = count.trim();
    if let Ok(whole) = counted.parse::<i64>() {
        return whole.checked_mul(nanos);
    }
    // A fractional count is as much of the unit as it names.
    let fraction = counted.parse::<f64>().ok()?;
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let nanos = (fraction * nanos as f64).trunc();
    (nanos.is_finite() && nanos.abs() < i64::MAX as f64).then_some(nanos as i64)
}

/// The nanoseconds a literal that carries its own units is — `'90 minutes'`, `'1 day 2 hours'`
/// — or `None` when it carries none, or one this reading has no fixed count for.
fn written_nanos(written: &str) -> Option<i64> {
    let mut parts = written.split_whitespace();
    let mut nanos: i64 = 0;
    let mut read = 0usize;
    while let Some(count) = parts.next() {
        let unit = parts.next()?;
        nanos = nanos.checked_add(counted_nanos(count, unit)?)?;
        read = read.saturating_add(1);
    }
    (read > 0).then_some(nanos)
}

/// How many nanoseconds one `unit` is, read without regard to case or to the plural the
/// statement may have written it in, and `None` for a unit that is no fixed count of them.
fn unit_nanos(unit: &str) -> Option<i64> {
    let folded = unit.trim().to_ascii_lowercase();
    let singular = folded.strip_suffix('s').unwrap_or(folded.as_str());
    UNIT_NANOS
        .iter()
        .find(|(named, _)| *named == singular)
        .map(|(_, nanos)| *nanos)
}

/// The value a literal is written as, as the text of it: a number, or the text a quoted literal
/// spells, either of which an interval's count may be written as.
fn written_value(expression: &Expr) -> Option<String> {
    match expression {
        Expr::Value(value) => match &value.value {
            SqlValue::Number(digits, _) => Some(digits.clone()),
            SqlValue::SingleQuotedString(text) | SqlValue::DoubleQuotedString(text) => {
                Some(text.clone())
            }
            _ => None,
        },
        Expr::UnaryOp {
            op: ::sqlparser::ast::UnaryOperator::Minus,
            expr,
        } => written_value(expr).map(|written| format!("-{}", written.trim())),
        Expr::UnaryOp {
            op: ::sqlparser::ast::UnaryOperator::Plus,
            expr,
        } => written_value(expr),
        Expr::Nested(inner) => written_value(inner),
        _ => None,
    }
}

/// `nanos` as the whole number the engine is handed in the interval's place.
fn whole_number(nanos: i64) -> Expr {
    Expr::Value(SqlValue::Number(nanos.to_string(), false).with_empty_span())
}

/// Whether `function` is a call of `named`, which a statement may spell in any case.
fn call_named(function: &Function, named: &str) -> bool {
    function
        .name
        .0
        .last()
        .and_then(ObjectNamePart::as_ident)
        .is_some_and(|ident| ident.value.eq_ignore_ascii_case(named))
}

/// `function` as a call of `named` instead, over the arguments it already carries.
fn renamed(function: &Function, named: &str) -> Expr {
    let mut renamed = function.clone();
    renamed.name = ObjectName(vec![ObjectNamePart::Identifier(Ident::new(named))]);
    Expr::Function(renamed)
}

/// The ONE argument `function` was called over, or `None` for a call of any other shape.
fn sole_argument(function: &Function) -> Option<Expr> {
    let FunctionArguments::List(FunctionArgumentList { args, .. }) = &function.args else {
        return None;
    };
    match args.as_slice() {
        [FunctionArg::Unnamed(FunctionArgExpr::Expr(argument))] => Some(argument.clone()),
        _ => None,
    }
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

/// The divisor one call was handed, and a FAILURE where that divisor is zero.
///
/// A zero divisor is no value at all, which is what the engine answers NULL for: a run that
/// divides by zero has faulted, and the run is reported as the failure it is rather than as a
/// row whose column the NULL dropped. Every other value is handed back exactly as it came, so
/// the engine's own division is what computes the quotient.
fn divisor_of(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let divisor = context.get_raw(0);
    if numeric_zero(divisor) {
        return Err(::rusqlite::Error::UserFunctionError(
            DIVISION_BY_ZERO.into(),
        ));
    }
    Ok(match divisor {
        // NULL divides into NULL rather than faulting: an absent value is not a zero.
        ValueRef::Null => Value::Null,
        ValueRef::Integer(whole) => Value::Integer(whole),
        ValueRef::Real(approximate) => Value::Real(approximate),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    })
}

/// Whether one value is the number zero, in whichever class the engine holds it.
fn numeric_zero(value: ValueRef<'_>) -> bool {
    match value {
        ValueRef::Null => false,
        ValueRef::Integer(whole) => whole == 0,
        ValueRef::Real(approximate) => approximate == 0.0,
        // Text that spells a number is that number; text that spells none is no zero.
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes)
            .trim()
            .parse::<f64>()
            .is_ok_and(|spelled| spelled == 0.0),
    }
}

#[cfg(test)]
mod tests;

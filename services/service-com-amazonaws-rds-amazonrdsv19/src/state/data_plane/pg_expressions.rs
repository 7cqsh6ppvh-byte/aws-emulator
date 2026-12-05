// SPDX-License-Identifier: CC0-1.0

//! The PostgreSQL EXPRESSION FORMS the embedded engine has no grammar for, computed by the
//! engine through functions of this server's own.
//!
//! PostgreSQL's expression grammar carries forms the SQL this engine (SQLite) reads does not:
//! a comparison QUANTIFIED over an array (`<value> = ANY (<array>)`, which is how every
//! driver binds a list of values to one placeholder) and an INTERVAL value with the
//! arithmetic over it (`<instant> + interval '1 month'`, which is how a client shifts a
//! timestamp). A session on the PostgreSQL wire that sends one of them is sending ordinary
//! application SQL, so each is EVALUATED rather than refused.
//!
//! Each form is rewritten into a call of a function this server registers on the engine's own
//! connection, so the engine plans and runs the statement like any other and nothing is
//! answered from the statement's text:
//!
//! * [`array`] — the ARRAY forms: the constructor, a subscript of one, the concatenation of
//!   one and the length of a dimension of one;
//! * [`quantified`] — the quantified comparison, over the elements of the array its right
//!   side names;
//! * [`interval`] — the `interval` type: the value a literal denotes, its text form, the
//!   instant that shifting another instant by it gives, and the span between two instants;
//! * [`extract`] — `EXTRACT(<field> FROM <source>)`, one field of a timestamp or of an
//!   interval;
//! * [`timestamptz`] — a value cast to `timestamp with time zone`: the instant its text names,
//!   rendered in the zone the session reads the clock in;
//! * [`jsonb`] — the JSON reads whose answer the engine words differently: a read as text, and
//!   the path operators.
//!
//! The rewriting runs over the statement's PARSE ([`postgres_expressions`]), reading the
//! statement as the CLIENT wrote it — before the session's own values are substituted and
//! before either dialect's syntax is rendered for the engine
//! ([`super::wire_session`]) — because what each form MEANS is decided by the types the
//! statement states: `'…'::timestamptz - '…'::timestamptz` is the span between two instants,
//! while the same operator over two numbers is arithmetic. Working over the parse is also what
//! keeps every operator's own precedence, so no form is matched in the statement's text. A
//! statement the parser does not read, or one carrying none of these forms, is handed to the
//! engine exactly as it was and the engine's own refusal is what the client is told.

use std::sync::{Arc, Mutex};

use sqlparser::ast::Expr;
use sqlparser::dialect::GenericDialect;

use super::sql_engine::{EngineError, ServerView};

/// The ARRAY forms: the constructor, a subscript, the concatenation and a dimension's length.
pub mod array;
/// `EXTRACT(<field> FROM <source>)`: one field of a timestamp or of an interval.
pub mod extract;
/// DATE arithmetic: `<date> + <integer>` and `<date> - <integer>`, the date shifted by that
/// many days.
pub mod date_arithmetic;
/// The `interval` type: the value a PostgreSQL interval literal denotes, and the arithmetic
/// over it.
pub mod interval;
/// The JSON operators the embedded engine words differently: a read AS TEXT and the path
/// forms.
pub mod jsonb;
/// A comparison QUANTIFIED over an array: `<value> <operator> ANY | SOME | ALL (<array>)`.
pub mod quantified;
/// A value cast to `timestamp with time zone`: the instant its text names, in the session's
/// own zone.
pub mod timestamptz;

/// Whether `function` is one of the engine functions this module's rewriting puts in a
/// statement's place, which is what admits it on the engine's connection
/// ([`super::sql_engine`]'s authorizer).
#[must_use]
pub fn is_engine_function(function: &str) -> bool {
    array::is_array_function(function)
        || quantified::is_quantified_function(function)
        || interval::is_interval_function(function)
        || extract::is_extract_function(function)
        || timestamptz::is_timestamptz_function(function)
        || jsonb::is_jsonb_function(function)
        || date_arithmetic::is_date_function(function)
}

/// The type the wire reports for a column one of those functions produced; `None` for a name
/// that is not one of them. Read by [`super::pg_server::function_result_type`], which is the
/// one place a computed column's type is decided.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    if quantified::is_quantified_function(function) {
        // A quantified comparison is a predicate: PostgreSQL answers one with a `boolean`.
        return Some("boolean");
    }
    if interval::is_interval_function(function) {
        return interval::function_result_type(function);
    }
    if let Some(named) = extract::function_result_type(function) {
        return Some(named);
    }
    if let Some(named) = jsonb::function_result_type(function) {
        return Some(named);
    }
    if let Some(named) = array::function_result_type(function) {
        return Some(named);
    }
    if let Some(named) = date_arithmetic::function_result_type(function) {
        return Some(named);
    }
    timestamptz::function_result_type(function)
}

/// The type a computed column that is a call of one of the ARRAY-valued functions is described
/// under, read off the value it produced; `None` for every other function.
///
/// An array's type is the array of its ELEMENTS' type, which no declaration of this engine
/// carries, so it is the one computed type decided by the value rather than by the function
/// alone — see [`array::array_column_type`], and `super::sql_engine`, which reads this where it
/// describes a statement's columns.
#[must_use]
pub fn array_column_type(function: &str, written: &str) -> Option<&'static str> {
    array::array_column_type(function, written)
}

/// Register every function this module's rewriting names on `conn`.
///
/// `view` is what the functions whose answer depends on the SESSION read it from — the zone a
/// value cast to `timestamptz` is rendered in ([`timestamptz`]) — which is the same view every
/// other server function of this endpoint answers from.
pub fn register_expression_functions(
    conn: &::rusqlite::Connection,
    view: &Arc<Mutex<ServerView>>,
) -> Result<(), EngineError> {
    array::register_array_functions(conn)?;
    quantified::register_quantified_functions(conn)?;
    interval::register_interval_functions(conn)?;
    extract::register_extract_function(conn)?;
    jsonb::register_jsonb_functions(conn)?;
    date_arithmetic::register_date_functions(conn)?;
    timestamptz::register_timestamptz_function(conn, view)
}

/// The statement with its PostgreSQL expression forms written as the calls this server
/// serves them by, or `None` for a statement that carries none — which is handed to the
/// embedded engine exactly as it was.
///
/// Only a session on the PostgreSQL wire is rewritten: the forms are that family's grammar,
/// and a MySQL session that sends one is sending a statement its own server would not read.
///
/// TWO passes over one parse, because two of the forms CONSUME an array constructor as part of
/// their own: a comparison quantified over `ARRAY[…]` takes the constructor's elements as its
/// own arguments ([`quantified`]), and a JSON path written as one takes them as the path's keys
/// ([`jsonb`]). The visitor reaches an expression's operands BEFORE the expression itself, so
/// the array forms are applied in a pass of their own AFTER every other form has had the
/// client's own constructor to read.
///
/// The passes share one budget, bounded in the statement's size and in how many nodes they
/// replace ([`MAX_REWRITTEN_BYTES`], [`MAX_REWRITES`]), so no statement can make them render a
/// subtree without limit — and a statement past either bound is handed over AS IT WAS rather
/// than rewritten in part.
#[must_use]
pub fn postgres_expressions(wire: super::EngineWire, sql: &str) -> Option<String> {
    if wire != super::EngineWire::Postgres
        || sql.len() > MAX_REWRITTEN_BYTES
        || !carries_one_of_the_forms(sql)
    {
        return None;
    }
    let mut statements = sqlparser::parser::Parser::parse_sql(&GenericDialect {}, sql).ok()?;
    let [statement] = statements.as_mut_slice() else {
        return None;
    };
    let mut budget = Budget::default();
    apply(statement, &mut budget, rewrite);
    if !budget.exhausted {
        apply(statement, &mut budget, array::rewritten);
    }
    // A statement whose rewriting would cost more than this pass serves is handed to the
    // engine AS IT WAS: a statement rewritten in part is neither the client's own statement
    // nor one this server serves.
    if budget.exhausted {
        return None;
    }
    budget.rewritten.then(|| statement.to_string())
}

/// Replace every node of `statement` that `written` answers for, out of `budget`.
fn apply(
    statement: &mut sqlparser::ast::Statement,
    budget: &mut Budget,
    written: fn(&Expr) -> Option<Expr>,
) {
    let _ = sqlparser::ast::visit_expressions_mut(statement, |expr| {
        // The visitor reaches every expression of the statement, so the budget is what ends
        // the pass: once it is spent nothing more is rendered or parsed.
        if budget.exhausted {
            return std::ops::ControlFlow::Break(());
        }
        if let Some(written) = written(expr) {
            if budget.spend() {
                *expr = written;
            }
        }
        std::ops::ControlFlow::<()>::Continue(())
    });
}

/// Whether `sql` could carry one of the forms this pass rewrites at all: a statement that
/// names neither a quantifier nor a date or time type pays nothing for being asked.
///
/// The words are read case-insensitively and may also appear as an identifier or inside a
/// literal, which is why this only decides whether to PARSE: what is rewritten is decided by
/// the parse and never by the text.
fn carries_one_of_the_forms(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    [
        "ANY", "SOME", "ALL", "INTERVAL", "TIMESTAMP", "DATE", "NOW", "EXTRACT", "JSON", "->",
        "#>", "@>", "<@", "ARRAY",
    ]
    .iter()
    .any(|word| upper.contains(word))
}

/// The most BYTES of statement this pass reads. Past it the statement is handed to the engine
/// as the client wrote it: the same ceiling the exact-decimal pass reads a statement under.
const MAX_REWRITTEN_BYTES: usize = 16 * 1024;

/// How many nodes one statement's rewriting may replace. Each replacement renders the
/// operands it carries, so this is what bounds the work one statement can ask of the pass — and
/// a statement carrying more forms than this is handed over unrewritten rather than rewritten
/// in part.
const MAX_REWRITES: usize = 256;

/// What the pass has left to spend, and whether it has changed anything.
#[derive(Debug, Default)]
struct Budget {
    /// How many nodes have been replaced.
    rewrites: usize,
    /// Whether the statement differs from the one that was parsed, which is what decides
    /// whether it is re-rendered at all.
    rewritten: bool,
    /// Whether a form was reached that the budget had nothing left to replace, which ends the
    /// pass and leaves the statement as it was.
    exhausted: bool,
}

impl Budget {
    /// Take one replacement off the budget, answering whether there was one to take.
    fn spend(&mut self) -> bool {
        if self.rewrites >= MAX_REWRITES {
            self.exhausted = true;
            return false;
        }
        self.rewrites += 1;
        self.rewritten = true;
        true
    }
}

/// The form `expr` is, as the call this server computes it by, or `None` for every other
/// expression. The forms are independent of each other, so each node is decided on its own.
///
/// The ARRAY forms are NOT here: they are applied in a pass of their own
/// ([`postgres_expressions`]), after the forms that read an array constructor of their own.
fn rewrite(expr: &Expr) -> Option<Expr> {
    quantified::rewritten(expr)
        // The DATE operators come first among the arithmetic ones: `<date> + <integer>` is the
        // date shifted by days ([`date_arithmetic`]), while the interval arithmetic below
        // decides the `+` and `-` of an instant and a SPAN — which a whole number is not.
        .or_else(|| date_arithmetic::rewritten(expr))
        .or_else(|| interval::rewritten(expr))
        .or_else(|| extract::rewritten(expr))
        .or_else(|| timestamptz::rewritten(expr))
        .or_else(|| jsonb::rewritten(expr))
}

/// One call of `function` over `arguments`, built by parsing it — the same construction the
/// exact-decimal pass builds its calls with, so a replacement that would not parse leaves the
/// statement as it was.
fn call(function: &str, arguments: &[String]) -> Option<Expr> {
    parsed(&format!("{function}({})", arguments.join(", ")))
}

/// The expression `sql` spells, or `None` where it does not parse as one.
fn parsed(sql: &str) -> Option<Expr> {
    sqlparser::parser::Parser::new(&GenericDialect {})
        .try_with_sql(sql)
        .ok()?
        .parse_expr()
        .ok()
}

/// `value` as a SQL TEXT literal, with the quotes inside it doubled, so a value this pass
/// carries into a statement reaches the engine as one literal whatever it contains.
fn text_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The engine's own refusal, carrying the sentence a client reads — the form a function
/// registered on the engine's connection reports a condition in.
fn failed(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a statement is rewritten only where its PARSE carries one of these forms, and a
    /// statement that carries none is handed to the engine exactly as it was.
    ///
    /// The rows span what the rule generalises over: which form it is, where in the statement
    /// it sits, and the three ways a statement can mention one of the words without using the
    /// form (an identifier, a string literal, a function of its own name).
    #[test]
    fn only_a_statement_whose_parse_carries_one_of_the_forms_is_rewritten() {
        let rows: &[(&str, &str, bool)] = &[
            ("a quantified comparison over a parameter", "SELECT 1 WHERE 'a' = ANY($1)", true),
            (
                "an interval added to an instant",
                "SELECT '2024-01-31 00:00:00+00'::timestamptz + interval '1 month'",
                true,
            ),
            (
                "the span between two instants",
                "SELECT '2024-01-02'::timestamptz - '2024-01-01'::timestamptz",
                true,
            ),
            ("an interval on its own", "SELECT interval '2 days'", true),
            ("a column named all", "SELECT all_rows FROM t", false),
            ("a literal naming a quantifier", "SELECT 'ANY' AS label", false),
            ("a statement carrying neither form", "SELECT count(*) FROM t", false),
        ];
        for (case, sql, expected) in rows {
            let rewritten = postgres_expressions(super::super::EngineWire::Postgres, sql);
            assert_eq!(
                rewritten.is_some(),
                *expected,
                "case {case:?}: expected rewritten={expected}, got {rewritten:?}"
            );
        }
    }

    /// RULE: the forms are the PostgreSQL family's grammar, so a session on the MySQL wire is
    /// never rewritten — its own server would not read them either.
    #[test]
    fn a_mysql_session_is_handed_its_statement_as_it_was() {
        for sql in [
            "SELECT 1 WHERE 'a' = ANY($1)",
            "SELECT now() + interval '1 month'",
        ] {
            let rewritten = postgres_expressions(super::super::EngineWire::MySql, sql);
            assert_eq!(
                rewritten, None,
                "case {sql:?}: a MySQL session keeps its statement, got {rewritten:?}"
            );
        }
    }

    /// RULE: a statement whose rewriting would cost more than the pass serves is left as it
    /// was rather than rewritten in part — the bound is the pass's, and a statement past it
    /// is the engine's to answer.
    #[test]
    fn a_statement_past_the_bound_is_left_as_it_was() {
        let long = format!(
            "SELECT 1 WHERE 'a' = ANY($1) AND '{}' = 'x'",
            "p".repeat(MAX_REWRITTEN_BYTES)
        );
        let rewritten = postgres_expressions(super::super::EngineWire::Postgres, &long);
        assert_eq!(
            rewritten, None,
            "a statement longer than the pass reads is left as it was, got {rewritten:?}"
        );
        // And one carrying more forms than the pass replaces: every one of them is the
        // engine's to answer, not the first few.
        let forms = |count: usize| {
            format!(
                "SELECT 1 WHERE {}",
                std::iter::repeat_n("'a' = ANY($1)", count)
                    .collect::<Vec<&str>>()
                    .join(" AND ")
            )
        };
        let rewritten =
            postgres_expressions(super::super::EngineWire::Postgres, &forms(MAX_REWRITES + 1));
        assert_eq!(
            rewritten, None,
            "a statement carrying more forms than the pass replaces is left as it was, got \
             {rewritten:?}"
        );
        // The same statement one form shorter is inside the bound, which is what makes the
        // case above the bound's doing and not the parser's.
        let inside = postgres_expressions(super::super::EngineWire::Postgres, &forms(MAX_REWRITES));
        assert!(
            inside.is_some_and(|rewritten| !rewritten.contains("ANY")),
            "a statement inside the bound is rewritten whole"
        );
    }
}

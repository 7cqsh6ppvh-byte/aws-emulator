// SPDX-License-Identifier: CC0-1.0

//! The `TRY_CAST` form of a cast: the one that answers NULL rather than failing the query.
//!
//! Athena's SQL is Trino's, which has two ways of reading a value to another type: `CAST`,
//! which fails the query on a value it cannot read, and `try_cast`, which answers NULL for it —
//! `try_cast('abc' AS integer)` is NULL and `try_cast('42' AS integer)` is 42. The engine under
//! [`super`] (SQLite) has no such production at all: its grammar reads `try_cast` as a call of a
//! function named `try_cast` and then finds the `AS` of a cast where an argument should stand,
//! so a statement AWS answers was refused as text that is not SQL.
//!
//! What this module does is name the same reading where the engine HAS a production for it: the
//! `TRY_CAST` becomes the plain `CAST` the engine takes, with the value JUDGED first by the
//! reading that answers NULL for a value the type does not hold — the NULL-answering half of
//! the checked numeric cast ([`super::strict_casts`]) and of the date/time cast
//! ([`super::temporal_casts`]), each of which this rewriting calls rather than repeating.
//!
//! The rewrite is on the PARSE — the statement is re-rendered from the tree it changed, so
//! nothing is spliced into the submitted text — and it keeps the cast's own type where it was,
//! so what a result set reports about the column's type is the type the cast named
//! ([`super::projection`]).
//!
//! A cast to a type neither reading covers (a character or a binary type) becomes the plain
//! `CAST` on its own: this engine's own cast to one of those reads every value and fails on
//! none, which is exactly what the `TRY_CAST` form asks for.

use ::sqlparser::ast::{CastKind, Expr};
use std::ops::ControlFlow;

use super::strict_casts::{self, CAST_ARGUMENT_OR_NULL_FUNCTION};
use super::temporal_casts::{self, Unreadable};
use crate::state::catalog_sql::statement::parse_statements;

/// `sql` with every `TRY_CAST` named where the engine has a production for it, or `None` when
/// the statement carries none — in which case the submitted text is what the engine runs.
pub(super) fn as_casts(sql: &str) -> Option<String> {
    // Nothing to name where the text carries no such cast: the check is on the submitted text,
    // so a statement carrying none is not parsed again here. Both spellings Trino's grammar
    // takes carry the word.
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
        if let Some(named) = named_in_the_engines_grammar(expression) {
            *expression = named;
            rewritten = true;
        }
        ControlFlow::<()>::Continue(())
    });
    rewritten.then(|| statement.to_string())
}

/// `expression` named where the engine's own grammar has a production for it, where it is a
/// `TRY_CAST`, and `None` for every other expression — which is left exactly as it was written.
fn named_in_the_engines_grammar(expression: &Expr) -> Option<Expr> {
    let Expr::Cast {
        kind,
        expr,
        data_type,
        format,
    } = expression
    else {
        return None;
    };
    // The two forms that answer NULL rather than failing, which is what they are FOR.
    if !matches!(kind, CastKind::TryCast | CastKind::SafeCast) {
        return None;
    }
    let argument = expr.as_ref().clone();
    // A date/time type is read by the date/time reading, which answers the whole value the text
    // names rather than this engine's numeric reading of it.
    if let Some((target, digits)) = temporal_casts::temporal_target(data_type) {
        return Some(temporal_casts::call_of(
            target,
            digits,
            argument,
            Unreadable::Null,
        ));
    }
    // A number or a boolean is judged first, so the engine's own cast never reads a value that
    // type does not hold; every other type is read by that cast alone, which fails on nothing.
    let judged = match strict_casts::checked_target(data_type) {
        Some(named) => strict_casts::call_of(CAST_ARGUMENT_OR_NULL_FUNCTION, named, argument),
        None => argument,
    };
    Some(Expr::Cast {
        kind: CastKind::Cast,
        expr: Box::new(judged),
        data_type: data_type.clone(),
        format: format.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a `TRY_CAST` is named where the engine has a production for it, with the value
    /// judged first by the reading that answers NULL for one the type does not hold; a cast
    /// that fails on a value it cannot read is left exactly as it was.
    ///
    /// The rows differ along the type the cast names, the spelling of the form, where in the
    /// statement it stands, and whether there is such a cast at all.
    #[test]
    fn a_try_cast_is_named_where_the_engine_has_a_production_for_it() {
        // (case, the statement submitted, what the engine must be handed: `None` for the text
        // as written)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            ("no cast at all", "SELECT 1 AS one", None),
            (
                "a cast that fails on a value it cannot read",
                "SELECT CAST(label AS integer) FROM \"t\"",
                None,
            ),
            (
                "a try-cast to a 32-bit number",
                "SELECT TRY_CAST('abc' AS integer) AS bad",
                Some(
                    "SELECT CAST(__athena_cast_argument_or_null('INT', 'abc') AS INTEGER) AS bad",
                ),
            ),
            (
                "a try-cast of a value the type does hold",
                "SELECT TRY_CAST('42' AS integer) AS good",
                Some(
                    "SELECT CAST(__athena_cast_argument_or_null('INT', '42') AS INTEGER) AS good",
                ),
            ),
            (
                "a try-cast to a boolean",
                "SELECT TRY_CAST(label AS boolean) FROM \"t\"",
                Some(
                    "SELECT CAST(__athena_cast_argument_or_null('BOOLEAN', label) AS BOOLEAN) \
                     FROM \"t\"",
                ),
            ),
            (
                "a try-cast to a calendar day, read by the date/time reading",
                "SELECT TRY_CAST(label AS date) FROM \"t\"",
                Some("SELECT __athena_temporal_try_cast('date', 0, label) FROM \"t\""),
            ),
            (
                "a try-cast to a character type, which this engine's cast fails on nothing for",
                "SELECT TRY_CAST(id AS varchar) FROM \"t\"",
                Some("SELECT CAST(id AS VARCHAR) FROM \"t\""),
            ),
            (
                "a try-cast in a predicate rather than in the select list",
                "SELECT id FROM \"t\" WHERE TRY_CAST(label AS integer) > 2",
                Some(
                    "SELECT id FROM \"t\" WHERE CAST(__athena_cast_argument_or_null('INT', \
                     label) AS INTEGER) > 2",
                ),
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = as_casts(sql);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

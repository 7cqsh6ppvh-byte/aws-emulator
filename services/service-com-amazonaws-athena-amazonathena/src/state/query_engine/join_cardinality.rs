// SPDX-License-Identifier: CC0-1.0

//! The row COUNT of an inner equi-join, computed from the join keys' own group counts.
//!
//! How many rows an inner equi-join has is decided by the join key alone: a key value that
//! both sides hold contributes the PRODUCT of the rows each side holds for it, and a value only
//! one side holds contributes none — so the count of the join is the sum of those products over
//! the key values the two sides share. That identity is what lets a query engine answer an
//! aggregate that depends on nothing but the join's cardinality from one pass over each side,
//! instead of building the joined rows and counting them: the work is the two sides' own row
//! counts rather than their product.
//!
//! The engine under [`super`] has no such plan of its own. It joins by iterating the second
//! relation for every row of the first, so a `count(*)` over an equi-join of two large
//! relations costs their product — a count AWS answers in seconds is one the engine is still
//! working through when the bound one run is held to ([`super::MAX_QUERY_DEADLINE`]) stops it,
//! and the execution then reports a FAILED query for a statement that has an answer. So the
//! count is asked for the way the identity above states it: each side's rows are grouped by its
//! own side of the join key, and the counts of the groups the two sides share are multiplied
//! and added up.
//!
//! The answer is the SAME value, including at the edges the identity has to agree with the join
//! on: a key value that is NULL joins to nothing, which the grouped form reproduces because an
//! equality over NULL is not true either, and a join with no shared key value at all counts
//! zero rows rather than none.
//!
//! The rewrite is on the PARSE, and it is attempted only for a statement that is EXACTLY this
//! count over exactly this join: the re-rendered projection and `FROM` clause have to account
//! for the whole statement, so a statement carrying any other clause — a predicate, a grouping,
//! an ordering, a limit — is handed to the engine byte for byte, as is one whose join is of any
//! other kind.

use std::ops::ControlFlow;

use ::sqlparser::ast::{
    BinaryOperator, Expr, JoinConstraint, JoinOperator, ObjectName, ObjectNamePart, Query,
    SelectItem, SetExpr, Statement as SqlStatement, TableFactor, Value as SqlValue, Visit, Visitor,
};

use crate::state::catalog_sql::statement::parse_statements;

/// The aggregates whose value depends on NOTHING BUT the number of rows the relation under
/// them has, each as the engine renders a call of it with its spacing removed and its letters
/// raised: a count of every row, however the statement wrote it.
///
/// Source: Athena's SQL reference, whose aggregate-functions chapter gives `count(*)` as "the
/// number of input rows" and `count(x)` as "the number of non-null input values", so a count
/// over a value that is never null — which is what a literal is — counts the rows as well. A
/// call carrying anything else (`DISTINCT`, a `FILTER`, an `OVER` clause, a column) renders
/// differently and is not one of these, because its value is not the row count.
const ROW_COUNT_CALLS: &[&str] = &["COUNT(*)", "COUNT(1)"];

/// The name the grouped form of each side reads its key under.
const KEY_COLUMN: &str = "k";

/// The name the grouped form of each side reads its row count under.
const COUNT_COLUMN: &str = "n";

/// The names the two grouped sides are read under: the left side's and the right side's.
const SIDE_RELATIONS: (&str, &str) = ("athena_join_left", "athena_join_right");

/// `sql` with the row count of an inner equi-join asked for as the sum over the join key's
/// shared groups of the product of the two sides' group counts, or `None` when the statement
/// is not one such count — in which case the submitted text is what the engine runs.
pub(super) fn counted(sql: &str) -> Option<String> {
    // Parsed through the one reader this crate reads a submitted statement with, so the
    // bounds it holds a parse to (the token count, the recursion limit) hold here too.
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    let SqlStatement::Query(query) = statements.remove(0) else {
        return None;
    };
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };
    let [item] = select.projection.as_slice() else {
        return None;
    };
    let [from] = select.from.as_slice() else {
        return None;
    };
    // The whole statement has to be this one projection over this one `FROM` clause: anything
    // else it carries — a predicate, a grouping, an ordering, a limit, a `WITH`, a set
    // operation — is a clause this reading says nothing about, and the re-rendering is what
    // establishes that there is none, whatever clauses the grammar has.
    if query.to_string() != format!("SELECT {item} FROM {from}") {
        return None;
    }
    if !counts_every_row(item) {
        return None;
    }
    // A statement carrying a BOUND PARAMETER is left exactly as written: the engine binds the
    // submission's parameters to the placeholders of the statement it is handed, by position,
    // and the grouped form renders each key once per side and once per grouping — so a
    // placeholder in it would be bound a different value, or none.
    if carries_a_parameter(&query) {
        return None;
    }
    let [join] = from.joins.as_slice() else {
        return None;
    };
    let (JoinOperator::Inner(JoinConstraint::On(on))
    | JoinOperator::Join(JoinConstraint::On(on))) = &join.join_operator
    else {
        return None;
    };
    let (left, right) = key_sides(on, &from.relation, &join.relation)?;
    let alias = match item {
        SelectItem::ExprWithAlias { alias, .. } => format!(" AS {alias}"),
        _ => String::new(),
    };
    let (first, second) = SIDE_RELATIONS;
    Some(format!(
        "SELECT CAST(COALESCE(SUM({first}.{COUNT_COLUMN} * {second}.{COUNT_COLUMN}), 0) AS \
         BIGINT){alias} FROM {} AS {first} JOIN {} AS {second} ON {first}.{KEY_COLUMN} = \
         {second}.{KEY_COLUMN}",
        grouped(left, &from.relation),
        grouped(right, &join.relation),
    ))
}

/// Whether `query` carries a bound PARAMETER's placeholder anywhere in it; see [`counted`].
fn carries_a_parameter(query: &Query) -> bool {
    let mut bound = Parameters { carried: false };
    let _ = query.visit(&mut bound);
    bound.carried
}

/// Answers whether one query carries a placeholder; see [`carries_a_parameter`].
#[derive(Debug)]
struct Parameters {
    /// Whether one was found.
    carried: bool,
}

impl Visitor for Parameters {
    type Break = ();

    fn pre_visit_expr(&mut self, expression: &Expr) -> ControlFlow<Self::Break> {
        if matches!(expression, Expr::Value(value) if matches!(value.value, SqlValue::Placeholder(..)))
        {
            self.carried = true;
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }
}

/// Whether `item` projects an aggregate whose value is the number of rows under it and
/// nothing else ([`ROW_COUNT_CALLS`]).
///
/// Read off the RENDERING of the projected expression rather than off the shape of the call:
/// every part of a call that would make its value something other than the row count — a
/// `DISTINCT`, a `FILTER`, an `OVER` clause, an argument that is a column — is part of that
/// rendering, so a call carrying one is not among the row counts above whatever the parse holds
/// it as.
fn counts_every_row(item: &SelectItem) -> bool {
    let projected = match item {
        SelectItem::UnnamedExpr(expression) => expression,
        SelectItem::ExprWithAlias { expr, .. } => expr,
        SelectItem::Wildcard(..) | SelectItem::QualifiedWildcard(..) => return false,
    };
    let called: String = projected
        .to_string()
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect();
    ROW_COUNT_CALLS.contains(&called.as_str())
}

/// The two sides of the equi-join key `on` states, as `(left, right)`: the expression over the
/// relation `first` and the one over the relation `second`, in that order whichever side of the
/// equality each was written on.
///
/// `None` unless the join condition is ONE equality whose two sides are an expression over
/// `first` and an expression over `second`: a condition of any other shape — a conjunction, a
/// comparison that is not equality, a side that reads both relations or neither unambiguously —
/// is not a key the grouped form can be keyed by, so the statement is left as written.
fn key_sides<'o>(
    on: &'o Expr,
    first: &TableFactor,
    second: &TableFactor,
) -> Option<(&'o Expr, &'o Expr)> {
    let Expr::BinaryOp {
        left,
        op: BinaryOperator::Eq,
        right,
    } = on
    else {
        return None;
    };
    let named = qualifier(first)?;
    let other = qualifier(second)?;
    // Two relations one name addresses are two relations this reading cannot tell apart, so
    // neither side of the key can be attributed to one of them.
    if named == other {
        return None;
    }
    if reads_only(left, &named) && reads_only(right, &other) {
        return Some((left.as_ref(), right.as_ref()));
    }
    if reads_only(right, &named) && reads_only(left, &other) {
        return Some((right.as_ref(), left.as_ref()));
    }
    None
}

/// Which projected column the grouped form below groups by: the FIRST one, which is the key
/// it projects. The grouping is written as that POSITION rather than as the key expression
/// again, because the key is projected under its own name once and a grouping term that is a
/// number is read as the position of a projected column rather than as the value it is — so
/// writing a key of any shape there would read as a position for some of them.
const KEY_POSITION: usize = 1;

/// The grouped form of one side: its rows counted per value of its own side `key` of the join
/// key, read from the relation `factor` exactly as the statement wrote it.
fn grouped(key: &Expr, factor: &TableFactor) -> String {
    format!(
        "(SELECT {key} AS {KEY_COLUMN}, COUNT(*) AS {COUNT_COLUMN} FROM {factor} \
         GROUP BY {KEY_POSITION})"
    )
}

/// The name a relation's columns are addressed by: its alias where it has one, and otherwise
/// the last part of the name it is read under — folded, because a relation name is addressed
/// without regard to case. `None` for a relation this reading cannot name, which is every
/// relation that is not one table or one derived query.
fn qualifier(factor: &TableFactor) -> Option<String> {
    let named = match factor {
        TableFactor::Table { name, alias, .. } => match alias {
            Some(alias) => alias.name.value.clone(),
            None => last_part(name)?,
        },
        TableFactor::Derived { alias, .. } => alias.as_ref()?.name.value.clone(),
        _ => return None,
    };
    Some(named.to_ascii_lowercase())
}

/// The last part of a qualified relation name, which is the relation itself.
fn last_part(name: &ObjectName) -> Option<String> {
    match name.0.last()? {
        ObjectNamePart::Identifier(ident) => Some(ident.value.clone()),
        _ => None,
    }
}

/// Whether every column `expression` reads is addressed through the relation `named`, so the
/// expression can be computed by that relation's own grouped form.
///
/// An UNQUALIFIED column is not one this reading can attribute to a relation, and a subquery
/// reads relations of its own, so either answers false: an expression this cannot place is one
/// the grouped form must not be keyed by. An expression that reads no column at all — a
/// constant — is placed in any relation, which is correct: its one group holds every row of
/// that side.
fn reads_only(expression: &Expr, named: &str) -> bool {
    let mut reading = Reads {
        named,
        only: true,
    };
    let _ = expression.visit(&mut reading);
    reading.only
}

/// Answers whether one expression reads nothing but one relation's columns; see
/// [`reads_only`].
#[derive(Debug)]
struct Reads<'n> {
    /// The relation the columns have to be addressed through, folded.
    named: &'n str,
    /// Whether every column read so far was.
    only: bool,
}

impl Visitor for Reads<'_> {
    type Break = ();

    fn pre_visit_expr(&mut self, expression: &Expr) -> ControlFlow<Self::Break> {
        let placed = match expression {
            // A column named on its own is resolved against every relation in scope, which
            // this reading does not do.
            Expr::Identifier(..) => false,
            // A subquery reads relations of its own, so what it reads is not this side's.
            Expr::Subquery(..) | Expr::Exists { .. } | Expr::InSubquery { .. } => false,
            Expr::CompoundIdentifier(parts) => {
                parts.len() == 2
                    && parts
                        .first()
                        .is_some_and(|part| part.value.eq_ignore_ascii_case(self.named))
            }
            _ => return ControlFlow::Continue(()),
        };
        if placed {
            return ControlFlow::Continue(());
        }
        self.only = false;
        ControlFlow::Break(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `count(*)` over an inner equi-join is asked for as the sum of the products of the
    /// join key's group counts, and every other statement is handed on as written.
    ///
    /// The rows differ along the shape of the key (a bare column, a computed value, a value
    /// that reads no column), which side of the equality each relation is on, the kind of
    /// join, how the count is written, and what else the statement carries.
    #[test]
    fn a_row_count_over_an_equi_join_is_asked_for_as_the_keys_group_counts() {
        // (case, the statement submitted, the fragments the rewrite must carry: `None` for
        //  the text as written)
        let cases: Vec<(&str, &str, Option<Vec<&str>>)> = vec![
            (
                "a computed key on both sides",
                "SELECT count(*) FROM \"big\" AS a JOIN \"big\" AS b ON a.id % 97 = b.id % 97",
                Some(vec![
                    "SELECT a.id % 97 AS k, COUNT(*) AS n FROM \"big\" AS a GROUP BY 1",
                    "SELECT b.id % 97 AS k, COUNT(*) AS n FROM \"big\" AS b GROUP BY 1",
                    "SUM(athena_join_left.n * athena_join_right.n)",
                    "ON athena_join_left.k = athena_join_right.k",
                ]),
            ),
            (
                "a bare column key, with the relations named by their own names",
                "SELECT count(*) FROM \"left\" JOIN \"right\" ON \"left\".id = \"right\".ref",
                Some(vec![
                    "SELECT \"left\".id AS k, COUNT(*) AS n FROM \"left\" GROUP BY 1",
                    "SELECT \"right\".ref AS k, COUNT(*) AS n FROM \"right\" GROUP BY 1",
                ]),
            ),
            (
                "the second relation's side written first",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON b.ref = a.id",
                Some(vec![
                    "SELECT a.id AS k, COUNT(*) AS n FROM \"l\" AS a",
                    "SELECT b.ref AS k, COUNT(*) AS n FROM \"r\" AS b",
                ]),
            ),
            (
                "a key side that reads no column at all, whose one group is every row",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = 5",
                Some(vec![
                    "SELECT a.id AS k, COUNT(*) AS n FROM \"l\" AS a GROUP BY 1",
                    "SELECT 5 AS k, COUNT(*) AS n FROM \"r\" AS b GROUP BY 1",
                ]),
            ),
            (
                "the count written as a count of a literal, and aliased",
                "SELECT count(1) AS pairs FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref",
                Some(vec!["AS BIGINT) AS pairs", "SELECT a.id AS k"]),
            ),
            (
                "an INNER JOIN written out",
                "SELECT count(*) FROM \"l\" AS a INNER JOIN \"r\" AS b ON a.id = b.ref",
                Some(vec!["SELECT a.id AS k", "SELECT b.ref AS k"]),
            ),
            (
                "a count over a column rather than over the rows",
                "SELECT count(a.id) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref",
                None,
            ),
            (
                "a count of the DISTINCT values of a column",
                "SELECT count(DISTINCT a.id) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref",
                None,
            ),
            (
                "a LEFT JOIN, whose unmatched rows the key's groups do not account for",
                "SELECT count(*) FROM \"l\" AS a LEFT JOIN \"r\" AS b ON a.id = b.ref",
                None,
            ),
            (
                "a predicate beside the join",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref WHERE a.id > 1",
                None,
            ),
            (
                "a grouping beside the join",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref GROUP BY a.id",
                None,
            ),
            (
                "a join condition that is more than one equality",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref AND a.x = b.y",
                None,
            ),
            (
                "a join condition that is no equality at all",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id > b.ref",
                None,
            ),
            (
                "a key side reading both relations",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id + b.ref = a.x",
                None,
            ),
            (
                "a key side naming a column through no relation",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON id = b.ref",
                None,
            ),
            (
                "one name addressing both relations",
                "SELECT count(*) FROM \"t\" JOIN \"t\" ON \"t\".id = \"t\".id",
                None,
            ),
            (
                "three relations joined",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = b.ref \
                 JOIN \"m\" AS c ON b.ref = c.id",
                None,
            ),
            (
                "a key side that is a bound parameter's placeholder",
                "SELECT count(*) FROM \"l\" AS a JOIN \"r\" AS b ON a.id = ?",
                None,
            ),
            (
                "a count over one relation, with no join at all",
                "SELECT count(*) FROM \"l\" AS a",
                None,
            ),
            (
                "a statement that is no query",
                "DROP TABLE \"l\"",
                None,
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = counted(sql);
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
}

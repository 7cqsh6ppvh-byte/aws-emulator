// SPDX-License-Identifier: CC0-1.0

//! The PLAN an `EXPLAIN` answers with: one column, named the way Athena names it, carrying
//! the plan the engine that would run the statement computed for it.
//!
//! `EXPLAIN <statement>` is a statement Athena serves: it ends SUCCEEDED and its result set
//! carries exactly ONE column, named `Query Plan`, whose rows are the lines of the plan. The
//! engine under [`super`] (SQLite) has an `EXPLAIN` of its own that answers something else
//! entirely — the INSTRUCTIONS of its virtual machine, eight columns of them (`addr`,
//! `opcode`, `p1` …) — so a client reading the plan was handed a result set of the wrong
//! arity, named after a different engine's registers.
//!
//! What this module does is put the statement where the engine answers a PLAN rather than
//! instructions, in the two halves every reading beside it is built from
//! ([`super::typed_literals`], [`super::table_functions`]):
//!
//! * the rewriting that asks the engine for the plan ([`as_plan_query`]): an `EXPLAIN` of a
//!   statement becomes the engine's own plan request over the SAME statement, so what runs is
//!   the statement's plan and not its instructions;
//! * the rendering of what came back ([`as_query_plan`]): the engine's plan nodes, each a
//!   line under the node it hangs off, in the one column Athena answers a plan in.
//!
//! The plan is the ENGINE's own: its nodes are what the engine decided to do with the
//! statement over the relations the catalog resolved for it. Nothing is synthesised from the
//! statement's text, and a statement the engine cannot plan fails exactly as it does when it
//! is run.

use ::sqlparser::ast::Statement as SqlStatement;

use super::StoredResultSet;
use crate::ops::types::{Datum, Row};
use crate::state::catalog_sql::statement::parse_statements;

/// The one column an `EXPLAIN` result set carries.
///
/// RECORDED behaviour: a client that runs `EXPLAIN <query>` and reads the result metadata
/// back is answered one `ColumnInfo` under this name.
pub const QUERY_PLAN_COLUMN: &str = "Query Plan";

/// How the engine under [`super`] is asked for the PLAN of a statement rather than for the
/// instructions it compiles to.
const PLAN_REQUEST: &str = "EXPLAIN QUERY PLAN ";

/// How deep one plan node is written under the node it hangs off.
const PLAN_INDENT: &str = "  ";

/// How deep a rendered plan node is written at most.
///
/// The EMULATOR's own bound: how many nodes a plan has is decided by the statement the caller
/// submitted, and a chain of them would otherwise be written at an indent that grows with the
/// plan's own length. A node deeper than this is written at this depth.
const MAX_PLAN_DEPTH: usize = 64;

/// The column of the engine's plan that carries WHAT a node does.
const PLAN_DETAIL_COLUMN: usize = 3;

/// The column of the engine's plan that carries a node's own number.
const PLAN_NODE_COLUMN: usize = 0;

/// The column of the engine's plan that carries the number of the node it hangs off.
const PLAN_PARENT_COLUMN: usize = 1;

/// `sql` as the request for its PLAN, or `None` when it is no `EXPLAIN` at all — in which
/// case the submitted statement is what the engine runs.
pub(super) fn as_plan_query(sql: &str) -> Option<String> {
    // The check is on the submitted text first, so a statement that explains nothing is not
    // parsed again here.
    if !sql.trim_start().get(..1).is_some_and(|first| {
        first.eq_ignore_ascii_case("e")
    }) {
        return None;
    }
    let mut statements = parse_statements(sql)?;
    if statements.len() != 1 {
        return None;
    }
    // Only the plain form: a statement that asks for the plan AND the measurements of a run
    // ("EXPLAIN ANALYZE") runs the statement, which this rewriting does not.
    let SqlStatement::Explain {
        statement,
        analyze: false,
        ..
    } = statements.remove(0)
    else {
        return None;
    };
    Some(format!("{PLAN_REQUEST}{statement}"))
}

/// The engine's plan as the result set an `EXPLAIN` answers with: one column under
/// [`QUERY_PLAN_COLUMN`], one row per plan node, each node written under the node it hangs
/// off.
pub(super) fn as_query_plan(plan: &StoredResultSet) -> StoredResultSet {
    let nodes: Vec<PlanNode> = plan.rows.iter().filter_map(PlanNode::of).collect();
    StoredResultSet {
        column_info: vec![super::column_metadata(
            QUERY_PLAN_COLUMN,
            Some(super::ColumnType::VarChar),
        )],
        rows: nodes
            .iter()
            .map(|node| Row {
                data: Some(vec![Datum {
                    var_char_value: Some(format!(
                        "{}{}",
                        PLAN_INDENT.repeat(node.depth(&nodes).min(MAX_PLAN_DEPTH)),
                        node.detail
                    )),
                }]),
            })
            .collect(),
    }
}

/// The number the engine gives the ROOT of a plan, which the nodes at its top level hang
/// off.
const ROOT_NODE: i64 = 0;

/// One node of the engine's own plan: its number, the node it hangs off, and what it does.
#[derive(Debug, Clone)]
struct PlanNode {
    /// The node's own number.
    id: i64,
    /// The number of the node it hangs off, [`ROOT_NODE`] for a node at the top level.
    parent: i64,
    /// What the node does, as the engine wrote it.
    detail: String,
}

impl PlanNode {
    /// The node one row of the engine's plan states, or `None` for a row carrying none.
    fn of(row: &Row) -> Option<Self> {
        let data = row.data.as_ref()?;
        let text = |column: usize| -> Option<&str> {
            data.get(column)?.var_char_value.as_deref()
        };
        let numbered = |column: usize| -> i64 {
            text(column)
                .and_then(|number| number.parse().ok())
                .unwrap_or(ROOT_NODE)
        };
        Some(Self {
            id: numbered(PLAN_NODE_COLUMN),
            parent: numbered(PLAN_PARENT_COLUMN),
            detail: text(PLAN_DETAIL_COLUMN).unwrap_or_default().to_string(),
        })
    }

    /// How deep this node hangs: how many nodes stand between it and the root of the plan.
    ///
    /// Walked no further than the plan has nodes, so a numbering that is not a tree is still
    /// rendered rather than walked for ever.
    fn depth(&self, nodes: &[Self]) -> usize {
        let mut depth = 0;
        let mut above = self.parent;
        while above != ROOT_NODE && depth < nodes.len() {
            depth += 1;
            let Some(parent) = nodes.iter().find(|node| node.id == above) else {
                break;
            };
            above = parent.parent;
        }
        depth
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a statement that asks for a plan is put where the engine answers a plan, and
    /// every other statement is handed on exactly as submitted.
    ///
    /// The rows differ along what the statement explains, whether it asks for a run as well,
    /// and whether it asks for a plan at all.
    #[test]
    fn a_statement_that_asks_for_a_plan_is_put_where_the_engine_answers_one() {
        // (case, the statement submitted, the plan request it becomes)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            (
                "a plan of a projection",
                "EXPLAIN SELECT 1",
                Some("EXPLAIN QUERY PLAN SELECT 1"),
            ),
            (
                "a plan of a read of a relation",
                "EXPLAIN SELECT id FROM \"shop.items\" WHERE id > 1",
                Some("EXPLAIN QUERY PLAN SELECT id FROM \"shop.items\" WHERE id > 1"),
            ),
            (
                "the same statement written in lower case",
                "explain select 1",
                Some("EXPLAIN QUERY PLAN SELECT 1"),
            ),
            ("a projection", "SELECT 1", None),
            ("a statement that names no plan", "SHOW TABLES", None),
            (
                "a plan that would also run the statement",
                "EXPLAIN ANALYZE SELECT 1",
                None,
            ),
            ("text that is no statement at all", "EXPLAIN", None),
        ];

        for (case, sql, expected) in &cases {
            let actual = as_plan_query(sql);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the plan is answered as ONE column, named the way Athena names it, with one row
    /// per plan node written under the node it hangs off.
    #[test]
    fn the_plan_is_one_column_of_nodes_each_under_the_node_it_hangs_off() {
        // A plan of three nodes: a root node, a node under it, and a node under that one.
        let engine_plan = StoredResultSet {
            column_info: Vec::new(),
            rows: vec![
                plan_row("2", "0", "SCAN shop.items"),
                plan_row("3", "2", "USE TEMP B-TREE FOR GROUP BY"),
                plan_row("4", "3", "LIST SUBQUERY"),
            ],
        };

        let plan = as_query_plan(&engine_plan);
        let names: Vec<&str> = plan
            .column_info
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![QUERY_PLAN_COLUMN],
            "case the plan's columns: expected one {QUERY_PLAN_COLUMN:?} column, got {names:?}"
        );
        let lines: Vec<Option<&str>> = plan
            .rows
            .iter()
            .map(|row| {
                row.data
                    .as_ref()
                    .and_then(|data| data.first())
                    .and_then(|datum| datum.var_char_value.as_deref())
            })
            .collect();
        assert_eq!(
            lines,
            vec![
                Some("SCAN shop.items"),
                Some("  USE TEMP B-TREE FOR GROUP BY"),
                Some("    LIST SUBQUERY"),
            ],
            "case the plan's lines: got {lines:?}"
        );
    }

    /// One row of the engine's own plan: the node's number, the node it hangs off, a column
    /// the engine does not use, and what the node does.
    fn plan_row(node: &str, parent: &str, detail: &str) -> Row {
        Row {
            data: Some(
                [node, parent, "0", detail]
                    .iter()
                    .map(|value| Datum {
                        var_char_value: Some((*value).to_string()),
                    })
                    .collect(),
            ),
        }
    }
}

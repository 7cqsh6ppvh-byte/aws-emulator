// SPDX-License-Identifier: CC0-1.0

//! The QUERY PLAN a warehouse answers an `EXPLAIN` with: the steps its engine
//! will really take, named in Amazon Redshift's own plan vocabulary, with each
//! join carrying how the rows it needs are MOVED between the slices they are
//! spread over.
//!
//! `EXPLAIN` "shows the execution plan for a query statement without running the
//! query" (the Amazon Redshift *EXPLAIN* reference), answering one text column,
//! `QUERY PLAN`, whose rows are the plan's nodes — `XN Seq Scan`, `XN Hash`,
//! `XN Hash Join`, `XN Sort`, `XN HashAggregate` — each child indented under its
//! parent behind `->`. The reference's "Join type" and "data redistribution"
//! sections are what a reader of the plan is after: a join whose rows are
//! already where they are needed carries `DS_DIST_NONE`, and one whose inner
//! relation has to be sent to every node carries `DS_BCAST_INNER`.
//!
//! What this module is NOT is a cost model. The nodes it reports are read off
//! the plan the emulator's own engine states for the statement
//! (`EXPLAIN QUERY PLAN`, whose rows name the relations it scans and the order
//! it scans them in), so the plan answered is the work that will really be done;
//! the cost, row and width estimates a cluster's planner puts beside each node
//! are that planner's own numbers, which nothing here computes, so they are left
//! out rather than invented.
//!
//! The REDISTRIBUTION of each join is computed from the declared storage of the
//! relations it joins ([`super::table_distribution`]) and the equality that
//! relates them, which is exactly what decides it on a cluster: a join of two
//! relations distributed on the columns the join equates needs no movement at
//! all, a relation every node already holds a copy of needs none either, and a
//! join whose inner relation is spread on anything else has that relation
//! broadcast.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use sqlparser::ast::{
    BinaryOperator, Expr, JoinConstraint, JoinOperator, ObjectName, Query, SelectItem, SetExpr,
    Statement, TableFactor, TableWithJoins, Visit, Visitor,
};
use sqlparser::dialect::RedshiftSqlDialect;
use sqlparser::parser::Parser;

use super::warehouse_statements::{DistributionStyle, StorageAttributes};

/// The column an `EXPLAIN` answers its plan under.
///
/// Source: the Amazon Redshift *EXPLAIN* reference, whose output is the single
/// column `QUERY PLAN`.
pub const PLAN_COLUMN: &str = "QUERY PLAN";

/// How a relation's rows are SPREAD over the slices of a warehouse, which is
/// what decides whether a join of it has to move any of them.
///
/// Read from the storage a `CREATE TABLE` declared
/// ([`super::table_distribution`]); a relation no declaration is held for is
/// spread the way a declaration naming no style leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spread {
    /// `DISTSTYLE KEY DISTKEY (column)`: the rows are placed by that column's
    /// values.
    Key(String),
    /// `DISTSTYLE EVEN`: the rows are spread round-robin, by nothing the
    /// statement can join on.
    Even,
    /// `DISTSTYLE ALL`: every node holds a copy of the whole relation.
    All,
    /// `DISTSTYLE AUTO`, which is what a declaration naming no style leaves —
    /// "Amazon Redshift assigns ALL distribution to a small table, then changes
    /// the table to EVEN distribution when the table grows larger". The engines
    /// behind this emulator spread a relation over no nodes at all, so an AUTO
    /// relation is the one a small table has.
    Auto,
}

impl Spread {
    /// How the table `declared` is spread.
    #[must_use]
    pub fn of(declared: Option<&StorageAttributes>) -> Self {
        let Some(attributes) = declared else {
            return Self::Auto;
        };
        match attributes.style() {
            DistributionStyle::Even => Self::Even,
            DistributionStyle::All => Self::All,
            DistributionStyle::Auto => Self::Auto,
            DistributionStyle::Key => match &attributes.distribution_key {
                Some(column) => Self::Key(column.clone()),
                None => Self::Even,
            },
        }
    }

    /// Whether every node holds the whole relation, which is what makes a join
    /// of it need no movement.
    fn held_everywhere(&self) -> bool {
        // AUTO is the small table's ALL distribution (see the variant's own
        // documentation), so a relation that declared no style is held
        // everywhere too.
        matches!(self, Self::All | Self::Auto)
    }

    /// Whether the rows are placed by `column`'s values.
    fn keyed_on(&self, column: &str) -> bool {
        match self {
            Self::Key(key) => key.eq_ignore_ascii_case(column),
            _ => false,
        }
    }
}

/// How the rows one join needs are MOVED before it runs, as a plan reports it.
///
/// Source: the Amazon Redshift *EXPLAIN* reference, "data redistribution" — the
/// attribute an `XN Hash Join`, `XN Merge Join` or `XN Nested Loop` node carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redistribution {
    /// "No redistribution is required, because corresponding slices are
    /// collocated": both relations are distributed on the columns the join
    /// equates.
    DistNone,
    /// "No redistribution is required, because the inner join table used
    /// DISTSTYLE ALL": every node already holds the whole inner relation.
    DistAllNone,
    /// "The entire inner table is redistributed to a single slice because the
    /// outer table uses DISTSTYLE ALL."
    DistAllInner,
    /// "A copy of the entire inner table is broadcast to all the compute
    /// nodes": the inner relation is not distributed on the column the join
    /// equates, so the rows a slice needs are not the rows it holds.
    BcastInner,
}

impl Redistribution {
    /// The attribute as a plan node spells it.
    #[must_use]
    pub fn as_plan_attribute(self) -> &'static str {
        match self {
            Self::DistNone => "DS_DIST_NONE",
            Self::DistAllNone => "DS_DIST_ALL_NONE",
            Self::DistAllInner => "DS_DIST_ALL_INNER",
            Self::BcastInner => "DS_BCAST_INNER",
        }
    }
}

/// How the rows of a join between relations spread as `outer` and `inner` are
/// moved, given the equality that relates them.
///
/// The rule is the reference's own: a slice can join the rows it holds when the
/// rows it needs are the rows it holds, which is so when both relations are
/// distributed on the columns the join equates, and so for free when a relation
/// is held in whole on every node. Where neither holds, the inner relation's
/// rows are not where the join needs them and a copy of it is broadcast.
#[must_use]
pub fn redistribution(
    outer: &Spread,
    inner: &Spread,
    equality: Option<&JoinEquality>,
) -> Redistribution {
    if inner.held_everywhere() {
        return Redistribution::DistAllNone;
    }
    if outer.held_everywhere() {
        return Redistribution::DistAllInner;
    }
    match equality {
        Some(equality)
            if outer.keyed_on(&equality.outer_column) && inner.keyed_on(&equality.inner_column) =>
        {
            Redistribution::DistNone
        }
        _ => Redistribution::BcastInner,
    }
}

/// The equality one join relates its two relations by, as the statement wrote
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinEquality {
    /// The OUTER relation it names, as the engine holds it.
    pub outer_relation: String,
    /// The column of the OUTER relation.
    pub outer_column: String,
    /// The column of the INNER relation.
    pub inner_column: String,
    /// The condition as the statement wrote it, which is what the plan reports
    /// the join was keyed on.
    pub text: String,
}

/// One step the engine stated it will take for a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A relation is read: the name the engine holds it under, and the name the
    /// statement refers to it by where that differs.
    Scan {
        relation: String,
        referred_to_as: Option<String>,
    },
    /// The rows are ordered.
    Sort,
    /// The rows are grouped.
    Aggregate,
}

/// Read the steps off the plan the engine stated: one entry per `detail` of its
/// own `EXPLAIN QUERY PLAN`, in the order it reports them, which is the order it
/// will take them in.
///
/// A detail naming something this vocabulary has no node for — the engine's own
/// devices for materialising a subquery, and the indexes it builds for itself,
/// neither of which a warehouse has — is left out: the plan reports the
/// relations the statement reads and the work done on their rows.
#[must_use]
pub fn steps(details: &[String]) -> Vec<Step> {
    details.iter().filter_map(|detail| step(detail)).collect()
}

/// One step, or `None` for a detail this vocabulary has no node for.
fn step(detail: &str) -> Option<Step> {
    let trimmed = detail.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("USE TEMP B-TREE FOR GROUP BY")
        || upper.starts_with("USE TEMP B-TREE FOR DISTINCT")
    {
        return Some(Step::Aggregate);
    }
    if upper.starts_with("USE TEMP B-TREE FOR ORDER BY") {
        return Some(Step::Sort);
    }
    // "SCAN <relation>" and "SEARCH <relation> USING …" both READ a relation: a
    // warehouse holds no secondary index, so either is a scan of that relation.
    let mut names = trimmed.split_whitespace();
    let verb = names.next()?;
    if !verb.eq_ignore_ascii_case("SCAN") && !verb.eq_ignore_ascii_case("SEARCH") {
        return None;
    }
    let relation = unquoted(names.next()?);
    // A source the engine named for ITSELF rather than a relation of the
    // database: the row a statement selecting no relation produces (`CONSTANT
    // ROW`), a subquery it materialised, a value list it scanned. None of them
    // is a relation this plan can report a scan of.
    if relation.is_empty()
        || ENGINE_OWN_SOURCES
            .iter()
            .any(|named| relation.eq_ignore_ascii_case(named))
        || relation.starts_with('(')
        || relation.starts_with('*')
    {
        return None;
    }
    let referred_to_as = match names.next() {
        Some(keyword) if keyword.eq_ignore_ascii_case("AS") => {
            names.next().map(|alias| unquoted(alias).to_string())
        }
        _ => None,
    };
    Some(Step::Scan {
        relation: relation.to_string(),
        referred_to_as,
    })
}

/// A name as the plan spells it, with the quoting an engine puts around one
/// taken off.
fn unquoted(name: &str) -> &str {
    name.trim_matches(|character| character == '"' || character == '`' || character == '\'')
}

/// The sources an engine's own plan names that are not relations of the
/// database: the single row a statement reading no relation produces, and the
/// subqueries and value lists it reads as sources of their own.
const ENGINE_OWN_SOURCES: [&str; 3] = ["CONSTANT", "SUBQUERY", "VALUES"];

/// What a statement DOES to the relation it names, where it does more than read
/// it — which is the node a plan carries over the scans.
///
/// Source: the Amazon Redshift *EXPLAIN* reference, which shows the plan of an
/// `INSERT`, `UPDATE` or `DELETE` as the operation over the rows it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dml {
    Insert,
    Update,
    Delete,
}

impl Dml {
    /// The node a plan reports it as.
    fn as_plan_node(self) -> &'static str {
        match self {
            Self::Insert => "XN Insert",
            Self::Update => "XN Update",
            Self::Delete => "XN Delete",
        }
    }
}

/// What `statement` does beyond reading, or `None` for one that only reads.
fn dml_of(statement: &Statement) -> Option<Dml> {
    match statement {
        Statement::Insert { .. } => Some(Dml::Insert),
        Statement::Update { .. } => Some(Dml::Update),
        Statement::Delete { .. } => Some(Dml::Delete),
        _ => None,
    }
}

/// The relations a statement names and the equalities it relates them by, which
/// is what the redistribution of each of its joins is decided from.
#[derive(Debug, Clone, Default)]
pub struct StatementJoins {
    /// The relation each name the statement refers to one by names: the alias it
    /// gave the relation, or the relation's own name, folded to one case.
    relations: BTreeMap<String, String>,
    /// The equalities the statement relates two relations by, by the pair of
    /// names it refers to them by (folded, in the order the statement wrote
    /// them).
    equalities: Vec<((String, String), (String, String))>,
    /// What the statement does beyond reading, which is the node over its scans.
    target: Option<Dml>,
}

impl StatementJoins {
    /// Read the relations and the equalities off `sql`, which is the statement
    /// as the engine will run it.
    ///
    /// A statement this cannot read relates nothing, and then every join of it
    /// is reported as one whose inner relation is broadcast — which is what a
    /// join the statement relates by no equality really needs.
    #[must_use]
    pub fn of(sql: &str) -> Self {
        let mut reader = Reader {
            joins: Self::default(),
        };
        let Ok(statements) = Parser::parse_sql(&RedshiftSqlDialect {}, sql) else {
            return reader.joins;
        };
        for statement in &statements {
            if reader.joins.target.is_none() {
                reader.joins.target = dml_of(statement);
            }
            // Every query of the statement, including the ones nested inside it:
            // the relations an `INSERT … SELECT` or a subquery reads are joined
            // the same way.
            let _walked = statement.visit(&mut reader);
        }
        reader.joins
    }

    /// What the statement does beyond reading its relations.
    #[must_use]
    pub fn target(&self) -> Option<Dml> {
        self.target
    }

    /// The relation the name `referred_to_as` names.
    #[must_use]
    pub fn relation(&self, referred_to_as: &str) -> Option<&str> {
        self.relations
            .get(&referred_to_as.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The equality this statement relates `inner` to any of `outer` by, with
    /// the columns read as the outer relation's and the inner relation's.
    #[must_use]
    pub fn equality(&self, outer: &[String], inner: &str) -> Option<JoinEquality> {
        let inner_names = self.names_of(inner);
        let outer_names: Vec<String> = outer.iter().flat_map(|held| self.names_of(held)).collect();
        for ((left_name, left_column), (right_name, right_column)) in &self.equalities {
            let relates = |first: &String, second: &String| {
                outer_names.contains(first) && inner_names.contains(second)
            };
            if relates(left_name, right_name) {
                return Some(JoinEquality {
                    outer_relation: self.relation(left_name).unwrap_or(left_name).to_string(),
                    outer_column: left_column.clone(),
                    inner_column: right_column.clone(),
                    text: format!("{left_name}.{left_column} = {right_name}.{right_column}"),
                });
            }
            if relates(right_name, left_name) {
                return Some(JoinEquality {
                    outer_relation: self.relation(right_name).unwrap_or(right_name).to_string(),
                    outer_column: right_column.clone(),
                    inner_column: left_column.clone(),
                    text: format!("{right_name}.{right_column} = {left_name}.{left_column}"),
                });
            }
        }
        None
    }

    /// Every name this statement may refer to the relation `relation` by: its
    /// own name and any alias it was given.
    fn names_of(&self, relation: &str) -> Vec<String> {
        let folded = relation.to_ascii_lowercase();
        let mut names: Vec<String> = self
            .relations
            .iter()
            .filter(|(_, named)| **named == folded)
            .map(|(referred_to_as, _)| referred_to_as.clone())
            .collect();
        if !names.contains(&folded) {
            names.push(folded);
        }
        names
    }

    /// Read one query's relations and equalities, and those of the queries
    /// nested in its projection.
    fn read_query(&mut self, query: &Query) {
        let SetExpr::Select(select) = query.body.as_ref() else {
            return;
        };
        for table in &select.from {
            self.read_from(table);
        }
        if let Some(selection) = &select.selection {
            self.read_equalities(selection, MAX_READ_DEPTH);
        }
        for item in &select.projection {
            if let SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } = item {
                self.read_equalities(expr, MAX_READ_DEPTH);
            }
        }
    }

    /// Read one `FROM` entry: the relation it reads and the relations and
    /// equalities of the joins hanging off it.
    fn read_from(&mut self, table: &TableWithJoins) {
        self.read_factor(&table.relation);
        for join in &table.joins {
            self.read_factor(&join.relation);
            if let JoinOperator::Join(JoinConstraint::On(on))
            | JoinOperator::Inner(JoinConstraint::On(on))
            | JoinOperator::Left(JoinConstraint::On(on))
            | JoinOperator::LeftOuter(JoinConstraint::On(on))
            | JoinOperator::Right(JoinConstraint::On(on))
            | JoinOperator::RightOuter(JoinConstraint::On(on))
            | JoinOperator::FullOuter(JoinConstraint::On(on)) = &join.join_operator
            {
                self.read_equalities(on, MAX_READ_DEPTH);
            }
        }
    }

    /// Record the relation one table factor reads, under the name the statement
    /// refers to it by.
    fn read_factor(&mut self, factor: &TableFactor) {
        let TableFactor::Table { name, alias, .. } = factor else {
            return;
        };
        let Some(relation) = last_part(name) else {
            return;
        };
        let referred_to_as = alias
            .as_ref()
            .map_or_else(|| relation.clone(), |alias| alias.name.value.clone());
        // Bounded like every other map a statement can grow: a statement naming
        // more relations than this has the ones past the bound reported as
        // relations the plan cannot attribute.
        if self.relations.len() < MAX_READ_RELATIONS {
            self.relations.insert(
                referred_to_as.to_ascii_lowercase(),
                relation.to_ascii_lowercase(),
            );
        }
    }

    /// Collect the equalities between two QUALIFIED columns out of one
    /// expression, descending at most `depth` levels into it.
    fn read_equalities(&mut self, expr: &Expr, depth: usize) {
        let Some(depth) = depth.checked_sub(1) else {
            return;
        };
        if self.equalities.len() >= MAX_READ_EQUALITIES {
            return;
        }
        match expr {
            Expr::Nested(inner) => self.read_equalities(inner, depth),
            Expr::BinaryOp { left, op, right } => {
                if *op == BinaryOperator::Eq {
                    if let (Some(first), Some(second)) = (qualified(left), qualified(right)) {
                        self.equalities.push((first, second));
                        return;
                    }
                }
                self.read_equalities(left, depth);
                self.read_equalities(right, depth);
            }
            _ => {}
        }
    }
}

/// The walk that reads every query of one statement, nested ones included.
struct Reader {
    joins: StatementJoins,
}

impl Visitor for Reader {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        self.joins.read_query(query);
        ControlFlow::Continue(())
    }
}

/// How deep into one expression the reading above descends, and how many
/// relations and equalities it holds for one statement: a statement spelling
/// more than any of them has the rest left unread, and a join the reading cannot
/// attribute is reported as one whose inner relation is broadcast.
const MAX_READ_DEPTH: usize = 64;
const MAX_READ_RELATIONS: usize = 64;
const MAX_READ_EQUALITIES: usize = 64;

/// The last part of a relation's name, which is the relation itself.
fn last_part(name: &ObjectName) -> Option<String> {
    name.0
        .last()
        .and_then(|part| part.as_ident())
        .map(|ident| ident.value.clone())
}

/// One side of an equality read as `(the name a relation is referred to by, the
/// column)`, or `None` for a side that is not a qualified column reference.
fn qualified(expr: &Expr) -> Option<(String, String)> {
    match expr {
        Expr::Nested(inner) => qualified(inner),
        Expr::CompoundIdentifier(parts) => {
            let [qualifier, column] = parts.as_slice() else {
                return None;
            };
            Some((
                qualifier.value.to_ascii_lowercase(),
                column.value.to_ascii_lowercase(),
            ))
        }
        _ => None,
    }
}

/// How many steps of an engine's plan one plan reports, how many lines it may
/// hold and how many bytes those lines may take.
///
/// A statement is the caller's to write, so the number of relations it reads —
/// and with it the depth of the join chain and the width of the indentation each
/// level adds — is the caller's too. Each is bounded here, and a statement whose
/// plan would pass any of them is answered with no plan at all rather than with
/// one this process holds an unbounded amount of
/// ([`query_plan`] answers `None`, which its caller reports as the refusal it
/// is). Well above the relations an analytic join reads, and far below what one
/// answer of this endpoint may hold.
pub const MAX_PLAN_STEPS: usize = 48;
/// See [`MAX_PLAN_STEPS`].
pub const MAX_PLAN_LINES: usize = 512;
/// See [`MAX_PLAN_STEPS`].
pub const MAX_PLAN_BYTES: usize = 64 * 1024;

/// The columns one level of the plan is indented by: two for the arrow's own
/// padding and four for the arrow itself, which is the shape the reference's
/// output has.
const LEVEL_COLUMNS: usize = 6;

/// The lines of one plan as they are emitted, each written ONCE and charged
/// against the bounds above.
#[derive(Debug, Default)]
struct Emitted {
    lines: Vec<String>,
    bytes: usize,
}

impl Emitted {
    /// Emit one node's line at `column`, behind the arrow that marks it a child
    /// of the node above it where it is one, and answer whether the plan is
    /// still inside its bounds.
    fn push(&mut self, column: usize, child: bool, text: &str) -> Option<()> {
        let line = match child.then(|| column.checked_sub(ARROW.len())) {
            Some(Some(at)) => format!("{}{ARROW}{text}", " ".repeat(at)),
            _ => format!("{}{text}", " ".repeat(column)),
        };
        if self.lines.len() >= MAX_PLAN_LINES
            || self.bytes.saturating_add(line.len()) > MAX_PLAN_BYTES
        {
            return None;
        }
        self.bytes = self.bytes.saturating_add(line.len());
        self.lines.push(line);
        Some(())
    }
}

/// What marks a line the CHILD of the node above it.
const ARROW: &str = "->  ";

/// The relations one plan SCANS, in the order the engine takes them and under
/// the names the warehouse's catalogue holds their storage by.
///
/// Read first, so a caller can look up how each of them is spread — which is
/// what the plan's joins are annotated from — without holding anything while the
/// plan is built.
#[must_use]
pub fn scanned_relations(steps: &[Step], joins: &StatementJoins) -> Vec<String> {
    steps
        .iter()
        .take(MAX_PLAN_STEPS)
        .filter_map(|step| match step {
            Step::Scan {
                relation,
                referred_to_as,
            } => Some(resolved(joins, relation, referred_to_as.as_deref())),
            _ => None,
        })
        .collect()
}

/// The `QUERY PLAN` rows a statement is answered with: the steps the engine
/// stated, joined as the statement relates them and annotated with how each
/// join's rows are moved.
///
/// `spread_of` answers how the relation held under an engine name is spread,
/// which the caller reads off the declared storage its own catalogue holds
/// ([`scanned_relations`] names the relations it will be asked about).
///
/// `None` for a statement whose plan would pass one of this module's bounds
/// ([`MAX_PLAN_STEPS`]): the caller reports that as the refusal it is rather
/// than holding an answer of a size the statement chose. Every line is emitted
/// ONCE, with its own indentation computed as the plan descends, so the answer
/// costs what it holds.
#[must_use]
pub fn query_plan(
    steps: &[Step],
    joins: &StatementJoins,
    spread_of: &dyn Fn(&str) -> Spread,
) -> Option<Vec<String>> {
    // The scans, in the order the engine takes them, and the work it does above
    // them. Each is bounded, so neither the depth of the chain below nor the
    // number of nodes over it is the caller's to choose.
    let mut scans: Vec<(String, Option<String>)> = Vec::new();
    let mut above: Vec<Step> = Vec::new();
    for step in steps {
        match step {
            Step::Scan {
                relation,
                referred_to_as,
            } => {
                if scans.len() >= MAX_PLAN_STEPS {
                    return None;
                }
                scans.push((relation.clone(), referred_to_as.clone()));
            }
            held => {
                if above.len() >= MAX_PLAN_STEPS {
                    return None;
                }
                above.push(held.clone());
            }
        }
    }
    // The relation each scan reads, which is what its storage is held under.
    let relations: Vec<String> = scans
        .iter()
        .map(|(relation, referred_to_as)| {
            resolved(joins, relation, referred_to_as.as_deref())
        })
        .collect();
    // One join per scan after the first: it is joined to the relations read
    // before it, and how its rows move follows their declared storage.
    let mut joined: Vec<(Redistribution, Option<String>)> = Vec::new();
    for (at, inner) in relations.iter().enumerate().skip(1) {
        let equality = joins.equality(&relations[..at], inner);
        // The side the join is keyed on is the OUTER relation the equality
        // names; a join the statement relates by none is decided on the
        // relation the engine read last.
        let outer = match equality.as_ref() {
            Some(equality) => spread_of(&equality.outer_relation),
            None => relations
                .get(at - 1)
                .map_or(Spread::Auto, |held| spread_of(held)),
        };
        joined.push((
            redistribution(&outer, &spread_of(inner), equality.as_ref()),
            equality.map(|equality| equality.text),
        ));
    }

    let mut out = Emitted::default();
    let mut column = 0usize;
    let mut child = false;
    // What the statement DOES with the rows sits over everything,
    if let Some(target) = joins.target() {
        out.push(column, child, target.as_plan_node())?;
        column += LEVEL_COLUMNS;
        child = true;
    }
    // then the work the engine does on them, the step it reported last
    // outermost,
    for step in above.iter().rev() {
        let node = match step {
            Step::Sort => "XN Sort",
            Step::Aggregate => "XN HashAggregate",
            Step::Scan { .. } => continue,
        };
        out.push(column, child, node)?;
        column += LEVEL_COLUMNS;
        child = true;
    }
    if scans.is_empty() {
        // A statement that reads no relation at all: what is above the scans is
        // the whole plan, and for a statement that reads nothing and writes
        // nothing there is no node to report — the caller says what such a
        // statement is planned as.
        return Some(out.lines);
    }
    // then the joins, the LAST one outermost, each hashing the relation it joins
    // in. The hashed side is emitted after the whole chain below it, which is
    // where the reference's output has it, so each level's own is held until the
    // descent reaches the first scan.
    let mut hashed: Vec<(usize, usize)> = Vec::new();
    for (at, (moved, condition)) in joined.iter().enumerate().rev() {
        out.push(
            column,
            child,
            &format!("XN Hash Join {}", moved.as_plan_attribute()),
        )?;
        if let Some(condition) = condition {
            out.push(column + 2, false, &format!("Hash Cond: ({condition})"))?;
        }
        hashed.push((column, at + 1));
        column += LEVEL_COLUMNS;
        child = true;
    }
    out.push(column, child, &scan_node(&scans, 0))?;
    for (column, at) in hashed.iter().rev() {
        // The hashed side is a node of its own over that relation's scan, each
        // one level below the join it belongs to.
        out.push(column + LEVEL_COLUMNS, true, "XN Hash")?;
        out.push(column + 2 * LEVEL_COLUMNS, true, &scan_node(&scans, *at))?;
    }
    Some(out.lines)
}

/// The line one scan is reported as: the relation it reads, and the name the
/// statement refers to it by where that differs.
fn scan_node(scans: &[(String, Option<String>)], at: usize) -> String {
    let Some((relation, referred_to_as)) = scans.get(at) else {
        return "XN Seq Scan".to_string();
    };
    let alias = referred_to_as
        .as_deref()
        .filter(|alias| !alias.eq_ignore_ascii_case(relation))
        .map(|alias| format!(" {alias}"))
        .unwrap_or_default();
    format!("XN Seq Scan on {relation}{alias}")
}

/// The relation a scan reads, as the statement refers to it: the plan may name
/// the alias, and what the storage is held under is the relation.
fn resolved(joins: &StatementJoins, relation: &str, referred_to_as: Option<&str>) -> String {
    if let Some(alias) = referred_to_as {
        if let Some(named) = joins.relation(alias) {
            return named.to_string();
        }
    }
    joins
        .relation(relation)
        .unwrap_or(relation)
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every detail of an engine's plan is read as the step it is, and one
    /// naming something this vocabulary has no node for is left out.
    #[test]
    fn the_engines_own_plan_is_read_as_the_steps_it_names() {
        // (case, the engine's detail, the step it is)
        let rows: Vec<(&str, &str, Option<Step>)> = vec![
            (
                "a scan of a relation",
                "SCAN fact",
                Some(Step::Scan {
                    relation: "fact".to_string(),
                    referred_to_as: None,
                }),
            ),
            (
                "a scan of an aliased relation",
                "SCAN dim AS d",
                Some(Step::Scan {
                    relation: "dim".to_string(),
                    referred_to_as: Some("d".to_string()),
                }),
            ),
            (
                "a keyed read, which a warehouse scans",
                "SEARCH dim USING AUTOMATIC COVERING INDEX (dkey=?)",
                Some(Step::Scan {
                    relation: "dim".to_string(),
                    referred_to_as: None,
                }),
            ),
            (
                "a quoted relation of a schema",
                "SCAN \"reporting.totals\"",
                Some(Step::Scan {
                    relation: "reporting.totals".to_string(),
                    referred_to_as: None,
                }),
            ),
            ("an ordering", "USE TEMP B-TREE FOR ORDER BY", Some(Step::Sort)),
            (
                "a grouping",
                "USE TEMP B-TREE FOR GROUP BY",
                Some(Step::Aggregate),
            ),
            ("a subquery the engine materialised", "SCAN (subquery-1)", None),
            ("the row a statement reading no relation produces", "SCAN CONSTANT ROW", None),
            ("a device of the engine's own", "MATERIALIZE 1", None),
        ];
        for (case, detail, expected) in rows {
            let read = step(detail);
            assert_eq!(
                read, expected,
                "case {case}: expected {expected:?} for {detail:?}, got {read:?}"
            );
        }
    }

    /// The storage a `CREATE TABLE` declared, read the one way this crate reads
    /// one.
    fn declared(sql: &str) -> StorageAttributes {
        super::super::warehouse_statements::storage_attributes(sql)
            .unwrap_or_else(|| panic!("the declaration {sql:?} is read"))
    }

    /// RULE: a join's redistribution is decided by how the two relations are
    /// spread and by the equality that relates them.
    #[test]
    fn how_a_joins_rows_move_follows_the_two_relations_spread() {
        let keyed = Spread::of(Some(&declared(
            "CREATE TABLE f (fid INT, dkey INT) DISTSTYLE KEY DISTKEY(dkey)",
        )));
        let other_key = Spread::of(Some(&declared(
            "CREATE TABLE g (gid INT, other INT) DISTSTYLE KEY DISTKEY(other)",
        )));
        let even = Spread::of(Some(&declared(
            "CREATE TABLE e (eid INT) DISTSTYLE EVEN",
        )));
        let all = Spread::of(Some(&declared(
            "CREATE TABLE a (aid INT) DISTSTYLE ALL",
        )));
        let on_dkey = JoinEquality {
            outer_relation: "f".to_string(),
            outer_column: "dkey".to_string(),
            inner_column: "dkey".to_string(),
            text: "f.dkey = d.dkey".to_string(),
        };
        // (case, the outer relation's spread, the inner's, the equality, what moves)
        let rows: Vec<(&str, &Spread, &Spread, Option<&JoinEquality>, Redistribution)> = vec![
            (
                "both distributed on the column the join equates",
                &keyed,
                &keyed,
                Some(&on_dkey),
                Redistribution::DistNone,
            ),
            (
                "the inner relation distributed on another column",
                &keyed,
                &other_key,
                Some(&on_dkey),
                Redistribution::BcastInner,
            ),
            (
                "the inner relation spread by nothing the join equates",
                &keyed,
                &even,
                Some(&on_dkey),
                Redistribution::BcastInner,
            ),
            (
                "no equality relating them at all",
                &keyed,
                &even,
                None,
                Redistribution::BcastInner,
            ),
            (
                "every node holding the inner relation",
                &keyed,
                &all,
                Some(&on_dkey),
                Redistribution::DistAllNone,
            ),
            (
                "every node holding the outer relation",
                &all,
                &even,
                Some(&on_dkey),
                Redistribution::DistAllInner,
            ),
        ];
        for (case, outer, inner, equality, expected) in rows {
            let moved = redistribution(outer, inner, equality);
            assert_eq!(
                moved, expected,
                "case {case}: expected {expected:?}, got {moved:?}"
            );
        }
    }

    /// RULE: the plan reports the relations the engine scans, joined as the
    /// statement relates them, with the inner relation of each join hashed.
    #[test]
    fn the_plan_reports_the_join_the_statement_wrote() {
        let sql = "SELECT f.fid, d.label FROM f JOIN dim d ON f.dkey = d.dkey";
        let joins = StatementJoins::of(sql);
        let steps = vec![
            Step::Scan {
                relation: "f".to_string(),
                referred_to_as: None,
            },
            Step::Scan {
                relation: "dim".to_string(),
                referred_to_as: Some("d".to_string()),
            },
        ];
        // Both relations distributed on the column the join equates: nothing
        // moves.
        let collocated = query_plan(&steps, &joins, &|_relation| {
            Spread::Key("dkey".to_string())
        })
        .expect("the plan of a two-relation join is inside every bound");
        assert_eq!(
            collocated,
            vec![
                "XN Hash Join DS_DIST_NONE".to_string(),
                "  Hash Cond: (f.dkey = d.dkey)".to_string(),
                "  ->  XN Seq Scan on f".to_string(),
                "  ->  XN Hash".to_string(),
                "        ->  XN Seq Scan on dim d".to_string(),
            ],
            "case collocated: got {collocated:?}"
        );
        // The same statement against a relation spread by nothing it equates:
        // the inner relation is broadcast, so the plan is a different one.
        let broadcast = query_plan(&steps, &joins, &|relation| match relation {
            "dim" => Spread::Even,
            _ => Spread::Key("dkey".to_string()),
        })
        .expect("the plan of a two-relation join is inside every bound");
        assert!(
            broadcast
                .first()
                .is_some_and(|line| line.contains("DS_BCAST_INNER")),
            "case broadcast: expected the inner relation to be broadcast, got {broadcast:?}"
        );
        assert_ne!(
            collocated, broadcast,
            "case the two plans: the distribution must change the plan"
        );
    }

    /// RULE: what a statement DOES to the rows it reads is the node over the
    /// scans, and a statement that writes rows it read from no relation is
    /// planned as that node alone.
    #[test]
    fn what_a_statement_writes_sits_over_what_it_reads() {
        // (case, the statement, the plan it is answered with)
        let rows: Vec<(&str, &str, Vec<String>)> = vec![
            (
                "an insert of values, which reads no relation",
                "INSERT INTO ledger VALUES (1, 10)",
                vec!["XN Insert".to_string()],
            ),
            (
                "a delete over the rows of its relation",
                "DELETE FROM ledger WHERE id = 1",
                vec![
                    "XN Delete".to_string(),
                    "  ->  XN Seq Scan on ledger".to_string(),
                ],
            ),
            (
                "an update over the rows of its relation",
                "UPDATE ledger SET amount = 1 WHERE id = 1",
                vec![
                    "XN Update".to_string(),
                    "  ->  XN Seq Scan on ledger".to_string(),
                ],
            ),
        ];
        for (case, sql, expected) in rows {
            let joins = StatementJoins::of(sql);
            // The scans the engine states for a statement over one relation.
            let steps = match joins.target() {
                Some(Dml::Insert) => Vec::new(),
                _ => vec![Step::Scan {
                    relation: "ledger".to_string(),
                    referred_to_as: None,
                }],
            };
            let plan = query_plan(&steps, &joins, &|_relation| Spread::Auto)
                .expect("the plan of a one-relation statement is inside every bound");
            assert_eq!(plan, expected, "case {case}: got {plan:?}");
        }
    }

    /// RULE: a statement reading one relation is answered with that scan alone,
    /// and the work above the scans sits above them.
    #[test]
    fn a_single_relation_is_scanned_and_the_ordering_sits_above_it() {
        let joins = StatementJoins::of("SELECT id FROM f ORDER BY id");
        let plan = query_plan(
            &[
                Step::Scan {
                    relation: "f".to_string(),
                    referred_to_as: None,
                },
                Step::Sort,
            ],
            &joins,
            &|_relation| Spread::Auto,
        )
        .expect("the plan of a one-relation statement is inside every bound");
        assert_eq!(
            plan,
            vec![
                "XN Sort".to_string(),
                "  ->  XN Seq Scan on f".to_string(),
            ],
            "got {plan:?}"
        );
    }

    /// RULE: the plan a statement is answered with is BOUNDED: a statement
    /// whose engine plan names more steps than this module reports is answered
    /// with no plan at all, and one inside the bound is answered with a plan
    /// whose every line is emitted once.
    #[test]
    fn a_plan_past_the_bound_is_answered_with_none() {
        // (case, how many relations the engine's plan scans, whether a plan is
        // answered)
        for (case, scans, planned) in [
            ("one relation", 1, true),
            ("the most relations a plan reports", MAX_PLAN_STEPS, true),
            ("one relation past the bound", MAX_PLAN_STEPS + 1, false),
            ("far past the bound", MAX_PLAN_STEPS * 8, false),
        ] {
            let names: Vec<String> = (0..scans).map(|at| format!("r{at}")).collect();
            let sql = format!("SELECT * FROM {}", names.join(", "));
            let joins = StatementJoins::of(&sql);
            let steps: Vec<Step> = names
                .iter()
                .map(|relation| Step::Scan {
                    relation: relation.clone(),
                    referred_to_as: None,
                })
                .collect();
            let plan = query_plan(&steps, &joins, &|_relation| Spread::Even);
            assert_eq!(
                plan.is_some(),
                planned,
                "case {case}: expected a plan = {planned}, got {plan:?}"
            );
            if let Some(plan) = plan {
                assert!(
                    plan.len() <= MAX_PLAN_LINES
                        && plan.iter().map(String::len).sum::<usize>() <= MAX_PLAN_BYTES,
                    "case {case}: expected the plan to stay inside its bounds, got {} lines",
                    plan.len()
                );
            }
        }
    }

    /// RULE: the equality is read whether the statement wrote it in the join's
    /// own clause or in the `WHERE` clause.
    #[test]
    fn an_equality_is_read_from_either_clause() {
        for (case, sql) in [
            (
                "the join's own clause",
                "SELECT * FROM f JOIN dim d ON f.dkey = d.dkey",
            ),
            (
                "the where clause of a comma join",
                "SELECT * FROM f, dim d WHERE f.dkey = d.dkey",
            ),
        ] {
            let joins = StatementJoins::of(sql);
            let equality = joins.equality(&["f".to_string()], "dim");
            assert_eq!(
                equality.map(|equality| (equality.outer_column, equality.inner_column)),
                Some(("dkey".to_string(), "dkey".to_string())),
                "case {case}: expected the equality to relate the two relations"
            );
        }
    }
}

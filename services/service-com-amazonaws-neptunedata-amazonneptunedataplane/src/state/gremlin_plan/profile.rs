// SPDX-License-Identifier: CC0-1.0

//! The Gremlin profile REPORT: the text a profile answers with for a traversal this engine
//! has RUN.
//!
//! A profile runs the submitted traversal, measures the run and reports what it measured,
//! so every number below is read off that run ([`crate::state::MeasuredTraversal`]) — the
//! clock around each step and around writing the answer, the stream each step produced, and
//! the work each step charged against the run's budget. Nothing here is derived from the
//! query text, and a section states nothing this engine did not measure.
//!
//! The report is a banner followed by one section per thing a profile states, each headed by
//! its name underlined with `=`, in this order:
//!
//! 1. `Query String` — the traversal as it was submitted;
//! 2. `Original Traversal` — the steps that traversal compiles to, the way Apache TinkerPop
//!    prints a compiled traversal;
//! 3. `Optimized Traversal` — the plan the engine ran it as, which is the plan the explain
//!    endpoint reports (see [`super::report`]) in its optimized form;
//! 4. `Runtime (ms)` — how long running the steps took, and how long writing the answer
//!    took;
//! 5. `Traversal Metrics` — one row per step: the traversers it produced, how long it took
//!    and what share of the run that was;
//! 6. `Predicates` — how many distinct predicates the graph it ran against holds;
//! 7. `Results` — how many results the traversal answered with, and, when the request asked
//!    for them, the results themselves;
//! 8. `Index Operations` — only when the request asked for them: the statement index
//!    operations the run charged, in total and per step, for the run and for writing its
//!    answer.

use std::fmt::Write as _;
use std::time::Duration;

use super::report::{banner, heading, write_plan};
use super::{build_plan, printed_steps, Traversal};

use crate::state::{
    printed_results, serialized_results, MeasuredTraversal, ResultSerializer, StepMetrics,
};

/// The title the report is headed with, centred between two rules.
const REPORT_TITLE: &str = "Neptune Gremlin Profile";

/// Where the results string is truncated when the request named no `profile.chop`.
///
/// Source: the documented default of the Gremlin profile API's `profile.chop` parameter.
pub const DEFAULT_RESULTS_CHOP: usize = 250;

/// Whether the gathered results are displayed when the request named no `profile.results`.
///
/// Source: the documented default of the Gremlin profile API's `profile.results` parameter.
pub const DEFAULT_RESULTS_DISPLAYED: bool = true;

/// Whether the index operations are reported when the request named no `profile.indexOps`.
///
/// Source: the documented default of the Gremlin profile API's `profile.indexOps`
/// parameter.
pub const DEFAULT_INDEX_OPS_REPORTED: bool = false;

/// How wide the step column of the metrics table is, and how wide each measured column is.
///
/// The table is read as columns, so each one is padded to a fixed width: the step name on
/// the left and every measurement right-aligned under its heading.
const STEP_COLUMN: usize = 60;
const COUNT_COLUMN: usize = 10;
const TRAVERSERS_COLUMN: usize = 12;
const TIME_COLUMN: usize = 16;
const SHARE_COLUMN: usize = 9;

/// The step column's entry for the row that totals the table.
const TOTAL_ROW: &str = ">TOTAL";

/// What a column of the total row states for a measurement that does not total: a count of
/// traversers is per step, so the total row carries no number for it.
const NOT_TOTALLED: &str = "-";

/// What the RUN contributes to the report. The measurements are the run's own; the two flags
/// and the chop are what the request asked for.
#[derive(Debug)]
pub struct ProfileContext<'run> {
    /// What the run of the traversal measured.
    pub measured: &'run MeasuredTraversal,
    /// How many distinct predicates the graph the traversal ran against holds.
    pub predicate_count: usize,
    /// Whether the gathered results are displayed as well as counted (`profile.results`).
    pub results: bool,
    /// How many characters of the results string are kept, or `None` to keep all of it
    /// (`profile.chop` set to zero).
    pub chop: Option<usize>,
    /// The serializer the gathered results are written in (`profile.serializer`), or `None`
    /// to print them.
    pub serializer: Option<ResultSerializer>,
    /// Whether the index operations the run charged are reported (`profile.indexOps`).
    pub index_ops: bool,
}

/// The profile report for `query`, which `traversal` is the reading of, from what the run
/// described by `context` measured.
#[must_use]
pub fn gremlin_profile_report(
    query: &str,
    traversal: &Traversal,
    context: &ProfileContext<'_>,
) -> String {
    let printed = printed_steps(traversal);
    let plan = build_plan(traversal, &printed);
    let measured = context.measured;

    let mut report = String::new();
    banner(&mut report, REPORT_TITLE);

    heading(&mut report, "Query String");
    let _ = writeln!(report, "{}", query.trim());
    let _ = writeln!(report);

    heading(&mut report, "Original Traversal");
    let _ = writeln!(
        report,
        "[{}]",
        printed
            .iter()
            .map(|step| step.text.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(report);

    heading(&mut report, "Optimized Traversal");
    write_plan(&mut report, &plan, true);
    let _ = writeln!(report);

    heading(&mut report, "Runtime (ms)");
    let _ = writeln!(
        report,
        "Query Execution: {}",
        milliseconds(measured.execution)
    );
    let _ = writeln!(
        report,
        "Serialization: {}",
        milliseconds(measured.serialization)
    );
    let _ = writeln!(report);

    heading(&mut report, "Traversal Metrics");
    write_metrics(&mut report, &measured.steps);
    let _ = writeln!(report);

    heading(&mut report, "Predicates");
    let _ = writeln!(report, "# of predicates: {}", context.predicate_count);
    let _ = writeln!(report);

    heading(&mut report, "Results");
    let _ = writeln!(report, "Count: {}", measured.results.len());
    if context.results {
        let _ = writeln!(report, "Output: {}", chopped(context));
    }

    if context.index_ops {
        let _ = writeln!(report);
        heading(&mut report, "Index Operations");
        write_index_operations(&mut report, context);
    }
    report
}

/// The metrics table: the headings, a rule under them, one row per step that ran and a row
/// totalling what they took.
fn write_metrics(report: &mut String, steps: &[StepMetrics]) {
    let _ = writeln!(
        report,
        "{:<STEP_COLUMN$}{:>COUNT_COLUMN$}{:>TRAVERSERS_COLUMN$}{:>TIME_COLUMN$}{:>SHARE_COLUMN$}",
        "Step", "Count", "Traversers", "Time (ms)", "% Dur"
    );
    let width = STEP_COLUMN + COUNT_COLUMN + TRAVERSERS_COLUMN + TIME_COLUMN + SHARE_COLUMN;
    let _ = writeln!(report, "{}", "-".repeat(width));

    let total: Duration = steps.iter().map(|step| step.elapsed).sum();
    for step in steps {
        let _ = writeln!(
            report,
            "{:<STEP_COLUMN$}{:>COUNT_COLUMN$}{:>TRAVERSERS_COLUMN$}{:>TIME_COLUMN$}{:>SHARE_COLUMN$}",
            step.step,
            step.count,
            // Every traverser this engine carries holds one element, so a step produces as
            // many traversers as it produced results: nothing is bulked into one traverser.
            step.count,
            milliseconds(step.elapsed),
            share(step.elapsed, total),
        );
    }
    let _ = writeln!(
        report,
        "{:>STEP_COLUMN$}{:>COUNT_COLUMN$}{:>TRAVERSERS_COLUMN$}{:>TIME_COLUMN$}{:>SHARE_COLUMN$}",
        TOTAL_ROW,
        NOT_TOTALLED,
        NOT_TOTALLED,
        milliseconds(total),
        NOT_TOTALLED,
    );
}

/// The index-operation report: what the run charged in total and per step, and what writing
/// its answer charged.
///
/// One unit is charged before each statement the run reads from the store and each value it
/// materialises, so what is reported is the work this run really did.
fn write_index_operations(report: &mut String, context: &ProfileContext<'_>) {
    let measured = context.measured;
    let _ = writeln!(report, "Query execution:");
    let _ = writeln!(
        report,
        "    # of statement index ops: {}",
        measured.execution_index_ops
    );
    for step in &measured.steps {
        let _ = writeln!(report, "        {}: {}", step.step, step.index_ops);
    }
    let _ = writeln!(report, "Serialization:");
    let _ = writeln!(
        report,
        "    # of statement index ops: {}",
        measured.serialization_index_ops
    );
}

/// The results string the report states, truncated where the request asked for it to be.
///
/// The results are printed as a report shows them unless the request named a serializer, in
/// which case they are written in that format; either way the string is cut at the number of
/// characters `profile.chop` named, which is what keeps a report of a large result set
/// readable.
fn chopped(context: &ProfileContext<'_>) -> String {
    let gathered = match context.serializer {
        Some(serializer) => serialized_results(&context.measured.results, serializer),
        None => printed_results(&context.measured.results),
    };
    match context.chop {
        Some(characters) => gathered.chars().take(characters).collect(),
        None => gathered,
    }
}

/// A span in milliseconds, as the report states one: three decimal places, which is the
/// resolution a profile reports a step's time at.
fn milliseconds(span: Duration) -> String {
    format!("{:.3}", span.as_secs_f64() * 1_000.0)
}

/// What share of `total` the span `part` is, as a percentage with two decimal places.
///
/// A run every step of which measured zero — one the clock could not separate — has no
/// share to report, so each step reports none of it rather than a share of nothing.
fn share(part: Duration, total: Duration) -> String {
    if total.is_zero() {
        return "0.00".to_string();
    }
    format!("{:.2}", part.as_secs_f64() / total.as_secs_f64() * 100.0)
}

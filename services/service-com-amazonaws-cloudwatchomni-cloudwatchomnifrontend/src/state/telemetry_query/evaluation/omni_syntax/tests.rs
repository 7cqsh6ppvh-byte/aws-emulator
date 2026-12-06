// SPDX-License-Identifier: CC0-1.0

//! What the query language's own forms are named as, and what the engine then answers for
//! them.
//!
//! The cases span what the rules of this module generalise over: which form is named (an array
//! written out, its expansion into rows, a relative window, a division), the UNIT and the shape
//! a relative window is written in, the class and the count of the elements an expansion
//! answers rows for, whether the expansion is written in the statement or inside a view's
//! definition, and whether a divisor is zero.

use super::*;

use super::super::{evaluate, RunCancellation, Row};

/// The one query `text` is, as the admission reads it.
fn statement_of(text: &str) -> Statement {
    crate::state::one_query_of(text).unwrap_or_else(|| panic!("{text:?} is one query"))
}

/// `text` as the engine is handed it, with every form the engine has no production for named
/// where it has one.
fn named(text: &str) -> String {
    let mut statement = statement_of(text);
    as_engine_productions(&mut statement);
    statement.to_string()
}

/// The rows running `text` answers over the account's datastore, with `views` defined.
fn run(text: &str, views: &[(&str, &str)]) -> Result<Vec<Row>, String> {
    let views: Vec<(String, Statement)> = views
        .iter()
        .map(|(view, definition)| ((*view).to_string(), statement_of(definition)))
        .collect();
    evaluate(
        &statement_of(text),
        &["default"],
        &views,
        &RunCancellation::default(),
    )
}

/// The window a statement bounds its scan with, written relative to the instant the run
/// happens at — the form the engine's grammar has no interval literal for.
const RELATIVE_WINDOW: &str = "WHERE `@timestamp` BETWEEN now() - INTERVAL '1' HOUR AND now()";

/// The value of column `column` in each row of `rows`, in the order the run answered them.
fn column_of(rows: &[Row], column: &str) -> Vec<Option<String>> {
    rows.iter().map(|row| row.get(column).cloned()).collect()
}

#[test]
fn each_form_the_engine_lacks_is_named_where_the_engine_has_a_production() {
    // Rows differ along WHICH form is named and whether the statement carries one at all: a
    // statement writing none is handed to the engine exactly as it was admitted.
    for (case, text, expected) in [
        (
            "no form of its own",
            "SELECT count(*) AS n FROM t",
            vec!["SELECT count(*) AS n FROM t"],
        ),
        (
            "an array written out",
            "SELECT make_array(1, 'two') AS a FROM t",
            vec!["json_array(1, 'two')"],
        ),
        (
            "an array expanded into rows",
            "SELECT unnest(make_array(1, 2)) AS v FROM t",
            vec![
                "\"__omni_unnest_0\".value AS v",
                "json_each(json_array(1, 2)) AS \"__omni_unnest_0\"",
            ],
        ),
        (
            "two arrays expanded in one select list",
            "SELECT unnest(make_array(1)) AS v, unnest(make_array(2)) AS w FROM t",
            vec!["\"__omni_unnest_0\".value", "\"__omni_unnest_1\".value"],
        ),
        (
            "an array expanded in a branch of a set operation",
            "SELECT unnest(make_array(1)) AS v FROM t UNION ALL SELECT unnest(make_array(2)) AS \
             v FROM t",
            vec!["\"__omni_unnest_0\".value", "\"__omni_unnest_1\".value"],
        ),
        (
            "a relative window",
            "SELECT 1 AS n FROM t WHERE at > now() - INTERVAL '1' HOUR",
            vec!["now() - 3600000000000"],
        ),
        (
            "a division",
            "SELECT 1 / n AS q FROM t",
            vec!["1 / __omni_nonzero_divisor(n)"],
        ),
        (
            "a remainder",
            "SELECT 7 % n AS r FROM t",
            vec!["7 % __omni_nonzero_divisor(n)"],
        ),
        (
            "a division of a division",
            "SELECT 8 / 4 / 2 AS q FROM t",
            vec!["__omni_nonzero_divisor(4)", "__omni_nonzero_divisor(2)"],
        ),
        (
            "an expansion whose call is of another shape, left as written",
            "SELECT unnest(make_array(1), make_array(2)) AS v FROM t",
            vec!["unnest("],
        ),
    ] {
        let rewritten = named(text);
        for fragment in expected {
            assert!(
                rewritten.contains(fragment),
                "case {case:?}: expected the statement handed to the engine to carry \
                 {fragment:?}, got {rewritten:?}"
            );
        }
        // Nothing of the language's own array forms may be left for the engine to resolve.
        assert!(
            !rewritten.contains("make_array") && !rewritten.contains("INTERVAL"),
            "case {case:?}: no form the engine lacks may be left, got {rewritten:?}"
        );
        // One wrapping per divisor: the guard is never nested inside itself.
        assert!(
            !rewritten.contains("__omni_nonzero_divisor(__omni_nonzero_divisor"),
            "case {case:?}: a divisor is checked once, got {rewritten:?}"
        );
    }
}

#[test]
fn a_relative_window_is_read_as_the_nanoseconds_it_counts() {
    // Rows differ along the UNIT the span is written in — every unit that is a fixed count of
    // nanoseconds, at the spelling and the plural a statement may write it in — the sign and
    // the shape of its count, and the form the literal itself is written in.
    for (case, written, expected) in [
        ("nanoseconds", "INTERVAL '5' NANOSECOND", Some(5_i64)),
        ("microseconds", "INTERVAL '5' MICROSECOND", Some(5_000)),
        ("milliseconds", "INTERVAL '5' MILLISECOND", Some(5_000_000)),
        ("seconds", "INTERVAL '30' SECOND", Some(30_000_000_000)),
        ("minutes", "INTERVAL '2' MINUTE", Some(120_000_000_000)),
        ("hours", "INTERVAL '1' HOUR", Some(3_600_000_000_000)),
        ("days", "INTERVAL '1' DAY", Some(86_400_000_000_000)),
        ("weeks", "INTERVAL '1' WEEK", Some(604_800_000_000_000)),
        ("a plural unit", "INTERVAL '2' HOURS", Some(7_200_000_000_000)),
        ("a lowercase unit", "INTERVAL '2' minute", Some(120_000_000_000)),
        ("a count written as a number", "INTERVAL 90 SECOND", Some(90_000_000_000)),
        ("a fractional count", "INTERVAL '1.5' HOUR", Some(5_400_000_000_000)),
        ("a negative count", "INTERVAL '-1' HOUR", Some(-3_600_000_000_000)),
        ("a unit inside the literal", "INTERVAL '90 minutes'", Some(5_400_000_000_000)),
        (
            "several units inside the literal",
            "INTERVAL '1 day 2 hours'",
            Some(93_600_000_000_000),
        ),
        // A unit of calendar length is no fixed count of nanoseconds, and neither is a span
        // written between two units or one carrying no unit at all.
        ("a month", "INTERVAL '1' MONTH", None),
        ("a year", "INTERVAL '1' YEAR", None),
        ("a span between two units", "INTERVAL '1-2' YEAR TO MONTH", None),
        ("no unit at all", "INTERVAL '7'", None),
    ] {
        let statement = statement_of(&format!("SELECT {written} AS span"));
        let mut counted = None;
        let _ = ::sqlparser::ast::visit_expressions(&statement, |expression: &Expr| {
            if let Expr::Interval(interval) = expression {
                counted = interval_nanos(interval);
            }
            ControlFlow::<()>::Continue(())
        });
        assert_eq!(
            counted, expected,
            "case {case:?}: expected {expected:?} nanoseconds, got {counted:?}"
        );
    }
}

#[test]
fn an_expanded_array_answers_one_row_per_element_in_the_statements_own_order() {
    // Rows differ along the CLASS of the elements, how many there are, the order asked for and
    // whether the statement bounds the rows it takes — and the window is the relative one the
    // engine's grammar has no literal for, so the whole run depends on both forms being named.
    for (case, projection, expected) in [
        (
            "whole numbers, largest first",
            "SELECT unnest(make_array(412, 857, 136, 690)) AS v FROM (SELECT count(*) AS n FROM \
             default {WINDOW}) ORDER BY v DESC",
            vec!["857", "690", "412", "136"],
        ),
        (
            "the same elements, smallest first",
            "SELECT unnest(make_array(412, 857, 136, 690)) AS v FROM (SELECT count(*) AS n FROM \
             default {WINDOW}) ORDER BY v ASC",
            vec!["136", "412", "690", "857"],
        ),
        (
            "text elements",
            "SELECT unnest(make_array('fig', 'date', 'apple')) AS v FROM (SELECT count(*) AS n \
             FROM default {WINDOW}) ORDER BY v",
            vec!["apple", "date", "fig"],
        ),
        (
            "approximate elements",
            "SELECT unnest(make_array(1.5, 0.5)) AS v FROM (SELECT count(*) AS n FROM default \
             {WINDOW}) ORDER BY v",
            vec!["0.5", "1.5"],
        ),
        (
            "one element",
            "SELECT unnest(make_array(7)) AS v FROM (SELECT count(*) AS n FROM default \
             {WINDOW})",
            vec!["7"],
        ),
        (
            "only the rows the statement takes",
            "SELECT unnest(make_array(412, 857, 136)) AS v FROM (SELECT count(*) AS n FROM \
             default {WINDOW}) ORDER BY v DESC LIMIT 2",
            vec!["857", "412"],
        ),
        (
            "elements the statement computes rather than writes out",
            "SELECT unnest(make_array(length('abcd'), 2 * 3)) AS v FROM (SELECT count(*) AS n \
             FROM default {WINDOW}) ORDER BY v",
            vec!["4", "6"],
        ),
    ] {
        let text = projection.replace("{WINDOW}", RELATIVE_WINDOW);
        let rows = run(&text, &[])
            .unwrap_or_else(|reason| panic!("case {case:?}: the statement runs: {reason}"));
        let answered = column_of(&rows, "v");
        let expected: Vec<Option<String>> = expected
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?}, got {rows:?}"
        );
    }
}

#[test]
fn a_view_defined_by_an_expansion_is_read_as_the_rows_it_expands() {
    // The expansion is inside the view's BODY, which the run confines to an untrusted schema:
    // a query over the view reads the rows that definition expands, as the view stands.
    let definition = format!(
        "SELECT unnest(make_array(734, 218, 965, 341, 587)) AS v FROM (SELECT count(*) AS n \
         FROM default {RELATIVE_WINDOW})"
    );
    for (case, text, expected) in [
        (
            "every row of the view, ascending",
            "SELECT v FROM `view.spread` ORDER BY v ASC",
            vec!["218", "341", "587", "734", "965"],
        ),
        (
            "the two largest",
            "SELECT v FROM `view.spread` ORDER BY v DESC LIMIT 2",
            vec!["965", "734"],
        ),
        (
            "a fold of the view's rows",
            "SELECT count(*) AS v FROM `view.spread`",
            vec!["5"],
        ),
    ] {
        let rows = run(text, &[("view.spread", &definition)])
            .unwrap_or_else(|reason| panic!("case {case:?}: the statement runs: {reason}"));
        let answered = column_of(&rows, "v");
        let expected: Vec<Option<String>> = expected
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?}, got {rows:?}"
        );
    }
}

#[test]
fn a_zero_divisor_fails_the_run_and_every_other_divisor_computes() {
    // Rows differ along the divisor: zero written out, zero computed by a fold of no records,
    // an approximate zero, each of the two operators a zero divisor makes no value of — and,
    // beside them, the divisors that do compute, including the absent value that is no zero.
    for (case, projection, expected) in [
        ("a divisor written as zero", "count(*) / 0", None),
        ("a remainder by zero", "count(*) % 0", None),
        ("a divisor folded from no records", "1 / count(*)", None),
        ("an approximate zero", "count(*) / 0.0", None),
        ("a zero divisor inside a sum", "1 + 8 / (count(*) * 2)", None),
        ("a divisor of one", "1 / (count(*) + 1)", Some("1")),
        ("whole division", "7 / (count(*) + 2)", Some("3")),
        ("approximate division", "7.0 / (count(*) + 2)", Some("3.5")),
        ("a remainder by a non-zero divisor", "7 % (count(*) + 2)", Some("1")),
        // An absent value is not a zero: dividing by it is the absent value SQL answers, which
        // a row carries no entry for, rather than a fault.
        ("a divisor with no value", "1 / max(latency)", Some("")),
    ] {
        let text =
            format!("SELECT {projection} AS ratio FROM default {RELATIVE_WINDOW}");
        let answered = run(&text, &[]);
        match expected {
            None => assert!(
                answered.is_err(),
                "case {case:?}: expected the run to fail, got {answered:?}"
            ),
            Some(value) => {
                let rows = answered.unwrap_or_else(|reason| {
                    panic!("case {case:?}: the statement runs: {reason}")
                });
                let read = column_of(&rows, "ratio");
                let expected = vec![(!value.is_empty()).then(|| value.to_string())];
                assert_eq!(
                    read, expected,
                    "case {case:?}: expected {expected:?}, got {rows:?}"
                );
            }
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! What the engine is handed, and what it answers.
//!
//! The cases span what the rules of this module generalise over: which names are rendered as
//! the one identifier the store resolved and which are left as the statement wrote them, the
//! fields a record is read as carrying, the readings of an instant a window is bounded with,
//! and the values a row carries for each class the engine answers.

use super::*;

/// The one query `text` is, as the admission reads it.
fn statement_of(text: &str) -> Statement {
    crate::state::one_query_of(text).unwrap_or_else(|| panic!("{text:?} is one query"))
}

/// The rows running `text` over a datastore named `datastore` answers, with `views` in the
/// account.
fn run(text: &str, views: &[(&str, &str)]) -> Result<Vec<Row>, String> {
    let views: Vec<(String, Statement)> = views
        .iter()
        .map(|(named, definition)| ((*named).to_string(), statement_of(definition)))
        .collect();
    evaluate(
        &statement_of(text),
        &["default"],
        &views,
        &RunCancellation::default(),
    )
}

#[test]
fn a_name_the_store_resolved_is_rendered_as_the_one_identifier_it_names() {
    let relations = vec!["default".to_string(), "view.errors".to_string()];
    // Rows differ along the FORM the name was written in and whether the store resolved it:
    // a word the engine's own grammar reserves, a dotted name that is one view rather than a
    // table in a schema, a quoted spelling of the same view, and a name the statement
    // defined for itself, which is left exactly as written.
    for (case, text, expected) in [
        (
            "a datastore whose name the grammar reserves",
            "SELECT 1 FROM default",
            "SELECT 1 FROM \"default\"",
        ),
        (
            "a dotted view name",
            "SELECT 1 FROM view.errors",
            "SELECT 1 FROM \"view.errors\"",
        ),
        (
            "a quoted view name",
            "SELECT 1 FROM \"view.errors\"",
            "SELECT 1 FROM \"view.errors\"",
        ),
        (
            "a name the statement defined for itself",
            "WITH recent AS (SELECT 1 FROM default) SELECT 2 FROM recent",
            "WITH recent AS (SELECT 1 FROM \"default\") SELECT 2 FROM recent",
        ),
    ] {
        let rendered = rendered_for_engine(&statement_of(text), &relations);
        assert_eq!(
            rendered, expected,
            "case {case:?}: expected {expected:?}, got {rendered:?}"
        );
    }
}

#[test]
fn a_record_carries_its_own_instant_and_every_field_the_reading_names() {
    let mut fields = Fields::new();
    note_field(&mut fields, TELEMETRY_INSTANT_FIELD);
    read_fields(
        &statement_of(
            "SELECT lower(d.service) AS name FROM default d WHERE d.latency > 1 AND `@message` \
             LIKE '%fault%' GROUP BY service",
        ),
        &mut fields,
    );
    let named: Vec<&str> = fields.values().map(String::as_str).collect();
    assert_eq!(
        named,
        vec!["@message", "@timestamp", "latency", "service"],
        "expected the instant plus every field the statement names, got {named:?}"
    );

    // A field is ONE field however the reading spells it, so the record it builds is a table
    // this engine accepts rather than one with a column named twice.
    let mut spelled = Fields::new();
    read_fields(
        &statement_of("SELECT Service FROM default WHERE service > 1 AND SERVICE < 2"),
        &mut spelled,
    );
    let named: Vec<&str> = spelled.values().map(String::as_str).collect();
    assert!(
        named.len() == 1 && named[0].eq_ignore_ascii_case("service"),
        "expected one field for one name however spelled, got {named:?}"
    );
    let ran = run("SELECT count(*) AS n FROM default WHERE Service > 1 AND SERVICE < 2", &[]);
    assert!(
        ran.is_ok(),
        "a statement spelling one field two ways must still run, got {ran:?}"
    );
}

#[test]
fn an_instant_is_read_from_each_form_a_window_is_written_in() {
    // Rows differ along the FORM the instant was written in, since a window may be bounded by
    // text or by a count since the epoch, and along the unit the reading names. Every one of
    // them answers the instant in the unit the window's own bounds are written in.
    for (case, expression, expected) in [
        (
            "an RFC 3339 instant",
            "to_timestamp('2026-01-01T00:00:00Z')",
            Some("1767225600000000000".to_string()),
        ),
        (
            "an instant written with a space",
            "to_timestamp('2026-01-01 00:00:00')",
            Some("1767225600000000000".to_string()),
        ),
        (
            "a date alone, which names that day's midnight",
            "to_timestamp('2026-01-01')",
            Some("1767225600000000000".to_string()),
        ),
        (
            "a count of seconds since the epoch",
            "to_timestamp(1767225600)",
            Some("1767225600000000000".to_string()),
        ),
        (
            "a count of seconds, with the unit named",
            "to_timestamp_seconds(1767225600)",
            Some("1767225600000000000".to_string()),
        ),
        (
            "a count of milliseconds, with the unit named",
            "to_timestamp_millis(1767225600250)",
            Some("1767225600250000000".to_string()),
        ),
        ("no instant at all", "to_timestamp(NULL)", None),
    ] {
        let rows = run(&format!("SELECT {expression} AS at"), &[])
            .unwrap_or_else(|reason| panic!("case {case:?}: the statement runs: {reason}"));
        // One row: the projection reads no record, so it answers the value it computed —
        // and a reading that answered no instant carries no entry for the column.
        let read = rows
            .first()
            .map(|row| row.get("at").cloned())
            .unwrap_or_else(|| panic!("case {case:?}: one row, got {rows:?}"));
        assert_eq!(
            read, expected,
            "case {case:?}: expected {expected:?}, got {read:?}"
        );
    }

    // Text that names no instant is no instant: the run fails rather than answering some
    // other one.
    let failed = run("SELECT to_timestamp('yesterday') AS at", &[]);
    assert!(
        failed.is_err(),
        "text that names no instant must fail the run, got {failed:?}"
    );
}

#[test]
fn a_view_is_read_through_the_definition_the_admission_read() {
    // A view over the datastore, and a view over that view: the run reads each through the
    // query its definition is, so a projection of the outer statement reads the inner one.
    let rows = run(
        "SELECT count(*) + 7 AS n FROM view.of_a_view",
        &[
            ("view.errors", "SELECT service FROM default"),
            ("view.of_a_view", "SELECT * FROM view.errors"),
        ],
    )
    .expect("the statement runs over the views the account holds");
    assert_eq!(
        rows,
        vec![[("n".to_string(), "7".to_string())].into_iter().collect()],
        "expected the one row the fold of the view's (empty) rows answers, got {rows:?}"
    );
}

#[test]
fn a_value_is_reported_as_the_text_of_its_own_class() {
    let rows = run(
        "SELECT 1 AS whole, 1.5 AS approximate, 2.0 AS whole_double, 'text' AS written, \
         NULL AS missing, x'4f6b' AS raw",
        &[],
    )
    .expect("the statement runs");
    let read = rows.first().expect("one row");
    let mut pairs: Vec<(&str, &str)> = read
        .iter()
        .map(|(column, value)| (column.as_str(), value.as_str()))
        .collect();
    pairs.sort_unstable();
    assert_eq!(
        pairs,
        vec![
            ("approximate", "1.5"),
            ("raw", "4f6b"),
            ("whole", "1"),
            ("whole_double", "2.0"),
            ("written", "text"),
        ],
        "expected each class rendered as its own text, and no entry for a null, got {pairs:?}"
    );
}

#[test]
fn a_result_set_past_the_runs_budget_fails_rather_than_being_retained() {
    // What the budget is charged on, rather than one oversized value: the rows differ along
    // WHERE the cost sits — in the values, in the column name each row repeats, and in the
    // row count — and a run whose result would hold more than the budget is refused instead of
    // being kept in the store.
    let long_alias = "x".repeat(1_000);
    let wide_value = "v".repeat(2_000);
    for (case, text, held) in [
        (
            "a result set of one small row",
            "SELECT 1 AS n".to_string(),
            true,
        ),
        (
            "many rows, each repeating a long column name",
            format!(
                "WITH RECURSIVE counted(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counted \
                 WHERE n < 100000) SELECT n AS {long_alias} FROM counted"
            ),
            false,
        ),
        (
            "many rows, each carrying a wide value",
            format!(
                "WITH RECURSIVE counted(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counted \
                 WHERE n < 100000) SELECT '{wide_value}' AS v FROM counted"
            ),
            false,
        ),
        (
            "more rows than the count alone allows, each tiny",
            "WITH RECURSIVE counted(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counted WHERE \
             n < 100000) SELECT n FROM counted"
                .to_string(),
            false,
        ),
    ] {
        let answered = run(&text, &[]);
        assert_eq!(
            answered.is_ok(),
            held,
            "case {case:?}: expected a run the budget {}, got {answered:?}",
            if held { "admits" } else { "refuses" }
        );
    }
}

#[test]
fn a_run_told_to_stop_answers_no_rows() {
    // The engine's work BLOCKS, so what releases its thread is the run reading the signal as
    // it works: a run told to stop is abandoned rather than answering a result.
    let cancellation = RunCancellation::default();
    cancellation.store(true, Ordering::SeqCst);
    let text = "WITH RECURSIVE counted(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counted \
                WHERE n < 1000000) SELECT count(*) AS n FROM counted";
    let stopped = evaluate(&statement_of(text), &["default"], &[], &cancellation);
    assert!(
        stopped.is_err(),
        "a run told to stop must not answer rows, got {stopped:?}"
    );
    // ... and the same statement runs when nothing tells it to stop.
    let ran = evaluate(
        &statement_of(text),
        &["default"],
        &[],
        &RunCancellation::default(),
    );
    assert!(
        ran.is_ok(),
        "the same statement must run when nothing stops it, got {ran:?}"
    );
}

#[test]
fn only_so_many_runs_are_evaluated_at_once() {
    // A run holds one thread for as long as it takes, so the places are counted: a request
    // that finds none is answered rather than queued, and a place is free again once the run
    // that held it stops.
    let held: Vec<RunPermit> = (0..CONCURRENT_RUNS)
        .map(|place| {
            RunPermit::take().unwrap_or_else(|| panic!("place {place} is free before any run"))
        })
        .collect();
    assert!(
        RunPermit::take().is_none(),
        "expected no place past the {CONCURRENT_RUNS} runs this process evaluates at once"
    );
    drop(held);
    assert!(
        RunPermit::take().is_some(),
        "a place must be free again once the runs holding them stop"
    );
}

#[test]
fn a_statement_that_reaches_outside_the_database_does_not_run() {
    // The engine is confined: a statement is a READ of what this run's database was built
    // from, so the host-filesystem escapes and the engine's own switches are refused.
    for (case, text) in [
        (
            "a function the engine defines that the permitted list does not",
            "SELECT sqlite_version() AS build",
        ),
        (
            "a function that reads a host file",
            "SELECT readfile('/etc/hosts') AS taken",
        ),
        (
            "a function that writes one",
            "SELECT writefile('/tmp/taken', 'x') AS taken",
        ),
        (
            "the engine's own code loader",
            "SELECT load_extension('x') AS taken",
        ),
    ] {
        let refused = run(text, &[]);
        assert!(
            refused.is_err(),
            "case {case:?}: expected the run to be refused, got {refused:?}"
        );
    }
}

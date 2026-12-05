// SPDX-License-Identifier: CC0-1.0

//! What a run answers over the EMPTY input this store's datastores are — the folds this
//! module's own name is the history of: the rows used to be read off the statement's select
//! list by a hand-rolled fold of an aggregation, and are now what the engine computes.
//!
//! The rows span what the rule generalises over rather than one recorded query: what the
//! projection DOES with its input (reports a record, folds one, computes a value without
//! reading one), how many rows that answers, how the column is named, and what a column with
//! no value over no records carries.

use super::*;
use crate::state::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState as State;

/// The window every case bounds its scan with, since an unbounded one is refused before any
/// run happens.
const WINDOW: &str = "WHERE `@timestamp` BETWEEN to_timestamp('2026-01-01T00:00:00Z') AND \
                      to_timestamp('2026-01-02T00:00:00Z')";

/// The rows `query_string` answers over this account's (empty) telemetry, as the pairs a
/// `Row` carries, with the status the run reached.
fn run(query_string: &str) -> (String, Vec<Vec<(String, String)>>) {
    let store = State::default();
    let scan = store
        .admit_telemetry_query(query_string)
        .unwrap_or_else(|reason| panic!("the query {query_string:?} is admitted: {reason}"))
        .run();
    assert_eq!(
        scan.records_matched,
        i64::try_from(scan.rows.len()).unwrap_or(i64::MAX),
        "the run matched the records it answered, got {scan:?}"
    );
    let rows = scan
        .rows
        .iter()
        .map(|row| {
            let mut pairs: Vec<(String, String)> = row
                .iter()
                .map(|(column, value)| (column.clone(), value.clone()))
                .collect();
            pairs.sort();
            pairs
        })
        .collect();
    (scan.status.clone(), rows)
}

/// One expected row, from the pairs written out in a case.
fn row(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut row: Vec<(String, String)> = pairs
        .iter()
        .map(|(column, value)| ((*column).to_string(), (*value).to_string()))
        .collect();
    row.sort();
    row
}

#[test]
fn a_statement_is_evaluated_over_the_empty_input_the_datastores_are() {
    for (case, projection, expected) in [
        ("a record reported", "service", vec![]),
        ("every field reported", "*", vec![]),
        ("a scalar over a record's own field", "lower(service) AS name", vec![]),
        ("an aliased count", "count(*) AS n", vec![row(&[("n", "0")])]),
        (
            "a count of one field",
            "count(service) AS seen",
            vec![row(&[("seen", "0")])],
        ),
        (
            "a sum, which has no value over no records",
            "sum(latency) AS total",
            vec![row(&[])],
        ),
        (
            "a count beside an aggregate with no value",
            "count(*) AS n, max(latency) AS worst",
            vec![row(&[("n", "0")])],
        ),
        (
            "arithmetic over an aggregate, which the fold could not compute",
            "count(*) * 3 + 5 AS total",
            vec![row(&[("total", "5")])],
        ),
        (
            "a division by an aggregate the statement keeps non-zero",
            "1 / (count(*) + 1) AS ratio",
            vec![row(&[("ratio", "1")])],
        ),
        (
            "a literal beside an aggregate",
            "'east' AS bucket, count(*) + 40 AS hits",
            vec![row(&[("bucket", "east"), ("hits", "40")])],
        ),
    ] {
        let (status, rows) = run(&format!(
            "SELECT {projection} FROM {DEFAULT_DATASTORE} {WINDOW}"
        ));
        assert_eq!(
            status, QUERY_STATUS_COMPLETE,
            "case {case:?}: the run is over, got {status:?}"
        );
        assert_eq!(
            rows, expected,
            "case {case:?}: expected {expected:?}, got {rows:?}"
        );
    }
}

#[test]
fn a_grouping_answers_one_row_per_group_and_an_empty_input_has_none() {
    let (status, rows) = run(&format!(
        "SELECT service, count(*) AS n FROM {DEFAULT_DATASTORE} {WINDOW} GROUP BY service"
    ));
    assert_eq!(
        (status.as_str(), rows.as_slice()),
        (QUERY_STATUS_COMPLETE, [].as_slice()),
        "a grouped statement answers one row per group, and no record is no group, got {rows:?}"
    );
}

#[test]
fn each_branch_of_a_set_operation_answers_its_own_row_in_the_order_asked_for() {
    // Three branches, each folding the same empty input into one row of its own, ordered by
    // the column the statement orders on: the rows are the PROJECTION's, so paging a result
    // set is exercised by a statement that reads no record at all.
    let branch = |bucket: &str, hits: i64| {
        format!(
            "SELECT '{bucket}' AS bucket, count(*) + {hits} AS hits FROM {DEFAULT_DATASTORE} \
             {WINDOW}"
        )
    };
    let query_string = format!(
        "{} UNION ALL {} UNION ALL {} ORDER BY hits DESC",
        branch("east", 40),
        branch("north", 15),
        branch("west", 3)
    );
    let (status, rows) = run(&query_string);
    assert_eq!(
        status, QUERY_STATUS_COMPLETE,
        "the run is over, got {status:?}"
    );
    assert_eq!(
        rows,
        vec![
            row(&[("bucket", "east"), ("hits", "40")]),
            row(&[("bucket", "north"), ("hits", "15")]),
            row(&[("bucket", "west"), ("hits", "3")]),
        ],
        "expected one row per branch in the order the statement asks for, got {rows:?}"
    );
}

#[test]
fn a_column_is_named_as_the_statement_names_it() {
    let (_, rows) = run(&format!(
        "SELECT count(*) FROM {DEFAULT_DATASTORE} {WINDOW}"
    ));
    let named: Vec<String> = rows
        .first()
        .map(|row| row.iter().map(|(column, _)| column.clone()).collect())
        .unwrap_or_default();
    assert_eq!(
        named,
        vec!["count(*)".to_string()],
        "an unaliased column is named as the statement wrote it, got {named:?}"
    );
}

#[test]
fn a_run_the_engine_cannot_complete_is_recorded_failed_with_no_rows() {
    // A reference nothing of the reading binds: the statement parses, names the account's
    // datastore and bounds its window, so it is ADMITTED — and then does not run.
    let store = State::default();
    let scan = store
        .admit_telemetry_query(&format!(
            "SELECT count(*) AS n FROM {DEFAULT_DATASTORE} d1 JOIN {DEFAULT_DATASTORE} d2 ON \
             true {WINDOW}"
        ))
        .expect("a bounded query over the account's datastore is admitted")
        .run();
    assert_eq!(
        (
            scan.status.as_str(),
            scan.rows.len(),
            scan.records_matched,
            scan.records_scanned
        ),
        (QUERY_STATUS_FAILED, 0, 0, 0),
        "a run that produced no result reports the failure rather than an empty success, got \
         {scan:?}"
    );
}

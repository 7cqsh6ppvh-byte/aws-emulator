// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what a telemetry RUN answers: the rows its statement projects, the
//! statistics of the run, and how a read pages them.
//!
//! The rules pinned here, over a SET of statements rather than one recorded query:
//!
//! * the rows a completed run answers are what EVALUATING the submitted statement over the
//!   telemetry the account holds projects — one row per result row, each value serialized as
//!   a string, in the order the statement's ordering clause asks for. So a projection that
//!   folds its input answers its one row, each branch of a set operation answers its own, a
//!   grouping answers one row per group (and no record is no group), and a projection that
//!   reports records answers none;
//! * `statistics.recordsMatched` is the number of records the run matched — the result records
//!   it answered, the whole set rather than the page a read reports;
//! * a read is paged at `maxResults` and offers a `nextToken` exactly while rows remain, so
//!   the pages of one result set partition it, in order, each row once;
//! * a view is read through the query its definition is, so a run over one projects what that
//!   definition projects.
//!
//! Every call goes through a real operation handler holding the shared engine, and each
//! assertion names its case and the actual value.

use std::collections::HashMap;

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::GetTelemetryQueryResultsInput;
use omni::state::{DEFAULT_DATASTORE, QUERY_STATUS_COMPLETE};

use super::telemetry_query_execution::Omni;

/// The window every statement bounds its scan with, written the way a caller bounds one: over
/// the field a telemetry record carries its own instant in, between two instants the query
/// language's own reading of a written timestamp names.
const WINDOW: &str = "WHERE `@timestamp` BETWEEN to_timestamp('2026-01-01T00:00:00Z') AND \
                      to_timestamp('2026-01-02T00:00:00Z')";

/// One case of the projection table: what a failing assertion calls it, the statement run,
/// and the rows it must answer.
type Case = (&'static str, String, Vec<HashMap<String, String>>);

/// A row as the wire carries one: a map of column to value.
fn row(columns: &[(&str, &str)]) -> HashMap<String, String> {
    columns
        .iter()
        .map(|(column, value)| ((*column).to_string(), (*value).to_string()))
        .collect()
}

/// One branch of a set operation: a label of its own and a count of the records the window
/// matched, offset so the branches differ.
fn branch(label: &str, offset: i64) -> String {
    format!(
        "SELECT '{label}' AS label, count(*) + {offset} AS tally FROM {DEFAULT_DATASTORE} {WINDOW}"
    )
}

/// A statement whose result set is one row per `branches` entry, ordered by the label each
/// carries.
fn union_of(branches: &[(&str, i64)]) -> String {
    let written: Vec<String> = branches
        .iter()
        .map(|(label, offset)| branch(label, *offset))
        .collect();
    format!("{} ORDER BY label", written.join(" UNION ALL "))
}

#[tokio::test]
async fn a_run_answers_the_rows_its_statement_projects() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");

    // Rows differ along what the statement DOES with its input and along the class of each
    // value it projects, because that is what decides the result rows: a fold, a computation
    // over a fold, a set operation of several folds, a grouping, and a projection of records.
    let cases: Vec<Case> = vec![
        (
            "a single aggregate projection",
            format!("SELECT count(*) AS tally FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![row(&[("tally", "0")])],
        ),
        (
            "arithmetic over an aggregate",
            format!("SELECT (count(*) + 3) * 3 AS tally FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![row(&[("tally", "9")])],
        ),
        (
            "a text value beside a whole number and an approximate one",
            format!(
                "SELECT 'east' AS bucket, count(*) + 40 AS hits, count(*) + 0.5 AS share FROM \
                 {DEFAULT_DATASTORE} {WINDOW}"
            ),
            vec![row(&[("bucket", "east"), ("hits", "40"), ("share", "0.5")])],
        ),
        (
            "a column with no value over no records, which carries no entry",
            format!(
                "SELECT count(*) AS tally, max(latency) AS worst FROM {DEFAULT_DATASTORE} {WINDOW}"
            ),
            vec![row(&[("tally", "0")])],
        ),
        (
            "one branch",
            union_of(&[("north", 15)]),
            vec![row(&[("label", "north"), ("tally", "15")])],
        ),
        (
            "two branches",
            union_of(&[("north", 15), ("east", 40)]),
            vec![
                row(&[("label", "east"), ("tally", "40")]),
                row(&[("label", "north"), ("tally", "15")]),
            ],
        ),
        (
            "three branches, ordered by the column the statement orders on",
            union_of(&[("west", 3), ("north", 15), ("east", 40)]),
            vec![
                row(&[("label", "east"), ("tally", "40")]),
                row(&[("label", "north"), ("tally", "15")]),
                row(&[("label", "west"), ("tally", "3")]),
            ],
        ),
        (
            "a grouping, which answers one row per group and no record is no group",
            format!(
                "SELECT service, count(*) AS tally FROM {DEFAULT_DATASTORE} {WINDOW} GROUP BY \
                 service"
            ),
            vec![],
        ),
        (
            "a projection of records, which answers one row per record",
            format!("SELECT service, latency FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![],
        ),
    ];

    for (case, query_string, expected) in cases {
        let submitted = omni
            .start_query(&session, &query_string)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));
        let read = omni
            .results_of(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the results are readable: {error:?}"));
        assert_eq!(
            read.status, QUERY_STATUS_COMPLETE,
            "case {case:?}: the run is over, got {:?}",
            read.status
        );
        assert_eq!(
            read.rows.as_deref(),
            Some(expected.as_slice()),
            "case {case:?}: expected {expected:?}, got {:?}",
            read.rows
        );
        // What the run MATCHED is the result records it answered; the datastore holds no
        // telemetry record, so the scan read none.
        let statistics = read
            .statistics
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: a run reports its statistics"));
        assert_eq!(
            (statistics.records_matched, statistics.records_scanned),
            (Some(expected.len() as i64), Some(0)),
            "case {case:?}: expected the matched records of the run, got {statistics:?}"
        );
        assert!(
            read.next_token.is_none(),
            "case {case:?}: one full page carries every row, got {:?}",
            read.next_token
        );
    }
}

#[tokio::test]
async fn the_pages_of_one_result_set_partition_it_in_order() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let branches = [("alpha", 1), ("bravo", 2), ("charlie", 3), ("delta", 4), ("echo", 5)];
    let submitted = omni
        .start_query(&session, &union_of(&branches))
        .await
        .expect("a bounded query over the account's datastore");
    let whole: Vec<HashMap<String, String>> = branches
        .iter()
        .map(|(label, tally)| row(&[("label", label), ("tally", &tally.to_string())]))
        .collect();

    // Rows differ along the page size asked for, at each published bound of `maxResults`
    // (`@range(min: 1, max: 1000)`) and at sizes that divide the result set and that do not:
    // however it is paged, the pages are the whole set, in order, each row once.
    for (case, page) in [
        ("one row per page", 1),
        ("a page that divides the set", 5),
        ("a page that does not divide it", 2),
        ("a page larger than the set", 1_000),
    ] {
        let mut collected: Vec<HashMap<String, String>> = Vec::new();
        let mut sizes: Vec<usize> = Vec::new();
        let mut token = None;
        // Bounded so a token that never clears cannot spin: one page per row plus one.
        for _ in 0..=whole.len() {
            let read = omni
                .results(GetTelemetryQueryResultsInput {
                    query_id: submitted.query_id.clone(),
                    next_token: token.clone(),
                    max_results: Some(page),
                })
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: a page is readable: {error:?}"));
            let rows = read.rows.clone().unwrap_or_default();
            assert!(
                rows.len() <= page as usize,
                "case {case:?}: a page carries at most the rows asked for, got {}",
                rows.len()
            );
            // The statistics are the RUN's: the whole matched set, whichever page is read.
            let matched = read
                .statistics
                .as_ref()
                .and_then(|statistics| statistics.records_matched);
            assert_eq!(
                matched,
                Some(whole.len() as i64),
                "case {case:?}: a page reports the records the run matched, got {matched:?}"
            );
            sizes.push(rows.len());
            collected.extend(rows);
            token = read.next_token;
            // A token is offered exactly while rows remain beyond the page just read.
            assert_eq!(
                token.is_some(),
                collected.len() < whole.len(),
                "case {case:?}: after {} of {} rows the token was {token:?}",
                collected.len(),
                whole.len()
            );
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the pages must end, got {token:?} after {sizes:?}"
        );
        assert_eq!(
            collected, whole,
            "case {case:?}: expected every row once in order, got {collected:?} in pages \
             {sizes:?}"
        );
        let expected_pages = whole.len().div_ceil(page as usize);
        assert_eq!(
            sizes.len(),
            expected_pages,
            "case {case:?}: expected {expected_pages} pages, got {sizes:?}"
        );
    }
}

#[tokio::test]
async fn a_run_over_a_view_projects_what_the_views_definition_projects() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    // The view carries the window of its own scan, and a projection of its own: a run over it
    // answers what that definition answers, as it stands when the query is submitted.
    for (case, name, offset, expected) in [
        ("a view the account defined", "view.tally", 7, "7"),
        ("another view of the account", "view.other_tally", 11, "11"),
    ] {
        omni.create_view(
            name,
            &format!(
                "SELECT 'the-view' AS source, count(*) + {offset} AS tally FROM \
                 {DEFAULT_DATASTORE} {WINDOW}"
            ),
        )
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the view is the account's: {error:?}"));
        let submitted = omni
            .start_query(&session, &format!("SELECT * FROM {name}"))
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));
        let read = omni
            .results_of(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the results are readable: {error:?}"));
        let expected_rows = vec![row(&[("source", "the-view"), ("tally", expected)])];
        assert_eq!(
            read.rows.as_deref(),
            Some(expected_rows.as_slice()),
            "case {case:?}: expected {expected_rows:?}, got {:?}",
            read.rows
        );
    }
}

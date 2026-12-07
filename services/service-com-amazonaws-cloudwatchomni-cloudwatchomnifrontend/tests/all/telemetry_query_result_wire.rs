// SPDX-License-Identifier: CC0-1.0

//! What a real rpcv2Cbor client reads back from a telemetry run: the result rows, the status
//! of the run, and the pages a read is served in — decoded off the wire rather than taken
//! from the handler's own return value.
//!
//! The rules pinned here, over a SET of statements rather than one recorded query:
//!
//! * a completed run answers the rows its statement PROJECTS over the telemetry the account
//!   holds — one row per result row, whether the projection folds its input, computes over a
//!   fold, unions several folds, expands an array into rows or reads a view's definition — and
//!   every value arrives as TEXT, whatever the type of the expression that produced it, because
//!   `RowList`'s rows are maps of string to string;
//! * such a result set is paged at the `maxResults` the request carries, with a `nextToken`
//!   exactly while rows remain, so the pages a client walks over the wire are the whole set, in
//!   order, each row once;
//! * a run that produced no result reports the status `QueryStatus` declares for a failure, with
//!   no rows, on every read of it.
//!
//! Each request below is serialized, dispatched through the router and decoded as a client's
//! would be, and each assertion names its case and the actual value. The suites beside this one
//! pin the same rules against the handlers directly; this one pins that the wire serves them.

use std::collections::HashMap;

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::{
    GetTelemetryQueryResultsInput, GetTelemetryQueryResultsOutput,
    GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA,
};
use omni::state::{DEFAULT_DATASTORE, QUERY_STATUS_COMPLETE, QUERY_STATUS_FAILED};

use super::telemetry_query_execution::Omni;
use super::view_name_rule::decoded;

/// The operation every read below drives.
const OPERATION: &str = "GetTelemetryQueryResults";

/// The window every statement bounds its scan with: over the field a telemetry record carries
/// its own instant in, between two written instants.
const WINDOW: &str = "WHERE `@timestamp` BETWEEN to_timestamp('2026-03-01T00:00:00Z') AND \
                      to_timestamp('2026-03-02T00:00:00Z')";

/// One case of the projection table: what a failing assertion calls it, the statement run, and
/// the rows a client must read back.
type Case = (&'static str, String, Vec<HashMap<String, String>>);

/// A row as `RowList` carries one: a map of column name to the value as text.
fn row(columns: &[(&str, &str)]) -> HashMap<String, String> {
    columns
        .iter()
        .map(|(column, value)| ((*column).to_string(), (*value).to_string()))
        .collect()
}

/// A statement whose projection expands `elements` into one row each, over a grouping-free
/// sub-select of the account's datastore, ordered by `ordering`.
fn expansion_of(elements: &str, ordering: &str) -> String {
    format!(
        "SELECT unnest(make_array({elements})) AS v FROM (SELECT count(*) AS n FROM \
         {DEFAULT_DATASTORE} {WINDOW}) {ordering}"
    )
}

/// Read one page of `query_id` over the wire and decode the answer a client would read.
async fn read_over_the_wire(
    omni: &Omni,
    case: &str,
    query_id: &str,
    next_token: Option<String>,
    max_results: Option<i32>,
) -> GetTelemetryQueryResultsOutput {
    let (status, body) = omni
        .over_the_wire(
            OPERATION,
            GET_TELEMETRY_QUERY_RESULTS_INPUT_SCHEMA,
            &GetTelemetryQueryResultsInput {
                query_id: query_id.to_string(),
                next_token,
                max_results,
            },
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a read of a query this account submitted is served, got {status} \
         {body:?}"
    );
    decoded(case, OPERATION, &body)
}

#[tokio::test]
async fn the_wire_serves_the_rows_a_completed_run_projects() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    // One view, so a run that reads one is in the table beside the runs that read the
    // datastore directly: its rows are what its definition projects.
    let view = "view.wire_fold";
    omni.create_view(
        view,
        &format!(
            "SELECT 'the-view' AS source, count(*) + 23 AS tally FROM {DEFAULT_DATASTORE} {WINDOW}"
        ),
    )
    .await
    .expect("a view of the account");

    // Rows differ along what the statement DOES with its input — a fold, a computation over a
    // fold, several folds unioned, an array expanded into rows, a view's definition — and along
    // the type of each value projected (text, a whole number, an approximate one), because the
    // rule is about the rows the projection produces and the text each value arrives as.
    let cases: Vec<Case> = vec![
        (
            "a fold of the records the window matched",
            format!("SELECT count(*) AS hits FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![row(&[("hits", "0")])],
        ),
        (
            "arithmetic over that fold",
            format!("SELECT count(*) * 4 + 7 AS total FROM {DEFAULT_DATASTORE} {WINDOW}"),
            vec![row(&[("total", "7")])],
        ),
        (
            "text beside a whole number and an approximate one",
            format!(
                "SELECT 'alpha' AS zone, count(*) + 12 AS hits, count(*) + 0.25 AS share FROM \
                 {DEFAULT_DATASTORE} {WINDOW}"
            ),
            vec![row(&[("zone", "alpha"), ("hits", "12"), ("share", "0.25")])],
        ),
        (
            "three folds unioned, in the order the statement asks for",
            format!(
                "SELECT 'north' AS label, count(*) + 2 AS tally FROM {DEFAULT_DATASTORE} {WINDOW} \
                 UNION ALL SELECT 'east' AS label, count(*) + 5 AS tally FROM {DEFAULT_DATASTORE} \
                 {WINDOW} UNION ALL SELECT 'south' AS label, count(*) + 9 AS tally FROM \
                 {DEFAULT_DATASTORE} {WINDOW} ORDER BY label"
            ),
            vec![
                row(&[("label", "east"), ("tally", "5")]),
                row(&[("label", "north"), ("tally", "2")]),
                row(&[("label", "south"), ("tally", "9")]),
            ],
        ),
        (
            "an array expanded into rows, largest first and bounded",
            expansion_of("13, 29, 7, 44", "ORDER BY v DESC LIMIT 3"),
            vec![
                row(&[("v", "44")]),
                row(&[("v", "29")]),
                row(&[("v", "13")]),
            ],
        ),
        (
            "a view, read through the projection its definition is",
            format!("SELECT * FROM `{view}`"),
            vec![row(&[("source", "the-view"), ("tally", "23")])],
        ),
    ];

    for (case, query_string, expected) in cases {
        let submitted = omni
            .start_query(&session, &query_string)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));
        let read = read_over_the_wire(&omni, case, &submitted.query_id, None, None).await;
        assert_eq!(
            read.status, QUERY_STATUS_COMPLETE,
            "case {case:?}: expected a completed run, got {:?}",
            read.status
        );
        assert_eq!(
            read.rows.as_deref(),
            Some(expected.as_slice()),
            "case {case:?}: expected {expected:?}, got {:?}",
            read.rows
        );
        assert!(
            read.next_token.is_none(),
            "case {case:?}: one full page carries every row, got {:?}",
            read.next_token
        );
    }
}

#[tokio::test]
async fn the_wire_pages_one_result_set_into_the_whole_set_in_order() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let submitted = omni
        .start_query(&session, &expansion_of("13, 29, 7, 44", "ORDER BY v ASC"))
        .await
        .expect("a query whose projection expands an array into rows");
    let whole: Vec<HashMap<String, String>> = ["7", "13", "29", "44"]
        .iter()
        .map(|value| row(&[("v", value)]))
        .collect();

    // Rows differ along the page size asked for, at each published bound of `maxResults`
    // (`@range(min: 1, max: 1000)`) and at sizes that divide the result set and that do not:
    // however a client pages it, the pages are the whole set, in order, each row once.
    for (case, page) in [
        ("one row per page", 1),
        ("a page that divides the set", 2),
        ("a page that does not divide it", 3),
        ("the largest page the model admits", 1_000),
    ] {
        let mut collected: Vec<HashMap<String, String>> = Vec::new();
        let mut sizes: Vec<usize> = Vec::new();
        let mut token = None;
        // Bounded so a token that never clears cannot spin: one page per row plus one.
        for _ in 0..=whole.len() {
            let read =
                read_over_the_wire(&omni, case, &submitted.query_id, token.clone(), Some(page))
                    .await;
            assert_eq!(
                read.status, QUERY_STATUS_COMPLETE,
                "case {case:?}: every page reports the run that completed, got {:?}",
                read.status
            );
            let rows = read.rows.clone().unwrap_or_default();
            assert!(
                rows.len() <= page as usize,
                "case {case:?}: a page carries at most the rows asked for, got {}",
                rows.len()
            );
            sizes.push(rows.len());
            collected.extend(rows);
            token = read.next_token;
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
async fn the_wire_serves_a_run_that_produced_no_result_as_the_failure_it_is() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");

    // Rows differ along where the zero divisor comes from and which operator is handed it: a
    // fold of the records the window matched, a divisor written out, and a fault inside a run
    // that expands an array into rows.
    for (case, query_string) in [
        (
            "a divisor folded from the records the window matched",
            format!("SELECT 5 / count(*) AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a divisor written as zero",
            format!("SELECT count(*) % 0 AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a fault in a run that expands an array into rows",
            expansion_of("44 / 0, 13", "ORDER BY v"),
        ),
    ] {
        let submitted = omni
            .start_query(&session, &query_string)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));

        // Read TWICE: the outcome is what the run recorded, so a client reads the same thing
        // however often it asks.
        for read_number in 1..=2 {
            let read = read_over_the_wire(&omni, case, &submitted.query_id, None, None).await;
            assert_eq!(
                read.status, QUERY_STATUS_FAILED,
                "case {case:?}: read {read_number} expected {QUERY_STATUS_FAILED}, got {:?}",
                read.status
            );
            assert_eq!(
                read.rows.as_deref(),
                Some([].as_slice()),
                "case {case:?}: read {read_number} expected no rows, got {:?}",
                read.rows
            );
            assert!(
                read.next_token.is_none(),
                "case {case:?}: read {read_number} has no page to resume, got {:?}",
                read.next_token
            );
        }
    }

    // ... and the session keeps running: a neighbour whose divisor is not zero is served the
    // value it computed, so the failure belongs to the run that faulted.
    let submitted = omni
        .start_query(
            &session,
            &format!("SELECT 6 / (count(*) + 3) AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        )
        .await
        .expect("a query whose divisor is not zero is admitted");
    let case = "a divisor of three";
    let read = read_over_the_wire(&omni, case, &submitted.query_id, None, None).await;
    let expected = vec![row(&[("ratio", "2")])];
    assert_eq!(
        (read.status.as_str(), read.rows.as_deref()),
        (QUERY_STATUS_COMPLETE, Some(expected.as_slice())),
        "a run that faulted leaves its neighbour's run alone: expected {expected:?}, got {read:?}"
    );
}

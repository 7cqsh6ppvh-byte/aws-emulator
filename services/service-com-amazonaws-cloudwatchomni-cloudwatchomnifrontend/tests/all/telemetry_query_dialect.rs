// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the FORMS a telemetry query's own language is written in, and for the
//! outcome of a run that faults while it runs.
//!
//! The rules pinned here, over a SET of statements rather than one recorded query:
//!
//! * a query whose projection expands an array into rows is RUN: it settles `Complete` with one
//!   `Row` per element, each value serialized as a string, in the order the statement's own
//!   ordering clause asks for and bounded by the rows it takes — written in the statement or
//!   inside the definition of a view the query reads — and a window written relative to the
//!   instant the run happens at bounds that run like any other window;
//! * such a result set is paged like any other: at the `maxResults` the request asks for, with
//!   a `nextToken` exactly while rows remain, and a token this service did not mint for that
//!   read is refused;
//! * a run that FAULTS while it runs — a division or a remainder whose divisor is zero —
//!   settles `Failed` with no rows and no share of the run complete, reports that same outcome
//!   however often it is read, and leaves the session usable for the queries that follow.
//!
//! Every call goes through a real operation handler holding the shared engine, and each
//! assertion names its case and the actual value.

use std::collections::HashMap;

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::GetTelemetryQueryResultsInput;
use omni::state::{
    DEFAULT_DATASTORE, INVALID_NEXT_TOKEN_MESSAGE, QUERY_STATUS_COMPLETE, QUERY_STATUS_FAILED,
    TELEMETRY_INSTANT_FIELD,
};

use super::telemetry_query_execution::{expect_refusal, Omni};

/// The window every statement below bounds its scan with, written RELATIVE to the instant the
/// run happens at: over the field a telemetry record carries its own instant in, between an
/// interval before now and now.
const WINDOW: &str = "WHERE `@timestamp` BETWEEN now() - INTERVAL '1' HOUR AND now()";

/// The status a `ValidationException` is answered with, and the code it carries.
const VALIDATION_STATUS: u16 = 400;

/// ... and the error code of that refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A statement whose projection expands `elements` into rows over a grouping-free sub-select,
/// ordered by `ordering`.
fn expansion_of(elements: &str, ordering: &str) -> String {
    format!(
        "SELECT unnest(make_array({elements})) AS v FROM (SELECT count(*) AS n FROM \
         {DEFAULT_DATASTORE} {WINDOW}) {ordering}"
    )
}

/// The value each row of `rows` carries for the column the expansion projects.
fn expanded(rows: Option<&[HashMap<String, String>]>) -> Vec<Option<String>> {
    rows.unwrap_or_default()
        .iter()
        .map(|row| row.get("v").cloned())
        .collect()
}

/// `values` as the column values a run must answer, one per row.
fn answered(values: &[&str]) -> Vec<Option<String>> {
    values
        .iter()
        .map(|value| Some((*value).to_string()))
        .collect()
}

#[tokio::test]
async fn a_projection_that_expands_an_array_answers_one_row_per_element() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");

    // Rows differ along the CLASS of the elements expanded, how many there are, the order the
    // statement asks for, whether it bounds the rows it takes, and the unit the relative window
    // is written in — the rule is one row per element in the statement's own order, whatever
    // those differ by.
    let cases: Vec<(&str, String, Vec<&str>)> = vec![
        (
            "seven whole numbers, largest first",
            expansion_of("412, 857, 136, 690, 273, 958, 521", "ORDER BY v DESC"),
            vec!["958", "857", "690", "521", "412", "273", "136"],
        ),
        (
            "the same elements, smallest first",
            expansion_of("412, 857, 136, 690, 273, 958, 521", "ORDER BY v ASC"),
            vec!["136", "273", "412", "521", "690", "857", "958"],
        ),
        (
            "text elements",
            expansion_of("'fig', 'date', 'kiwi', 'grape'", "ORDER BY v"),
            vec!["date", "fig", "grape", "kiwi"],
        ),
        (
            "approximate elements",
            expansion_of("2.5, 0.5, 1.5", "ORDER BY v DESC"),
            vec!["2.5", "1.5", "0.5"],
        ),
        (
            "one element",
            expansion_of("7", ""),
            vec!["7"],
        ),
        (
            "only the rows the statement takes",
            expansion_of("412, 857, 136", "ORDER BY v DESC LIMIT 2"),
            vec!["857", "412"],
        ),
        (
            "elements the statement computes rather than writes out",
            expansion_of("length('abcd'), 2 * 3", "ORDER BY v"),
            vec!["4", "6"],
        ),
        (
            "a window written in another unit of the same relative form",
            format!(
                "SELECT unnest(make_array(3, 1, 2)) AS v FROM (SELECT count(*) AS n FROM \
                 {DEFAULT_DATASTORE} WHERE `{TELEMETRY_INSTANT_FIELD}` BETWEEN now() - INTERVAL \
                 '30' MINUTE AND now()) ORDER BY v"
            ),
            vec!["1", "2", "3"],
        ),
        (
            "a window written as several units inside one literal",
            format!(
                "SELECT unnest(make_array(20, 10)) AS v FROM (SELECT count(*) AS n FROM \
                 {DEFAULT_DATASTORE} WHERE `{TELEMETRY_INSTANT_FIELD}` BETWEEN now() - INTERVAL \
                 '1 day 2 hours' AND now()) ORDER BY v"
            ),
            vec!["10", "20"],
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
            "case {case:?}: expected a completed run, got {read:?}"
        );
        let rows = expanded(read.rows.as_deref());
        let expected_rows = answered(&expected);
        assert_eq!(
            rows, expected_rows,
            "case {case:?}: expected {expected_rows:?}, got {:?}",
            read.rows
        );
        // Each row carries exactly the column the projection named, so a value is read back by
        // the alias the statement gave it rather than being dropped.
        for row in read.rows.clone().unwrap_or_default() {
            let columns: Vec<&String> = row.keys().collect();
            assert_eq!(
                columns,
                vec![&"v".to_string()],
                "case {case:?}: expected the one column the projection names, got {columns:?}"
            );
        }
        let statistics = read
            .statistics
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: a run reports its statistics"));
        assert_eq!(
            (
                statistics.percent_complete,
                statistics.records_matched,
                statistics.records_scanned
            ),
            (Some(100), Some(expected.len() as i64), Some(0)),
            "case {case:?}: expected the statistics of the completed run, got {statistics:?}"
        );
        assert!(
            read.next_token.is_none(),
            "case {case:?}: one full page carries every row, got {:?}",
            read.next_token
        );
    }
}

#[tokio::test]
async fn the_pages_of_an_expanded_result_set_partition_it_in_order() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let elements = ["958", "857", "690", "521", "412", "273", "136"];
    let submitted = omni
        .start_query(
            &session,
            &expansion_of("412, 857, 136, 690, 273, 958, 521", "ORDER BY v DESC"),
        )
        .await
        .expect("a query whose projection expands an array");

    // Rows differ along the page size asked for, at each published bound of `maxResults`
    // (`@range(min: 1, max: 1000)`) and at sizes that divide the result set and that do not:
    // however it is paged, the pages are the whole set, in order, each row once.
    for (case, page) in [
        ("one row per page", 1),
        ("a page that does not divide the set", 3),
        ("a page that divides it", 7),
        ("a page larger than the set", 1_000),
    ] {
        let mut collected: Vec<Option<String>> = Vec::new();
        let mut sizes: Vec<usize> = Vec::new();
        let mut token = None;
        // Bounded so a token that never clears cannot spin: one page per row plus one.
        for _ in 0..=elements.len() {
            let read = omni
                .results(GetTelemetryQueryResultsInput {
                    query_id: submitted.query_id.clone(),
                    next_token: token.clone(),
                    max_results: Some(page),
                })
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: a page is readable: {error:?}"));
            assert_eq!(
                read.status, QUERY_STATUS_COMPLETE,
                "case {case:?}: every page reports the run that completed, got {:?}",
                read.status
            );
            let rows = expanded(read.rows.as_deref());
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
                collected.len() < elements.len(),
                "case {case:?}: after {} of {} rows the token was {token:?}",
                collected.len(),
                elements.len()
            );
            if token.is_none() {
                break;
            }
        }
        let expected = answered(&elements);
        assert_eq!(
            collected, expected,
            "case {case:?}: expected every row once in order, got {collected:?} in pages {sizes:?}"
        );
        let expected_pages = elements.len().div_ceil(page as usize);
        assert_eq!(
            sizes.len(),
            expected_pages,
            "case {case:?}: expected {expected_pages} pages, got {sizes:?}"
        );
    }

    // A token this service did not mint for THIS read names no resume point in it, and the
    // refusal is the same whichever page of the set it is handed against.
    for (case, token) in [
        ("text no service minted", "sim2real-page-2".to_string()),
        (
            "an altered copy of a token this read issued",
            format!(
                "{}x",
                omni::state::encode_telemetry_query_row_page_token(&submitted.query_id, 3)
            ),
        ),
    ] {
        let refused = omni
            .results(GetTelemetryQueryResultsInput {
                query_id: submitted.query_id.clone(),
                next_token: Some(token),
                max_results: Some(3),
            })
            .await;
        expect_refusal(
            case,
            refused,
            VALIDATION_STATUS,
            VALIDATION_EXCEPTION,
            INVALID_NEXT_TOKEN_MESSAGE,
        );
    }
}

#[tokio::test]
async fn a_view_defined_by_an_expansion_is_read_as_the_rows_it_expands() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");
    let name = "view.expanded_spread";
    omni.create_view(name, &expansion_of("734, 218, 965, 341, 587", ""))
        .await
        .expect("a view defined by an expansion is the account's to create");

    // Rows differ along what the query over the view does with those rows: lists them in each
    // order, bounds how many it takes, and folds them.
    for (case, query_string, expected) in [
        (
            "every row of the view, ascending",
            format!("SELECT v FROM `{name}` ORDER BY v ASC"),
            vec!["218", "341", "587", "734", "965"],
        ),
        (
            "the two largest",
            format!("SELECT v FROM `{name}` ORDER BY v DESC LIMIT 2"),
            vec!["965", "734"],
        ),
    ] {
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
            "case {case:?}: expected a completed run, got {read:?}"
        );
        let rows = expanded(read.rows.as_deref());
        let expected_rows = answered(&expected);
        assert_eq!(
            rows, expected_rows,
            "case {case:?}: expected {expected_rows:?}, got {:?}",
            read.rows
        );
    }

    // The rows are the VIEW's, so a fold of them counts the elements its definition expands.
    let folded = omni
        .start_query(&session, &format!("SELECT count(*) AS n FROM `{name}`"))
        .await
        .expect("a fold of the view's rows is admitted");
    let read = omni
        .results_of(&folded.query_id)
        .await
        .expect("the results are readable");
    let expected = vec![HashMap::from([("n".to_string(), "5".to_string())])];
    assert_eq!(
        read.rows.as_deref(),
        Some(expected.as_slice()),
        "expected the fold of the five rows the view expands, got {:?}",
        read.rows
    );
}

#[tokio::test]
async fn a_run_that_faults_while_it_runs_is_reported_as_the_failure_it_is() {
    let omni = Omni::new();
    let session = omni.start_session().await.expect("a session");

    // Rows differ along WHERE the zero divisor comes from and which operator it is handed to: a
    // fold of no records, a fold of no records matching a predicate, a zero written out, an
    // approximate zero, a remainder, and a fault inside a wider expression. Every one of them
    // is a run that produced no result.
    for (case, query_string) in [
        (
            "a divisor folded from no records",
            format!("SELECT 1 / count(*) AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a divisor folded from no records matching a value",
            format!(
                "SELECT 1 / count(*) AS ratio FROM {DEFAULT_DATASTORE} {WINDOW} AND \
                 `@message` = 'a-value-no-record-carries'"
            ),
        ),
        (
            "a divisor written as zero",
            format!("SELECT count(*) / 0 AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "an approximate zero",
            format!("SELECT count(*) / 0.0 AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a remainder by zero",
            format!("SELECT count(*) % 0 AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a fault inside a wider expression",
            format!("SELECT 1 + 8 / (count(*) * 2) AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
        ),
        (
            "a fault in a run that expands an array into rows",
            expansion_of("412 / 0, 857", "ORDER BY v"),
        ),
    ] {
        let submitted = omni
            .start_query(&session, &query_string)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));

        // Read TWICE: the outcome is what the run recorded, so it is the same on every read.
        for read_number in 1..=2 {
            let read = omni
                .results_of(&submitted.query_id)
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: read {read_number} is answered: {error:?}")
                });
            assert_eq!(
                read.status, QUERY_STATUS_FAILED,
                "case {case:?}: read {read_number} expected {QUERY_STATUS_FAILED}, got {read:?}"
            );
            assert_eq!(
                read.rows.as_deref(),
                Some([].as_slice()),
                "case {case:?}: read {read_number} expected no rows, got {:?}",
                read.rows
            );
            let statistics = read
                .statistics
                .clone()
                .unwrap_or_else(|| panic!("case {case:?}: a run reports its statistics"));
            assert_eq!(
                (
                    statistics.percent_complete,
                    statistics.records_matched,
                    statistics.records_scanned
                ),
                (Some(0), Some(0), Some(0)),
                "case {case:?}: read {read_number} expected the statistics of a run that \
                 produced nothing, got {statistics:?}"
            );
            assert!(
                read.next_token.is_none(),
                "case {case:?}: read {read_number} has no page to resume, got {:?}",
                read.next_token
            );
        }
    }

    // ... and the session keeps running: a neighbour whose divisor is not zero still completes
    // with the value it computed, so the failure belongs to the run that faulted.
    for (case, projection, expected) in [
        ("a divisor of one", "1 / (count(*) + 1)", "1"),
        ("whole division", "7 / (count(*) + 2)", "3"),
        ("approximate division", "7.0 / (count(*) + 2)", "3.5"),
        ("a remainder by a non-zero divisor", "7 % (count(*) + 2)", "1"),
    ] {
        let submitted = omni
            .start_query(
                &session,
                &format!("SELECT {projection} AS ratio FROM {DEFAULT_DATASTORE} {WINDOW}"),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the query is admitted: {error:?}"));
        let read = omni
            .results_of(&submitted.query_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the results are readable: {error:?}"));
        assert_eq!(
            read.status, QUERY_STATUS_COMPLETE,
            "case {case:?}: expected a completed run, got {read:?}"
        );
        let expected_rows = vec![HashMap::from([(
            "ratio".to_string(),
            expected.to_string(),
        )])];
        assert_eq!(
            read.rows.as_deref(),
            Some(expected_rows.as_slice()),
            "case {case:?}: expected {expected_rows:?}, got {:?}",
            read.rows
        );
    }
}

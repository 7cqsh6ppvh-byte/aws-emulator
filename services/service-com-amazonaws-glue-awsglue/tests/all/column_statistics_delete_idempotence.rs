// SPDX-License-Identifier: CC0-1.0

//! The Data Catalog's table-level column statistics, over the two rules this suite pins:
//! the DELETE of one column's statistics, and how the surface words a table it cannot
//! resolve.
//!
//! Rule 1 — a delete that addresses one named record is IDEMPOTENT over that record: a
//! record the resolved parent does not hold is already in the state the request asks for, so
//! the call is served and nothing is removed. The absence of one column's statistics is
//! reported where this surface reports it, in band on the READ's `Errors` list as an
//! `ErrorDetail` carrying `EntityNotFoundException` and its own fixed sentence — never
//! promoted into a top-level refusal of the delete.
//!
//! Rule 2 — an operation that resolves a catalog TABLE by name and cannot find it refuses
//! with the templated sentence that NAMES the table (`Table <name> not found.`, rendered in
//! the Hive-compatible fold the catalog keys a table under), the wording every
//! table-resolving operation other than `GetTable` answers with. The database miss above it
//! is the database surface's own templated sentence.
//!
//! Each suite is a TABLE whose rows differ along what the rules generalise over: how many
//! columns hold statistics, which of them the delete names, how many times the delete is
//! repeated, whether the named column ever had statistics or is even declared, and the form
//! of the table name that resolves to nothing.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok, ERROR_DETAIL_TAG};

/// The fixed sentence this surface reports a column it holds no statistics for with, in the
/// READ's `Errors` list. Source: the recorded `ColumnError$Error$ErrorMessage` of that read,
/// also carried by `service_com_amazonaws_glue_awsglue::state::messages`.
const NO_STATISTICS_SENTENCE: &str = "Statistics do not exist for this column";

/// The error code that sentence is reported under: the `EntityNotFoundException` the read
/// models ("a specified entity does not exist"),
/// `smithy_query operation=GetColumnStatisticsForTable`.
const NOT_FOUND_CODE: &str = "EntityNotFoundException";

/// The longest `NameString` the model accepts, which is what `TableName` and `ColumnName`
/// target: "len 1..255" (`smithy_query operation=GetColumnStatisticsForTable`).
const MAX_NAME_LENGTH: usize = 255;

/// The columns every table in this suite declares, in the order it declares them.
const COLUMNS: [&str; 3] = ["order_id", "shipment_code", "amount"];

/// One `ColumnStatistics` entry for `column`, under the `LONG` figures an integer column's
/// statistics are reported with (`smithy_query shape=ColumnStatisticsData`).
fn long_statistics(column: &str, distinct: u64) -> Value {
    json!({
        "ColumnName": column,
        "ColumnType": "int",
        "AnalyzedTime": 1_700_000_000.0,
        "StatisticsData": {
            "Type": "LONG",
            "LongColumnStatisticsData": {
                "MinimumValue": 1,
                "MaximumValue": 1000,
                "NumberOfNulls": 0,
                "NumberOfDistinctValues": distinct
            }
        }
    })
}

/// Create `database` holding `table`, declaring [`COLUMNS`]: a table's statistics are
/// addressed THROUGH the stored table, so it has to exist first.
async fn seed(router: &MultiServiceRouter, database: &str, table: &str) {
    let columns: Vec<Value> = COLUMNS
        .iter()
        .map(|column| json!({ "Name": column, "Type": "int" }))
        .collect();
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": database } }),
    )
    .await;
    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": database,
            "TableInput": {
                "Name": table,
                "StorageDescriptor": { "Location": "s3://lake/stats/", "Columns": columns }
            }
        }),
    )
    .await;
}

/// Store statistics for each column of `columns` on the seeded table.
async fn write_statistics(
    router: &MultiServiceRouter,
    database: &str,
    table: &str,
    columns: &[&str],
) {
    let entries: Vec<Value> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| long_statistics(column, 10 + index as u64))
        .collect();
    let answer = ok(
        router,
        "UpdateColumnStatisticsForTable",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "ColumnStatisticsList": entries
        }),
    )
    .await;
    assert!(
        answer["Errors"].is_null() || answer["Errors"] == json!([]),
        "the write of {columns:?} must store every entry, got {answer}"
    );
}

/// `DeleteColumnStatisticsForTable` for one column, as `(status, body)`.
async fn delete_statistics(
    router: &MultiServiceRouter,
    database: &str,
    table: &str,
    column: &str,
) -> (u16, Value) {
    call(
        router,
        "DeleteColumnStatisticsForTable",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "ColumnName": column
        }),
    )
    .await
}

/// `GetColumnStatisticsForTable` over `columns`, as the served body.
async fn read_statistics(
    router: &MultiServiceRouter,
    database: &str,
    table: &str,
    columns: &[&str],
) -> Value {
    ok(
        router,
        "GetColumnStatisticsForTable",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "ColumnNames": columns
        }),
    )
    .await
}

/// The columns the read reports statistics for, in the order it reported them.
fn columns_with_statistics(answer: &Value) -> Vec<String> {
    answer["ColumnStatisticsList"]
        .as_array()
        .unwrap_or_else(|| panic!("the read reports a ColumnStatisticsList, got {answer}"))
        .iter()
        .map(|entry| {
            entry["ColumnName"]
                .as_str()
                .unwrap_or_else(|| panic!("every entry carries a ColumnName, got {entry}"))
                .to_string()
        })
        .collect()
}

/// The columns the read reports in `Errors`, in the order it reported them.
fn columns_in_errors(answer: &Value) -> Vec<String> {
    answer["Errors"]
        .as_array()
        .unwrap_or_else(|| panic!("the read reports an Errors list, got {answer}"))
        .iter()
        .map(|entry| {
            entry["ColumnName"]
                .as_str()
                .unwrap_or_else(|| panic!("every error carries a ColumnName, got {entry}"))
                .to_string()
        })
        .collect()
}

/// Assert that the read reports `column` in band, as this surface reports a column it holds
/// no statistics for: the per-column `ErrorDetail` with the modelled code and the fixed
/// sentence.
fn assert_reported_in_band(case: &str, column: &str, answer: &Value) {
    let entry = answer["Errors"]
        .as_array()
        .and_then(|errors| {
            errors
                .iter()
                .find(|entry| entry["ColumnName"] == json!(column))
        })
        .unwrap_or_else(|| {
            panic!("case {case}: the read must report {column} in Errors, got {answer}")
        });
    let detail = &entry["Error"];
    assert_eq!(
        detail["__type"],
        json!(ERROR_DETAIL_TAG),
        "case {case}: the nested detail carries its own type tag, got {detail}"
    );
    assert_eq!(
        detail["ErrorCode"],
        json!(NOT_FOUND_CODE),
        "case {case}: a column with no statistics is a miss, got {detail}"
    );
    assert_eq!(
        detail["ErrorMessage"],
        json!(NO_STATISTICS_SENTENCE),
        "case {case}: the detail says why {column} was not satisfied, got {detail}"
    );
}

/// A delete of one column's statistics is served however many times it is made: the first
/// call removes them, every later one is served and removes nothing, and the sibling columns
/// keep the statistics their own write stored.
///
/// The rows differ along how many columns hold statistics, which one the delete names, and
/// how many times the delete is repeated.
#[tokio::test]
async fn a_repeated_delete_of_one_columns_statistics_is_served() {
    // (case, the columns written, the column deleted, how many deletes are made)
    let cases: Vec<(&str, Vec<&str>, &str, usize)> = vec![
        (
            "the only column holding statistics, deleted twice",
            vec![COLUMNS[0]],
            COLUMNS[0],
            2,
        ),
        (
            // The recorded shape: two columns written, the first deleted twice, the sibling
            // still readable.
            "one of two columns, deleted twice",
            vec![COLUMNS[0], COLUMNS[1]],
            COLUMNS[1],
            2,
        ),
        (
            "the first of three columns, deleted three times",
            COLUMNS.to_vec(),
            COLUMNS[0],
            3,
        ),
        (
            "the last of three columns, deleted four times",
            COLUMNS.to_vec(),
            COLUMNS[2],
            4,
        ),
    ];

    for (case, written, deleted, repeats) in &cases {
        let router = emulator();
        seed(&router, "stats_db", "events").await;
        write_statistics(&router, "stats_db", "events", written).await;

        for attempt in 0..*repeats {
            let (status, body) = delete_statistics(&router, "stats_db", "events", deleted).await;
            assert_eq!(
                status, 200,
                "case {case} attempt {attempt}: the delete must be served, got {status} with \
                 {body}"
            );
            assert!(
                body.is_null() || body == json!({}),
                "case {case} attempt {attempt}: the delete reports no members, got {body}"
            );
        }

        // Every column that was written and NOT deleted still answers with statistics; the
        // deleted one is reported in band, once, and never as a refusal.
        let answer = read_statistics(&router, "stats_db", "events", &COLUMNS).await;
        let survivors: Vec<String> = written
            .iter()
            .filter(|column| *column != deleted)
            .map(|column| (*column).to_string())
            .collect();
        let reported = columns_with_statistics(&answer);
        assert_eq!(
            reported, survivors,
            "case {case}: expected the sibling columns {survivors:?} to keep their \
             statistics, got {reported:?} in {answer}"
        );
        assert_reported_in_band(case, deleted, &answer);
        let errored = columns_in_errors(&answer);
        assert_eq!(
            errored.iter().filter(|column| *column == deleted).count(),
            1,
            "case {case}: the deleted column is reported once, got {errored:?}"
        );
    }
}

/// A delete naming a column that never held statistics is served too: the request asks for
/// the state the catalog is already in, whether the table declares that column or not, and
/// the columns that DO hold statistics are untouched.
///
/// The rows differ along the form of the named column: one the table declares with no
/// statistics written, one it does not declare at all, a stored column name in another
/// casing, and a name at the modelled length bound.
#[tokio::test]
async fn deleting_statistics_a_column_never_had_is_served() {
    let router = emulator();
    seed(&router, "unwritten_db", "events").await;
    write_statistics(&router, "unwritten_db", "events", &[COLUMNS[0]]).await;

    let longest = "c".repeat(MAX_NAME_LENGTH);
    // (case, the column the delete names)
    let cases: Vec<(&str, String)> = vec![
        (
            "a declared column no write ever covered",
            COLUMNS[1].to_string(),
        ),
        (
            "a column the table does not declare",
            "never_declared".to_string(),
        ),
        (
            // A column name is addressed without regard to case, so this names the same
            // column as the row above — which holds no statistics either.
            "a declared column with no statistics, in another casing",
            COLUMNS[1].to_uppercase(),
        ),
        ("a name at the modelled length bound", longest),
    ];

    for (case, column) in &cases {
        for attempt in 0..2 {
            let (status, body) =
                delete_statistics(&router, "unwritten_db", "events", column).await;
            assert_eq!(
                status, 200,
                "case {case} attempt {attempt}: the delete must be served, got {status} with \
                 {body}"
            );
        }
    }

    // The column that does hold statistics was never touched by any of those calls.
    let answer = read_statistics(&router, "unwritten_db", "events", &[COLUMNS[0]]).await;
    assert_eq!(
        columns_with_statistics(&answer),
        vec![COLUMNS[0].to_string()],
        "case after every served delete: the written column must keep its statistics, got \
         {answer}"
    );
}

/// An address this surface cannot resolve is refused, and the refusal NAMES what resolved to
/// nothing: a table the database does not hold is the templated table sentence, a database
/// the catalog does not hold is the templated database sentence, and each is rendered in the
/// Hive-compatible fold the catalog keys the name under.
///
/// The rows are the forms of an unresolvable name — never created, created and dropped,
/// another casing of a stored name, a single character, a name at the modelled length bound
/// — crossed with each operation of this surface that resolves a table.
#[tokio::test]
async fn an_unresolvable_table_or_database_is_named_in_the_refusal() {
    let router = emulator();
    seed(&router, "address_db", "events").await;
    ok(
        &router,
        "CreateTable",
        &json!({ "DatabaseName": "address_db", "TableInput": { "Name": "dropped" } }),
    )
    .await;
    ok(
        &router,
        "DeleteTable",
        &json!({ "DatabaseName": "address_db", "Name": "dropped" }),
    )
    .await;

    let longest = "t".repeat(MAX_NAME_LENGTH);
    // (case, the TableName the request names)
    let tables: Vec<(&str, String)> = vec![
        ("a table nothing created", "no_such_table".to_string()),
        ("a table that was created and dropped", "dropped".to_string()),
        ("a single-character table name", "t".to_string()),
        (
            "a name at the modelled length bound",
            longest.clone(),
        ),
        (
            "a mixed-case name nothing created",
            "Missing_Table".to_string(),
        ),
    ];

    for (case, table) in &tables {
        let expected = format!("Table {} not found.", table.to_ascii_lowercase());
        let requests: Vec<(&str, Value)> = vec![
            (
                "GetColumnStatisticsForTable",
                json!({
                    "DatabaseName": "address_db",
                    "TableName": table,
                    "ColumnNames": [COLUMNS[0]]
                }),
            ),
            (
                "DeleteColumnStatisticsForTable",
                json!({
                    "DatabaseName": "address_db",
                    "TableName": table,
                    "ColumnName": COLUMNS[0]
                }),
            ),
            (
                "UpdateColumnStatisticsForTable",
                json!({
                    "DatabaseName": "address_db",
                    "TableName": table,
                    "ColumnStatisticsList": [long_statistics(COLUMNS[0], 4)]
                }),
            ),
        ];

        for (operation, request) in &requests {
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                status, 400,
                "case {case} via {operation}: an unresolvable table must be refused, got \
                 {status} with {body}"
            );
            assert!(
                error_code(&body).contains(NOT_FOUND_CODE),
                "case {case} via {operation}: expected {NOT_FOUND_CODE}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                expected,
                "case {case} via {operation}: the refusal must name the table that resolved \
                 to nothing, got {body}"
            );
        }
    }

    // One step further out: the DATABASE is what resolved to nothing, so the refusal is the
    // database surface's own sentence naming it.
    for (case, database) in [
        ("a database nothing created", "no_such_db".to_string()),
        ("a mixed-case database nothing created", "No_Such_DB".to_string()),
    ] {
        let (status, body) = call(
            &router,
            "GetColumnStatisticsForTable",
            &json!({
                "DatabaseName": &database,
                "TableName": "events",
                "ColumnNames": [COLUMNS[0]]
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: an unresolvable database must be refused, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Database {} not found.", database.to_ascii_lowercase()),
            "case {case}: the refusal must name the database that resolved to nothing, got \
             {body}"
        );
    }

    // The table that DOES exist is unaffected by every refusal above.
    let answer = read_statistics(&router, "address_db", "events", &[COLUMNS[0]]).await;
    assert_eq!(
        columns_in_errors(&answer),
        vec![COLUMNS[0].to_string()],
        "case after every refusal: the stored table holds no statistics yet, got {answer}"
    );
}

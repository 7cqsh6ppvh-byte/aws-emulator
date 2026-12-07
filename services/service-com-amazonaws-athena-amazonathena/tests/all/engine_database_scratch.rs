// SPDX-License-Identifier: CC0-1.0

//! What one statement materialises in the engine database it runs in, and for how long.
//!
//! THE RULE UNDER TEST: the rows a statement reads are the OBJECTS at its table's location,
//! read again for every run — so what a run materialises is that run's scratch, and what one
//! query may read is bounded by that one query rather than by everything the queries before
//! it in the same database read. An engine database is held per catalog and database name
//! and outlives any one statement, so a statement that left its rows behind would take that
//! room from every later statement in the same database; Athena has no such coupling between
//! two queries, and a `SELECT` over a registered table answers its rows however many other
//! tables of the same database were read before it.
//!
//! The cases span what the rule generalises over: how many queries have already read data in
//! the database, how much each of them read (together far more than any single one of them,
//! so a database that kept them all would be out of room), and whether one query reads one
//! of those tables or two of them at once.
//!
//! The mounting, the wire and the per-execution helpers are [`crate::result_reuse_window`]'s,
//! so this suite drives the one path a client's own submissions take. Nothing here asserts on
//! the wall clock: every execution is polled until it is terminal.

use crate::result_reuse_window::{answered, emulator, s3_put, Rows};

use serde_json::{json, Value};

/// The bucket the tables' data and the queries' results live in.
const BUCKET: &str = "athena-engine-scratch";

/// Where every query here writes its results.
const OUTPUT_LOCATION: &str = "s3://athena-engine-scratch/results/";

/// The database every table below is registered in, and therefore the ONE engine database
/// every query below runs in: the catalog's own `default` database, which a statement that
/// qualifies no name resolves in.
const DATABASE: &str = "default";

/// How many wide tables are registered and read, one query each.
///
/// Together they hold more data than one engine database has room for, so a database that
/// kept what each query materialised would refuse one of these reads; each one on its own is
/// well inside that room.
const WIDE_TABLES: usize = 5;

/// How many records each wide table holds.
const WIDE_RECORDS: usize = 11_000;

/// How long one of those records is, padding included: long records keep the row count small
/// while the BYTES are what fills a database.
const WIDE_RECORD_BYTES: usize = 1_000;

/// The records the narrow table holds, read after every wide one.
const NARROW_CSV: &str = "1,alpha\n2,beta\n3,gamma\n";

/// The delimited text one wide table's object holds.
fn wide_csv() -> String {
    let padding = "x".repeat(WIDE_RECORD_BYTES - 20);
    let mut body = String::with_capacity(WIDE_RECORDS * WIDE_RECORD_BYTES);
    for record in 0..WIDE_RECORDS {
        body.push_str(&format!("{record},{padding}\n"));
    }
    body
}

/// The submission body for `sql`, run in [`DATABASE`].
fn submission(sql: &str) -> Value {
    json!({
        "QueryString": sql,
        "QueryExecutionContext": { "Database": DATABASE, "Catalog": "AwsDataCatalog" },
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    })
}

/// The one value a counting query answers with.
fn counted(case: &str, rows: &Rows) -> i64 {
    let value = rows
        .first()
        .and_then(|row| row.first())
        .unwrap_or_else(|| panic!("case {case:?}: expected one counted row, got {rows:?}"));
    value
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a count, got {value:?}"))
}

/// Every query in one database reads its own table's rows, however much data the queries
/// before it read in that same database: what a run materialises is its own scratch.
#[tokio::test]
async fn one_statements_rows_are_not_room_taken_from_the_next() {
    let router = emulator();
    s3_put(&router, "setup", &format!("/{BUCKET}"), "").await;
    s3_put(
        &router,
        "setup",
        &format!("/{BUCKET}/narrow/rows.csv"),
        NARROW_CSV,
    )
    .await;
    let narrow_ddl = format!(
        "CREATE EXTERNAL TABLE narrow (`id` int, `name` string) ROW FORMAT DELIMITED FIELDS \
         TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://{BUCKET}/narrow/'"
    );
    answered(&router, "setup", &submission(&narrow_ddl)).await;

    let body = wide_csv();
    for index in 0..WIDE_TABLES {
        let case = format!("the wide table {index}");
        s3_put(
            &router,
            &case,
            &format!("/{BUCKET}/wide{index}/rows.csv"),
            &body,
        )
        .await;
        let ddl = format!(
            "CREATE EXTERNAL TABLE wide{index} (`id` int, `pad` string) ROW FORMAT DELIMITED \
             FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION 's3://{BUCKET}/wide{index}/'"
        );
        answered(&router, &case, &submission(&ddl)).await;
    }

    // One query per wide table, each in the same database as the last: the rows of every one
    // of them are read, so no query is short of room because of the queries before it.
    for index in 0..WIDE_TABLES {
        let case = format!("the read of the wide table {index}, after {index} wide reads before it");
        let read = answered(
            &router,
            &case,
            &submission(&format!("SELECT count(*) AS n FROM wide{index}")),
        )
        .await;
        let actual = counted(&case, &read.rows);
        assert_eq!(
            actual,
            i64::try_from(WIDE_RECORDS).unwrap_or(i64::MAX),
            "case {case:?}: expected the table's {WIDE_RECORDS} rows, got {actual}"
        );
        assert!(
            read.scanned > 0,
            "case {case:?}: a run that read the data scanned some of it, got {}",
            read.scanned
        );
    }

    // One query over TWO of them at once, which materialises both and is still inside the
    // room one query has.
    let case = "one query over two of the wide tables at once";
    let both = answered(
        &router,
        case,
        &submission(
            "SELECT count(*) AS n FROM (SELECT id FROM wide0 UNION ALL SELECT id FROM wide1)",
        ),
    )
    .await;
    let actual = counted(case, &both.rows);
    assert_eq!(
        actual,
        i64::try_from(WIDE_RECORDS * 2).unwrap_or(i64::MAX),
        "case {case:?}: expected the rows of both tables, got {actual}"
    );

    // And the narrow table, read last of all: its three rows are there whatever the queries
    // before it read.
    let case = "the read of the narrow table, last of all";
    let narrow = answered(
        &router,
        case,
        &submission("SELECT id, name FROM narrow ORDER BY id"),
    )
    .await;
    let expected: Rows = vec![
        vec!["1".to_string(), "alpha".to_string()],
        vec!["2".to_string(), "beta".to_string()],
        vec!["3".to_string(), "gamma".to_string()],
    ];
    assert_eq!(
        narrow.rows, expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        narrow.rows
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The statements of DIFFERENT connections run at the same time, driven
//! end-to-end over the wire.
//!
//! The RULE: a data warehouse runs the statements of ONE connection one at a
//! time — a session is one connection, and a submission into a busy one is
//! refused — but it runs the statements of different connections concurrently.
//! So a submission made outside the connection that is holding a database
//! reaches a terminal status while that connection still holds it, and reports
//! what it really read of the database as it stands committed. What stays
//! serialized is a submission that CHANGES the database: it waits for its turn
//! on that database and lands its change exactly once, which is what the next
//! read of the database then sees.

use serde_json::{json, Value};

use super::emulator::{id_of, list, wait_for_terminal, Emulator};

/// The provisioned cluster and the database every submission below is made
/// against, which is the connection the single-service harness resolves.
const CLUSTER: &str = "my-cluster";
const DATABASE: &str = "dev";

/// How long a row that opens a session of its own keeps it alive: longer than
/// this suite takes, so what ends that session is the test and never the clock.
const SESSION_KEEP_ALIVE_SECONDS: i32 = 90;

/// The connection a submission is made through.
fn connect() -> Value {
    json!({"ClusterIdentifier": CLUSTER, "Database": DATABASE, "DbUser": "awsuser"})
}

/// One row of the table: a submission made while ANOTHER connection holds the
/// database.
struct Row {
    /// The case this row is reported under.
    label: &'static str,
    /// The operation it is submitted with.
    operation: &'static str,
    /// Its statements, in submission order: `ExecuteStatement` carries one,
    /// `BatchExecuteStatement` one or more.
    statements: &'static [&'static str],
    /// Whether it opens a session of its own, so the rows span a submission on
    /// no connection the caller holds and one on a connection that outlives it.
    session: bool,
    /// The one cell the LAST of its statements must report — what says it really
    /// ran, against the database as it stands committed, rather than being
    /// reported as having run.
    reported: i64,
}

/// The request `row` is submitted as.
fn request_for(row: &Row) -> Value {
    let mut request = connect();
    if row.operation == "BatchExecuteStatement" {
        request["Sqls"] = json!(row.statements);
    } else {
        assert_eq!(
            row.statements.len(),
            1,
            "case {}: ExecuteStatement submits one statement",
            row.label
        );
        request["Sql"] = json!(row.statements[0]);
    }
    if row.session {
        request["SessionKeepAliveSeconds"] = json!(SESSION_KEEP_ALIVE_SECONDS);
    }
    request
}

/// The `Id` whose result is read: a batch records one statement per `Sqls`
/// entry, and "a suffix indicates the number of the SQL statement" of it,
/// counted from one
/// (`smithy_query(query="doc",shape="SubStatementData",member="Id")`).
fn result_id(row: &Row, id: &str) -> String {
    if row.operation == "BatchExecuteStatement" {
        format!("{id}:{}", row.statements.len())
    } else {
        id.to_string()
    }
}

/// The single whole-number cell the result of `id` carries, which the Data API
/// reports as `longValue`.
async fn reported_value(emulator: &Emulator, case: &str, id: &str) -> i64 {
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": id}))
        .await;
    let records = list(&fetched, "Records");
    let row = records
        .first()
        .unwrap_or_else(|| panic!("case {case}: a read that ran reports a row, got {fetched}"));
    row[0]["longValue"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case}: expected a longValue, got {fetched}"))
}

/// A submission whose statements only READ runs while another connection holds
/// its database, and reports what it read of the committed database; one that
/// CHANGES the database waits for its turn on it and then lands the change once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_runs_while_another_connection_holds_the_database() {
    let emulator = Emulator::new();
    // What the reads below are served from: a table of rows, committed before
    // any connection holds the database.
    emulator
        .run("CREATE TABLE ledger (id INTEGER, amount INTEGER)")
        .await;
    emulator
        .run("INSERT INTO ledger VALUES (1, 10), (2, 20)")
        .await;

    // Another connection takes this database and keeps it for the whole table
    // below, so every submission made from here on is one its database is busy
    // for — whatever the host does with the rest of this test.
    let held = emulator.hold_turn(CLUSTER, DATABASE);

    // The rows differ along the operation they are submitted with, how many
    // statements they carry, whether they open a connection that outlives them,
    // and what they read: a constant, one row of a table, an aggregate over
    // every row of it.
    let rows: &[Row] = &[
        Row {
            label: "a constant read on no connection of the caller's",
            operation: "ExecuteStatement",
            statements: &["SELECT 5"],
            session: false,
            reported: 5,
        },
        Row {
            label: "a read of one row of a table the database holds",
            operation: "ExecuteStatement",
            statements: &["SELECT amount FROM ledger WHERE id = 2"],
            session: false,
            reported: 20,
        },
        Row {
            label: "an aggregate over every row of it",
            operation: "ExecuteStatement",
            statements: &["SELECT sum(amount) FROM ledger"],
            session: false,
            reported: 30,
        },
        Row {
            label: "a read on a session of its own",
            operation: "ExecuteStatement",
            statements: &["SELECT count(*) FROM ledger"],
            session: true,
            reported: 2,
        },
        Row {
            label: "a batch of two reads",
            operation: "BatchExecuteStatement",
            statements: &["SELECT count(*) FROM ledger", "SELECT 7"],
            session: false,
            reported: 7,
        },
        Row {
            label: "a batch of one read on a session of its own",
            operation: "BatchExecuteStatement",
            statements: &["SELECT max(amount) FROM ledger"],
            session: true,
            reported: 20,
        },
    ];

    for row in rows {
        let label = row.label;
        let submitted = emulator.ok(row.operation, &request_for(row)).await;
        let id = id_of(&submitted);
        let described = wait_for_terminal(&emulator, label, &id).await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {label}: a read submitted while another connection holds the database must \
             reach FINISHED, got {described}"
        );
        let value = reported_value(&emulator, label, &result_id(row, &id)).await;
        assert_eq!(
            value, row.reported,
            "case {label}: expected the result {}, got {value}",
            row.reported
        );
    }

    // The other half of the rule: a submission that CHANGES the database is
    // serialized on it, so while that database is held it does not run at all.
    let mut writing = connect();
    writing["Sql"] = json!("INSERT INTO ledger VALUES (3, 30)");
    let submitted = emulator.ok("ExecuteStatement", &writing).await;
    let writing_id = id_of(&submitted);
    let described = emulator
        .ok("DescribeStatement", &json!({"Id": &writing_id}))
        .await;
    assert_eq!(
        described["Status"], "SUBMITTED",
        "a submission that changes the database waits for its turn on it, got {described}"
    );

    // And it runs as soon as the database is handed on, landing its change
    // exactly once — which the next read of the database reports.
    drop(held);
    let described = wait_for_terminal(&emulator, "the write that was queued", &writing_id).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "the queued write runs once the database is handed on, got {described}"
    );
    let total = emulator.run("SELECT sum(amount) FROM ledger").await;
    let value = reported_value(&emulator, "the read after the write", &total).await;
    assert_eq!(
        value, 60,
        "the write landed exactly once, so the rows total 60, got {value}"
    );
}

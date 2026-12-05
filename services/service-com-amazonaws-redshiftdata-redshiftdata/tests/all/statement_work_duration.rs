// SPDX-License-Identifier: CC0-1.0

//! How long a statement RUNS, driven over the wire through the shared harness in
//! [`super::emulator`]: every call below is a real `POST /` with
//! `X-Amz-Target: RedshiftData.<Operation>`, so what is asserted is the
//! emulator's HTTP behaviour and not a handler's return value.
//!
//! The rule under test: a statement runs for as long as the work its plan has to
//! do takes, and that work is the row combinations the plan must evaluate — so a
//! statement relating two relations by a predicate a warehouse can key neither
//! side of is a job of one combination per pair of their rows, and the
//! `Duration` the Data API reports for it ("the amount of time in nanoseconds
//! that the statement ran") grows with those pairs instead of being the same
//! small number for every statement. What follows from it is the synchronous
//! mode: a caller's `WaitTimeSeconds` is measured against that span, so a wait
//! shorter than the job answers with a non-terminal status while a wait longer
//! than a trivial statement answers with its result set.
//!
//! The first case is asserted over a TABLE rather than one statement, because
//! what the rule generalises over is the SIZE of the relations the predicate
//! ranges over: each row joins a relation of a different size to itself through
//! the same mixed equality, and the span each one must reach is computed from
//! that size by the rule itself. Its counter-case is the same join written as an
//! equality a warehouse CAN key, which ranges over no cross product at all and
//! must therefore report a shorter run.

use serde_json::{json, Value};

use service_com_amazonaws_redshiftdata_redshiftdata::state::statement_cost;

use super::emulator::{
    flag, id_of, list, number, wait_for_terminal, Emulator, RUNNING_STATUSES,
    SHORTEST_MODELLED_WAIT_SECONDS, WAIT_SECONDS,
};

/// The connection every submission below is made with: one documented
/// authorization combination (a provisioned cluster as a database user).
fn connection(database: &str) -> Value {
    json!({
        "ClusterIdentifier": "my-cluster",
        "Database": database,
        "DbUser": "awsuser",
    })
}

/// How many rows the relations the cases join hold. The rows differ by three
/// orders of magnitude, so the pairs they range over differ by six: a `Duration`
/// that did not follow the work would have to satisfy every one of them.
const JOINED_ROWS: &[i64] = &[40, 4_000, 20_000, 80_000];

/// The predicate a warehouse can key NEITHER side of: both relations appear on
/// one side of the equality, so every pair of their rows is a combination it has
/// to evaluate. No pair of positive integers sums to a negative constant, so it
/// selects no rows whatever the relation holds.
fn unkeyed_join(table: &str) -> String {
    format!("SELECT count(*) FROM {table} a, {table} b WHERE a.n + b.n = -1")
}

/// The same join written as an equality a warehouse keys as the caller wrote it:
/// one bare column on each side, which bounds the pairs it looks at to one per
/// row.
fn keyed_join(table: &str) -> String {
    format!("SELECT count(*) FROM {table} a, {table} b WHERE a.n = b.n")
}

/// The `Duration` a statement reports is the span the work its predicate ranges
/// over takes, so it grows with the rows the joined relations hold — and a
/// predicate the warehouse can key ranges over no cross product and reports a
/// shorter run than the same join it cannot.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_reported_duration_follows_the_pairs_the_predicate_ranges_over() {
    let emulator = Emulator::new();
    let mut reported: Vec<i64> = Vec::new();

    for rows in JOINED_ROWS {
        let case = format!("a relation of {rows} rows");
        let table = format!("joined{rows}");
        seed(&emulator, "dev", &table, *rows).await;

        let described = finished(&emulator, &case, "dev", &unkeyed_join(&table)).await;
        // The engine really evaluated the predicate over the rows it holds: no
        // pair of them satisfies it.
        assert_eq!(
            counted(&emulator, &case, &described).await,
            0,
            "case {case}: no pair of positive integers sums to -1, got {described}"
        );

        // One combination per pair of rows is the work the statement asked for,
        // and the span that work takes is what it must report having run for.
        let pairs = u128::try_from(*rows).unwrap_or_default().pow(2);
        let owed = i64::try_from(statement_cost::span(pairs).as_nanos()).unwrap_or(i64::MAX);
        let duration = number(&described, "Duration");
        assert!(
            duration >= owed,
            "case {case}: a join ranging over {pairs} pairs of rows runs for at least {owed}ns, \
             got {duration}ns: {described}"
        );
        reported.push(duration);
    }

    // The counter-case, over the largest relation: the same two relations joined
    // by an equality the warehouse keys as written range over one pair per row
    // rather than their cross product, so that statement runs for less.
    let largest = JOINED_ROWS.last().copied().unwrap_or_default();
    let case = format!("a keyed equality over {largest} rows");
    let table = format!("joined{largest}");
    let described = finished(&emulator, &case, "dev", &keyed_join(&table)).await;
    assert_eq!(
        counted(&emulator, &case, &described).await,
        largest,
        "case {case}: every row of the relation equals itself, got {described}"
    );
    let keyed = number(&described, "Duration");
    let unkeyed = reported.last().copied().unwrap_or_default();
    assert!(
        keyed < unkeyed,
        "case {case}: a join the warehouse keys must report a shorter run than the same join it \
         cannot, got {keyed}ns against {unkeyed}ns"
    );
}

/// What follows from the rule: the Data API's synchronous mode is usable, because
/// a wait shorter than a statement's work is answered with the status it has
/// reached while a wait that covers a trivial statement is answered with its
/// outcome — so the caller can fetch the rows without polling.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_shorter_than_the_work_answers_with_a_running_status() {
    let emulator = Emulator::new();
    let case = "the synchronous mode";
    let rows = JOINED_ROWS.last().copied().unwrap_or_default();
    let table = format!("waited{rows}");
    seed(&emulator, "dev", &table, rows).await;

    // The shortest wait the model admits, against a job of this many pairs: the
    // statement cannot have stopped by the time it expires, so what the submit
    // answers with is the status it has reached.
    let mut request = connection("dev");
    request["Sql"] = json!(unkeyed_join(&table));
    request["WaitTimeSeconds"] = json!(SHORTEST_MODELLED_WAIT_SECONDS);
    let waited = emulator.ok("ExecuteStatement", &request).await;
    let answered = waited["Status"].as_str().unwrap_or_default().to_string();
    assert!(
        RUNNING_STATUSES.contains(&answered.as_str()),
        "case {case}: a wait of {SHORTEST_MODELLED_WAIT_SECONDS}s cannot cover a join over \
         {rows} rows, so it must answer with one of {RUNNING_STATUSES:?}, got {waited}"
    );

    // And the other half: a wait that outlasts a trivial statement is answered
    // with its outcome, on a database of its own so it does not queue behind the
    // job above.
    let mut request = connection("dev2");
    request["Sql"] = json!("SELECT 1 AS id");
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let trivial = emulator.ok("ExecuteStatement", &request).await;
    assert_eq!(
        trivial["Status"], "FINISHED",
        "case {case}: a wait of {WAIT_SECONDS}s must cover a statement that reads nothing, got \
         {trivial}"
    );
    assert!(
        flag(&trivial, "HasResultSet"),
        "case {case}: a submit answered with FINISHED reports that its rows are there, got \
         {trivial}"
    );
    // So the rows are fetchable with no intervening DescribeStatement.
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": trivial["Id"]}))
        .await;
    assert_eq!(
        list(&fetched, "Records").len(),
        1,
        "case {case}: the statement's one row must be fetchable straight away, got {fetched}"
    );

    // Nothing is left running: the job the short wait gave up on still reaches a
    // terminal status of its own.
    let described = wait_for_terminal(&emulator, case, &id_of(&waited)).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case}: the job the caller stopped waiting for must still finish, got {described}"
    );
}

/// Submit `sql` against `database`, wait for it, and require that it FINISHED.
async fn finished(emulator: &Emulator, case: &str, database: &str, sql: &str) -> Value {
    let mut request = connection(database);
    request["Sql"] = json!(sql);
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let submitted = emulator.ok("ExecuteStatement", &request).await;
    let described = wait_for_terminal(emulator, case, &id_of(&submitted)).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case}: [{sql}] must reach FINISHED, got {described}"
    );
    described
}

/// The single number the statement `described` answered.
async fn counted(emulator: &Emulator, case: &str, described: &Value) -> i64 {
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": described["Id"]}))
        .await;
    let records = list(&fetched, "Records");
    assert_eq!(
        records.len(),
        1,
        "case {case}: a count answers one row, got {fetched}"
    );
    records[0]
        .as_array()
        .and_then(|cells| cells.first())
        .and_then(|cell| cell["longValue"].as_i64())
        .unwrap_or_else(|| panic!("case {case}: a count answers one number, got {fetched}"))
}

/// Create `table` in `database` with one integer column and fill it with the
/// integers 1 to `rows`.
async fn seed(emulator: &Emulator, database: &str, table: &str, rows: i64) {
    finished(
        emulator,
        "seeding",
        database,
        &format!("CREATE TABLE {table} (n INT)"),
    )
    .await;
    finished(
        emulator,
        "seeding",
        database,
        &format!(
            "WITH RECURSIVE counter(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counter \
             WHERE n < {rows}) INSERT INTO {table} SELECT n FROM counter"
        ),
    )
    .await;
}

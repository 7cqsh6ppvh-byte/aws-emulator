// SPDX-License-Identifier: CC0-1.0

//! The AUTHORIZATION statements of Amazon Redshift's dialect, over the Data
//! API: the group statements (`CREATE GROUP`, `ALTER GROUP`, `DROP GROUP`) and
//! the `GRANT`/`REVOKE` forms that name a group, a user or `PUBLIC`.
//!
//! RULE: a Redshift database runs its authorization DDL against its own
//! catalogue of principals and privileges — no SQL engine's grammar is involved
//! — so each statement of the family FINISHES when the principals and the
//! objects it names are there, is refused in the warehouse's own words when one
//! of them is not, and the catalogue it wrote is what the next statement of the
//! family reads.
//!
//! The rows span what the rule generalises over rather than repeating one
//! statement: every statement of the family, the optional clauses each form
//! admits (`WITH USER`, a list of users, `RENAME TO`), the three kinds of
//! principal a grant may name, the three kinds of object it may be granted on,
//! and the case a name is written in. The one statement the issue recorded
//! (`CREATE GROUP <name>`) is one row of the first table.

use serde_json::{json, Value};

use super::emulator::{Emulator, WAIT_SECONDS};

/// Run `sql` on one database and answer the statement record, already terminal.
async fn run(emulator: &Emulator, sql: &str) -> Value {
    let submitted = emulator
        .execute_and_wait(&json!({
            "ClusterIdentifier": "my-cluster",
            "Database": "dev",
            "DbUser": "awsuser",
            "Sql": sql,
            "WaitTimeSeconds": WAIT_SECONDS,
        }))
        .await;
    emulator
        .ok("DescribeStatement", &json!({"Id": submitted["Id"]}))
        .await
}

/// Run `sql` and require that it FINISHED.
async fn finishes(emulator: &Emulator, case: &str, sql: &str) {
    let described = run(emulator, sql).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case:?}: {sql} must finish, got status {} error {}",
        described["Status"], described["Error"]
    );
}

/// Run `sql`, require that it FAILED, and answer the message it failed with.
async fn fails(emulator: &Emulator, case: &str, sql: &str) -> String {
    let described = run(emulator, sql).await;
    assert_eq!(
        described["Status"], "FAILED",
        "case {case:?}: {sql} must fail, got {described}"
    );
    described["Error"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a failed statement reports why: {described}"))
        .to_string()
}

/// RULE: every statement of the group family runs on the database's own
/// catalogue of principals, and FINISHES.
///
/// The rows are the whole family and every optional clause its grammar admits,
/// run in an order where each one's principals and objects are already there.
#[tokio::test]
async fn every_group_statement_runs_on_the_databases_own_catalogue() {
    let emulator = Emulator::new();
    for (case, sql) in [
        // The statement the issue recorded, on its own.
        ("a group of no members", "CREATE GROUP dbg_group"),
        (
            "a group created with its members",
            "CREATE GROUP loaders WITH USER awsuser",
        ),
        (
            "a group created with the WITH keyword left out",
            "CREATE GROUP readers USER awsuser",
        ),
        ("a group named in upper case", "CREATE GROUP MixedCase"),
        (
            "the schema the grants below name",
            "CREATE SCHEMA reporting",
        ),
        (
            "a table of that schema",
            "CREATE TABLE reporting.totals (id INT, amount DECIMAL(9,2))",
        ),
        (
            "a row of that table",
            "INSERT INTO reporting.totals (id, amount) VALUES (1, 2.50)",
        ),
        (
            "usage on a schema, to a group",
            "GRANT USAGE ON SCHEMA reporting TO GROUP dbg_group",
        ),
        (
            "select on a relation of it, to a group",
            "GRANT SELECT ON reporting.totals TO GROUP dbg_group",
        ),
        (
            "every privilege on a schema, to a group",
            "GRANT ALL ON SCHEMA reporting TO GROUP loaders",
        ),
        (
            "select on every relation of a schema, to a group",
            "GRANT SELECT ON ALL TABLES IN SCHEMA reporting TO GROUP readers",
        ),
        (
            "two privileges at once, to two groups at once",
            "GRANT INSERT, UPDATE ON reporting.totals TO GROUP dbg_group, GROUP loaders",
        ),
        (
            "usage on a schema, to a user",
            "GRANT USAGE ON SCHEMA reporting TO awsuser",
        ),
        (
            "usage on a schema, to PUBLIC",
            "GRANT USAGE ON SCHEMA reporting TO PUBLIC",
        ),
        (
            "a privilege revoked from a group",
            "REVOKE SELECT ON reporting.totals FROM GROUP dbg_group",
        ),
        (
            "every privilege revoked from PUBLIC",
            "REVOKE ALL ON SCHEMA reporting FROM PUBLIC",
        ),
        (
            "a user added to a group",
            "ALTER GROUP dbg_group ADD USER awsuser",
        ),
        (
            "two users added at once",
            "ALTER GROUP loaders ADD USER awsuser, analyst",
        ),
        (
            "a user dropped from a group",
            "ALTER GROUP loaders DROP USER analyst",
        ),
        (
            "a group renamed",
            "ALTER GROUP readers RENAME TO auditors",
        ),
        ("a group dropped", "DROP GROUP auditors"),
        (
            "a group dropped in another case than it was created in",
            "DROP GROUP mixedcase",
        ),
    ] {
        finishes(&emulator, case, sql).await;
    }
}

/// RULE: the catalogue a group statement wrote is what the next statement of
/// the family reads — so a group that is there is refused a second time, one
/// that is not there cannot be altered, dropped or granted to, and a schema that
/// is not there cannot be granted on.
#[tokio::test]
async fn the_catalogue_is_read_back_by_the_family_that_wrote_it() {
    let emulator = Emulator::new();
    for (case, sql) in [
        ("the group this suite reads back", "CREATE GROUP analysts"),
        ("the schema it is granted on", "CREATE SCHEMA reporting"),
        (
            "the privilege it holds",
            "GRANT USAGE ON SCHEMA reporting TO GROUP analysts",
        ),
    ] {
        finishes(&emulator, case, sql).await;
    }
    for (case, sql, expected) in [
        (
            "a group the database already holds",
            "CREATE GROUP analysts",
            "ERROR: group \"analysts\" already exists",
        ),
        (
            "the same name in another case",
            "CREATE GROUP ANALYSTS",
            "ERROR: group \"ANALYSTS\" already exists",
        ),
        (
            "a group that was never created",
            "DROP GROUP nosuchgroup",
            "ERROR: group \"nosuchgroup\" does not exist",
        ),
        (
            "a membership in a group that was never created",
            "ALTER GROUP nosuchgroup ADD USER awsuser",
            "ERROR: group \"nosuchgroup\" does not exist",
        ),
        (
            "a rename of a group that was never created",
            "ALTER GROUP nosuchgroup RENAME TO analysts",
            "ERROR: group \"nosuchgroup\" does not exist",
        ),
        (
            "a rename onto a group that is already there",
            "ALTER GROUP analysts RENAME TO analysts",
            "ERROR: group \"analysts\" already exists",
        ),
        (
            "a grant to a group that was never created",
            "GRANT USAGE ON SCHEMA reporting TO GROUP nosuchgroup",
            "ERROR: group \"nosuchgroup\" does not exist",
        ),
        (
            "a revoke from a group that was never created",
            "REVOKE USAGE ON SCHEMA reporting FROM GROUP nosuchgroup",
            "ERROR: group \"nosuchgroup\" does not exist",
        ),
        (
            "a grant on a schema the database does not hold",
            "GRANT USAGE ON SCHEMA nosuchschema TO GROUP analysts",
            "ERROR: schema \"nosuchschema\" does not exist",
        ),
        (
            "a grant on every relation of a schema it does not hold",
            "GRANT SELECT ON ALL TABLES IN SCHEMA nosuchschema TO GROUP analysts",
            "ERROR: schema \"nosuchschema\" does not exist",
        ),
    ] {
        let reported = fails(&emulator, case, sql).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
    // And the group a refused statement named is still exactly where it was: it
    // can be dropped, and then it is gone — which is the catalogue answering
    // for both halves of its own state.
    finishes(&emulator, "the group is still there", "DROP GROUP analysts").await;
    let reported = fails(
        &emulator,
        "the group is gone",
        "GRANT USAGE ON SCHEMA reporting TO GROUP analysts",
    )
    .await;
    assert_eq!(
        reported, "ERROR: group \"analysts\" does not exist",
        "case the group is gone: a dropped group may not be granted to, got {reported:?}"
    );
}

/// RULE: a group statement is read as this DIALECT reads one — off the token
/// stream the dialect's own tokenizer produced — so the keyword `GROUP` inside a
/// string literal, a comment or a quoted identifier starts no statement, and a
/// statement of this family is not confused with the `GROUP BY` clause that
/// spells the same word.
#[tokio::test]
async fn the_group_keyword_is_read_as_this_dialect_reads_it() {
    let emulator = Emulator::new();
    for (case, sql) in [
        (
            "the clause that spells the same word",
            "CREATE TABLE sales (region VARCHAR(8), amount INT)",
        ),
        (
            "a row of it",
            "INSERT INTO sales (region, amount) VALUES ('west', 3)",
        ),
        (
            "a grouped read",
            "SELECT region, sum(amount) FROM sales GROUP BY region",
        ),
        (
            "the word inside a string literal",
            "INSERT INTO sales (region, amount) VALUES ('CREATE GROUP x', 1)",
        ),
        (
            "the word inside a comment",
            "SELECT count(*) FROM sales -- CREATE GROUP x",
        ),
        (
            "the word as a quoted identifier",
            "CREATE TABLE \"group\" (id INT)",
        ),
    ] {
        finishes(&emulator, case, sql).await;
    }
    // The literal really went in as written, so nothing re-read it as a
    // statement of the family.
    let described = run(
        &emulator,
        "SELECT region FROM sales WHERE amount = 1",
    )
    .await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case the stored literal: the read must finish, got {described}"
    );
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": described["Id"]}))
        .await;
    assert_eq!(
        fetched["Records"][0][0],
        json!({"stringValue": "CREATE GROUP x"}),
        "case the stored literal: expected the row as written, got {fetched}"
    );
}

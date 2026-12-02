// SPDX-License-Identifier: CC0-1.0

//! What the SQL ENGINE behind a statement answers, driven end-to-end over the
//! wire: every call below is a real `POST /` with `X-Amz-Target:
//! RedshiftData.<Operation>` dispatched through the router.
//!
//! The rules under test, each asserted over a SET of inputs rather than over one
//! statement:
//!
//! 1. A statement the engine refuses reports the sentence the DATA WAREHOUSE
//!    words that refusal with — the PostgreSQL-derived text its engine emits,
//!    under the `ERROR: ` severity every statement error carries — and never
//!    another engine's wording.
//! 2. `DROP DATABASE` takes a database out of the warehouse's catalogue: the
//!    statement FINISHES, the database stops being listed and stops being
//!    connectable, and the two refusals the statement has are the warehouse's.
//! 3. A relation a statement QUALIFIES with a schema is that schema's relation,
//!    whether the statement reads it, creates it, alters it or drops it.
//! 4. The Redshift scalar functions the engine does not carry are computed:
//!    `LPAD`/`RPAD` pad, truncate and default their pad string.
//! 5. The niladic SESSION functions read the session the statement runs in: the
//!    database user it resolved to, its database and its search path's schema.
//! 6. A cast to a type the warehouse's type system does not define FAILS, and
//!    the result read of such a statement is then refused.
//! 7. While a batch runs, its statements report individually how far it has got.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_redshiftdata_redshiftdata::state::caller_database_user;

use super::emulator::{
    id_of, list, wait_for_terminal, Emulator, Warehouses, UNBOUNDED_SQL, WAIT_SECONDS,
};

/// The connection every statement of this suite is submitted on.
fn cluster() -> Value {
    json!({"ClusterIdentifier": "my-cluster", "Database": "dev", "DbUser": "awsuser"})
}

/// How long a poll of a running batch waits for the state it is looking for.
/// Generous: what it waits for is the engine reaching a statement, which a
/// loaded host may take its time over.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long each look of such a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Submit `sql`, wait for it and report the record it reached.
async fn described(emulator: &Emulator, sql: &str) -> Value {
    let mut request = cluster();
    request["Sql"] = json!(sql);
    let submitted = emulator.execute_and_wait(&request).await;
    wait_for_terminal(emulator, sql, &id_of(&submitted)).await
}

/// Submit `sql`, which must FINISH, and report the record.
async fn finished(emulator: &Emulator, case: &str, sql: &str) -> Value {
    let record = described(emulator, sql).await;
    assert_eq!(
        record["Status"], "FINISHED",
        "case {case}: {sql} must finish, got {record}"
    );
    record
}

/// Submit `sql`, which must FAIL, and report the `Error` it failed with.
async fn failed(emulator: &Emulator, case: &str, sql: &str) -> String {
    let record = described(emulator, sql).await;
    assert_eq!(
        record["Status"], "FAILED",
        "case {case}: {sql} must fail, got {record}"
    );
    record["Error"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a failed statement reports why: {record}"))
        .to_string()
}

/// The one row and one column `sql` must produce: its value and the name the
/// column is answered under.
async fn one_cell(emulator: &Emulator, case: &str, sql: &str) -> (Value, String) {
    let record = finished(emulator, case, sql).await;
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": id_of(&record)}))
        .await;
    let records = list(&fetched, "Records");
    assert_eq!(
        records.len(),
        1,
        "case {case}: {sql} must produce one row, got {fetched}"
    );
    let cells = records[0].as_array().cloned().unwrap_or_default();
    assert_eq!(
        cells.len(),
        1,
        "case {case}: {sql} must produce one value, got {fetched}"
    );
    let columns = list(&fetched, "ColumnMetadata");
    let name = columns
        .first()
        .and_then(|column| column["name"].as_str())
        .unwrap_or_default()
        .to_string();
    (cells[0].clone(), name)
}

// ---------------------------------------------------------------------------
// RULE 1: the engine's refusal, in the warehouse's own words
// ---------------------------------------------------------------------------

/// A statement the engine refuses carries the sentence the warehouse words that
/// refusal with.
///
/// The rows differ along what the rule generalises over: WHICH condition the
/// statement hits (a relation that is not there, a column of one that is, a
/// function the warehouse does not have, a relation that is already there) and
/// the shape of the name in it (bare, schema-qualified, and a name no row of
/// any recording carried).
#[tokio::test]
async fn an_engine_refusal_is_reported_in_the_warehouses_own_wording() {
    let emulator = Emulator::new();
    emulator.run("CREATE SCHEMA sales").await;
    emulator.run("CREATE TABLE present (id INTEGER)").await;

    let rows = [
        (
            "a bare relation the database does not hold",
            "SELECT * FROM absent_relation",
            "ERROR: relation \"absent_relation\" does not exist",
        ),
        (
            "another such relation, named differently",
            "SELECT id FROM nothing_here WHERE id = 1",
            "ERROR: relation \"nothing_here\" does not exist",
        ),
        (
            "a relation of a schema the database holds",
            "SELECT * FROM sales.absent_relation",
            "ERROR: relation \"sales.absent_relation\" does not exist",
        ),
        (
            "an insert into a relation that is not there",
            "INSERT INTO still_absent (id) VALUES (1)",
            "ERROR: relation \"still_absent\" does not exist",
        ),
        (
            "a column the relation does not declare",
            "SELECT missing_column FROM present",
            "ERROR: column \"missing_column\" does not exist",
        ),
        (
            "a function the warehouse does not have",
            "SELECT no_such_redshift_function(1)",
            "ERROR: function no_such_redshift_function does not exist",
        ),
        (
            "a relation the database already holds",
            "CREATE TABLE present (id INTEGER)",
            "ERROR: relation \"present\" already exists",
        ),
    ];

    for (case, sql, expected) in rows {
        let error = failed(&emulator, case, sql).await;
        assert_eq!(
            error, expected,
            "case {case}: expected {expected:?}, got {error:?}"
        );
    }

    // And whatever the condition, the sentence opens with the severity every
    // statement error of that engine carries.
    for (case, sql) in [
        ("an unreadable text", "SELECT ** FROM"),
        ("a text that stops early", "SELECT 1 +"),
    ] {
        let error = failed(&emulator, case, sql).await;
        assert!(
            error.starts_with("ERROR: "),
            "case {case}: every statement error opens with the warehouse's severity, got {error:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2: DROP DATABASE
// ---------------------------------------------------------------------------

/// The databases `ListDatabases` reports through `connection`.
async fn listed_databases(warehouses: &Warehouses, connection: &Value) -> Vec<String> {
    let listed = warehouses.data_ok("ListDatabases", connection).await;
    list(&listed, "Databases")
        .iter()
        .map(|name| name.as_str().unwrap_or_default().to_string())
        .collect()
}

/// Submit `sql` through `connection` on a warehouse harness, waiting for it, and
/// report the record it reached.
async fn warehouse_record(warehouses: &Warehouses, connection: &Value, sql: &str) -> Value {
    let mut request = connection.clone();
    request["Sql"] = json!(sql);
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let submitted = warehouses.data_ok("ExecuteStatement", &request).await;
    warehouses
        .data_ok("DescribeStatement", &json!({"Id": submitted["Id"]}))
        .await
}

/// The same, for a statement that must FINISH.
async fn warehouse_finished(warehouses: &Warehouses, case: &str, connection: &Value, sql: &str) {
    let record = warehouse_record(warehouses, connection, sql).await;
    assert_eq!(
        record["Status"], "FINISHED",
        "case {case}: {sql} must finish, got {record}"
    );
}

/// The same, for one that must FAIL, answering the `Error` it failed with.
async fn warehouse_failed(
    warehouses: &Warehouses,
    case: &str,
    connection: &Value,
    sql: &str,
) -> String {
    let record = warehouse_record(warehouses, connection, sql).await;
    assert_eq!(
        record["Status"], "FAILED",
        "case {case}: {sql} must fail, got {record}"
    );
    record["Error"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a failed statement reports why: {record}"))
        .to_string()
}

/// `DROP DATABASE` finishes and the database is gone from the warehouse: it is
/// no longer listed, and a statement submitted against it is answered with the
/// backend's own fatal line for a connection to a database that is not there.
///
/// Driven against the warehouses that OWN the databases — a serverless workgroup
/// and a provisioned cluster — because what a warehouse holds is its own control
/// plane's answer joined with this service's catalogue.
///
/// The rows differ in the CASE the statement is written in and in whether it
/// names `IF EXISTS`, and the refusals cover a database the warehouse does not
/// have and the one the connection is open on.
#[tokio::test]
async fn drop_database_takes_the_database_out_of_the_warehouses_catalogue() {
    let warehouses = Warehouses::new();
    warehouses
        .create_workgroup_with_database("drop-workgroup", Some("devdb"))
        .await;
    warehouses
        .create_cluster_with_database("drop-cluster", Some("devdb"))
        .await;

    let targets = [
        (
            "a serverless workgroup",
            json!({"WorkgroupName": "drop-workgroup", "Database": "devdb", "DbUser": "awsuser"}),
        ),
        (
            "a provisioned cluster",
            json!({"ClusterIdentifier": "drop-cluster", "Database": "devdb", "DbUser": "awsuser"}),
        ),
    ];

    for (target, connection) in &targets {
        let rows = [
            ("upper case", "DROP DATABASE", "reporting_one"),
            ("lower case", "drop database", "reporting_two"),
            ("if exists", "DROP DATABASE IF EXISTS", "reporting_three"),
        ];

        for (form, statement, database) in rows {
            let case = format!("{target}, {form}");
            warehouse_finished(
                &warehouses,
                &case,
                connection,
                &format!("CREATE DATABASE {database}"),
            )
            .await;
            let after_create = listed_databases(&warehouses, connection).await;
            assert!(
                after_create.contains(&database.to_string()),
                "case {case}: a created database is one of the warehouse's, got {after_create:?}"
            );

            warehouse_finished(
                &warehouses,
                &case,
                connection,
                &format!("{statement} {database}"),
            )
            .await;
            let after_drop = listed_databases(&warehouses, connection).await;
            assert!(
                !after_drop.contains(&database.to_string()),
                "case {case}: a dropped database is none of the warehouse's, got {after_drop:?}"
            );

            // And it cannot be connected to any more: the statement is accepted
            // and then fails on the connection it could not make.
            let mut dropped = connection.clone();
            dropped["Database"] = json!(database);
            let error = warehouse_failed(&warehouses, &case, &dropped, "SELECT 1").await;
            assert_eq!(
                error,
                format!("FATAL: database \"{database}\" does not exist"),
                "case {case}: expected the backend's fatal line, got {error:?}"
            );
        }

        // `IF EXISTS` on a database the warehouse does not have is not an error;
        // without it, the statement is refused naming that database.
        warehouse_finished(
            &warehouses,
            target,
            connection,
            "DROP DATABASE IF EXISTS never_created",
        )
        .await;
        let error = warehouse_failed(
            &warehouses,
            target,
            connection,
            "DROP DATABASE never_created",
        )
        .await;
        assert_eq!(
            error, "ERROR: database \"never_created\" does not exist",
            "case {target}: expected the warehouse's sentence for a database it does not have, \
             got {error:?}"
        );

        // And the database the connection is open on cannot be dropped by a
        // statement of that connection.
        let error =
            warehouse_failed(&warehouses, target, connection, "DROP DATABASE devdb").await;
        assert_eq!(
            error, "ERROR: cannot drop the currently open database",
            "case {target}: expected the warehouse's sentence for dropping the open database, \
             got {error:?}"
        );
        let still_there = listed_databases(&warehouses, connection).await;
        assert!(
            still_there.contains(&"devdb".to_string()),
            "case {target}: the connected database is still the warehouse's, got {still_there:?}"
        );

        // The database the warehouse's own control plane PROVISIONED it with is
        // a database of the warehouse like any other: dropped from a connection
        // open on another one, it is gone from every surface of this service —
        // even though that control plane goes on reporting it.
        warehouse_finished(
            &warehouses,
            target,
            connection,
            "CREATE DATABASE elsewhere",
        )
        .await;
        let mut other = connection.clone();
        other["Database"] = json!("elsewhere");
        warehouse_finished(&warehouses, target, &other, "DROP DATABASE devdb").await;
        let left = listed_databases(&warehouses, &other).await;
        assert!(
            !left.contains(&"devdb".to_string()),
            "case {target}: the provisioned database was dropped, so it is none of the \
             warehouse's, got {left:?}"
        );
        let mut gone = connection.clone();
        gone["Database"] = json!("devdb");
        let error = warehouse_failed(&warehouses, target, &gone, "SELECT 1").await;
        assert_eq!(
            error, "FATAL: database \"devdb\" does not exist",
            "case {target}: the provisioned database cannot be connected to once dropped, got \
             {error:?}"
        );
        // And the catalogue readers answer for it the same way.
        for operation in ["ListDatabases", "ListTables", "ListSchemas", "DescribeTable"] {
            let (status, refused) = warehouses.data(operation, &gone).await;
            assert_eq!(
                status, 400,
                "case {target}: {operation} must refuse a dropped database, got {status} \
                 {refused}"
            );
            assert_eq!(
                refused["Message"].as_str(),
                Some("FATAL: database \"devdb\" does not exist"),
                "case {target}: {operation} must answer the backend's fatal line, got {refused}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 3: a schema-qualified relation is that schema's relation
// ---------------------------------------------------------------------------

/// A relation a statement qualifies with a schema is that schema's relation —
/// in a definition as much as in a reference.
///
/// The rows differ in WHAT the statement does with the qualified name: creates a
/// view of it, creates a table from it, inserts into it, reads it back, alters
/// it and drops it. Each is a statement whose qualifier the engine would
/// otherwise read as naming a database.
#[tokio::test]
async fn a_schema_qualified_relation_is_that_schemas_relation() {
    let emulator = Emulator::new();
    emulator.run("CREATE SCHEMA tabs").await;
    emulator
        .run("CREATE TABLE tabs.orders (id INTEGER, total INTEGER)")
        .await;

    for (case, sql) in [
        (
            "an insert into a qualified relation",
            "INSERT INTO tabs.orders (id, total) VALUES (1, 500)",
        ),
        (
            "a view over a qualified relation, qualified itself",
            "CREATE VIEW tabs.big_orders AS SELECT id FROM tabs.orders WHERE total > 100",
        ),
        (
            "a table built from a qualified relation",
            "CREATE TABLE tabs.order_ids AS SELECT id FROM tabs.orders",
        ),
        (
            "a qualified relation altered",
            "ALTER TABLE tabs.order_ids ADD COLUMN note VARCHAR(16)",
        ),
        (
            "a qualified view dropped",
            "DROP VIEW tabs.big_orders",
        ),
    ] {
        finished(&emulator, case, sql).await;
    }

    // The view the statements built was the SCHEMA's: it was listed under that
    // schema while it existed, and reading it served the schema's rows.
    emulator
        .run("CREATE VIEW tabs.big_orders AS SELECT id FROM tabs.orders WHERE total > 100")
        .await;
    let listed = emulator.ok("ListTables", &cluster()).await;
    let reported: Vec<String> = list(&listed, "Tables")
        .iter()
        .map(|table| {
            format!(
                "{}.{}",
                table["schema"].as_str().unwrap_or_default(),
                table["name"].as_str().unwrap_or_default()
            )
        })
        .collect();
    for expected in ["tabs.orders", "tabs.big_orders", "tabs.order_ids"] {
        assert!(
            reported.contains(&expected.to_string()),
            "expected {expected} among the database's relations, got {reported:?}"
        );
    }
    let (cell, _name) = one_cell(
        &emulator,
        "a read of the schema's view",
        "SELECT id FROM tabs.big_orders",
    )
    .await;
    assert_eq!(
        cell,
        json!({"longValue": 1}),
        "the view serves the schema's own rows, got {cell}"
    );

    // A qualifier the database holds no schema for is not a database either:
    // the relation it names is one the database does not have.
    let error = failed(
        &emulator,
        "a qualifier that is no schema of the database",
        "CREATE VIEW absent_schema.v AS SELECT id FROM tabs.orders",
    )
    .await;
    assert!(
        error.starts_with("ERROR: "),
        "expected the warehouse's own refusal, got {error:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 4: LPAD/RPAD
// ---------------------------------------------------------------------------

/// `LPAD` and `RPAD` are computed: a string shorter than the length asked for is
/// padded on that side, a longer one is truncated, and a call naming no pad
/// string pads with the documented default.
///
/// The rows differ in the side, the pad string (one character, several, none at
/// all), whether the string is shorter or longer than the length, and the kind of
/// value padded.
#[tokio::test]
async fn the_pad_functions_pad_truncate_and_default_their_pad() {
    let emulator = Emulator::new();
    let rows = [
        ("left, one pad character", "SELECT LPAD('7', 4, '0')", "0007"),
        (
            "left, a pad of several characters",
            "SELECT LPAD('x', 5, 'ab')",
            "ababx",
        ),
        (
            "left, a string longer than the length",
            "SELECT LPAD('abcdef', 3, '0')",
            "abc",
        ),
        (
            "left, no pad named",
            "SELECT LPAD('ab', 4)",
            "  ab",
        ),
        (
            "right, one pad character",
            "SELECT RPAD('7', 4, '0')",
            "7000",
        ),
        (
            "right, a string longer than the length",
            "SELECT RPAD('abcdef', 2, '0')",
            "ab",
        ),
        ("right, no pad named", "SELECT RPAD('ab', 4)", "ab  "),
        (
            "a number padded, as the implicit conversion gives it",
            "SELECT LPAD(42, 5, '0')",
            "00042",
        ),
        (
            "a length of zero asks for no characters",
            "SELECT LPAD('abc', 0, '0')",
            "",
        ),
        (
            "padded and then repeated, as a generated column is",
            "SELECT REPEAT(LPAD(CAST(1 AS VARCHAR), 4, '0'), 3)",
            "000100010001",
        ),
    ];

    for (case, sql, expected) in rows {
        let (cell, _name) = one_cell(&emulator, case, sql).await;
        assert_eq!(
            cell,
            json!({"stringValue": expected}),
            "case {case}: expected {expected:?}, got {cell}"
        );
    }

    // A NULL argument makes the result NULL, as it does for the whole family.
    let (cell, _name) = one_cell(&emulator, "a null string", "SELECT LPAD(NULL, 4, '0')").await;
    assert_eq!(
        cell,
        json!({"isNull": true}),
        "a null argument makes the result null, got {cell}"
    );
}

// ---------------------------------------------------------------------------
// RULE 5: the session functions
// ---------------------------------------------------------------------------

/// The niladic session functions read the session the statement runs in, and the
/// column each is answered under is named after the function.
///
/// The rows differ in WHICH function is read and in what it is read against: the
/// user the submission named, the user an unnamed submission resolved to, the
/// database the statement runs in and the schema at the front of its search
/// path.
#[tokio::test]
async fn the_session_functions_read_the_session_the_statement_runs_in() {
    let emulator = Emulator::new();

    let rows = [
        ("the effective user", "select current_user", "awsuser"),
        ("the connected user", "SELECT SESSION_USER", "awsuser"),
        ("the current database", "select current_database", "dev"),
        ("the search path's schema", "select current_schema", "public"),
    ];
    for (case, sql, expected) in rows {
        let (cell, name) = one_cell(&emulator, case, sql).await;
        assert_eq!(
            cell,
            json!({"stringValue": expected}),
            "case {case}: expected {expected:?}, got {cell}"
        );
        let function = sql
            .rsplit(' ')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert_eq!(
            name, function,
            "case {case}: the column is named after the function, got {name:?}"
        );
    }

    // Read inside a larger statement, where the value is a value like any
    // other: the same session, and the alias the statement gives it.
    let (cell, name) = one_cell(
        &emulator,
        "the user inside an expression",
        "SELECT UPPER(current_user) AS who",
    )
    .await;
    assert_eq!(
        cell,
        json!({"stringValue": "AWSUSER"}),
        "the session's user is a value like any other, got {cell}"
    );
    assert_eq!(name, "who", "the statement named that column, got {name:?}");

    // A submission that names NO authorization method of its own runs as the
    // user its IAM identity maps to, and reads that user.
    let mut request = json!({"ClusterIdentifier": "my-cluster", "Database": "dev"});
    request["Sql"] = json!("select current_user");
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let submitted = emulator.ok("ExecuteStatement", &request).await;
    let record = wait_for_terminal(&emulator, "an unnamed user", &id_of(&submitted)).await;
    assert_eq!(
        record["Status"], "FINISHED",
        "a statement reading the session must finish, got {record}"
    );
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": id_of(&record)}))
        .await;
    assert_eq!(
        fetched["Records"],
        json!([[{"stringValue": caller_database_user()}]]),
        "the statement runs as the user its IAM identity maps to, got {fetched}"
    );

    // A QUOTED name is an identifier that happens to be spelled like the
    // function, and never reads the session.
    let (cell, _name) = one_cell(
        &emulator,
        "a quoted name",
        "SELECT \"current_user\" FROM (SELECT 1 AS id) AS t",
    )
    .await;
    assert_ne!(
        cell,
        json!({"stringValue": "awsuser"}),
        "a quoted name is an identifier, not the session's user, got {cell}"
    );
}

/// `CURRENT_SCHEMA` is the first schema of the connection's SEARCH PATH that the
/// database holds: a `SET search_path` moves it, a schema the database does not
/// hold is skipped, and a path naming nothing it holds has no current schema at
/// all.
///
/// Each row is ONE submission, because a parameter belongs to the connection the
/// statements share: the rows differ in what the path names (one schema, several,
/// a schema of the user's own, entries the database does not hold) and in which
/// of those the database has.
#[tokio::test]
async fn the_current_schema_is_the_first_schema_of_the_search_path_the_database_holds() {
    let emulator = Emulator::new();
    emulator.run("CREATE SCHEMA sales").await;
    emulator.run("CREATE SCHEMA awsuser").await;

    let rows = [
        (
            "the path the engine runs with, where the user has a schema",
            "select current_schema",
            Some("awsuser"),
        ),
        (
            "a path of one schema",
            "SET search_path TO sales; select current_schema",
            Some("sales"),
        ),
        (
            "a path whose first entry the database does not hold",
            "SET search_path TO nosuch, sales; select current_schema",
            Some("sales"),
        ),
        (
            "a path naming the default schema",
            "SET search_path TO public, sales; select current_schema",
            Some("public"),
        ),
        (
            "a path naming nothing the database holds",
            "SET search_path TO nosuch, neither; select current_schema",
            None,
        ),
    ];

    for (case, sql, expected) in rows {
        let (cell, _name) = one_cell(&emulator, case, sql).await;
        let expected = match expected {
            Some(schema) => json!({"stringValue": schema}),
            None => json!({"isNull": true}),
        };
        assert_eq!(
            cell, expected,
            "case {case}: expected {expected}, got {cell}"
        );
    }

    // And a schema the statements of one submission CREATE is the current one
    // for the statement after it, because the path is read per statement.
    let (cell, _name) = one_cell(
        &emulator,
        "a schema created and then put at the front of the path",
        "CREATE SCHEMA reporting; SET search_path TO reporting; select current_schema",
    )
    .await;
    assert_eq!(
        cell,
        json!({"stringValue": "reporting"}),
        "the path is read for each statement, got {cell}"
    );
}

// ---------------------------------------------------------------------------
// RULE 6: a cast to a type the warehouse does not define
// ---------------------------------------------------------------------------

/// A cast to a type the warehouse's type system does not define fails the
/// statement, and the result read of such a statement is then refused; a cast to
/// a type it does define is carried out.
///
/// The rows differ in the type named and in the form the cast is written in
/// (`::` and `CAST(… AS …)`), and the types cover both sides of the published
/// set — including the types this emulator implements on top of the engine.
#[tokio::test]
async fn a_cast_to_a_type_the_warehouse_does_not_define_fails() {
    let emulator = Emulator::new();

    // Types PostgreSQL has and Amazon Redshift does not, cast in both forms.
    let undefined = [
        ("the uuid type", "SELECT 1::uuid", "uuid"),
        ("the uuid type, spelled as a cast", "SELECT CAST(1 AS UUID)", "uuid"),
        ("the json type", "SELECT '{}'::json", "json"),
        ("the jsonb type", "SELECT '{}'::jsonb", "jsonb"),
        ("the bytea type", "SELECT 'x'::bytea", "bytea"),
        (
            "an undefined type inside a larger statement",
            "SELECT id FROM (SELECT 1 AS id) AS t WHERE t.id = 1::uuid",
            "uuid",
        ),
    ];
    for (case, sql, type_name) in undefined {
        let record = described(&emulator, sql).await;
        assert_eq!(
            record["Status"], "FAILED",
            "case {case}: {sql} names no type of the warehouse, got {record}"
        );
        assert_eq!(
            record["Error"].as_str(),
            Some(format!("ERROR: type \"{type_name}\" does not exist").as_str()),
            "case {case}: expected the warehouse's sentence, got {record}"
        );
        assert_eq!(
            record["HasResultSet"],
            json!(false),
            "case {case}: a statement that failed has no result set, got {record}"
        );

        // And the result read of it is refused: there is no result to serve.
        let (status, refused) = emulator
            .call("GetStatementResult", &json!({"Id": id_of(&record)}))
            .await;
        assert!(
            (400..500).contains(&status),
            "case {case}: a failed statement has no rows to serve, got {status} {refused}"
        );
        assert_eq!(
            refused["Message"].as_str(),
            Some("Query does not have result. Please check query status with DescribeStatement."),
            "case {case}: expected the missing-result refusal, got {refused}"
        );
    }

    // The types the warehouse DOES define are cast as before.
    let defined = [
        ("an integer", "SELECT '7'::INTEGER", json!({"longValue": 7})),
        (
            "a character type",
            "SELECT 42::VARCHAR",
            json!({"stringValue": "42"}),
        ),
        (
            "a character type under its published alias",
            "SELECT 42::CHARACTER VARYING(8)",
            json!({"stringValue": "42"}),
        ),
        (
            "an approximate numeric",
            "SELECT '2.5'::DOUBLE PRECISION * 2",
            json!({"doubleValue": 5.0}),
        ),
        (
            "a type this emulator implements on top of the engine",
            "SELECT '256.78'::money",
            json!({"doubleValue": 256.78}),
        ),
    ];
    for (case, sql, expected) in defined {
        let (cell, _name) = one_cell(&emulator, case, sql).await;
        assert_eq!(
            cell, expected,
            "case {case}: expected {expected}, got {cell}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 7: a batch reports which statement it has reached
// ---------------------------------------------------------------------------

/// The `Status` of each statement of a batch, in submission order.
fn sub_statuses(described: &Value) -> Vec<String> {
    list(described, "SubStatements")
        .iter()
        .map(|sub| sub["Status"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// While a batch is running, its statements report individually how far it has
/// got: the ones it has finished report FINISHED and the one the engine is
/// running reports STARTED — so a caller can see which statement the batch has
/// reached, and stop it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_batchs_statements_report_which_one_it_has_reached() {
    let emulator = Emulator::new();
    emulator.run("CREATE TABLE ledger (n INTEGER)").await;

    // A batch of one quick statement and one that runs until a bound stops it,
    // submitted with no wait at all: the request answers as soon as the batch is
    // accepted, and the batch runs on.
    let submitted = emulator
        .ok(
            "BatchExecuteStatement",
            &{
                let mut request = cluster();
                request["ExecutionMode"] = json!("TRANSACTION");
                request["Sqls"] = json!(["INSERT INTO ledger (n) VALUES (1)", UNBOUNDED_SQL]);
                request
            },
        )
        .await;
    let id = id_of(&submitted);

    // Polled for, because what it waits for is the engine reaching the second
    // statement rather than any amount of time passing.
    let started = Instant::now();
    let reached = loop {
        let described = emulator.ok("DescribeStatement", &json!({"Id": &id})).await;
        let statuses = sub_statuses(&described);
        if statuses == vec!["FINISHED".to_string(), "STARTED".to_string()] {
            break described;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "a running batch must report the statement it has reached, saw {statuses:?}: \
             {described}"
        );
        assert_ne!(
            described["Status"], "ABORTED",
            "the batch must still be running while this is polled for: {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        reached["Status"], "STARTED",
        "the batch itself is running while its second statement is: {reached}"
    );
    let subs = list(&reached, "SubStatements");
    assert!(
        subs[0]["Error"].is_null(),
        "the statement that finished reports no error: {reached}"
    );

    // Stopped where it had got to: the batch ends ABORTED, the statement it had
    // finished keeps the outcome the engine gave it, and the work of its
    // transaction was rolled back.
    let cancelled = emulator
        .ok("CancelStatement", &json!({"Id": &id}))
        .await;
    assert_eq!(
        cancelled["Status"],
        json!(true),
        "cancelling a running batch stops it: {cancelled}"
    );
    let stopped = wait_for_terminal(&emulator, "a cancelled batch", &id).await;
    assert_eq!(
        stopped["Status"], "ABORTED",
        "a cancelled batch lands ABORTED: {stopped}"
    );
    assert_eq!(
        sub_statuses(&stopped),
        vec!["FINISHED".to_string(), "ABORTED".to_string()],
        "the statement the batch had finished keeps its outcome: {stopped}"
    );

    let (cell, _name) = one_cell(
        &emulator,
        "the rolled-back insert",
        "SELECT COUNT(*) FROM ledger",
    )
    .await;
    assert_eq!(
        cell,
        json!({"longValue": 0}),
        "the transaction the batch ran in was rolled back, got {cell}"
    );
}

/// Every statement of a batch that runs to the end reports its own outcome, and
/// the ones it finished along the way report it while the batch is still
/// running: the statuses a caller reads are per statement and never the batch's
/// own.
#[tokio::test]
async fn every_statement_of_a_batch_reports_its_own_outcome() {
    let emulator = Emulator::new();
    let submitted = emulator
        .batch_and_wait(&{
            let mut request = cluster();
            request["Sqls"] = json!([
                "CREATE TABLE counted (n INTEGER)",
                "INSERT INTO counted (n) VALUES (1)",
                "SELECT n FROM counted",
            ]);
            request
        })
        .await;
    let id = id_of(&submitted);
    let described = wait_for_terminal(&emulator, "a batch that finishes", &id).await;
    assert_eq!(
        sub_statuses(&described),
        vec![
            "FINISHED".to_string(),
            "FINISHED".to_string(),
            "FINISHED".to_string()
        ],
        "every statement of a batch that finished reports FINISHED: {described}"
    );
    let subs = list(&described, "SubStatements");
    assert_eq!(
        subs[2]["HasResultSet"],
        json!(true),
        "the statement that produced rows reports a result set: {described}"
    );

    // And the rows that statement produced are the ones its own result serves,
    // whichever of them reported it.
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": format!("{id}:3")}))
        .await;
    assert_eq!(
        fetched["Records"],
        json!([[{"longValue": 1}]]),
        "the statement's own rows are served for it, got {fetched}"
    );
}

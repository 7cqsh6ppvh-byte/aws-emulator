// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DIALECT each published engine endpoint EXECUTES: the statement
//! forms, functions, operators, type limits and session rules of the engine the instance's
//! `Engine` names.
//!
//! The rules under test, each over a SET of inputs rather than one recorded statement:
//!
//! * a MySQL endpoint evaluates the MySQL function and operator set (`IF`, `DATE_FORMAT`, the
//!   integer-division operator) and reads MySQL's own statement forms (an `ENUM` column, the
//!   `IGNORE` conflict clause, the `DUAL` pseudo-table);
//! * a refused row names the key the client's own engine names: MySQL quotes the duplicate
//!   value and the index, whether or not the statement named its columns;
//! * a PostgreSQL endpoint generates keys from the objects a PostgreSQL schema generates them
//!   with — a sequence, a `SERIAL` column and a generated-UUID default;
//! * a PostgreSQL column holds a value to its declared type, and a write of one it does not
//!   admit is refused under PostgreSQL's own SQLSTATE;
//! * `date + integer` resolves to the date shifted by that many days;
//! * a statement that fails inside a PostgreSQL transaction aborts it until it ends;
//! * a database user a session CREATED logs in with its own password and is held to exactly
//!   the privileges it was granted, on both engines.

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, postgres_login, MySqlSession, PostgresSession, Refusal,
    Rows, Transport,
};
use crate::db_instances::emulator;
use smithy_server_runtime::MultiServiceRouter;

/// The master user every instance here is created with, and its test password.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// A MySQL instance with a master session open on its endpoint, and the address that endpoint
/// publishes.
async fn mysql_instance(identifier: &str) -> (MultiServiceRouter, MySqlSession, String, u16) {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        identifier,
        "mysql",
        &params!["EngineVersion" => "8.0.39"],
    )
    .await;
    let session = mysql_login(
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session, address, port)
}

/// A PostgreSQL instance with a master session open on its endpoint.
async fn postgres_instance(
    identifier: &str,
) -> (MultiServiceRouter, PostgresSession, String, u16) {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        identifier,
        "postgres",
        &params!["EngineVersion" => "16.4"],
    )
    .await;
    let session = postgres_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session, address, port)
}

/// The rows a MySQL statement answered with, which it must not be refused for.
async fn mysql_rows(case: &str, session: &mut MySqlSession, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must run, got {refusal:?}"))
}

/// The refusal a MySQL statement earned, which it must not run.
async fn mysql_refusal(case: &str, session: &mut MySqlSession, sql: &str) -> Refusal {
    match session.query(sql).await {
        Err(refusal) => refusal,
        Ok(rows) => panic!("case {case:?}: {sql:?} must be refused, got {rows:?}"),
    }
}

/// The rows a PostgreSQL statement answered with, which it must not be refused for.
async fn pg_rows(case: &str, session: &mut PostgresSession, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must run, got {refusal:?}"))
}

/// The refusal a PostgreSQL statement earned, which it must not run.
async fn pg_refusal(case: &str, session: &mut PostgresSession, sql: &str) -> Refusal {
    match session.query(sql).await {
        Err(refusal) => refusal,
        Ok(rows) => panic!("case {case:?}: {sql:?} must be refused, got {rows:?}"),
    }
}

/// The one row an answer carries, as text.
fn only_row(rows: &Rows) -> Vec<Option<String>> {
    rows.rows.first().cloned().unwrap_or_default()
}

#[tokio::test]
async fn a_mysql_endpoint_evaluates_the_functions_and_operators_of_its_own_dialect() {
    let (_router, mut session, ..) = mysql_instance("emu-forms-my-fn").await;

    // The rows span what the rule generalises over: which function or operator it is, the
    // operand types each takes, and the specifiers a formatted date names.
    //
    // Source: the MySQL Reference Manual's "Flow Control Functions" (`IF`), "Date and Time
    // Functions" (`DATE_FORMAT` and its specifier table) and "Arithmetic Operators" (`DIV`,
    // "integer division … discards the fractional part").
    let rows: &[(&str, &str, Vec<&str>)] = &[
        (
            "the three forms the recorded client sends together",
            "SELECT IF(2 > 1, 'yes', 'no'), DATE_FORMAT('2024-05-06', '%Y/%m'), 7 DIV 2",
            vec!["yes", "2024/05", "3"],
        ),
        (
            "the control-flow function taking its third operand",
            "SELECT IF(1 > 2, 'yes', 'no')",
            vec!["no"],
        ),
        (
            "a formatted date and time, under other specifiers",
            "SELECT DATE_FORMAT('2024-05-06 14:03:09', '%d/%m/%Y %H:%i:%S'), \
             DATE_FORMAT('2024-05-06', '%M %W')",
            vec!["06/05/2024 14:03:09", "May Monday"],
        ),
        (
            "integer division over other operands",
            "SELECT 9 DIV 4, -9 DIV 4, 7 DIV 7, (3 + 4) DIV 2",
            vec!["2", "-2", "1", "3"],
        ),
        (
            "the same operators inside a bigger expression",
            "SELECT IF(10 DIV 3 = 3, 'three', 'other')",
            vec!["three"],
        ),
    ];
    for (case, sql, expected) in rows {
        let answered = mysql_rows(case, &mut session, sql).await;
        let actual: Vec<Option<String>> = only_row(&answered);
        let expected: Vec<Option<String>> = expected
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // The AGGREGATE whose separator and ordering MySQL writes as clauses of the call, over
    // rows of a table: the values concatenated in the order asked for, separated by the string
    // asked for.
    mysql_rows(
        "a table of values to concatenate",
        &mut session,
        "CREATE TABLE tags (id INT PRIMARY KEY, t VARCHAR(8))",
    )
    .await;
    mysql_rows(
        "the rows",
        &mut session,
        "INSERT INTO tags VALUES (1, 'red'), (2, 'green'), (3, 'blue')",
    )
    .await;
    for (case, sql, expected) in [
        (
            "the separator and the ordering",
            "SELECT GROUP_CONCAT(t ORDER BY id DESC SEPARATOR '|') FROM tags",
            "blue|green|red",
        ),
        (
            "the separator alone",
            "SELECT GROUP_CONCAT(t SEPARATOR '-') FROM tags",
            "red-green-blue",
        ),
        (
            "the ordering alone, under the default separator",
            "SELECT GROUP_CONCAT(t ORDER BY id) FROM tags",
            "red,green,blue",
        ),
        (
            "neither clause",
            "SELECT GROUP_CONCAT(t) FROM tags",
            "red,green,blue",
        ),
    ] {
        let answered = mysql_rows(case, &mut session, sql).await;
        assert_eq!(
            answered.only(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }

    // And the other family's functions are no functions of this one, which is what a client
    // probing the engine it is talking to reads.
    let refusal = mysql_refusal(
        "a PostgreSQL-only function",
        &mut session,
        "SELECT pg_backend_pid()",
    )
    .await;
    assert!(
        refusal.message.contains("pg_backend_pid"),
        "a function only the other family defines is refused as undefined, got {refusal:?}"
    );
}

#[tokio::test]
async fn a_mysql_endpoint_reads_the_statement_forms_of_its_own_dialect() {
    let (_router, mut session, ..) = mysql_instance("emu-forms-my-ddl").await;

    // An ENUM column is accepted and holds only its declared members.
    mysql_rows(
        "an enumerated column",
        &mut session,
        "CREATE TABLE status_rows (id INT PRIMARY KEY, s ENUM('new','done') NOT NULL)",
    )
    .await;
    for (case, member) in [("the first member", "new"), ("the second", "done")] {
        let sql = format!("INSERT INTO status_rows VALUES ({}, '{member}')", member.len());
        mysql_rows(case, &mut session, &sql).await;
    }
    let read = mysql_rows(
        "the members stored",
        &mut session,
        "SELECT s FROM status_rows ORDER BY s",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("done".to_string())],
            vec![Some("new".to_string())]
        ],
        "an enumerated column stores its declared members, got {read:?}"
    );
    // ... and rejects every other value, in the words a MySQL server in strict mode refuses
    // one with.
    for (case, value) in [
        ("a value outside the list", "bogus"),
        ("the empty string", ""),
        ("a member with trailing text", "newer"),
    ] {
        let sql = format!("INSERT INTO status_rows VALUES (9, '{value}')");
        let refusal = mysql_refusal(case, &mut session, &sql).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            ("1265", "Data truncated for column 's' at row 1"),
            "case {case:?}: expected the truncated-data refusal, got {refusal:?}"
        );
    }

    // The IGNORE conflict clause skips the rows a unique key already holds instead of
    // refusing the statement.
    mysql_rows(
        "a table with a key",
        &mut session,
        "CREATE TABLE kv (id INT PRIMARY KEY, label VARCHAR(16))",
    )
    .await;
    mysql_rows(
        "the row already there",
        &mut session,
        "INSERT INTO kv VALUES (1, 'first')",
    )
    .await;
    mysql_rows(
        "the conflict clause",
        &mut session,
        "INSERT IGNORE INTO kv VALUES (1, 'second'), (2, 'other')",
    )
    .await;
    let read = mysql_rows(
        "the rows after it",
        &mut session,
        "SELECT id, label FROM kv ORDER BY id",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("1".to_string()), Some("first".to_string())],
            vec![Some("2".to_string()), Some("other".to_string())],
        ],
        "the duplicate row is skipped and the rest written, got {read:?}"
    );

    // The DUAL pseudo-table names no relation at all.
    for (case, sql, expected) in [
        ("a constant select", "SELECT 1 + 1 AS two FROM DUAL", "2"),
        (
            "the same with a clause after it",
            "SELECT 3 * 3 AS nine FROM dual WHERE 1 = 1",
            "9",
        ),
        (
            "a function over it",
            "SELECT DATE_FORMAT('2024-05-06', '%Y') AS year FROM DUAL",
            "2024",
        ),
    ] {
        let answered = mysql_rows(case, &mut session, sql).await;
        assert_eq!(
            answered.only(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_duplicate_key_is_refused_with_the_entry_and_the_index_mysql_names() {
    let (_router, mut session, ..) = mysql_instance("emu-forms-my-dup").await;
    mysql_rows(
        "a table with a primary key",
        &mut session,
        "CREATE TABLE parts (id INT PRIMARY KEY, label VARCHAR(16))",
    )
    .await;
    mysql_rows(
        "the rows already there",
        &mut session,
        "INSERT INTO parts (id, label) VALUES (1, 'one'), (2, 'two')",
    )
    .await;

    // The rows span what the rule generalises over: whether the statement NAMED its columns,
    // how many rows it writes, which row repeats the key, and the statement kind.
    let rows: &[(&str, &str, &str)] = &[
        (
            "a multi-row insert naming no columns",
            "INSERT INTO parts VALUES (3, 'three'), (2, 'again')",
            "Duplicate entry '2' for key 'parts.PRIMARY'",
        ),
        (
            "a multi-row insert naming its columns",
            "INSERT INTO parts (id, label) VALUES (4, 'four'), (1, 'again')",
            "Duplicate entry '1' for key 'parts.PRIMARY'",
        ),
        (
            "a single-row insert naming no columns",
            "INSERT INTO parts VALUES (2, 'again')",
            "Duplicate entry '2' for key 'parts.PRIMARY'",
        ),
        (
            "an insert whose columns are written in another order",
            "INSERT INTO parts (label, id) VALUES ('again', 2)",
            "Duplicate entry '2' for key 'parts.PRIMARY'",
        ),
        (
            "an update onto a key another row holds",
            "UPDATE parts SET id = 2 WHERE id = 1",
            "Duplicate entry '2' for key 'parts.PRIMARY'",
        ),
    ];
    for (case, sql, expected) in rows {
        let refusal = mysql_refusal(case, &mut session, sql).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            ("1062", *expected),
            "case {case:?}: expected the duplicate-entry refusal, got {refusal:?}"
        );
    }
    // Nothing of a refused statement is written: the whole statement is refused.
    let read = mysql_rows(
        "the rows after the refusals",
        &mut session,
        "SELECT id FROM parts ORDER BY id",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("1".to_string())],
            vec![Some("2".to_string())]
        ],
        "a refused insert writes none of its rows, got {read:?}"
    );
}

#[tokio::test]
async fn a_postgres_endpoint_generates_keys_the_way_a_postgres_schema_asks_for_them() {
    let (_router, mut session, ..) = postgres_instance("emu-forms-pg-keys").await;

    // A SEQUENCE hands out its start value and then advances by its increment, and `currval`
    // answers the value it handed out.
    pg_rows(
        "a sequence",
        &mut session,
        "CREATE SEQUENCE app_seq START 100 INCREMENT 10",
    )
    .await;
    for (case, expected) in [("the first value", "100"), ("the second", "110")] {
        let answered = pg_rows(case, &mut session, "SELECT nextval('app_seq')").await;
        assert_eq!(
            answered.only(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }
    let answered = pg_rows("the current value", &mut session, "SELECT currval('app_seq')").await;
    assert_eq!(
        answered.only(),
        Some("110"),
        "currval answers the value nextval handed out, got {answered:?}"
    );
    // A sequence of another shape, which is what the parameters generalise over.
    pg_rows(
        "a descending sequence",
        &mut session,
        "CREATE SEQUENCE down_seq START -1 INCREMENT -1",
    )
    .await;
    let answered = pg_rows("its first value", &mut session, "SELECT nextval('down_seq')").await;
    assert_eq!(
        answered.only(),
        Some("-1"),
        "a descending sequence starts at its own start value, got {answered:?}"
    );
    // ... and a sequence the database has not got is an undefined relation.
    let refusal = pg_refusal(
        "a sequence that does not exist",
        &mut session,
        "SELECT nextval('no_such_seq')",
    )
    .await;
    assert_eq!(
        (refusal.code.as_str(), refusal.message.as_str()),
        ("42P01", "relation \"no_such_seq\" does not exist"),
        "expected the undefined-relation refusal, got {refusal:?}"
    );

    // A SERIAL column assigns increasing ids, which the insert returns.
    pg_rows(
        "a serial table",
        &mut session,
        "CREATE TABLE tickets (id SERIAL PRIMARY KEY, label text)",
    )
    .await;
    for (case, label, expected) in [
        ("the first id", "first", "1"),
        ("the second", "second", "2"),
        ("the third", "third", "3"),
    ] {
        let sql = format!("INSERT INTO tickets (label) VALUES ('{label}') RETURNING id");
        let answered = pg_rows(case, &mut session, &sql).await;
        assert_eq!(
            answered.only(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }
    let read = pg_rows(
        "the ids stored",
        &mut session,
        "SELECT id FROM tickets ORDER BY id",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("1".to_string())],
            vec![Some("2".to_string())],
            vec![Some("3".to_string())],
        ],
        "a serial column assigns 1, 2, 3 …, got {read:?}"
    );

    // A generated-UUID default assigns a value to every row that omits the column, and two
    // rows get two different values.
    pg_rows(
        "a table defaulting to a generated uuid",
        &mut session,
        "CREATE TABLE docs (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), t text)",
    )
    .await;
    for label in ["one", "two"] {
        let sql = format!("INSERT INTO docs (t) VALUES ('{label}')");
        pg_rows("a row with no id", &mut session, &sql).await;
    }
    let read = pg_rows("the ids generated", &mut session, "SELECT id FROM docs").await;
    let ids: Vec<String> = read
        .rows
        .iter()
        .filter_map(|row| row.first().cloned().flatten())
        .collect();
    assert_eq!(ids.len(), 2, "both rows carry an id, got {read:?}");
    for id in &ids {
        // The 8-4-4-4-12 form of a UUID, which is what the function's value is.
        let groups: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(
            groups,
            vec![8, 4, 4, 4, 12],
            "the generated id must be a UUID, got {id:?}"
        );
    }
    assert_ne!(
        ids.first(),
        ids.get(1),
        "two rows get two different generated ids, got {ids:?}"
    );
}

#[tokio::test]
async fn a_postgres_column_holds_a_value_to_its_declared_type_and_its_date_arithmetic() {
    let (_router, mut session, ..) = postgres_instance("emu-forms-pg-types").await;
    pg_rows(
        "a table with declared limits",
        &mut session,
        "CREATE TABLE limits (s varchar(3), n smallint, c char(2))",
    )
    .await;

    // The rows span what the rule generalises over: which type's bound it is, which side of
    // the bound the value is on, and the PUBLISHED bounds of the type with one step past them.
    //
    // Source: PostgreSQL's "Character Types" (`character varying(n)` holds "at most n
    // characters") and "Numeric Types" (`smallint` is "-32768 to +32767").
    let refused: &[(&str, &str, &str, &str)] = &[
        (
            "a string longer than the column",
            "INSERT INTO limits VALUES ('abcd', 1, 'ab')",
            "22001",
            "value too long for type character varying(3)",
        ),
        (
            "a string longer than a blank-padded column",
            "INSERT INTO limits VALUES ('abc', 1, 'abc')",
            "22001",
            "value too long for type character(2)",
        ),
        (
            "a number past the top of the range",
            "INSERT INTO limits VALUES ('abc', 32768, 'ab')",
            "22003",
            "smallint out of range",
        ),
        (
            "a number past the bottom of the range",
            "INSERT INTO limits VALUES ('abc', -32769, 'ab')",
            "22003",
            "smallint out of range",
        ),
        (
            "an update onto a value the column does not admit",
            "UPDATE limits SET s = 'abcd'",
            "22001",
            "value too long for type character varying(3)",
        ),
    ];
    for (case, sql, code, message) in refused {
        let refusal = pg_refusal(case, &mut session, sql).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            (*code, *message),
            "case {case:?}: expected the type's own refusal, got {refusal:?}"
        );
    }
    // ... and the values the types DO admit are stored, including each published bound.
    for (case, sql) in [
        ("the longest string the column holds", "INSERT INTO limits VALUES ('abc', 1, 'ab')"),
        ("the top of the range", "INSERT INTO limits VALUES ('a', 32767, 'a')"),
        ("the bottom of the range", "INSERT INTO limits VALUES ('a', -32768, 'a')"),
    ] {
        pg_rows(case, &mut session, sql).await;
    }
    let read = pg_rows(
        "the rows stored",
        &mut session,
        "SELECT count(*) FROM limits",
    )
    .await;
    assert_eq!(
        read.only(),
        Some("3"),
        "only the rows the columns admit are stored, got {read:?}"
    );

    // `date + integer` is the date shifted by that many days, and `date - integer` the other
    // way: the rows span the shift's size and direction, and the month and year it crosses.
    let dates: &[(&str, &str, Vec<&str>)] = &[
        (
            "the shifts the recorded client reads",
            "SELECT ('2024-01-01'::date + 31)::text, ('2024-01-01'::date + 60)::text",
            vec!["2024-02-01", "2024-03-01"],
        ),
        (
            "a shift inside the month, and one across the year",
            "SELECT ('2024-01-01'::date + 5)::text, ('2024-12-31'::date + 1)::text",
            vec!["2024-01-06", "2025-01-01"],
        ),
        (
            "a shift across the leap day, and one backwards",
            "SELECT ('2024-02-28'::date + 2)::text, ('2024-03-01'::date - 60)::text",
            vec!["2024-03-01", "2024-01-01"],
        ),
        (
            "a typed literal, and the number written first",
            "SELECT (DATE '2024-01-01' + 1)::text, (1 + '2024-01-01'::date)::text",
            vec!["2024-01-02", "2024-01-02"],
        ),
        (
            "the days between two dates, which is what their difference is",
            "SELECT ('2024-02-01'::date - '2024-01-03'::date)::text, \
             ('2024-01-03'::date - '2024-02-01'::date)::text",
            vec!["29", "-29"],
        ),
    ];
    for (case, sql, expected) in dates {
        let answered = pg_rows(case, &mut session, sql).await;
        let actual = only_row(&answered);
        let expected: Vec<Option<String>> = expected
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_statement_aborts_a_postgres_transaction_until_it_ends() {
    let (_router, mut session, ..) = postgres_instance("emu-forms-pg-abort").await;
    pg_rows(
        "a table with a key",
        &mut session,
        "CREATE TABLE keys (id int PRIMARY KEY)",
    )
    .await;
    pg_rows("the row already there", &mut session, "INSERT INTO keys VALUES (10)").await;

    // The rows span what the rule generalises over: which statement fails inside the
    // transaction, and which statement is then refused for the transaction's state.
    let provocations: &[(&str, &str)] = &[
        ("a duplicate key", "INSERT INTO keys VALUES (10)"),
        ("a relation the database has not got", "SELECT * FROM no_such_table"),
        ("a statement that does not parse", "SELECT FROM WHERE"),
    ];
    for (case, provocation) in provocations {
        pg_rows(case, &mut session, "BEGIN").await;
        let failure = pg_refusal(case, &mut session, provocation).await;
        assert!(
            failure.code != "25P02",
            "case {case:?}: the first failure is its own condition, got {failure:?}"
        );
        // Every later command of the block is refused, whatever it is.
        for (later_case, later) in [
            ("a write", "INSERT INTO keys VALUES (20)"),
            ("a read", "SELECT count(*) FROM keys"),
            ("a create", "CREATE TABLE later (id int)"),
            ("a savepoint", "SAVEPOINT s"),
        ] {
            let refusal = pg_refusal(later_case, &mut session, later).await;
            assert_eq!(
                (refusal.code.as_str(), refusal.message.as_str()),
                (
                    "25P02",
                    "current transaction is aborted, commands ignored until end of transaction \
                     block"
                ),
                "case {case:?}/{later_case:?}: expected the aborted-transaction refusal, got \
                 {refusal:?}"
            );
        }
        // The ROLLBACK ends the block, and the session serves statements again.
        pg_rows(case, &mut session, "ROLLBACK").await;
        let read = pg_rows(case, &mut session, "SELECT count(*) FROM keys").await;
        assert_eq!(
            read.only(),
            Some("1"),
            "case {case:?}: after the rollback the session reads again, and the aborted \
             transaction wrote nothing, got {read:?}"
        );
    }

    // A COMMIT of an aborted transaction commits nothing: PostgreSQL rolls it back, and the
    // rows the block wrote are gone.
    pg_rows("a commit of an aborted block", &mut session, "BEGIN").await;
    pg_rows(
        "a row the block writes",
        &mut session,
        "INSERT INTO keys VALUES (30)",
    )
    .await;
    pg_refusal(
        "the statement that aborts it",
        &mut session,
        "INSERT INTO keys VALUES (10)",
    )
    .await;
    pg_rows("the commit", &mut session, "COMMIT").await;
    let read = pg_rows("the rows after it", &mut session, "SELECT count(*) FROM keys").await;
    assert_eq!(
        read.only(),
        Some("1"),
        "a commit of an aborted transaction commits none of its rows, got {read:?}"
    );

    // And a ROLLBACK TO SAVEPOINT leaves the transaction usable, which is the other way out
    // of the aborted state.
    pg_rows("a savepoint block", &mut session, "BEGIN").await;
    pg_rows("the savepoint", &mut session, "SAVEPOINT probe").await;
    pg_refusal(
        "the statement that aborts it",
        &mut session,
        "INSERT INTO keys VALUES (10)",
    )
    .await;
    pg_rows(
        "the rollback to the savepoint",
        &mut session,
        "ROLLBACK TO SAVEPOINT probe",
    )
    .await;
    pg_rows(
        "a statement after it",
        &mut session,
        "INSERT INTO keys VALUES (40)",
    )
    .await;
    pg_rows("the commit", &mut session, "COMMIT").await;
    let read = pg_rows(
        "the rows after the savepoint block",
        &mut session,
        "SELECT id FROM keys ORDER BY id",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("10".to_string())],
            vec![Some("40".to_string())]
        ],
        "the statements after the rollback to the savepoint are committed, got {read:?}"
    );
}

#[tokio::test]
async fn a_mysql_user_a_session_created_logs_in_and_is_held_to_its_grants() {
    let (_router, mut master, address, port) = mysql_instance("emu-forms-my-user").await;
    const APP_USER: &str = "s2r_app";
    const APP_PASSWORD: &str = "app-Secret-77";

    for (case, sql) in [
        ("the table the user may read", "CREATE TABLE open_rows (id INT PRIMARY KEY)"),
        ("a row of it", "INSERT INTO open_rows VALUES (1)"),
        ("the table it may not", "CREATE TABLE closed_rows (id INT PRIMARY KEY)"),
        ("a row of that", "INSERT INTO closed_rows VALUES (1)"),
    ] {
        mysql_rows(case, &mut master, sql).await;
    }
    mysql_rows(
        "the user",
        &mut master,
        &format!("CREATE USER '{APP_USER}'@'%' IDENTIFIED BY '{APP_PASSWORD}'"),
    )
    .await;
    mysql_rows(
        "the grant",
        &mut master,
        &format!("GRANT SELECT ON {DATABASE}.open_rows TO '{APP_USER}'@'%'"),
    )
    .await;

    // The user logs in with its OWN password, and with nothing else.
    let refusal = match mysql_login(
        &address,
        port,
        Transport::Plaintext,
        APP_USER,
        "not-the-password",
        Some(DATABASE),
    )
    .await
    {
        Err(refusal) => refusal,
        Ok(_) => panic!("a wrong password must admit nothing"),
    };
    assert_eq!(
        refusal.code, "1045",
        "a wrong password is refused as access denied, got {refusal:?}"
    );
    let mut app = mysql_login(
        &address,
        port,
        Transport::Plaintext,
        APP_USER,
        APP_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the user the master created must be admitted with its own password");

    // What it was granted, it may do.
    let read = mysql_rows(
        "the granted read",
        &mut app,
        "SELECT id FROM open_rows",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![vec![Some("1".to_string())]],
        "the granted table is readable, got {read:?}"
    );

    // Everything else is refused, naming the command, the account and the table.
    let refused: &[(&str, &str, &str)] = &[
        ("a read of another table", "SELECT id FROM closed_rows", "SELECT"),
        ("a write of the granted table", "INSERT INTO open_rows VALUES (2)", "INSERT"),
        ("a change of it", "UPDATE open_rows SET id = 3", "UPDATE"),
        ("a removal from it", "DELETE FROM open_rows WHERE id = 1", "DELETE"),
    ];
    for (case, sql, verb) in refused {
        let refusal = mysql_refusal(case, &mut app, sql).await;
        let table = match sql.contains("closed_rows") {
            true => "closed_rows",
            false => "open_rows",
        };
        assert_eq!(
            refusal.code, "1142",
            "case {case:?}: expected the table-access refusal, got {refusal:?}"
        );
        // The fixed text of MySQL's own sentence, with the host the session's own server
        // names: the account and the table come from the session and the statement.
        assert!(
            refusal
                .message
                .starts_with(&format!("{verb} command denied to user '{APP_USER}'@'"))
                && refusal
                    .message
                    .ends_with(&format!("' for table '{table}'")),
            "case {case:?}: expected MySQL's own denial sentence, got {refusal:?}"
        );
    }

    // A further grant is honoured from then on, which is what makes the privileges state and
    // not a fixed answer.
    mysql_rows(
        "the second grant",
        &mut master,
        &format!("GRANT INSERT ON {DATABASE}.open_rows TO '{APP_USER}'@'%'"),
    )
    .await;
    mysql_rows(
        "the write it now holds",
        &mut app,
        "INSERT INTO open_rows VALUES (2)",
    )
    .await;
    let read = mysql_rows("the rows it wrote", &mut app, "SELECT count(*) FROM open_rows").await;
    assert_eq!(
        read.only(),
        Some("2"),
        "the user writes once it holds the privilege, got {read:?}"
    );
}

#[tokio::test]
async fn a_postgres_role_a_session_created_connects_and_is_held_to_its_grants() {
    let (_router, mut master, address, port) = postgres_instance("emu-forms-pg-role").await;
    const APP_ROLE: &str = "s2r_clerk";
    const APP_PASSWORD: &str = "clerk-Secret-77";

    for (case, sql) in [
        ("the table the role may read", "CREATE TABLE open_rows (id int PRIMARY KEY)"),
        ("a row of it", "INSERT INTO open_rows VALUES (1)"),
        ("the table it may not", "CREATE TABLE ledger (id int PRIMARY KEY)"),
        ("a row of that", "INSERT INTO ledger VALUES (1)"),
    ] {
        pg_rows(case, &mut master, sql).await;
    }
    pg_rows(
        "the role",
        &mut master,
        &format!("CREATE ROLE {APP_ROLE} LOGIN PASSWORD '{APP_PASSWORD}'"),
    )
    .await;
    pg_rows(
        "the grant",
        &mut master,
        &format!("GRANT SELECT ON TABLE open_rows TO {APP_ROLE}"),
    )
    .await;

    // The role connects with its OWN password, and with nothing else.
    let refusal = match postgres_login(
        &address,
        port,
        Transport::Tls,
        APP_ROLE,
        "not-the-password",
        Some(DATABASE),
    )
    .await
    {
        Err(refusal) => refusal,
        Ok(_) => panic!("a wrong password must admit nothing"),
    };
    assert_eq!(
        refusal.code, "28P01",
        "a wrong password is refused as a failed authentication, got {refusal:?}"
    );
    let mut clerk = postgres_login(
        &address,
        port,
        Transport::Tls,
        APP_ROLE,
        APP_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the role the master created must be admitted with its own password");

    let read = pg_rows("the granted read", &mut clerk, "SELECT id FROM open_rows").await;
    assert_eq!(
        read.rows,
        vec![vec![Some("1".to_string())]],
        "the granted table is readable, got {read:?}"
    );

    // Everything it was not granted is refused, in PostgreSQL's own words.
    let refused: &[(&str, &str, &str)] = &[
        ("a read of another table", "SELECT id FROM ledger", "ledger"),
        ("a write of the granted table", "INSERT INTO open_rows VALUES (2)", "open_rows"),
        ("a change of it", "UPDATE open_rows SET id = 3", "open_rows"),
        ("a removal from it", "DELETE FROM open_rows WHERE id = 1", "open_rows"),
    ];
    for (case, sql, table) in refused {
        let refusal = pg_refusal(case, &mut clerk, sql).await;
        assert_eq!(
            (refusal.code.as_str(), refusal.message.as_str()),
            ("42501", format!("permission denied for table {table}").as_str()),
            "case {case:?}: expected PostgreSQL's own denial, got {refusal:?}"
        );
    }

    // A further grant is honoured from then on.
    pg_rows(
        "the second grant",
        &mut master,
        &format!("GRANT INSERT ON TABLE open_rows TO {APP_ROLE}"),
    )
    .await;
    pg_rows(
        "the write it now holds",
        &mut clerk,
        "INSERT INTO open_rows VALUES (2)",
    )
    .await;
    let read = pg_rows("the rows it wrote", &mut clerk, "SELECT count(*) FROM open_rows").await;
    assert_eq!(
        read.only(),
        Some("2"),
        "the role writes once it holds the privilege, got {read:?}"
    );

    // And a table the ROLE ITSELF created is its own: an owner holds every privilege on its
    // own relation, which is why PostgreSQL records no access control list for one.
    pg_rows(
        "a table the role creates",
        &mut clerk,
        "CREATE TABLE clerk_notes (id int PRIMARY KEY, note text)",
    )
    .await;
    for (case, sql) in [
        ("a write of its own table", "INSERT INTO clerk_notes VALUES (1, 'mine')"),
        ("a change of it", "UPDATE clerk_notes SET note = 'still mine' WHERE id = 1"),
    ] {
        pg_rows(case, &mut clerk, sql).await;
    }
    let read = pg_rows(
        "the row it wrote into its own table",
        &mut clerk,
        "SELECT note FROM clerk_notes",
    )
    .await;
    assert_eq!(
        read.only(),
        Some("still mine"),
        "a role reads and writes the table it created itself, got {read:?}"
    );
}

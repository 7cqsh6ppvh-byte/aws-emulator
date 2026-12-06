// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the UPSERT a MySQL client sends to a served MySQL-family endpoint:
//! `INSERT … ON DUPLICATE KEY UPDATE`.
//!
//! The rule under test: a statement in the client's own dialect is served by the endpoint that
//! publishes that engine's wire, so MySQL's upsert clause does what MySQL documents — "if a row
//! to be inserted would cause a duplicate value in a UNIQUE index or PRIMARY KEY, an UPDATE of
//! the old row occurs", and a row that causes no duplicate is inserted as it stands. The
//! assignments of that clause read the STORED row through a bare column reference and the row
//! that WOULD have been inserted through either spelling MySQL gives it: the `VALUES(<column>)`
//! function, or `<alias>.<column>` where the insert declared a row alias.
//!
//! Every statement below goes over a real TCP connection to the address and port the control
//! plane published, speaking the MySQL protocol as a stock driver speaks it, so what is
//! exercised is the endpoint a client connects to and not an in-process shortcut.
//!
//! The rows span what the rule generalises over: which key the incoming row conflicts on (the
//! primary key, a unique column that is not the primary key, none at all), which spelling
//! reads the incoming row (the function, a row alias, a row alias carrying column aliases, a
//! reference spelling the alias in another case — an unquoted identifier is case-insensitive),
//! how many columns the clause assigns and whether an assignment reads the stored row's own
//! value, and how many rows the insert carries. The second test runs the same table against
//! the other engine of the MySQL family, whose wire is the same one.

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, MySqlSession, Transport, DATABASE, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::db_instances::emulator;

/// One upsert case: the statement a client sends, and the rows the table holds afterwards.
struct Case {
    case: &'static str,
    /// The upsert, sent against a table that already holds the seeded row below.
    upsert: &'static str,
    /// `(id, val, hits, name)` of every row the table then holds, in `id` order.
    expected: &'static [(&'static str, &'static str, &'static str, &'static str)],
}

/// The row every case's table is seeded with before its upsert is sent: one row with a primary
/// key, a unique name, and a counter an assignment can read.
const SEEDED: &str = "INSERT INTO upserted (id, val, hits, name) VALUES (1, 'stored', 7, 'alpha')";

/// The table every case's upsert writes: a primary key and a second UNIQUE key, so a case can
/// conflict on either of them.
const CREATED: &str = "CREATE TABLE upserted (id INT PRIMARY KEY, val VARCHAR(64), \
                       hits INT NOT NULL DEFAULT 0, name VARCHAR(32) UNIQUE)";

/// The cases, run against every engine of the MySQL family.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "the function spelling updates the row the primary key already holds",
            upsert: "INSERT INTO upserted (id, val) VALUES (1, 'sent') \
                     ON DUPLICATE KEY UPDATE val = VALUES(val)",
            expected: &[("1", "sent", "7", "alpha")],
        },
        Case {
            case: "a row alias reads the same incoming row",
            upsert: "INSERT INTO upserted (id, val) VALUES (1, 'sent') AS fresh \
                     ON DUPLICATE KEY UPDATE val = fresh.val",
            expected: &[("1", "sent", "7", "alpha")],
        },
        Case {
            case: "a row alias carrying column aliases",
            upsert: "INSERT INTO upserted (id, val) VALUES (1, 'sent') AS fresh (i, v) \
                     ON DUPLICATE KEY UPDATE val = fresh.v",
            expected: &[("1", "sent", "7", "alpha")],
        },
        Case {
            case: "a reference spelling that alias in another case",
            upsert: "INSERT INTO upserted (id, val) VALUES (1, 'sent') AS fresh \
                     ON DUPLICATE KEY UPDATE val = FRESH.VAL",
            expected: &[("1", "sent", "7", "alpha")],
        },
        Case {
            case: "an assignment that reads the stored row's own value beside one that does not",
            upsert: "INSERT INTO upserted (id, val) VALUES (1, 'sent') \
                     ON DUPLICATE KEY UPDATE val = VALUES(val), hits = hits + 1",
            expected: &[("1", "sent", "8", "alpha")],
        },
        Case {
            case: "a row that duplicates no key at all is inserted",
            upsert: "INSERT INTO upserted (id, val, name) VALUES (2, 'added', 'beta') \
                     ON DUPLICATE KEY UPDATE val = VALUES(val)",
            expected: &[("1", "stored", "7", "alpha"), ("2", "added", "0", "beta")],
        },
        Case {
            case: "a duplicate of the unique key that is not the primary key",
            upsert: "INSERT INTO upserted (id, val, name) VALUES (3, 'sent', 'alpha') \
                     ON DUPLICATE KEY UPDATE val = VALUES(val)",
            expected: &[("1", "sent", "7", "alpha")],
        },
        Case {
            case: "an insert of several rows, one of which duplicates a key",
            upsert: "INSERT INTO upserted (id, val, name) VALUES (1, 'sent', 'alpha'), \
                     (4, 'added', 'delta') ON DUPLICATE KEY UPDATE val = VALUES(val)",
            expected: &[("1", "sent", "7", "alpha"), ("4", "added", "0", "delta")],
        },
    ]
}

#[tokio::test]
async fn a_mysql_client_upsert_updates_the_duplicated_row_and_inserts_every_other() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-upsert-mysql", "mysql", &[]).await;
    run_the_cases("mysql", &address, port).await;
}

#[tokio::test]
async fn the_mariadb_endpoint_serves_the_same_upsert() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-upsert-mariadb", "mariadb", &[]).await;
    run_the_cases("mariadb", &address, port).await;
}

/// Open a session on the published endpoint and run every case on a table of its own.
async fn run_the_cases(engine: &str, address: &str, port: u16) {
    let mut session = login(engine, address, port).await;
    for Case {
        case,
        upsert,
        expected,
    } in cases()
    {
        let case = format!("{engine}: {case}");
        for statement in ["DROP TABLE IF EXISTS upserted", CREATED, SEEDED] {
            run(&case, &mut session, statement).await;
        }
        run(&case, &mut session, upsert).await;
        let read = session
            .query("SELECT id, val, hits, name FROM upserted ORDER BY id")
            .await
            .unwrap_or_else(|refusal| panic!("case {case:?}: the read back: {refusal:?}"));
        let actual: Vec<Vec<Option<String>>> = read.rows.clone();
        let expected: Vec<Vec<Option<String>>> = expected
            .iter()
            .map(|(id, val, hits, name)| {
                vec![
                    Some((*id).to_string()),
                    Some((*val).to_string()),
                    Some((*hits).to_string()),
                    Some((*name).to_string()),
                ]
            })
            .collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the rows {expected:?}, got {actual:?}"
        );
    }
}

/// Run one statement that must be served.
async fn run(case: &str, session: &mut MySqlSession, sql: &str) {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must run, got {refusal:?}"));
}

/// A session on the published endpoint, as a stock driver opens one.
async fn login(engine: &str, address: &str, port: u16) -> MySqlSession {
    mysql_login(
        address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .unwrap_or_else(|refusal| {
        panic!("{engine}: the published endpoint must admit the master user, got {refusal:?}")
    })
}

// SPDX-License-Identifier: CC0-1.0

//! The TRANSACTION a session on a cluster's endpoint runs in, and what a client
//! is told about a row the warehouse refused.
//!
//! The rules under test:
//!
//! * **each session on `Cluster$Endpoint` has a transaction of its OWN**: a
//!   `BEGIN` it sends is accepted whatever another session has open, what it
//!   writes inside that transaction it reads back itself, no other session sees
//!   any of it until the commit, and a `ROLLBACK` leaves the database exactly as
//!   it was — the `CREATE TABLE` done inside the transaction included. That is
//!   the isolation Amazon Redshift documents for concurrent write operations
//!   ("Managing concurrent write operations", "Serializable isolation": each
//!   transaction runs as if it had the database to itself);
//! * **a row the warehouse refuses is reported as the warehouse reports it**:
//!   `SQLSTATE XX000` (its "Invalid operation" class, not the integrity classes a
//!   PostgreSQL server uses), a message that names the offending COLUMN, and a
//!   DETAIL block carrying the warehouse's own numeric code for the refusal — and
//!   the refused row is not in the table afterwards.
//!
//! The client is the one the sibling suites drive the wire with
//! ([`crate::cluster_engine_endpoint`]), written against the PostgreSQL protocol
//! itself, so what these cases exercise is what a stock driver sends when it
//! leaves autocommit — and everything runs in ONE process.
//!
//! The rows span what each rule generalises over: the statements a transaction
//! may carry (a write, a read of its own write, a declaration), both ends of a
//! transaction (commit and rollback), a second and a third session reading
//! around it, and — for the refusal — every form a null reaches a `NOT NULL`
//! column in: written as a literal, computed by an expression, omitted from the
//! column list, carried by the second row of a multi-row insert, and written by
//! an update.

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Rows, Transport,
    MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_engine_sql_surface::DATABASE;
use crate::cluster_lifecycle::Emulator;

/// The numeric code Amazon Redshift reports for a null written into a column
/// that does not admit one, which its DETAIL block carries on a `code:` line.
///
/// Source: the error the warehouse reports for that refusal — `Cannot insert a
/// NULL value into column <column>`, error 8007 of the internal errors its
/// detail block reports.
const NULL_INTO_NOT_NULL_CODE: &str = "8007";

/// The `SQLSTATE` a cluster reports a row it refused under: the internal-error
/// class, which is not the class a PostgreSQL server reports a constraint
/// violation in.
const INVALID_OPERATION: &str = "XX000";

/// A serving cluster and where its endpoint answers, so a case can open as many
/// sessions on that one cluster as its rule needs.
struct Endpoint {
    emulator: Emulator,
    address: String,
    port: u16,
}

impl Endpoint {
    /// Create a single-node cluster, wait for it to serve, and read the endpoint
    /// it publishes.
    async fn opened(identifier: &'static str) -> Self {
        let emulator = Emulator::new();
        let described = available_cluster(
            &emulator,
            identifier,
            &[("ClusterType", "single-node"), ("DBName", DATABASE)],
        )
        .await;
        let (address, port) = endpoint_of(identifier, &described);
        Self {
            emulator,
            address,
            port,
        }
    }

    /// Open one more session on it, as the cluster's admin user.
    async fn session(&self, case: &str) -> PostgresSession {
        postgres_login(
            case,
            &self.emulator,
            &self.address,
            self.port,
            Transport::Plaintext,
            MASTER_USER,
            MASTER_PASSWORD,
            Some(DATABASE),
        )
        .await
        .unwrap_or_else(|refusal| {
            panic!("case {case}: the admin user must be admitted, got {refusal:?}")
        })
    }
}

/// Run a statement that must succeed.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must be served, got {refusal:?}"))
}

/// The first column of every row an answer carries.
fn column(answered: &Rows) -> Vec<String> {
    answered
        .rows
        .iter()
        .map(|row| row.first().cloned().flatten().unwrap_or_default())
        .collect()
}

/// The ids a session reads out of the shared table.
async fn ids(session: &mut PostgresSession, case: &str) -> Vec<String> {
    column(&run(session, case, "SELECT id FROM ledger ORDER BY id").await)
}

/// RULE: a session's transaction is its own — its `BEGIN` is accepted while
/// another session is working, it reads its own uncommitted writes, no other
/// session sees them, and its `ROLLBACK` discards both the rows and the
/// declarations it made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_session_has_a_transaction_of_its_own() {
    let endpoint = Endpoint::opened("sql-session-transactions").await;
    let mut writer = endpoint.session("the writer").await;
    let mut observer = endpoint.session("the observer").await;

    // With each statement committing on its own: the table and one row.
    for (case, sql) in [
        (
            "the table the sessions share",
            "CREATE TABLE ledger (id INT NOT NULL, label VARCHAR(16))",
        ),
        (
            "the committed row",
            "INSERT INTO ledger (id, label) VALUES (1, 'kept')",
        ),
    ] {
        run(&mut writer, case, sql).await;
    }
    assert_eq!(
        ids(&mut observer, "the observer's first read").await,
        vec!["1".to_string()],
        "case the observer's first read: expected the committed row"
    );
    // The observer's own transaction control, which a driver sends after a read:
    // there is nothing to commit, and it is answered rather than refused.
    run(&mut observer, "the observer's commit", "COMMIT").await;

    // The writer leaves autocommit, which is a `BEGIN` on the wire — accepted
    // while another session has been working on the same database.
    for (case, sql) in [
        ("the begin a driver sends", "BEGIN"),
        (
            "the row inside the transaction",
            "INSERT INTO ledger (id, label) VALUES (2, 'rolled back')",
        ),
        (
            "the table the transaction declares",
            "CREATE TABLE staging_in_transaction (id INT NOT NULL)",
        ),
        (
            "the row that table holds",
            "INSERT INTO staging_in_transaction (id) VALUES (7)",
        ),
    ] {
        run(&mut writer, case, sql).await;
    }

    // The writer reads its OWN uncommitted work.
    assert_eq!(
        ids(&mut writer, "the writer's own read").await,
        vec!["1".to_string(), "2".to_string()],
        "case the writer's own read: a session must see what its transaction wrote"
    );
    // The observer sees none of it — neither the row nor the table.
    assert_eq!(
        ids(&mut observer, "the observer during the transaction").await,
        vec!["1".to_string()],
        "case the observer during the transaction: an uncommitted row must be invisible to \
         another session"
    );
    let hidden = observer
        .query("SELECT id FROM staging_in_transaction")
        .await
        .expect_err(
            "case the observer during the transaction: a table declared inside an open \
             transaction must be invisible to another session",
        );
    assert_eq!(
        hidden.code, "42P01",
        "case the observer during the transaction: expected the undefined-relation class, got \
         {hidden:?}"
    );
    // And the observer's own `BEGIN`, while the writer's transaction is open, is
    // its own transaction and not an error.
    for (case, sql) in [
        ("the observer's begin", "BEGIN"),
        ("the observer's rollback", "ROLLBACK"),
    ] {
        run(&mut observer, case, sql).await;
    }

    // The rollback discards the row AND the declaration.
    run(&mut writer, "the rollback", "ROLLBACK").await;
    assert_eq!(
        ids(&mut writer, "the writer after the rollback").await,
        vec!["1".to_string()],
        "case the writer after the rollback: the rolled-back row must be gone"
    );
    let discarded = writer
        .query("SELECT id FROM staging_in_transaction")
        .await
        .expect_err("case the writer after the rollback: the in-transaction DDL must be gone");
    assert_eq!(
        discarded.code, "42P01",
        "case the writer after the rollback: expected the undefined-relation class, got \
         {discarded:?}"
    );
    // A session opened afterwards is served by the same database and sees
    // exactly what was committed.
    let mut third = endpoint.session("a session opened afterwards").await;
    assert_eq!(
        ids(&mut third, "a session opened afterwards").await,
        vec!["1".to_string()],
        "case a session opened afterwards: expected the committed row alone"
    );
}

/// RULE: the other end of the same transaction — a `COMMIT` carries over
/// everything the transaction did, rows and declarations alike, and every other
/// session reads it from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_committed_transaction_stands_for_every_session() {
    let endpoint = Endpoint::opened("sql-committed-transaction").await;
    let mut writer = endpoint.session("the writer").await;
    let mut observer = endpoint.session("the observer").await;
    for (case, sql) in [
        (
            "the table the sessions share",
            "CREATE TABLE ledger (id INT NOT NULL, label VARCHAR(16))",
        ),
        ("the transaction", "BEGIN"),
        (
            "the row it writes",
            "INSERT INTO ledger (id, label) VALUES (1, 'committed')",
        ),
        (
            "the table it declares",
            "CREATE TABLE committed_in_transaction (id INT NOT NULL)",
        ),
        (
            "the row that table holds",
            "INSERT INTO committed_in_transaction (id) VALUES (3)",
        ),
        ("the commit", "COMMIT"),
    ] {
        run(&mut writer, case, sql).await;
    }
    assert_eq!(
        ids(&mut observer, "the observer after the commit").await,
        vec!["1".to_string()],
        "case the observer after the commit: expected the committed row"
    );
    let declared = run(
        &mut observer,
        "the table the commit carried over",
        "SELECT id FROM committed_in_transaction",
    )
    .await;
    assert_eq!(
        column(&declared),
        vec!["3".to_string()],
        "case the table the commit carried over: expected the row it holds, got {declared:?}"
    );
}

/// One refused row: the statement that writes a null into a column that does not
/// admit one, and the column the refusal must name.
struct Refused {
    case: &'static str,
    sql: &'static str,
    /// The column the first line of the refusal names.
    column: &'static str,
    /// The whole sentence, where the warehouse's wording for this form is known;
    /// `None` leaves the case asserting the class, the code and the column.
    message: Option<&'static str>,
}

/// The refused-row cases: every form a null reaches a `NOT NULL` column in.
fn refused() -> Vec<Refused> {
    vec![
        Refused {
            case: "a literal null",
            sql: "INSERT INTO guarded (id, val) VALUES (2, NULL)",
            column: "val",
            message: Some("Cannot insert a NULL value into column val"),
        },
        Refused {
            case: "a literal null into the other NOT NULL column",
            sql: "INSERT INTO guarded (id, val) VALUES (NULL, 'x')",
            column: "id",
            message: Some("Cannot insert a NULL value into column id"),
        },
        Refused {
            case: "a NOT NULL column the column list omits",
            sql: "INSERT INTO guarded (id) VALUES (3)",
            column: "val",
            message: Some("Cannot insert a NULL value into column val"),
        },
        Refused {
            case: "a null an expression computes",
            sql: "INSERT INTO guarded (id, val) VALUES (4, nullif('a', 'a'))",
            column: "val",
            message: Some("Cannot insert a NULL value into column val"),
        },
        Refused {
            case: "the second row of a multi-row insert",
            sql: "INSERT INTO guarded (id, val) VALUES (5, 'ok'), (6, NULL)",
            column: "val",
            message: Some("Cannot insert a NULL value into column val"),
        },
        Refused {
            case: "an update that nulls the column",
            sql: "UPDATE guarded SET val = NULL WHERE id = 1",
            column: "val",
            message: None,
        },
    ]
}

/// RULE: a row this warehouse refuses carries its own `SQLSTATE`, a message
/// naming the column, and a DETAIL block with the warehouse's numeric code —
/// and the refused row is not in the table afterwards, whichever form the null
/// reached the column in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_row_carries_the_warehouses_code_and_never_lands() {
    let endpoint = Endpoint::opened("sql-refused-rows").await;
    let mut session = endpoint.session("the session").await;
    for (case, sql) in [
        (
            "the table a refusal is read against",
            "CREATE TABLE guarded (id INT NOT NULL, val VARCHAR(32) NOT NULL, note VARCHAR(8)) \
             DISTSTYLE EVEN",
        ),
        (
            "the row that is accepted",
            "INSERT INTO guarded (id, val) VALUES (1, 'kept')",
        ),
    ] {
        run(&mut session, case, sql).await;
    }

    for row in refused() {
        let case = row.case;
        let Err(refusal) = session.query(row.sql).await else {
            panic!("case {case:?}: {:?} must be refused", row.sql)
        };
        assert_eq!(
            refusal.code, INVALID_OPERATION,
            "case {case:?}: expected the warehouse's own class {INVALID_OPERATION}, got \
             {refusal:?}"
        );
        assert!(
            refusal.message.contains(row.column),
            "case {case:?}: expected the refusal to name the column {:?}, got {refusal:?}",
            row.column
        );
        if let Some(message) = row.message {
            assert_eq!(
                refusal.message, message,
                "case {case:?}: expected the warehouse's own sentence, got {refusal:?}"
            );
        }
        let detail = refusal.detail.clone().unwrap_or_default();
        assert!(
            detail.lines().any(|line| {
                line.split_whitespace().collect::<Vec<&str>>()
                    == ["code:", NULL_INTO_NOT_NULL_CODE]
            }),
            "case {case:?}: expected the DETAIL block to carry the code \
             {NULL_INTO_NOT_NULL_CODE}, got {detail:?}"
        );
        assert!(
            detail.contains(&refusal.message),
            "case {case:?}: expected the DETAIL block to carry the error sentence, got {detail:?}"
        );
    }

    // Every refused row is absent: the table holds what was accepted, as it was
    // accepted, and nothing else.
    let held = run(
        &mut session,
        "what the table holds",
        "SELECT id, val FROM guarded ORDER BY id",
    )
    .await;
    assert_eq!(
        held.rows,
        vec![vec![Some("1".to_string()), Some("kept".to_string())]],
        "case what the table holds: expected only the accepted row, got {held:?}"
    );
}

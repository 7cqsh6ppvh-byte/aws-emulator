// SPDX-License-Identifier: CC0-1.0

//! `ABORT`, the transaction control a Redshift client may end a transaction
//! with, over the endpoint a provisioned cluster publishes.
//!
//! The rule under test: **`ABORT` ends the transaction the session that sent it
//! has open, exactly as `ROLLBACK` does — the session's uncommitted rows and the
//! relations it declared are discarded, no other session ever saw them, and one
//! sent outside a transaction changes nothing and is not refused.**
//!
//! Source: the Amazon Redshift *ABORT* reference — "ABORT … aborts the
//! currently running transaction and discards all updates made by that
//! transaction … This command performs the same function as the ROLLBACK
//! command" — and PostgreSQL's own, whose wire this warehouse speaks ("ABORT is
//! a PostgreSQL extension … it is equivalent to ROLLBACK"). The `WORK` and
//! `TRANSACTION` noise words both references admit are optional.
//!
//! What the suite beside this one pins is the ISOLATION a session's transaction
//! has (`cluster_session_transactions`); what this one adds is the one control
//! of that transaction the server had not been ending, each of its spellings,
//! and the other session's view across it.
//!
//! The rows span what the rule generalises over: each spelling of the statement,
//! a transaction that wrote rows, one that declared a relation, and one sent
//! with no transaction open at all. The client is the one the sibling suites
//! drive the wire with, so what these cases exercise is what a stock driver
//! sends, and everything runs in one process.

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Rows, Transport,
    MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::Emulator;

/// The database every case below runs on.
const DATABASE: &str = "devdb";

/// Two sessions on one freshly created, serving cluster's published endpoint —
/// what a connection pool, or a reader beside a writer, holds.
async fn two_sessions_on(
    emulator: &Emulator,
    identifier: &str,
) -> (PostgresSession, PostgresSession) {
    let described = available_cluster(
        emulator,
        identifier,
        &[("ClusterType", "single-node"), ("DBName", DATABASE)],
    )
    .await;
    let (address, port) = endpoint_of(identifier, &described);
    let open = || async {
        postgres_login(
            identifier,
            emulator,
            &address,
            port,
            Transport::Plaintext,
            MASTER_USER,
            MASTER_PASSWORD,
            Some(DATABASE),
        )
        .await
        .unwrap_or_else(|refusal| {
            panic!("case {identifier}: the admin user must be admitted, got {refusal:?}")
        })
    };
    (open().await, open().await)
}

/// Run a statement that must succeed.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must be served, got {refusal:?}"))
}

/// The ids the table `table` holds, as `session` sees them.
async fn ids(session: &mut PostgresSession, case: &str, table: &str) -> Vec<String> {
    let read = run(
        session,
        case,
        &format!("SELECT id FROM {table} ORDER BY id"),
    )
    .await;
    read.rows
        .iter()
        .map(|row| row.first().cloned().flatten().unwrap_or_default())
        .collect()
}

/// The spellings of the statement, as the reference admits them: the bare verb
/// and each of its optional noise words.
const SPELLINGS: &[(&str, &str)] = &[
    ("the bare verb", "ABORT"),
    ("the WORK noise word", "ABORT WORK"),
    ("the TRANSACTION noise word", "ABORT TRANSACTION"),
    ("the verb in lower case", "abort"),
];

/// RULE: every spelling of `ABORT` discards what the session's transaction had
/// written, and the other session never saw it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_spelling_of_abort_discards_the_transaction() {
    let emulator = Emulator::new();
    let (mut writer, mut observer) = two_sessions_on(&emulator, "abort-rows").await;
    run(
        &mut writer,
        "the table the sessions share",
        "CREATE TABLE tx (id INT NOT NULL)",
    )
    .await;
    run(
        &mut writer,
        "the committed row",
        "INSERT INTO tx (id) VALUES (1)",
    )
    .await;

    for (index, (case, statement)) in SPELLINGS.iter().enumerate() {
        // The row each case writes is its own, so a case that failed to discard
        // its row is visible in the next one too.
        let id = index + 2;
        run(&mut writer, case, "BEGIN").await;
        run(
            &mut writer,
            case,
            &format!("INSERT INTO tx (id) VALUES ({id})"),
        )
        .await;
        assert_eq!(
            ids(&mut writer, case, "tx").await,
            vec!["1".to_string(), id.to_string()],
            "case {case:?}: the writer reads its own uncommitted row"
        );
        assert_eq!(
            ids(&mut observer, case, "tx").await,
            vec!["1".to_string()],
            "case {case:?}: the other session must see only the committed row"
        );
        run(&mut writer, case, statement).await;
        for (whose, session) in [
            ("the writer", &mut writer),
            ("the other session", &mut observer),
        ] {
            assert_eq!(
                ids(session, case, "tx").await,
                vec!["1".to_string()],
                "case {case:?}: after {statement:?} the row must be nowhere, read by {whose}"
            );
        }
    }
}

/// RULE: a relation a transaction DECLARED goes with the `ABORT` too, and the
/// commit of a later transaction is what makes one stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relation_declared_inside_the_transaction_goes_with_the_abort() {
    let emulator = Emulator::new();
    let (mut writer, mut observer) = two_sessions_on(&emulator, "abort-declared").await;
    for (case, sql) in [
        ("the transaction the writer opens", "BEGIN"),
        (
            "the table it declares inside it",
            "CREATE TABLE staged (id INT NOT NULL) DISTSTYLE EVEN",
        ),
        ("a row of that table", "INSERT INTO staged (id) VALUES (1)"),
    ] {
        run(&mut writer, case, sql).await;
    }
    let refused = observer
        .query("SELECT id FROM staged")
        .await
        .expect_err("a relation no committed transaction declared must not resolve");
    assert_eq!(
        (refused.code.as_str(), refused.message.as_str()),
        ("42P01", "relation \"staged\" does not exist"),
        "case the other session while the transaction is open: expected the warehouse's own \
         undefined-relation refusal, got {refused:?}"
    );

    run(&mut writer, "the abort", "ABORT").await;
    for (whose, session) in [
        ("the writer", &mut writer),
        ("the other session", &mut observer),
    ] {
        let refused = session
            .query("SELECT id FROM staged")
            .await
            .expect_err("the aborted declaration must leave no relation");
        assert_eq!(
            refused.code, "42P01",
            "case after the abort, read by {whose}: expected the undefined-relation class, got \
             {refused:?}"
        );
    }

    // Declared again and COMMITTED, the table is there for both sessions.
    for (case, sql) in [
        ("the transaction that commits the declaration", "BEGIN"),
        (
            "the table it declares",
            "CREATE TABLE staged (id INT NOT NULL) DISTSTYLE EVEN",
        ),
        ("a row of it", "INSERT INTO staged (id) VALUES (7)"),
        ("the commit", "COMMIT"),
    ] {
        run(&mut writer, case, sql).await;
    }
    assert_eq!(
        ids(&mut observer, "the other session after the commit", "staged").await,
        vec!["7".to_string()],
        "case the other session after the commit: the committed declaration and its row are there"
    );
}

/// RULE: an `ABORT` with no transaction open changes nothing and is not refused
/// — which is what a server answers a transaction control with nothing to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abort_outside_a_transaction_changes_nothing() {
    let emulator = Emulator::new();
    let (mut session, _idle) = two_sessions_on(&emulator, "abort-outside").await;
    run(
        &mut session,
        "the table the case reads",
        "CREATE TABLE tx (id INT NOT NULL)",
    )
    .await;
    run(
        &mut session,
        "the committed row",
        "INSERT INTO tx (id) VALUES (1)",
    )
    .await;
    for (case, statement) in SPELLINGS {
        run(&mut session, case, statement).await;
        assert_eq!(
            ids(&mut session, case, "tx").await,
            vec!["1".to_string()],
            "case {case:?}: an abort outside a transaction must change nothing"
        );
    }
    // And the session still works: the statement was answered, not fatal.
    run(
        &mut session,
        "a row written after the aborts",
        "INSERT INTO tx (id) VALUES (2)",
    )
    .await;
    assert_eq!(
        ids(&mut session, "after the aborts", "tx").await,
        vec!["1".to_string(), "2".to_string()],
        "case after the aborts: the session keeps serving"
    );
}

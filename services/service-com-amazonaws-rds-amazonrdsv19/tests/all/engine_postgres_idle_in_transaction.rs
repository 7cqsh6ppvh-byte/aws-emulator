// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the state a PostgreSQL session is in BETWEEN statements, and for the
//! parameter that bounds it.
//!
//! The rules under test:
//!
//! * `pg_stat_activity.state` is what the backend is doing: `active` while a statement of it
//!   runs, `idle` between statements, and `idle in transaction` — "the backend is in a
//!   transaction, but is not currently executing a query" — for one that has a transaction open;
//! * `idle_in_transaction_session_timeout` bounds that last state: the server "terminates any
//!   session that has been idle … within an open transaction for longer than the specified
//!   amount of time", which the client reads as `FATAL` `25P03` and the loss of its connection,
//!   while a session with no transaction open is bounded by nothing.
//!
//! Nothing here waits out a span: what each phase waits for is the CONDITION — the state the
//! other session has reached, and the session being gone from the view — read again until it
//! holds or a deadline far longer than it takes has passed.

use std::time::{Duration, Instant};

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, PostgresSession, Rows, Transport,
};
use crate::db_instances::emulator;

/// The master user every instance here is created with, and its test password.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// How long the poll below may look for a condition before the test gives up: generous, because
/// what it waits for is a condition another session reaches and not a fixed span.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long it waits between readings.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The rows a statement answered with, which it has to answer at all.
async fn rows(session: &mut PostgresSession, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("{sql:?} must run, got {refusal:?}"))
}

/// The state another session is reported in, and `None` once it is gone from the view.
async fn state_of(watcher: &mut PostgresSession, pid: &str) -> Option<String> {
    rows(
        watcher,
        &format!("SELECT state FROM pg_stat_activity WHERE pid = {pid}"),
    )
    .await
    .only()
    .map(str::to_string)
}

#[tokio::test]
async fn a_session_idle_inside_a_transaction_is_reported_and_bounded() {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        "emu-pg-idle-in-transaction",
        "postgres",
        &params!["EngineVersion" => "16.4"],
    )
    .await;
    let open = || async {
        postgres_login(
            &address,
            port,
            Transport::Tls,
            MASTER_USER,
            MASTER_PASSWORD,
            Some(DATABASE),
        )
        .await
        .expect("the master user must be admitted")
    };
    let mut watcher = open().await;
    let mut session = open().await;
    let pid = rows(&mut session, "SELECT pg_backend_pid()")
        .await
        .only()
        .expect("the session reports its own pid")
        .to_string();

    // Between statements with no transaction open, the session is idle.
    assert_eq!(
        state_of(&mut watcher, &pid).await.as_deref(),
        Some("idle"),
        "expected a session between statements to be reported idle"
    );
    // ... and inside a transaction it is in the state of its own that PostgreSQL reports.
    rows(&mut session, "BEGIN").await;
    assert_eq!(
        state_of(&mut watcher, &pid).await.as_deref(),
        Some("idle in transaction"),
        "expected a session with a transaction open to be reported idle in transaction"
    );
    // The view carries how long it has been in that state, which is what a client reads to
    // find a session holding a transaction open.
    let elapsed = rows(
        &mut watcher,
        &format!(
            "SELECT EXTRACT(EPOCH FROM (now() - state_change)) FROM pg_stat_activity \
             WHERE pid = {pid}"
        ),
    )
    .await
    .only()
    .expect("the view carries the instant the state changed")
    .parse::<f64>()
    .expect("the elapsed time is a number");
    assert!(
        elapsed >= 0.0,
        "expected the time since the state changed to be a span, got {elapsed}"
    );
    // Ending the transaction takes it back to idle.
    rows(&mut session, "COMMIT").await;
    assert_eq!(
        state_of(&mut watcher, &pid).await.as_deref(),
        Some("idle"),
        "expected a session that ended its transaction to be reported idle again"
    );

    // The PARAMETER is what bounds that state: the session sets its own, opens a transaction
    // and is terminated by the server for staying idle inside it.
    rows(&mut session, "SET idle_in_transaction_session_timeout = '1s'").await;
    rows(&mut session, "BEGIN").await;
    rows(&mut session, "SELECT 1").await;
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let state = state_of(&mut watcher, &pid).await;
        if state.is_none() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the server must terminate a session idle in a transaction past its own timeout; \
             last read {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    // What the terminated client is told: PostgreSQL's own condition for it, which its next
    // statement reads before the connection is gone.
    let refusal = session
        .query("SELECT 1")
        .await
        .expect_err("the terminated session must be told why");
    assert_eq!(
        (refusal.code.as_str(), refusal.message.as_str()),
        (
            "25P03",
            "terminating connection due to idle-in-transaction timeout"
        ),
        "expected PostgreSQL's own condition for the timeout, got {refusal:?}"
    );
    // And the session with no transaction open is bounded by nothing: it is still serving.
    rows(&mut watcher, "SET idle_in_transaction_session_timeout = '1s'").await;
    assert_eq!(
        rows(&mut watcher, "SELECT 1").await.only(),
        Some("1"),
        "a session with no transaction open must keep being served"
    );
}

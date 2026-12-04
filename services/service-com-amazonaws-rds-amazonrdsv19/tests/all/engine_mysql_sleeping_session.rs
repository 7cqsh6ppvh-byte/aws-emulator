// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a MySQL endpoint reports about a session that is SLEEPING, and for
//! the `KILL` that ends it.
//!
//! The rules under test:
//!
//! * `SLEEP(<duration>)` "sleeps (pauses) for the number of seconds given by duration, then
//!   returns 0" — the session's own thread waits, so every other session of the endpoint keeps
//!   being served while it does;
//! * the process list reports what each thread is DOING: `Command`, `Time`, `State` — "an
//!   action, event, or state that indicates what the thread is doing" — and `Info`, so a thread
//!   inside a `SLEEP` call is reported with the state MySQL names for it (`User sleep`) and a
//!   client can find that connection and end it;
//! * `KILL <id>` ends the session that id names: "the thread … is terminated", and the killed
//!   client's connection is closed rather than answered, which is what it reports as the server
//!   going away in the middle of its statement.
//!
//! The assertions span what the rules generalise over: a sleep that elapses and one another
//! session interrupts, the two surfaces the process list is read through (`SHOW PROCESSLIST` and
//! `information_schema.PROCESSLIST`), and both sides of the `KILL` — the session that issues it
//! and the session it ends.
//!
//! Nothing here waits out a span: what the admin session waits for is the CONDITION — the state
//! the victim's thread has to be in before it can be killed — read again until it holds or a
//! deadline far longer than it takes has passed.

use std::time::{Duration, Instant};

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, Transport, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::emulator;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The state MySQL reports for a thread inside a `SLEEP` call.
const USER_SLEEP: &str = "User sleep";

/// How long the victim below asks to sleep for: far longer than the admin session needs to find
/// it and end it, so what ends the statement is the `KILL` and never the duration.
const SLEEP_SECONDS: u32 = 20;

/// How long the poll below may look for the state before the test gives up: generous, because
/// what it waits for is a condition another task reaches and not a fixed span.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between readings.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

#[tokio::test]
async fn a_sleeping_session_is_reported_as_sleeping_and_can_be_killed() {
    let router = emulator();
    let (address, port) = available_instance(&router, "emu-mysql-sleep", "mysql", &params![]).await;
    let session = |user: &'static str, password: &'static str| {
        let address = address.clone();
        async move {
            mysql_login(
                &address,
                port,
                Transport::Tls,
                user,
                password,
                Some(DATABASE),
            )
            .await
            .expect("the master user must be admitted")
        }
    };
    let mut admin = session(MASTER_USER, MASTER_PASSWORD).await;
    let mut victim = session(MASTER_USER, MASTER_PASSWORD).await;

    // A sleep that elapses answers what MySQL's own function answers: 0.
    let elapsed = admin
        .query("SELECT SLEEP(0)")
        .await
        .expect("a sleep of no time must run");
    assert_eq!(
        elapsed.only(),
        Some("0"),
        "expected the value MySQL's own SLEEP answers, got {elapsed:?}"
    );
    assert_eq!(
        elapsed.columns,
        vec!["SLEEP(0)".to_string()],
        "expected the call itself to label the column, got {elapsed:?}"
    );

    // The victim's own connection id, which is what a client passes to `KILL`.
    let victim_id = victim
        .query("SELECT CONNECTION_ID()")
        .await
        .expect("the session must report its own id")
        .only()
        .expect("the id is one value")
        .to_string();

    // It starts sleeping, on its own connection, while the admin session keeps being served.
    let statement = format!("SELECT SLEEP({SLEEP_SECONDS})");
    let sleeping = {
        let statement = statement.clone();
        tokio::spawn(async move { victim.query(&statement).await })
    };

    // What the admin session WAITS for is the condition: the victim's thread reported in the
    // state MySQL names for a `SLEEP` call.
    let deadline = Instant::now() + POLL_DEADLINE;
    let listed = loop {
        let listed = admin
            .query(&format!(
                "SELECT COMMAND, STATE, INFO FROM information_schema.PROCESSLIST \
                 WHERE ID = {victim_id}"
            ))
            .await
            .expect("the process list must be readable");
        let state = listed
            .rows
            .first()
            .and_then(|row| row.get(1).cloned().flatten())
            .unwrap_or_default();
        if state == USER_SLEEP {
            break listed;
        }
        assert!(
            Instant::now() < deadline,
            "connection {victim_id} never reached the process-list state {USER_SLEEP:?}; last \
             read {listed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        listed.rows,
        vec![vec![
            Some("Query".to_string()),
            Some(USER_SLEEP.to_string()),
            Some(statement.clone()),
        ]],
        "expected the thread's command, state and statement, got {listed:?}"
    );
    // The same row through the statement a client reads the list with.
    let shown = admin
        .query("SHOW FULL PROCESSLIST")
        .await
        .expect("the process list must be readable");
    let victim_row = shown
        .rows
        .iter()
        .find(|row| row.first().cloned().flatten().as_deref() == Some(victim_id.as_str()))
        .unwrap_or_else(|| panic!("the victim must be in the list, got {shown:?}"));
    assert_eq!(
        victim_row.get(6).cloned().flatten().as_deref(),
        Some(USER_SLEEP),
        "expected the State column of SHOW PROCESSLIST to carry it too, got {shown:?}"
    );
    // ... and this session, which is running the statement that reads the list, is reported as
    // executing rather than as sleeping: the state is each thread's own.
    let admin_state = admin
        .query("SELECT STATE FROM information_schema.PROCESSLIST WHERE ID = CONNECTION_ID()")
        .await
        .expect("the process list must be readable");
    assert_eq!(
        admin_state.only(),
        Some("executing"),
        "expected the reading session to be reported as executing, got {admin_state:?}"
    );

    // The `KILL` ends the victim: its connection is closed rather than answered, which is what
    // its client reads as the server going away in the middle of its statement.
    admin
        .query(&format!("KILL {victim_id}"))
        .await
        .expect("the session must be killable");
    let outcome = sleeping.await;
    assert!(
        outcome.is_err(),
        "expected the killed session's connection to be closed mid-statement, got {outcome:?}"
    );
    // And the endpoint no longer holds it: a `KILL` of the same id has nothing to end.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let refusal = admin.query(&format!("KILL {victim_id}")).await;
        match refusal {
            Err(refusal) => {
                assert_eq!(
                    (refusal.code.as_str(), refusal.message.as_str()),
                    ("1094", format!("Unknown thread id: {victim_id}").as_str()),
                    "expected MySQL's own condition for an id nothing is connected under, got \
                     {refusal:?}"
                );
                break;
            }
            Ok(_) => {
                assert!(
                    Instant::now() < deadline,
                    "the endpoint must stop holding the killed session"
                );
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}

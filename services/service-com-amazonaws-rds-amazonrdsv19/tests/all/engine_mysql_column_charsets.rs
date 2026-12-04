// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CHARACTER SET a MySQL column holds its text in, on a published
//! engine endpoint.
//!
//! The rule under test: a column's character set is its REPERTOIRE — "the repertoire of a
//! character set is the collection of characters in the set" — so a write of text carrying a
//! character the set has not got is refused by a server in strict mode rather than stored:
//! `ER_TRUNCATED_WRONG_VALUE_FOR_FIELD` (1366), `Incorrect string value: '<bytes>' for column
//! '<name>' at row <n>`, and the statement has no effect. Only a set whose repertoire carries
//! the character accepts it — and a server NOT in strict mode stores the value with every
//! character the set cannot hold replaced by `?`, saying the same condition as a warning.
//!
//! The table spans what the rule generalises over: the set the column was declared with
//! (`utf8mb4`, `utf8`/`utf8mb3`, `latin1`, `ascii` and the table's own default, beside a column
//! that declared none), the class of character written (ASCII, a Latin-1 letter, a cp1252
//! punctuation character, a BMP character and one outside the BMP), the statement that writes it
//! (`INSERT`, a later row of a multi-row `INSERT`, `UPDATE`) and the session's `sql_mode`, which
//! is what decides whether the condition refuses the statement or adjusts the value.
//!
//! Nothing here waits out a span: the instance is brought to `available` by polling a reporting
//! call, through the helper the engine-endpoint suites share.

use crate::db_instance_engine_endpoint::{
    available_instance, mysql_login, MySqlSession, Refusal, Transport, DATABASE, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::db_instances::emulator;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The character outside the Basic Multilingual Plane every row below writes: U+1F600, four
/// bytes in UTF-8.
const OUTSIDE_THE_BMP: &str = "😀";

/// Its bytes, as the refusal names them.
const OUTSIDE_THE_BMP_BYTES: &str = "\\xF0\\x9F\\x98\\x80";

/// One row of the write table: the case, the table written, the text written, and the refusal
/// it takes — or none, where the column's set holds every character of it.
type WriteRow<'a> = (&'a str, &'a str, &'a str, Option<Refusal>);

/// A MySQL instance with a session open on its published endpoint.
async fn mysql_session(
    identifier: &str,
) -> (smithy_server_runtime::MultiServiceRouter, MySqlSession) {
    let router = emulator();
    let (address, port) = available_instance(&router, identifier, "mysql", &params![]).await;
    let session = mysql_login(
        &address,
        port,
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session)
}

/// Run a statement that must run.
async fn run(case: &str, session: &mut MySqlSession, sql: &str) {
    if let Err(refusal) = session.query(sql).await {
        panic!("case {case:?}: {sql:?} must run, got {refusal:?}");
    }
}

/// What a write the column's character set does not hold is refused with.
fn incorrect_string(bytes: &str, column: &str, row: usize) -> Refusal {
    Refusal {
        code: "1366".to_string(),
        message: format!("Incorrect string value: '{bytes}' for column '{column}' at row {row}"),
    }
}

#[tokio::test]
async fn text_a_columns_character_set_cannot_hold_is_refused() {
    let (_router, mut session) = mysql_session("emu-mysql-charset").await;
    // One table per character set a column can be declared with, plus the table-level default
    // and the column that names none at all (which holds its text in the server's set).
    for (case, statement) in [
        (
            "a column declared utf8mb4",
            "CREATE TABLE notes_mb4 (id int PRIMARY KEY, body text CHARACTER SET utf8mb4)",
        ),
        (
            "a column declared with the old name of the three-byte set",
            "CREATE TABLE notes_mb3 (id int PRIMARY KEY, body text CHARACTER SET utf8)",
        ),
        (
            "a column declared latin1",
            "CREATE TABLE notes_latin (id int PRIMARY KEY, body text CHARACTER SET latin1)",
        ),
        (
            "a column declared ascii",
            "CREATE TABLE notes_ascii (id int PRIMARY KEY, body varchar(50) CHARACTER SET ascii)",
        ),
        (
            "a table whose own default is the three-byte set",
            "CREATE TABLE notes_default (id int PRIMARY KEY, body text) \
             ENGINE=InnoDB DEFAULT CHARSET=utf8mb3",
        ),
        (
            "a column that names no set, which this endpoint holds to no repertoire",
            "CREATE TABLE notes_server (id int PRIMARY KEY, body text)",
        ),
    ] {
        run(case, &mut session, statement).await;
    }

    // (case, the table, the text written, the refusal it takes — or none, where the set holds
    // every character of it)
    let cases: &[WriteRow<'_>] = &[
        (
            "a character outside the BMP in a utf8mb4 column",
            "notes_mb4",
            OUTSIDE_THE_BMP,
            None,
        ),
        (
            "the same character in a utf8mb3 column",
            "notes_mb3",
            OUTSIDE_THE_BMP,
            Some(incorrect_string(OUTSIDE_THE_BMP_BYTES, "body", 1)),
        ),
        (
            "a BMP character in that same column",
            "notes_mb3",
            "漢字",
            None,
        ),
        (
            "the same character in a latin1 column",
            "notes_latin",
            OUTSIDE_THE_BMP,
            Some(incorrect_string(OUTSIDE_THE_BMP_BYTES, "body", 1)),
        ),
        (
            "a BMP character latin1 has not got",
            "notes_latin",
            "漢字",
            Some(incorrect_string("\\xE6\\xBC\\xA2", "body", 1)),
        ),
        ("a Latin-1 letter in a latin1 column", "notes_latin", "Grüße", None),
        (
            // cp1252 carries punctuation Latin-1 itself has not got, and `latin1` is that set.
            "a cp1252 punctuation character in a latin1 column",
            "notes_latin",
            "it’s 12 €",
            None,
        ),
        (
            "a Latin-1 letter in an ascii column",
            "notes_ascii",
            "Grüße",
            Some(incorrect_string("\\xC3\\xBC", "body", 1)),
        ),
        ("plain text in an ascii column", "notes_ascii", "plain text", None),
        (
            "a character outside the BMP in a column holding the table's default",
            "notes_default",
            OUTSIDE_THE_BMP,
            Some(incorrect_string(OUTSIDE_THE_BMP_BYTES, "body", 1)),
        ),
        (
            // A column whose declaration named no character set is held to no repertoire of
            // its own: which set it has follows the server's configuration rather than
            // anything the table states.
            "the same character in a column that declared no set",
            "notes_server",
            OUTSIDE_THE_BMP,
            None,
        ),
    ];
    for (index, (case, table, written, expected)) in cases.iter().enumerate() {
        let id = index + 1;
        let sql = format!("INSERT INTO {table} (id, body) VALUES ({id}, '{written}')");
        let answer = session.query(&sql).await;
        match expected {
            Some(expected) => {
                let refusal = answer
                    .err()
                    .unwrap_or_else(|| panic!("case {case:?}: {sql:?} must be refused"));
                assert_eq!(
                    &refusal, expected,
                    "case {case:?}: expected {expected:?}, got {refusal:?}"
                );
                // "the statement has no effect": the row the refusal stopped is not there.
                let held = session
                    .query(&format!("SELECT count(*) FROM {table} WHERE id = {id}"))
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: the count must run, got {refusal:?}"));
                assert_eq!(
                    held.only(),
                    Some("0"),
                    "case {case:?}: a refused write must leave no row, got {held:?}"
                );
            }
            None => {
                if let Err(refusal) = answer {
                    panic!("case {case:?}: {sql:?} must run, got {refusal:?}");
                }
                let held = session
                    .query(&format!("SELECT body FROM {table} WHERE id = {id}"))
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: the read must run, got {refusal:?}"));
                assert_eq!(
                    held.only(),
                    Some(*written),
                    "case {case:?}: the column must hold the text it admitted, got {held:?}"
                );
            }
        }
    }

    // The ROW the refusal names is the row of the statement the value was written in, and an
    // `UPDATE` writes one value for every row it changes, which MySQL names row 1 for.
    let refusal = session
        .query(&format!(
            "INSERT INTO notes_mb3 (id, body) VALUES (20, 'fine'), (21, '{OUTSIDE_THE_BMP}')"
        ))
        .await
        .expect_err("the second row must be refused");
    assert_eq!(
        refusal,
        incorrect_string(OUTSIDE_THE_BMP_BYTES, "body", 2),
        "expected the row of the statement the value was written in, got {refusal:?}"
    );
    run(
        "a row to update",
        &mut session,
        "INSERT INTO notes_mb3 (id, body) VALUES (30, 'fine')",
    )
    .await;
    let refusal = session
        .query(&format!(
            "UPDATE notes_mb3 SET body = '{OUTSIDE_THE_BMP}' WHERE id = 30"
        ))
        .await
        .expect_err("the update must be refused");
    assert_eq!(
        refusal,
        incorrect_string(OUTSIDE_THE_BMP_BYTES, "body", 1),
        "expected the same condition for an update, got {refusal:?}"
    );
    let held = session
        .query("SELECT body FROM notes_mb3 WHERE id = 30")
        .await
        .expect("the read must run");
    assert_eq!(
        held.only(),
        Some("fine"),
        "a refused update must leave the row as it was, got {held:?}"
    );
}

#[tokio::test]
async fn without_strict_mode_the_column_holds_the_text_its_set_can_hold() {
    let (_router, mut session) = mysql_session("emu-mysql-charset-lenient").await;
    run(
        "the table",
        &mut session,
        "CREATE TABLE notes (id int PRIMARY KEY, body text CHARACTER SET utf8)",
    )
    .await;
    // Out of strict mode the same write runs, with the text the column CAN hold, and the
    // server says what it did in the session's diagnostics area.
    run(
        "leaving strict mode",
        &mut session,
        "SET sql_mode = 'NO_ENGINE_SUBSTITUTION'",
    )
    .await;
    run(
        "the write",
        &mut session,
        &format!("INSERT INTO notes (id, body) VALUES (1, 'kept {OUTSIDE_THE_BMP} kept')"),
    )
    .await;
    // What the server has to say about the value it adjusted, read before any other statement
    // replaces the diagnostics area.
    let warnings = session
        .query("SHOW WARNINGS")
        .await
        .expect("the diagnostics must be readable");
    let said: Vec<Option<String>> = warnings
        .rows
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the server must say what it did, got {warnings:?}"));
    assert_eq!(
        said.get(1).cloned().flatten().as_deref(),
        Some("1366"),
        "expected the condition's own number, got {warnings:?}"
    );
    assert_eq!(
        said.get(2).cloned().flatten().as_deref(),
        Some(
            format!("Incorrect string value: '{OUTSIDE_THE_BMP_BYTES}' for column 'body' at row 1")
                .as_str()
        ),
        "expected the condition's own sentence, got {warnings:?}"
    );
    let held = session
        .query("SELECT body, HEX(body) FROM notes WHERE id = 1")
        .await
        .expect("the read must run");
    assert_eq!(
        held.rows,
        vec![vec![
            Some("kept ? kept".to_string()),
            Some("6B657074203F206B657074".to_string()),
        ]],
        "expected the character the set cannot hold to be stored as '?', got {held:?}"
    );
}

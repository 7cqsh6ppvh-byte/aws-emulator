// SPDX-License-Identifier: CC0-1.0

//! What a PartiQL statement that STOPS where the grammar needs a term is refused with, driven
//! end to end over the wire.
//!
//! RULE under test: a statement this dialect cannot parse is refused `400 ValidationException`
//! with the fixed sentence `Statement wasn't well formed, can't be processed: ` and the parser's
//! own phrase for the position the parse stopped at
//! (`smithy_query(query="doc",shape="ExecuteStatement")` documents the surface; the sentence is
//! the one every parse defect of it carries). Text that simply RUNS OUT is reported by the
//! POSITION it ran out at: a position that needs a NAME — a source path, a projection, a SET
//! clause's attribute, an alias — states `Expected identifier for simple path`, the parse
//! having stopped on the path that name opens, while a position that admits a TERM states
//! `Unexpected term`, there being nothing there to be the wrong kind of thing. A token that IS
//! there and is no name earns the name position's phrase too, which is the control below.
//!
//! The rows differ along what the rule generalises over: WHERE the text stops (after a source
//! path's `.`, after a `FROM`, after an `INTO`, after a verb, after a `SET`, after a `WHERE`,
//! after an `ORDER BY`, after an `AS`, inside a projection path), which VERB the statement
//! opens with, and whether the names it did spell are quoted or bare. The controls are the
//! other side: a token that is present and is no name earns the name position's phrase, and the
//! same statements completed are served.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every statement below addresses, named in lower case so a statement can address
/// it unquoted as well as quoted.
const TABLE: &str = "stoppedstatements";

/// The fixed sentence every parse defect of this surface is refused with, over the parser's
/// phrase for the position the parse stopped at.
fn parse_failure(phrase: &str) -> String {
    format!("Statement wasn't well formed, can't be processed: {phrase}")
}

/// The phrase a position that needs a NAME earns — the token there is no name, or the text ran
/// out before it, the parse having stopped on the path that name opens.
const EXPECTED_IDENTIFIER: &str = "Expected identifier for simple path";

/// The phrase a position that admits a TERM and has none earns: there is nothing there to be
/// the wrong kind of thing.
const UNEXPECTED_TERM: &str = "Unexpected term";

/// The emulator holding that table with one item in it, so the controls can be served and the
/// refusals can be shown to write nothing.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {"pk": {"S": "seed"}, "n": {"N": "1"}, "note": {"S": "kept"}},
        }),
    )
    .await;
    router
}

/// Run one statement that must be refused and report the sentence it was refused with, having
/// checked the status and the code every PartiQL refusal carries.
async fn refused(router: &MultiServiceRouter, case: &str, statement: &str) -> String {
    let (status, answered) = call(router, "ExecuteStatement", json!({"Statement": statement})).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({statement:?}): expected a 400 ValidationException, got {status} with \
         {answered}"
    );
    message(&answered)
}

#[tokio::test]
async fn text_that_stops_is_reported_by_the_position_it_ran_out_at() {
    let router = seeded().await;

    // Every position the text can run out at, over all four data-manipulation verbs and both
    // spellings of the names each one does state, with the phrase that position earns.
    for (case, statement, phrase) in [
        (
            "a source path that stops after the qualifier's dot",
            format!("SELECT * FROM \"{TABLE}\"."),
            EXPECTED_IDENTIFIER,
        ),
        (
            "the same source path spelled bare",
            format!("SELECT * FROM {TABLE}."),
            EXPECTED_IDENTIFIER,
        ),
        (
            "a SELECT that stops after its FROM",
            "SELECT * FROM".to_string(),
            EXPECTED_IDENTIFIER,
        ),
        (
            "a DELETE that stops after its FROM",
            "DELETE FROM".to_string(),
            EXPECTED_IDENTIFIER,
        ),
        (
            "an INSERT that stops after its INTO",
            "INSERT INTO".to_string(),
            EXPECTED_IDENTIFIER,
        ),
        (
            "an UPDATE that stops after its verb",
            "UPDATE".to_string(),
            EXPECTED_IDENTIFIER,
        ),
        (
            "an UPDATE that stops after its SET",
            format!("UPDATE \"{TABLE}\" SET"),
            EXPECTED_IDENTIFIER,
        ),
        (
            "a SELECT that stops before its predicate",
            format!("SELECT * FROM \"{TABLE}\" WHERE"),
            UNEXPECTED_TERM,
        ),
        (
            "a SELECT that stops after its ORDER BY",
            format!("SELECT * FROM \"{TABLE}\" ORDER BY"),
            EXPECTED_IDENTIFIER,
        ),
        (
            "a projection that stops after a step into a path",
            "SELECT note.".to_string(),
            EXPECTED_IDENTIFIER,
        ),
        (
            "a projection that stops after its AS",
            "SELECT note AS".to_string(),
            EXPECTED_IDENTIFIER,
        ),
    ] {
        let answered = refused(&router, case, &statement).await;
        assert_eq!(
            answered,
            parse_failure(phrase),
            "case {case:?} ({statement:?}): expected the phrase of the position the text stops \
             at, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_token_that_is_there_and_is_no_name_keeps_the_identifier_phrase() {
    let router = seeded().await;

    // The CONTRAST: at these positions a token IS present and is not a name, which is the same
    // defect the identifier phrase states — one phrase for the name position, however it
    // failed.
    for (case, statement) in [
        (
            "a single-quoted attribute name in a projection",
            format!("SELECT 'pk' FROM \"{TABLE}\""),
        ),
        (
            "a defined function on the left of a SET clause",
            format!("UPDATE \"{TABLE}\" SET size(n) = 2 WHERE pk = 'seed'"),
        ),
        (
            "a number run together with a word, in a projection",
            format!("SELECT 6_7 FROM \"{TABLE}\""),
        ),
    ] {
        let answered = refused(&router, case, &statement).await;
        assert_eq!(
            answered,
            parse_failure(EXPECTED_IDENTIFIER),
            "case {case:?} ({statement:?}): a token that is there and is no name earns the \
             identifier phrase, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn the_refused_statements_change_nothing_and_their_completions_are_served() {
    let router = seeded().await;

    // Nothing above wrote or removed anything: the seeded item is exactly as it was.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "seed"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        read["Item"],
        json!({"pk": {"S": "seed"}, "n": {"N": "1"}, "note": {"S": "kept"}}),
        "a refused statement changes nothing, got {read}"
    );

    // And the same statements, COMPLETED, are served — so the refusals above are the position
    // the text stopped at and not the shape of the statement.
    for (case, statement) in [
        (
            "the SELECT its source names a table in",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed'"),
        ),
        (
            "the SELECT with an ORDER BY on the key it names",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'seed' ORDER BY pk"),
        ),
        (
            "the INSERT its target names a table in",
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'written', 'n': 2}}"),
        ),
        (
            "the UPDATE its SET clause names an attribute in",
            format!("UPDATE \"{TABLE}\" SET n = 2 WHERE pk = 'seed'"),
        ),
        (
            "the DELETE its FROM clause names a table in",
            format!("DELETE FROM \"{TABLE}\" WHERE pk = 'written'"),
        ),
    ] {
        let (status, answered) =
            call(&router, "ExecuteStatement", json!({"Statement": &statement})).await;
        assert_eq!(
            status, 200,
            "case {case:?} ({statement:?}): expected the completed statement to be served, got \
             {status} with {answered}"
        );
    }

    // The write the completed statements made is readable back, and the one they removed is
    // gone: the served rows above did the work they state.
    let written = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "seed"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        written["Item"]["n"],
        json!({"N": "2"}),
        "the completed UPDATE must be readable back, got {written}"
    );
    let removed = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "written"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        removed.get("Item"),
        None::<&Value>,
        "the completed DELETE must have removed the item it named, got {removed}"
    );
}

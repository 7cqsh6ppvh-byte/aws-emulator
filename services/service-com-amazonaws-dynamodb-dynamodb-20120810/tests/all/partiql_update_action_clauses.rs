// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ACTION CLAUSES of a PartiQL `UPDATE`.
//!
//! One rule, over every surface that runs a statement: an `UPDATE`'s action clause states
//! exactly ONE action and the clause keyword is written again for each further action
//! (`SET a = 1 SET b = 2`, `REMOVE a REMOVE b`), so a comma standing after an action
//! separates nothing this grammar states — it is a token past the expression it follows,
//! and the WHOLE statement is refused before anything of it is applied. A comma where the
//! grammar DOES state one — inside a function's argument list, a list, a map, a bag, a
//! projection list — is read as the grammar states it.
//!
//! The tables span what the rule generalises over rather than one recorded statement: which
//! clause carries the comma (`SET`, `REMOVE`, the two mixed), how many actions the statement
//! states, WHERE the comma stands (between two actions, before the predicate, before the
//! `RETURNING` clause), which order the statement states its source in, how it spells its
//! keywords, and which surface runs it (`ExecuteStatement`, `BatchExecuteStatement`,
//! `ExecuteTransaction`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every statement below addresses, keyed by one string attribute.
const TABLE: &str = "clauses";

/// The key of the item the statements address.
const KEY: &str = "one";

/// AWS's sentence for a token past a complete expression: the fixed statement-defect
/// preamble plus the parser's fixed phrase for that position.
const UNEXPECTED_TOKEN: &str =
    "Statement wasn't well formed, can't be processed: Unexpected token after expression";

/// The item the fixture seeds, which every row starts from.
fn seeded_item() -> Value {
    json!({
        "pk": {"S": KEY},
        "a": {"N": "1"},
        "b": {"N": "2"},
        "note": {"S": "kept"},
        "l": {"L": [{"N": "1"}]},
        "ss": {"SS": ["x"]},
    })
}

/// An emulator holding the table, with the fixture item stored.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    reseed(&router).await;
    router
}

/// Put the fixture item back as it was seeded, so each row starts from one state.
async fn reseed(router: &MultiServiceRouter) {
    ok(
        router,
        "PutItem",
        json!({"TableName": TABLE, "Item": seeded_item()}),
    )
    .await;
}

/// The item stored under [`KEY`], or `Null` when that key holds none.
async fn stored(router: &MultiServiceRouter) -> Value {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": KEY}}, "ConsistentRead": true}),
    )
    .await;
    read.get("Item").cloned().unwrap_or(Value::Null)
}

/// The statements a comma after an action is written into, each with the case it covers.
///
/// The rows differ along which clause the comma follows, how many actions stand around it,
/// where it stands in the statement, which order the source is stated in, and how the
/// keywords are spelled.
fn comma_after_an_action() -> Vec<(&'static str, String)> {
    vec![
        (
            "two assignments separated by a comma",
            format!("UPDATE \"{TABLE}\" SET x = 'one', y = 'two' WHERE pk = '{KEY}'"),
        ),
        (
            "three assignments separated by commas",
            format!("UPDATE \"{TABLE}\" SET x = 1, y = 2, z = 3 WHERE pk = '{KEY}'"),
        ),
        (
            "two removals separated by a comma",
            format!("UPDATE \"{TABLE}\" REMOVE a, b WHERE pk = '{KEY}'"),
        ),
        (
            "a removal and an assignment separated by a comma",
            format!("UPDATE \"{TABLE}\" REMOVE a, x = 1 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma after the LAST action of a repeated keyword",
            format!("UPDATE \"{TABLE}\" SET x = 1 SET y = 2, z = 3 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma standing before the predicate",
            format!("UPDATE \"{TABLE}\" SET x = 1, WHERE pk = '{KEY}'"),
        ),
        (
            "a comma standing before the RETURNING clause",
            format!("UPDATE \"{TABLE}\" SET x = 1, RETURNING ALL NEW * WHERE pk = '{KEY}'"),
        ),
        (
            "a comma after an action whose value is a function call",
            format!(
                "UPDATE \"{TABLE}\" SET l = list_append(l, [2]), x = 1 WHERE pk = '{KEY}'"
            ),
        ),
        (
            "a comma after a removal of a document path",
            format!("UPDATE \"{TABLE}\" REMOVE l[0], note WHERE pk = '{KEY}'"),
        ),
        (
            "the source stated first, with a comma between the actions",
            format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1, y = 2"),
        ),
        (
            "keywords in lower case, with a comma between the actions",
            format!("update \"{TABLE}\" set x = 1, y = 2 where pk = '{KEY}'"),
        ),
    ]
}

/// RULE: a comma after an action is a token past the expression it follows, so the
/// statement is refused — 400 `ValidationException` with AWS's sentence for that position
/// — and the addressed item is left exactly as it stood.
#[tokio::test]
async fn a_comma_after_an_action_is_a_token_past_the_expression() {
    let router = seeded().await;

    for (case, statement) in comma_after_an_action() {
        let (status, answered) = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?} ({statement:?}): expected HTTP 400, got {status} with {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {case:?} ({statement:?}): expected a ValidationException, got {answered}"
        );
        assert_eq!(
            message(&answered),
            UNEXPECTED_TOKEN,
            "case {case:?} ({statement:?}): expected {UNEXPECTED_TOKEN:?}, got {answered}"
        );
        let held = stored(&router).await;
        assert_eq!(
            held,
            seeded_item(),
            "case {case:?} ({statement:?}): a refused statement applies nothing, got {held}"
        );
    }
}

/// RULE: the same comma is the same defect on the surfaces that run a statement in a LIST
/// — reported in the batch slot that carried it, and for the whole transaction naming the
/// slot — and neither applies anything.
#[tokio::test]
async fn the_same_comma_is_the_same_defect_in_a_batch_and_in_a_transaction() {
    let router = seeded().await;
    let listed = format!("UPDATE \"{TABLE}\" SET x = 1, y = 2 WHERE pk = '{KEY}'");
    let sound = format!("UPDATE \"{TABLE}\" SET x = 1 SET y = 2 WHERE pk = '{KEY}'");

    // A batch answers 200 and reports the defect in the slot that carried it; the slot
    // beside it is served, so the batch is not refused as a whole.
    let answered = ok(
        &router,
        "BatchExecuteStatement",
        json!({"Statements": [{"Statement": listed.clone()}, {"Statement": sound.clone()}]}),
    )
    .await;
    assert_eq!(
        answered["Responses"][0]["Error"]["Code"],
        json!("ValidationError"),
        "case a batch slot carrying the comma: expected the per-slot validation code, got \
         {answered}"
    );
    assert_eq!(
        answered["Responses"][0]["Error"]["Message"],
        json!(UNEXPECTED_TOKEN),
        "case a batch slot carrying the comma: expected {UNEXPECTED_TOKEN:?}, got {answered}"
    );
    assert_eq!(
        answered["Responses"][1].get("Error"),
        None,
        "case the slot beside it: a sound statement is served, got {answered}"
    );
    let after_batch = stored(&router).await;
    assert_eq!(
        after_batch["x"],
        json!({"N": "1"}),
        "case the slot beside it: its actions are applied, got {after_batch}"
    );

    // A transaction is refused as a WHOLE, naming the slot the statement stood in, and
    // applies nothing — the item still carries what the batch left.
    reseed(&router).await;
    let (status, refused) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [
            {"Statement": sound.clone()},
            {"Statement": listed.clone()},
        ]}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a transaction slot carrying the comma: expected HTTP 400, got {status} with \
         {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case a transaction slot carrying the comma: expected a ValidationException, got \
         {refused}"
    );
    assert_eq!(
        message(&refused),
        format!("Validation failed in TransactStatements[1]: {UNEXPECTED_TOKEN}"),
        "case a transaction slot carrying the comma: expected the slot-prefixed sentence, got \
         {refused}"
    );
    let after_transaction = stored(&router).await;
    assert_eq!(
        after_transaction,
        seeded_item(),
        "case a refused transaction: nothing of it is applied, got {after_transaction}"
    );
}

/// One statement the grammar states, with the attributes a later read must report.
struct ServedRow {
    case: &'static str,
    statement: String,
    /// The `(attribute, value)` pairs the stored item must carry afterwards; `Null` asserts
    /// the attribute is gone.
    expected: Vec<(&'static str, Value)>,
}

/// The statements that state their actions as this grammar does, each with what the
/// addressed item must carry afterwards.
///
/// The rows differ along how many actions the statement repeats the keyword for, which
/// keywords it repeats, the order it states its source in, and WHERE the commas the
/// grammar does state stand (a function's argument list, a list, a map, a bag).
fn served_table() -> Vec<ServedRow> {
    vec![
        ServedRow {
            case: "one assignment",
            statement: format!("UPDATE \"{TABLE}\" SET x = 'one' WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"S": "one"}))],
        },
        ServedRow {
            case: "two assignments, one clause keyword each",
            statement: format!("UPDATE \"{TABLE}\" SET x = 1 SET y = 2 WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "three assignments, one clause keyword each",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1 SET y = 2 SET z = 3 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("x", json!({"N": "1"})),
                ("y", json!({"N": "2"})),
                ("z", json!({"N": "3"})),
            ],
        },
        ServedRow {
            case: "two removals, one clause keyword each",
            statement: format!("UPDATE \"{TABLE}\" REMOVE a REMOVE b WHERE pk = '{KEY}'"),
            expected: vec![("a", Value::Null), ("b", Value::Null)],
        },
        ServedRow {
            case: "an assignment beside a removal",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 'set' REMOVE note WHERE pk = '{KEY}'"
            ),
            expected: vec![("x", json!({"S": "set"})), ("note", Value::Null)],
        },
        ServedRow {
            case: "the source stated first, with the keyword repeated",
            statement: format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1 SET y = 2"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "the commas of a function's argument list",
            statement: format!(
                "UPDATE \"{TABLE}\" SET l = list_append(l, [2, 3]) WHERE pk = '{KEY}'"
            ),
            expected: vec![("l", json!({"L": [{"N": "1"}, {"N": "2"}, {"N": "3"}]}))],
        },
        ServedRow {
            case: "the commas of a bag a set function takes",
            statement: format!(
                "UPDATE \"{TABLE}\" SET ss = set_add(ss, <<'y', 'z'>>) WHERE pk = '{KEY}'"
            ),
            expected: vec![("ss", json!({"SS": ["x", "y", "z"]}))],
        },
        ServedRow {
            case: "the commas of a map value",
            statement: format!(
                "UPDATE \"{TABLE}\" SET m = {{'one': 1, 'two': 2}} WHERE pk = '{KEY}'"
            ),
            expected: vec![("m", json!({"M": {"one": {"N": "1"}, "two": {"N": "2"}}}))],
        },
    ]
}

/// RULE: a clause per action states the write, so every action the statement writes is
/// applied and readable afterwards — while the commas the grammar does state, inside a
/// value or an argument list, are read as values.
#[tokio::test]
async fn a_clause_per_action_applies_every_action_it_states() {
    let router = seeded().await;

    for row in served_table() {
        reseed(&router).await;
        let answered = ok(
            &router,
            "ExecuteStatement",
            json!({"Statement": row.statement.clone()}),
        )
        .await;
        assert!(
            answered.get("Error").is_none(),
            "case {:?} ({:?}): expected the statement to be served, got {answered}",
            row.case,
            row.statement
        );
        let held = stored(&router).await;
        for (attribute, expected) in &row.expected {
            let mut actual = held[*attribute].clone();
            if let Some(members) = actual["SS"].as_array() {
                let mut sorted: Vec<Value> = members.clone();
                sorted.sort_by_key(ToString::to_string);
                actual = json!({"SS": sorted});
            }
            assert_eq!(
                &actual,
                expected,
                "case {:?} ({:?}): expected {attribute} {expected:?}, got {held}",
                row.case,
                row.statement
            );
        }
    }
}

/// RULE: the comma is refused for the UPDATE action list alone — the clauses the grammar
/// separates with commas elsewhere still read as lists.
#[tokio::test]
async fn the_commas_other_clauses_state_are_still_read() {
    let router = seeded().await;

    // A projection list, an INSERT's tuple, and a predicate's function arguments: each
    // carries a comma the grammar states, so each is served.
    let projected = ok(
        &router,
        "ExecuteStatement",
        json!({"Statement": format!("SELECT pk, a, b FROM \"{TABLE}\" WHERE pk = '{KEY}'")}),
    )
    .await;
    assert_eq!(
        projected["Items"][0],
        json!({"pk": {"S": KEY}, "a": {"N": "1"}, "b": {"N": "2"}}),
        "case a projection list: expected the three attributes it named, got {projected}"
    );

    ok(
        &router,
        "ExecuteStatement",
        json!({"Statement":
            format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': 'fresh', 'a': 1, 'b': 2}}")}),
    )
    .await;
    let inserted = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "fresh"}}}),
    )
    .await;
    assert_eq!(
        inserted["Item"],
        json!({"pk": {"S": "fresh"}, "a": {"N": "1"}, "b": {"N": "2"}}),
        "case an INSERT tuple: expected every entry it listed, got {inserted}"
    );

    let filtered = ok(
        &router,
        "ExecuteStatement",
        json!({"Statement":
            format!("SELECT pk FROM \"{TABLE}\" WHERE pk = '{KEY}' AND begins_with(note, 'k')")}),
    )
    .await;
    assert_eq!(
        filtered["Items"],
        json!([{"pk": {"S": KEY}}]),
        "case a predicate's argument list: expected the item it matched, got {filtered}"
    );
}

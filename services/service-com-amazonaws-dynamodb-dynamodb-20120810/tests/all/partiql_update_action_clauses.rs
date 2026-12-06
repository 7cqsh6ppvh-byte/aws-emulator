// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ACTION CLAUSES of a PartiQL `UPDATE`.
//!
//! One rule, over every surface that runs a statement: an action clause states ONE action —
//! a `SET` states one assignment, a `REMOVE` states one path — and a statement states a
//! further action by writing the clause keyword AGAIN (`SET x = 1 SET y = 2`,
//! `REMOVE a REMOVE b`). Nothing else joins two actions: an action is complete at the value
//! or the path it names, so text carrying on there with anything but another clause keyword,
//! the predicate or the `RETURNING` clause is a token past an expression the grammar reads no
//! further, and the WHOLE statement is refused for it — 400 `ValidationException` carrying
//! the parse-defect sentence — before any of its actions touches the item. The comma a SQL
//! habit puts between two actions is exactly such a token.
//!
//! The commas the grammar DOES state are untouched by that: a projection list, an `INSERT`'s
//! tuple, a list/map/bag literal and a function's argument list each carry commas that are
//! part of the value or clause they stand in, and are read as they always were.
//!
//! The tables span what the rule generalises over rather than one statement: where the comma
//! stands (between two assignments, between two paths, before the predicate, before the
//! `RETURNING` clause, at the end of the text, doubled, between actions of different kinds),
//! which order the statement states its source in, how it spells its keywords, how many
//! actions a statement states, what stands on an assignment's right-hand side (a scalar, a
//! list, a map and a bag literal, a call, arithmetic), which document an action names, and
//! which surface runs it (`ExecuteStatement`, `BatchExecuteStatement`, `ExecuteTransaction`).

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
        "l": {"L": [{"N": "1"}, {"N": "2"}]},
        "m": {"M": {"keep": {"N": "7"}}},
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

/// A set's members in one order, so a stored `SS` can be compared whatever order the store
/// reports it in.
fn sorted_members(value: &Value) -> Value {
    match value.get("SS").and_then(Value::as_array) {
        Some(members) => {
            let mut sorted: Vec<Value> = members.clone();
            sorted.sort_by_key(ToString::to_string);
            json!({"SS": sorted})
        }
        None => value.clone(),
    }
}

/// The statements that carry a token where an action clause is already complete, each with
/// the case it covers.
///
/// The rows differ along where that token stands and what it is: a comma between two
/// assignments, between two paths, before the predicate, before the `RETURNING` clause, at
/// the end of the text, doubled, between actions of different kinds; a bare name after a
/// complete assignment; and the same comma in the order that states the source first.
fn token_past_a_complete_action() -> Vec<(&'static str, String)> {
    vec![
        (
            "a comma between two assignments",
            format!("UPDATE \"{TABLE}\" SET x = 1, y = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma between three assignments",
            format!("UPDATE \"{TABLE}\" SET x = 1, y = 2, z = 3 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma between two paths of a removal",
            format!("UPDATE \"{TABLE}\" REMOVE a, b WHERE pk = '{KEY}'"),
        ),
        (
            "a comma between a list element and an attribute, both removed",
            format!("UPDATE \"{TABLE}\" REMOVE l[0], note WHERE pk = '{KEY}'"),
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
            "a comma ending the whole statement",
            format!("UPDATE \"{TABLE}\" SET x = 1,"),
        ),
        (
            "a comma ending a removal at the end of the statement",
            format!("UPDATE \"{TABLE}\" REMOVE a,"),
        ),
        (
            "two commas in a row",
            format!("UPDATE \"{TABLE}\" SET x = 1,, y = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma followed by the clause keyword again",
            format!("UPDATE \"{TABLE}\" SET x = 1, SET y = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "a comma followed by the other clause's keyword",
            format!("UPDATE \"{TABLE}\" SET x = 1, REMOVE b WHERE pk = '{KEY}'"),
        ),
        (
            "an assignment after a comma that follows a removal",
            format!("UPDATE \"{TABLE}\" REMOVE a, x = 1 WHERE pk = '{KEY}'"),
        ),
        (
            "a bare name after a complete assignment",
            format!("UPDATE \"{TABLE}\" SET x = 1 y = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "the source stated first, with a comma between two assignments",
            format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1, y = 2"),
        ),
        (
            "the source stated first, with a comma ending the text",
            format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1,"),
        ),
        (
            "keywords in lower case, with a comma between two assignments",
            format!("update \"{TABLE}\" set x = 1, y = 2 where pk = '{KEY}'"),
        ),
    ]
}

/// RULE: a token standing where an action clause is already complete — a comma above all —
/// is a token past an expression the grammar reads no further, so the statement is refused
/// (400 `ValidationException` with the parse-defect sentence) and the addressed item is left
/// exactly as it stood.
#[tokio::test]
async fn a_token_past_a_complete_action_refuses_the_whole_statement() {
    let router = seeded().await;

    for (case, statement) in token_past_a_complete_action() {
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

/// RULE: two actions naming the SAME document overlap, and that is a rule about the paths
/// rather than about the statement's form — a second clause keyword naming the path its
/// predecessor named is refused, and nothing of the statement is applied.
#[tokio::test]
async fn two_actions_may_not_name_the_same_document() {
    let router = seeded().await;
    let overlapping = "Two document paths overlap with each other; must remove or rewrite one \
                       of these paths; path one: [x], path two: [x]";

    for (case, statement) in [
        (
            "the same attribute assigned twice over two clause keywords",
            format!("UPDATE \"{TABLE}\" SET x = 1 SET x = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "the same attribute assigned and then removed",
            format!("UPDATE \"{TABLE}\" SET x = 1 REMOVE x WHERE pk = '{KEY}'"),
        ),
    ] {
        let (status, answered) = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str(), message(&answered)),
            (400, "ValidationException", overlapping.to_string()),
            "case {case:?} ({statement:?}): expected {overlapping:?}, got {status} with {answered}"
        );
        let held = stored(&router).await;
        assert_eq!(
            held,
            seeded_item(),
            "case {case:?} ({statement:?}): a refused statement applies nothing, got {held}"
        );
    }
}

/// RULE: the form of the action clauses is the same statement on the surfaces that run
/// statements in a LIST — the batch slot and the transaction — so a statement stating its
/// actions as this grammar does is served there too, and one carrying a token past a complete
/// action is the same defect there: reported in the slot that carried it in a batch, and
/// naming the slot and refusing the whole call in a transaction.
#[tokio::test]
async fn the_clause_form_is_the_same_in_a_batch_and_in_a_transaction() {
    let router = seeded().await;
    let stated = format!("UPDATE \"{TABLE}\" SET x = 1 SET y = 2 WHERE pk = '{KEY}'");
    let defective = format!("UPDATE \"{TABLE}\" SET x = 1, y = 2 WHERE pk = '{KEY}'");

    // A batch answers 200: the slot stating its actions as the grammar does applies both of
    // them, and the slot whose comma stands past a complete action reports the defect in that
    // slot alone.
    let answered = ok(
        &router,
        "BatchExecuteStatement",
        json!({"Statements": [{"Statement": stated.clone()}, {"Statement": defective.clone()}]}),
    )
    .await;
    assert_eq!(
        answered["Responses"][0].get("Error"),
        None,
        "case the batch slot stating two clauses: it is served, got {answered}"
    );
    assert_eq!(
        answered["Responses"][1]["Error"]["Code"],
        json!("ValidationError"),
        "case the batch slot whose comma stands past a complete action: expected the per-slot \
         validation code, got {answered}"
    );
    assert_eq!(
        answered["Responses"][1]["Error"]["Message"],
        json!(UNEXPECTED_TOKEN),
        "case the batch slot whose comma stands past a complete action: expected \
         {UNEXPECTED_TOKEN:?}, got {answered}"
    );
    let after_batch = stored(&router).await;
    assert_eq!(
        (after_batch["x"].clone(), after_batch["y"].clone()),
        (json!({"N": "1"}), json!({"N": "2"})),
        "case the batch slot stating two clauses: both its actions are applied, got {after_batch}"
    );

    // A transaction applies every action of every slot, all at once.
    reseed(&router).await;
    let (status, served) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [{"Statement": stated.clone()}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case a transaction slot stating two clauses: expected HTTP 200, got {status} with \
         {served}"
    );
    let after_transaction = stored(&router).await;
    assert_eq!(
        (
            after_transaction["x"].clone(),
            after_transaction["y"].clone()
        ),
        (json!({"N": "1"}), json!({"N": "2"})),
        "case a transaction slot stating two clauses: both its actions are applied, got \
         {after_transaction}"
    );

    // A transaction is refused as a WHOLE for the token past a complete action, naming the
    // slot the statement stood in, and applies nothing.
    reseed(&router).await;
    let (status, refused) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [
            {"Statement": stated.clone()},
            {"Statement": defective.clone()},
        ]}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a transaction slot whose comma stands past a complete action: expected HTTP 400, \
         got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case a transaction slot whose comma stands past a complete action: expected a \
         ValidationException, got {refused}"
    );
    assert_eq!(
        message(&refused),
        format!("Validation failed in TransactStatements[1]: {UNEXPECTED_TOKEN}"),
        "case a transaction slot whose comma stands past a complete action: expected the \
         slot-prefixed sentence, got {refused}"
    );
    let after_refusal = stored(&router).await;
    assert_eq!(
        after_refusal,
        seeded_item(),
        "case a refused transaction: nothing of it is applied, got {after_refusal}"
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
/// The rows differ along how many clauses each statement states, which kinds of action stand
/// beside each other, what the assignments' right-hand sides are (a scalar, a list, a map and
/// a bag literal, a call, arithmetic), which document an action names, the order the source is
/// stated in, and how the keywords are spelled.
fn served_table() -> Vec<ServedRow> {
    vec![
        ServedRow {
            case: "one assignment",
            statement: format!("UPDATE \"{TABLE}\" SET x = 'one' WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"S": "one"}))],
        },
        ServedRow {
            case: "two assignments, one clause keyword each",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 'one' SET y = 'two' WHERE pk = '{KEY}'"
            ),
            expected: vec![("x", json!({"S": "one"})), ("y", json!({"S": "two"}))],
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
            case: "a removal naming a list element beside one naming an attribute",
            statement: format!(
                "UPDATE \"{TABLE}\" REMOVE l[0] REMOVE note WHERE pk = '{KEY}'"
            ),
            expected: vec![("l", json!({"L": [{"N": "2"}]})), ("note", Value::Null)],
        },
        ServedRow {
            case: "assignments beside removals",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1 SET y = 2 REMOVE a REMOVE note WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("x", json!({"N": "1"})),
                ("y", json!({"N": "2"})),
                ("a", Value::Null),
                ("note", Value::Null),
            ],
        },
        ServedRow {
            case: "an assignment naming a map member beside one naming an attribute",
            statement: format!(
                "UPDATE \"{TABLE}\" SET m.deep = 'in' SET x = 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("m", json!({"M": {"keep": {"N": "7"}, "deep": {"S": "in"}}})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "a list, a map and a bag literal, each in its own clause",
            statement: format!(
                "UPDATE \"{TABLE}\" SET mixedlist = [1, 'a', true] \
                 SET mixedmap = {{'a':1,'b':'x'}} SET fresh = <<'p', 'q'>> WHERE pk = '{KEY}'"
            ),
            expected: vec![
                (
                    "mixedlist",
                    json!({"L": [{"N": "1"}, {"S": "a"}, {"BOOL": true}]}),
                ),
                ("mixedmap", json!({"M": {"a": {"N": "1"}, "b": {"S": "x"}}})),
                ("fresh", json!({"SS": ["p", "q"]})),
            ],
        },
        ServedRow {
            case: "a function call beside a scalar assignment",
            statement: format!(
                "UPDATE \"{TABLE}\" SET l = list_append(l, [3]) SET x = 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("l", json!({"L": [{"N": "1"}, {"N": "2"}, {"N": "3"}]})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "a set function beside a scalar assignment",
            statement: format!(
                "UPDATE \"{TABLE}\" SET ss = set_add(ss, <<'y', 'z'>>) SET x = 1 \
                 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("ss", json!({"SS": ["x", "y", "z"]})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "arithmetic in each of two clauses",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = a + 1 SET y = b - 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![("x", json!({"N": "2"})), ("y", json!({"N": "1"}))],
        },
        ServedRow {
            case: "the source stated first, with two clauses",
            statement: format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1 SET y = 2"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "keywords in lower case, with two clauses",
            statement: format!("update \"{TABLE}\" set x = 1 set y = 2 where pk = '{KEY}'"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "two clauses beside a RETURNING clause",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1 SET y = 2 WHERE pk = '{KEY}' RETURNING ALL NEW *"
            ),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
    ]
}

/// RULE: every action a statement states with its own clause keyword is applied and readable
/// afterwards — and the commas the grammar states inside a value or an argument list are
/// still read as part of that value.
#[tokio::test]
async fn every_action_a_statement_states_is_applied() {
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
            let actual = match held.get(*attribute) {
                Some(value) => sorted_members(value),
                None => Value::Null,
            };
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

/// RULE: because the refusal is of the WHOLE statement, an item a refused statement named
/// keeps every attribute it had — the attributes it was created with and the attributes an
/// earlier, accepted statement gave it — and a read after the refusal reports all of them.
#[tokio::test]
async fn an_item_a_refused_statement_named_keeps_every_attribute() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE,
               "Item": {"pk": {"S": "kept"}, "note": {"S": "seeded"}, "a": {"N": "1"}}}),
    )
    .await;
    // Two further attributes, written by a statement that states each of its actions as the
    // grammar does — so they are stored before the refused statement names them.
    ok(
        &router,
        "ExecuteStatement",
        json!({"Statement": format!(
            "UPDATE \"{TABLE}\" SET grown = 'one' SET also = 'two' WHERE pk = 'kept'"
        )}),
    )
    .await;
    let before = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "kept"}}, "ConsistentRead": true}),
    )
    .await["Item"]
        .clone();
    assert_eq!(
        before,
        json!({"pk": {"S": "kept"}, "note": {"S": "seeded"}, "a": {"N": "1"},
               "grown": {"S": "one"}, "also": {"S": "two"}}),
        "case the accepted statement: both its actions are stored, got {before}"
    );

    // Each statement below would take attributes away if any part of it ran. Every one is
    // refused, and the item is whole after each.
    for (case, statement) in [
        (
            "a removal of two attributes separated by a comma",
            format!("UPDATE \"{TABLE}\" REMOVE grown, also WHERE pk = 'kept'"),
        ),
        (
            "a removal of three attributes separated by commas",
            format!("UPDATE \"{TABLE}\" REMOVE grown, also, note WHERE pk = 'kept'"),
        ),
        (
            "an assignment and a removal separated by a comma",
            format!("UPDATE \"{TABLE}\" SET a = 2, REMOVE grown WHERE pk = 'kept'"),
        ),
        (
            "a removal whose comma ends the statement",
            format!("UPDATE \"{TABLE}\" REMOVE grown,"),
        ),
    ] {
        let (status, refused) = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            (status, message(&refused)),
            (400, UNEXPECTED_TOKEN.to_string()),
            "case {case:?} ({statement:?}): expected {UNEXPECTED_TOKEN:?}, got {status} with \
             {refused}"
        );
        let after = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "kept"}}, "ConsistentRead": true}),
        )
        .await["Item"]
            .clone();
        assert_eq!(
            after, before,
            "case {case:?} ({statement:?}): the refused statement took nothing away, expected \
             {before}, got {after}"
        );
    }
}

/// RULE: the comma lists of the OTHER clauses are read as they always were — a projection
/// list, an `INSERT`'s tuple, a function's argument list.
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

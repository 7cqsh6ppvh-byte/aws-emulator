// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ACTION CLAUSES of a PartiQL `UPDATE`.
//!
//! One rule, over every surface that runs a statement: an action clause states a
//! comma-separated LIST of actions of its OWN kind — the update-expression grammar the
//! clause is rendered into states its actions the same way (`SET a = :a, b = :b REMOVE c,
//! d`) — and the clause keyword may be written again to open a further list, so
//! `SET a = 1, b = 2`, `SET a = 1 SET b = 2` and `REMOVE a, b` all apply every action they
//! list, in the order they list them. A comma is followed by another action OF THAT
//! CLAUSE'S KIND, so a comma followed by anything else — the predicate, the `RETURNING`
//! clause, the end of the statement, a clause keyword, an action of the other kind — states
//! no action, and the WHOLE statement is refused before anything of it is applied.
//!
//! The tables span what the rule generalises over rather than one recorded statement: which
//! clause carries the comma (`SET`, `REMOVE`, the two beside each other), how many actions
//! the list states, what stands on an assignment's right-hand side (a scalar, a list, a map
//! and a bag literal, a call, arithmetic), which document an action names (an attribute, a
//! map member, a list element), which order the statement states its source in, how it
//! spells its keywords, and which surface runs it (`ExecuteStatement`,
//! `BatchExecuteStatement`, `ExecuteTransaction`).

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

/// The same preamble over the phrase for one of the dialect's KEYWORDS standing where only
/// an action may stand.
const UNEXPECTED_KEYWORD: &str = "Statement wasn't well formed, can't be processed: Unexpected keyword";

/// The same preamble over the phrase for a position the statement spells no token at all at.
const UNEXPECTED_TERM: &str = "Statement wasn't well formed, can't be processed: Unexpected term";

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

/// The statements a comma stands in that opens NO further action, each with the case it
/// covers and the whole sentence it must earn.
///
/// The rows differ along what follows the comma — the predicate, the `RETURNING` clause, the
/// end of the statement, the clause keyword again, the other clause's keyword, another
/// comma, an action of the other kind — and along which clause carried it.
fn comma_opening_no_action() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "a comma standing before the predicate",
            format!("UPDATE \"{TABLE}\" SET x = 1, WHERE pk = '{KEY}'"),
            UNEXPECTED_KEYWORD,
        ),
        (
            "a comma standing before the RETURNING clause",
            format!("UPDATE \"{TABLE}\" SET x = 1, RETURNING ALL NEW * WHERE pk = '{KEY}'"),
            UNEXPECTED_KEYWORD,
        ),
        (
            "a comma ending a removal list before the predicate",
            format!("UPDATE \"{TABLE}\" REMOVE a, WHERE pk = '{KEY}'"),
            UNEXPECTED_KEYWORD,
        ),
        (
            "a comma followed by the clause keyword again",
            format!("UPDATE \"{TABLE}\" SET x = 1, SET y = 2 WHERE pk = '{KEY}'"),
            UNEXPECTED_KEYWORD,
        ),
        (
            "a comma followed by the other clause's keyword",
            format!("UPDATE \"{TABLE}\" SET x = 1, REMOVE b WHERE pk = '{KEY}'"),
            UNEXPECTED_KEYWORD,
        ),
        (
            "a comma ending the whole statement",
            format!("UPDATE \"{TABLE}\" SET x = 1,"),
            UNEXPECTED_TERM,
        ),
        (
            "a comma ending a removal list at the end of the statement",
            format!("UPDATE \"{TABLE}\" REMOVE a,"),
            UNEXPECTED_TERM,
        ),
        (
            "two commas in a row",
            format!("UPDATE \"{TABLE}\" SET x = 1,, y = 2 WHERE pk = '{KEY}'"),
            "Statement wasn't well formed, can't be processed: Expected identifier for simple path",
        ),
        (
            "an assignment standing in a list of removals",
            format!("UPDATE \"{TABLE}\" REMOVE a, x = 1 WHERE pk = '{KEY}'"),
            UNEXPECTED_TOKEN,
        ),
        (
            "the source stated first, with a comma opening no action",
            format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1,"),
            UNEXPECTED_TERM,
        ),
    ]
}

/// RULE: a comma that opens no action of its clause's kind states nothing this grammar
/// reads, so the statement is refused — 400 `ValidationException` with the sentence for
/// that position — and the addressed item is left exactly as it stood.
#[tokio::test]
async fn a_comma_that_opens_no_action_refuses_the_whole_statement() {
    let router = seeded().await;

    for (case, statement, expected) in comma_opening_no_action() {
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
            expected,
            "case {case:?} ({statement:?}): expected {expected:?}, got {answered}"
        );
        let held = stored(&router).await;
        assert_eq!(
            held,
            seeded_item(),
            "case {case:?} ({statement:?}): a refused statement applies nothing, got {held}"
        );
    }
}

/// RULE: two actions of one clause naming the SAME document overlap, whichever way the
/// statement lists them — the list goes through the rule a repeated clause keyword does.
#[tokio::test]
async fn two_actions_of_one_list_may_not_name_the_same_document() {
    let router = seeded().await;
    let overlapping = "Two document paths overlap with each other; must remove or rewrite one \
                       of these paths; path one: [x], path two: [x]";

    for (case, statement) in [
        (
            "the same attribute assigned twice in one comma list",
            format!("UPDATE \"{TABLE}\" SET x = 1, x = 2 WHERE pk = '{KEY}'"),
        ),
        (
            "the same attribute assigned twice over two clause keywords",
            format!("UPDATE \"{TABLE}\" SET x = 1 SET x = 2 WHERE pk = '{KEY}'"),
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

/// RULE: the same comma list is the same statement on the surfaces that run statements in a
/// LIST — served in the batch slot and inside the transaction — and a comma that opens no
/// action is the same defect there, reported in the slot that carried it and, for a
/// transaction, naming the slot and refusing the whole call.
#[tokio::test]
async fn a_comma_list_runs_the_same_in_a_batch_and_in_a_transaction() {
    let router = seeded().await;
    let listed = format!("UPDATE \"{TABLE}\" SET x = 1, y = 2 WHERE pk = '{KEY}'");
    let defective = format!("UPDATE \"{TABLE}\" SET x = 1, WHERE pk = '{KEY}'");

    // A batch answers 200: the slot carrying the list applies both its actions, and the
    // slot whose comma opens no action reports the defect in that slot alone.
    let answered = ok(
        &router,
        "BatchExecuteStatement",
        json!({"Statements": [{"Statement": listed.clone()}, {"Statement": defective.clone()}]}),
    )
    .await;
    assert_eq!(
        answered["Responses"][0].get("Error"),
        None,
        "case the batch slot carrying the comma list: it is served, got {answered}"
    );
    assert_eq!(
        answered["Responses"][1]["Error"]["Code"],
        json!("ValidationError"),
        "case the batch slot whose comma opens no action: expected the per-slot validation \
         code, got {answered}"
    );
    assert_eq!(
        answered["Responses"][1]["Error"]["Message"],
        json!(UNEXPECTED_KEYWORD),
        "case the batch slot whose comma opens no action: expected {UNEXPECTED_KEYWORD:?}, got \
         {answered}"
    );
    let after_batch = stored(&router).await;
    assert_eq!(
        (after_batch["x"].clone(), after_batch["y"].clone()),
        (json!({"N": "1"}), json!({"N": "2"})),
        "case the batch slot carrying the comma list: both its actions are applied, got \
         {after_batch}"
    );

    // A transaction applies every action of every slot's list, all at once.
    reseed(&router).await;
    let (status, served) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [{"Statement": listed.clone()}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case a transaction slot carrying the comma list: expected HTTP 200, got {status} with \
         {served}"
    );
    let after_transaction = stored(&router).await;
    assert_eq!(
        (
            after_transaction["x"].clone(),
            after_transaction["y"].clone()
        ),
        (json!({"N": "1"}), json!({"N": "2"})),
        "case a transaction slot carrying the comma list: both its actions are applied, got \
         {after_transaction}"
    );

    // A transaction is refused as a WHOLE for the comma that opens no action, naming the
    // slot the statement stood in, and applies nothing.
    reseed(&router).await;
    let (status, refused) = call(
        &router,
        "ExecuteTransaction",
        json!({"TransactStatements": [
            {"Statement": listed.clone()},
            {"Statement": defective.clone()},
        ]}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a transaction slot whose comma opens no action: expected HTTP 400, got {status} \
         with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case a transaction slot whose comma opens no action: expected a ValidationException, \
         got {refused}"
    );
    assert_eq!(
        message(&refused),
        format!("Validation failed in TransactStatements[1]: {UNEXPECTED_KEYWORD}"),
        "case a transaction slot whose comma opens no action: expected the slot-prefixed \
         sentence, got {refused}"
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
/// The rows differ along how many actions each list states, whether the list or a repeated
/// clause keyword states them, which kinds of action stand beside each other, what the
/// assignments' right-hand sides are (a scalar, a list, a map and a bag literal, a call,
/// arithmetic), which document an action names, the order the source is stated in, and how
/// the keywords are spelled.
fn served_table() -> Vec<ServedRow> {
    vec![
        ServedRow {
            case: "one assignment",
            statement: format!("UPDATE \"{TABLE}\" SET x = 'one' WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"S": "one"}))],
        },
        ServedRow {
            case: "two assignments separated by a comma",
            statement: format!("UPDATE \"{TABLE}\" SET x = 'one', y = 'two' WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"S": "one"})), ("y", json!({"S": "two"}))],
        },
        ServedRow {
            case: "three assignments separated by commas",
            statement: format!("UPDATE \"{TABLE}\" SET x = 1, y = 2, z = 3 WHERE pk = '{KEY}'"),
            expected: vec![
                ("x", json!({"N": "1"})),
                ("y", json!({"N": "2"})),
                ("z", json!({"N": "3"})),
            ],
        },
        ServedRow {
            case: "two assignments, one clause keyword each",
            statement: format!("UPDATE \"{TABLE}\" SET x = 1 SET y = 2 WHERE pk = '{KEY}'"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "a comma list opened by a repeated clause keyword",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1 SET y = 2, z = 3 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("x", json!({"N": "1"})),
                ("y", json!({"N": "2"})),
                ("z", json!({"N": "3"})),
            ],
        },
        ServedRow {
            case: "two removals separated by a comma",
            statement: format!("UPDATE \"{TABLE}\" REMOVE a, b WHERE pk = '{KEY}'"),
            expected: vec![("a", Value::Null), ("b", Value::Null)],
        },
        ServedRow {
            case: "two removals, one clause keyword each",
            statement: format!("UPDATE \"{TABLE}\" REMOVE a REMOVE b WHERE pk = '{KEY}'"),
            expected: vec![("a", Value::Null), ("b", Value::Null)],
        },
        ServedRow {
            case: "a removal list naming a list element and an attribute",
            statement: format!("UPDATE \"{TABLE}\" REMOVE l[0], note WHERE pk = '{KEY}'"),
            expected: vec![("l", json!({"L": [{"N": "2"}]})), ("note", Value::Null)],
        },
        ServedRow {
            case: "a list of assignments beside a list of removals",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1, y = 2 REMOVE a, note WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("x", json!({"N": "1"})),
                ("y", json!({"N": "2"})),
                ("a", Value::Null),
                ("note", Value::Null),
            ],
        },
        ServedRow {
            case: "an assignment naming a map member inside a list",
            statement: format!(
                "UPDATE \"{TABLE}\" SET m.deep = 'in', x = 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("m", json!({"M": {"keep": {"N": "7"}, "deep": {"S": "in"}}})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "a list, a map and a bag literal in one comma list",
            statement: format!(
                "UPDATE \"{TABLE}\" SET mixedlist = [1, 'a', true], mixedmap = {{'a':1,'b':'x'}}, \
                 fresh = <<'p', 'q'>> WHERE pk = '{KEY}'"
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
            case: "a function call inside a comma list",
            statement: format!(
                "UPDATE \"{TABLE}\" SET l = list_append(l, [3]), x = 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("l", json!({"L": [{"N": "1"}, {"N": "2"}, {"N": "3"}]})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "a set function inside a comma list",
            statement: format!(
                "UPDATE \"{TABLE}\" SET ss = set_add(ss, <<'y', 'z'>>), x = 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![
                ("ss", json!({"SS": ["x", "y", "z"]})),
                ("x", json!({"N": "1"})),
            ],
        },
        ServedRow {
            case: "arithmetic on both sides of a comma",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = a + 1, y = b - 1 WHERE pk = '{KEY}'"
            ),
            expected: vec![("x", json!({"N": "2"})), ("y", json!({"N": "1"}))],
        },
        ServedRow {
            case: "the source stated first, with a comma list",
            statement: format!("FROM \"{TABLE}\" WHERE pk = '{KEY}' SET x = 1, y = 2"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "keywords in lower case, with a comma list",
            statement: format!("update \"{TABLE}\" set x = 1, y = 2 where pk = '{KEY}'"),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
        ServedRow {
            case: "a comma list beside a RETURNING clause",
            statement: format!(
                "UPDATE \"{TABLE}\" SET x = 1, y = 2 WHERE pk = '{KEY}' RETURNING ALL NEW *"
            ),
            expected: vec![("x", json!({"N": "1"})), ("y", json!({"N": "2"}))],
        },
    ]
}

/// RULE: every action a clause lists is applied and readable afterwards, whether the list
/// states them with commas or the clause keyword states them again — and the commas the
/// grammar states inside a value or an argument list are still read as part of that value.
#[tokio::test]
async fn every_action_a_clause_lists_is_applied() {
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

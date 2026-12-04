// SPDX-License-Identifier: CC0-1.0

//! What a comma-separated action list of a PartiQL `UPDATE` WRITES, driven end to end over
//! the wire on every surface that runs a statement.
//!
//! RULE under test: an action clause states a list of actions of its own kind, so a `SET`
//! clause listing N assignments applies all N — each value stored under the type the value
//! itself has, whatever stands beside it in the list — and the same list writes the same item
//! whichever surface runs the statement (`ExecuteStatement`, `BatchExecuteStatement`,
//! `ExecuteTransaction`). The list is a form of the statement and not a type rule: the
//! refusals about a value's CONTENTS hold inside a list exactly as they hold alone, and a
//! refused statement writes none of its actions.
//!
//! The suite beside this one (`partiql_update_action_clauses`) pins which commas the grammar
//! reads and which it refuses; what is pinned HERE is the ITEM a list that is read leaves —
//! how many actions it carries, which types they write, and that all three surfaces agree.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every statement below addresses, keyed by one string attribute.
const TABLE: &str = "actionlists";

/// The key of the item the statements address.
const KEY: &str = "p1";

/// The item the fixture seeds: the string set the type rules below are stated about, and two
/// numbers for the arithmetic a list may carry.
fn seeded_item() -> Value {
    json!({
        "pk": {"S": KEY},
        "goodset": {"SS": ["x", "y"]},
        "n": {"N": "1"},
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

/// The item stored under [`KEY`].
async fn stored(router: &MultiServiceRouter) -> Value {
    ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": KEY}}, "ConsistentRead": true}),
    )
    .await["Item"]
        .clone()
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

/// One assignment a list may carry: the text the statement spells, and the attribute and
/// stored value it writes.
struct Assignment {
    text: &'static str,
    attribute: &'static str,
    stored: fn() -> Value,
}

/// The assignments the lists below are built from, one per kind of right-hand side the
/// grammar reads: a number, a string, a boolean, a list literal whose members are of
/// different types, a map literal, a bag literal (a set), a call, and arithmetic over a
/// stored attribute.
fn assignments() -> Vec<Assignment> {
    vec![
        Assignment {
            text: "num = 42",
            attribute: "num",
            stored: || json!({"N": "42"}),
        },
        Assignment {
            text: "word = 'hello'",
            attribute: "word",
            stored: || json!({"S": "hello"}),
        },
        Assignment {
            text: "flag = true",
            attribute: "flag",
            stored: || json!({"BOOL": true}),
        },
        Assignment {
            text: "mixedlist = [1, 'a', true]",
            attribute: "mixedlist",
            stored: || json!({"L": [{"N": "1"}, {"S": "a"}, {"BOOL": true}]}),
        },
        Assignment {
            text: "mixedmap = {'a':1,'b':'x'}",
            attribute: "mixedmap",
            stored: || json!({"M": {"a": {"N": "1"}, "b": {"S": "x"}}}),
        },
        Assignment {
            text: "freshset = <<'p', 'q'>>",
            attribute: "freshset",
            stored: || json!({"SS": ["p", "q"]}),
        },
        Assignment {
            text: "goodset = set_add(goodset, <<'z'>>)",
            attribute: "goodset",
            stored: || json!({"SS": ["x", "y", "z"]}),
        },
        Assignment {
            text: "tally = n + 2",
            attribute: "tally",
            stored: || json!({"N": "3"}),
        },
    ]
}

/// The statement whose `SET` clause lists the FIRST `count` of [`assignments`].
fn listing(count: usize) -> String {
    let listed: Vec<&str> = assignments()
        .iter()
        .take(count)
        .map(|assignment| assignment.text)
        .collect();
    format!(
        "UPDATE \"{TABLE}\" SET {} WHERE pk = '{KEY}'",
        listed.join(", ")
    )
}

/// Run `statement` on one surface, and answer the HTTP status and body it came back with.
async fn on_surface(
    router: &MultiServiceRouter,
    surface: &str,
    statement: &str,
) -> (u16, Value) {
    let request = match surface {
        "ExecuteStatement" => json!({"Statement": statement}),
        "BatchExecuteStatement" => json!({"Statements": [{"Statement": statement}]}),
        "ExecuteTransaction" => json!({"TransactStatements": [{"Statement": statement}]}),
        other => panic!("no surface named {other}"),
    };
    call(router, surface, request).await
}

/// RULE: a `SET` clause listing N assignments applies every one of them, each under its own
/// type — for every length of list from one action up to one of every kind the grammar reads.
#[tokio::test]
async fn a_set_list_applies_every_assignment_it_states() {
    let router = seeded().await;
    let all = assignments();

    for count in 1..=all.len() {
        reseed(&router).await;
        let statement = listing(count);
        let (status, answered) =
            on_surface(&router, "ExecuteStatement", &statement).await;
        assert_eq!(
            status, 200,
            "case a list of {count} assignment(s) ({statement:?}): expected HTTP 200, got \
             {status} with {answered}"
        );
        let held = stored(&router).await;
        for assignment in all.iter().take(count) {
            let actual = held
                .get(assignment.attribute)
                .map_or(Value::Null, sorted_members);
            assert_eq!(
                actual,
                (assignment.stored)(),
                "case a list of {count} assignment(s) ({statement:?}): expected {} {:?}, got \
                 {held}",
                assignment.attribute,
                (assignment.stored)()
            );
        }
        // The actions the list does NOT state are not written by it.
        for assignment in all.iter().skip(count) {
            if assignment.attribute == "goodset" {
                continue;
            }
            assert_eq!(
                held.get(assignment.attribute),
                None,
                "case a list of {count} assignment(s) ({statement:?}): it writes no {}, got \
                 {held}",
                assignment.attribute
            );
        }
    }
}

/// RULE: the same list writes the same item on every surface that runs a statement.
#[tokio::test]
async fn every_surface_writes_the_same_item_for_one_list() {
    let router = seeded().await;
    let all = assignments();
    let statement = listing(all.len());

    for surface in [
        "ExecuteStatement",
        "BatchExecuteStatement",
        "ExecuteTransaction",
    ] {
        reseed(&router).await;
        let (status, answered) = on_surface(&router, surface, &statement).await;
        assert_eq!(
            status, 200,
            "case {surface} running the list: expected HTTP 200, got {status} with {answered}"
        );
        assert_eq!(
            answered["Responses"][0].get("Error"),
            None,
            "case {surface} running the list: expected no per-slot error, got {answered}"
        );
        let held = stored(&router).await;
        for assignment in &all {
            let actual = held
                .get(assignment.attribute)
                .map_or(Value::Null, sorted_members);
            assert_eq!(
                actual,
                (assignment.stored)(),
                "case {surface} running the list: expected {} {:?}, got {held}",
                assignment.attribute,
                (assignment.stored)()
            );
        }
    }
}

/// RULE: what a SET's members may be is a rule about the VALUE and not about the list, so a
/// bag whose members are of different types, and a set function given a member of another
/// type, are refused inside a list exactly as they are refused alone — and the list's other
/// actions are not written either.
#[tokio::test]
async fn a_value_the_type_rules_refuse_is_refused_inside_a_list() {
    let router = seeded().await;
    const MIXED_BAG: &str =
        "Unsupported data type in Bag. DynamoDB only supports either numbers or strings in bags";
    const WRONG_OPERAND: &str = "An operand in the update expression has an incorrect data type";

    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a bag literal mixing a number and a string, alone",
            format!("UPDATE \"{TABLE}\" SET goodset = <<1, 'z'>> WHERE pk = '{KEY}'"),
            MIXED_BAG,
        ),
        (
            "a bag literal mixing a number and a string, inside a list",
            format!(
                "UPDATE \"{TABLE}\" SET num = 1, goodset = <<1, 'z'>> WHERE pk = '{KEY}'"
            ),
            MIXED_BAG,
        ),
        (
            "a number added to a string set, alone",
            format!(
                "UPDATE \"{TABLE}\" SET goodset = set_add(goodset, <<5>>) WHERE pk = '{KEY}'"
            ),
            WRONG_OPERAND,
        ),
        (
            "a number added to a string set, inside a list",
            format!(
                "UPDATE \"{TABLE}\" SET num = 1, goodset = set_add(goodset, <<5>>) \
                 WHERE pk = '{KEY}'"
            ),
            WRONG_OPERAND,
        ),
    ];

    for (case, statement, expected) in rows {
        reseed(&router).await;
        let (status, answered) = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str(), message(&answered)),
            (400, "ValidationException", expected.to_string()),
            "case {case:?} ({statement:?}): expected {expected:?}, got {status} with {answered}"
        );
        let held = stored(&router).await;
        assert_eq!(
            held,
            seeded_item(),
            "case {case:?} ({statement:?}): a refused statement writes nothing, got {held}"
        );
    }
}

/// RULE: a statement that MINTS an item carries its values as one tuple, and a bag literal
/// in it stores a set — the value forms a list of assignments writes are the same forms an
/// `INSERT` writes, so an inserted item reads back with the same types.
#[tokio::test]
async fn an_insert_carries_the_same_value_forms_a_set_list_does() {
    let router = seeded().await;

    let (status, answered) = call(
        &router,
        "ExecuteStatement",
        json!({"Statement": format!(
            "INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'goodset': <<'x', 'y'>>, \
             'mixedlist': [1, 'a', true]}}"
        ), "Parameters": [{"S": "minted"}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case an INSERT carrying a bag and a list literal: expected HTTP 200, got {status} with \
         {answered}"
    );
    let inserted = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "minted"}}, "ConsistentRead": true}),
    )
    .await["Item"]
        .clone();
    assert_eq!(
        sorted_members(&inserted["goodset"]),
        json!({"SS": ["x", "y"]}),
        "case an INSERT carrying a bag literal: expected the string set it spelled, got \
         {inserted}"
    );
    assert_eq!(
        inserted["mixedlist"],
        json!({"L": [{"N": "1"}, {"S": "a"}, {"BOOL": true}]}),
        "case an INSERT carrying a list literal: expected the per-element types it spelled, got \
         {inserted}"
    );
}

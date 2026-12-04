// SPDX-License-Identifier: CC0-1.0

//! The NAME a value-operand refusal publishes for the domain the operand was held to, and
//! the vocabulary it spells the operand's type in.
//!
//! RULE: a value operand of an update action that is outside the closed set of types that
//! action accepts is refused `400 ValidationException` naming the OPERATOR the expression
//! wrote, the operand's own type in ONE vocabulary — the NAME the data model gives that
//! `AttributeValue` type (`Binary` for "An attribute of type Binary", written as the one
//! word its target shape is named by), whichever set the clause names — and the
//! value-operand type set the operand's own TYPE names: the ADD-operand set for a NUMBER or
//! a STRING, whichever operator refused it, and otherwise the set the refusing operator's
//! own domain is published under. The clause is a statement about the REQUEST, so it does
//! not depend on what the addressed item holds, on whether it exists, or on which surface
//! carried the expression.
//!
//! The two actions still accept different types — "The ADD action only supports Number and
//! set data types" and "The DELETE action only supports set data types"
//! (`smithy_query(query="doc", shape="com.amazonaws.dynamodb#UpdateItemInput",
//! member="UpdateExpression")`) — which is WHICH operands are refused; which set a refusal
//! names is the recorded behaviour above, keyed by the operand's type.
//!
//! Driven as a table over the two operators, every `AttributeValue` type each one refuses,
//! the state of the addressed item (an item that exists, and a key no item is stored
//! under), and both surfaces that read an `UpdateExpression`. The whole-message table over
//! that closure is `tests/all/update_operand_type_sets.rs`; what this suite pins is the set
//! name and the vocabulary, which is one fact of every clause in it.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row addresses: one string partition key.
const TABLE: &str = "ValueOperandTypeSet";

/// The key the seeded item is stored under.
fn key() -> Value {
    json!({"pk": {"S": "stored"}})
}

/// A key no item is stored under.
fn empty_key() -> Value {
    json!({"pk": {"S": "nothing"}})
}

/// The name of the domain of the types that may be an `ADD` operand, which a clause names
/// for an operand whose own type names it whichever operator refused it.
const ADD_TYPE_SET: &str = "ALLOWED_FOR_ADD_OPERAND";

/// The name of the domain of the types that may be a `DELETE` operand, which a `DELETE`
/// clause names for every other type outside that domain.
const DELETE_TYPE_SET: &str = "ALLOWED_FOR_DELETE_OPERAND";

/// A table holding one item that carries a number and a string set, so a row addresses a
/// path its operator could be applied to and is refused for its OPERAND alone.
async fn seeded() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {
            "pk": {"S": "stored"},
            "n": {"N": "7"},
            "ss": {"SS": ["a"]},
        }}),
    )
    .await;
    router
}

/// Every `AttributeValue` type `operator` does NOT accept, as `(the type name a clause
/// spells it with, whether a clause about it names the ADD-operand set, a value of that
/// type)`.
///
/// From the union's own member list (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#AttributeValue")`) less the types the action's documented
/// domain admits: `ADD` takes a number and the three set types, `DELETE` the three set
/// types, so a number is refused by `DELETE` alone.
fn refused_types(operator: &str) -> Vec<(&'static str, bool, Value)> {
    let mut refused: Vec<(&'static str, bool, Value)> = vec![
        ("String", true, json!({"S": "text"})),
        ("Binary", false, json!({"B": "AQI="})),
        ("Map", false, json!({"M": {"inner": {"S": "v"}}})),
        ("List", false, json!({"L": [{"S": "v"}]})),
        ("Null", false, json!({"NULL": true})),
        ("Boolean", false, json!({"BOOL": true})),
    ];
    if operator == "DELETE" {
        refused.push(("Number", true, json!({"N": "3"})));
    }
    refused
}

/// The clause such an operand earns, without the envelope the operation counts it in.
fn expected_clause(operator: &str, operand_type: &str, names_the_add_set: bool) -> String {
    let type_set = if operator == "ADD" || names_the_add_set {
        ADD_TYPE_SET
    } else {
        DELETE_TYPE_SET
    };
    format!(
        "Incorrect operand type for operator or function; operator: {operator}, operand type: \
         {operand_type}, typeSet: {type_set}"
    )
}

#[tokio::test]
async fn the_type_set_a_refused_value_operand_names_follows_its_own_type() {
    let router = seeded().await;

    for operator in ["ADD", "DELETE"] {
        // A path the operator COULD be applied to, so a row is refused for its operand's
        // type and for nothing else: the stored number for `ADD`, the stored set for both.
        let path = if operator == "ADD" { "n" } else { "ss" };
        for (operand_type, names_the_add_set, operand) in refused_types(operator) {
            // The same operand against an item that exists and against a key no item is
            // stored under: the clause is about the request, so both state it.
            for (item, addressed) in [("a stored item", key()), ("no item at all", empty_key())] {
                let case =
                    format!("{operator} {path} an operand of type {operand_type} over {item}");
                let (status, body) = call(
                    &router,
                    "UpdateItem",
                    json!({
                        "TableName": TABLE,
                        "Key": addressed,
                        "UpdateExpression": format!("{operator} {path} :v"),
                        "ExpressionAttributeValues": {":v": operand.clone()},
                    }),
                )
                .await;
                let expected = format!(
                    "1 validation error detected: Invalid UpdateExpression: {}",
                    expected_clause(operator, operand_type, names_the_add_set)
                );
                assert_eq!(
                    (status, error_code(&body).as_str(), message(&body)),
                    (400, "ValidationException", expected.clone()),
                    "case {case:?}: expected {expected:?}, got {status} with {body}"
                );
            }
        }
    }

    // Nothing was written by any refused row: the stored values stand and the empty key
    // still holds no item.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": key(), "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        (read["Item"]["n"].clone(), read["Item"]["ss"].clone()),
        (json!({"N": "7"}), json!({"SS": ["a"]})),
        "case a refused operand: the stored values are untouched, got {read}"
    );
    let absent = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": empty_key(), "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        absent.get("Item"),
        None,
        "case a refused operand: no item is created, got {absent}"
    );
}

#[tokio::test]
async fn the_type_set_does_not_depend_on_the_surface_that_carried_the_expression() {
    let router = seeded().await;

    // The transactional write reads the same expression through the same reader, so it
    // states the same clause — carried by the CANCELLATION REASON of the action that
    // stated it. One row per operator, each given a type that operator refuses, including
    // both sets a `DELETE` clause can name.
    for (operator, operand_type, names_the_add_set, expression, operand) in [
        ("ADD", "String", true, "ADD n :v", json!({"S": "x"})),
        ("DELETE", "Number", true, "DELETE ss :v", json!({"N": "3"})),
        ("DELETE", "String", true, "DELETE ss :v", json!({"S": "x"})),
        (
            "DELETE",
            "List",
            false,
            "DELETE ss :v",
            json!({"L": [{"S": "v"}]}),
        ),
    ] {
        let case = format!("a transactional {operator} of a {operand_type}");
        let (status, body) = call(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [{"Update": {
                "TableName": TABLE,
                "Key": key(),
                "UpdateExpression": expression,
                "ExpressionAttributeValues": {":v": operand},
            }}]}),
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&body).as_str(),
                body["CancellationReasons"][0]["Code"].as_str(),
            ),
            (400, "TransactionCanceledException", Some("ValidationError")),
            "case {case:?}: expected the action cancelled, got {status} with {body}"
        );
        let stated = body["CancellationReasons"][0]["Message"]
            .as_str()
            .unwrap_or("<no reason>")
            .to_string();
        let clause = expected_clause(operator, operand_type, names_the_add_set);
        assert!(
            stated.contains(&clause),
            "case {case:?}: expected {clause:?}, got {stated:?}"
        );
    }
}

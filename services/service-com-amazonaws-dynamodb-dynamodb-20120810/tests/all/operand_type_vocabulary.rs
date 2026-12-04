// SPDX-License-Identifier: CC0-1.0

//! The VOCABULARY a value-operand refusal spells the operand's type in.
//!
//! Every call goes over the wire through the same `MultiServiceRouter` the emulator's front
//! doors use, so what is asserted is what an SDK client sees.
//!
//! RULE: the clause an update operator earns for an operand of a type it cannot take —
//! `Incorrect operand type for operator or function; operator: <OP>, operand type: <TYPE>,
//! typeSet: <SET>` — spells `<TYPE>` as the type's own name in UPPER case (`BOOL` for a
//! boolean, `STRING` for a string, `LIST` for a list, `NULL` for a null), never in the
//! mixed-case wording the model's member documentation uses for that type
//! (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#AttributeValue")`). The
//! vocabulary is a property of THIS clause: the sibling clause about an operand a FUNCTION
//! cannot take (`operator or function: begins_with, operand type: M`) keeps the union member
//! tag, so the two are not one rendering.
//!
//! The rows span every `AttributeValue` type an update operator refuses, both operators, and
//! both surfaces that read an `UpdateExpression` — `UpdateItem` and the transactional write,
//! which share one expression reader.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row addresses: one string partition key.
const TABLE: &str = "OperandVocabulary";

/// The item every row addresses.
fn key() -> Value {
    json!({"pk": {"S": "k1"}})
}

/// A table holding one item that carries a number and a string set, so a row addresses a path
/// its operator could be applied to and is refused for its OPERAND alone.
async fn seeded() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {
            "pk": {"S": "k1"},
            "n": {"N": "1"},
            "ss": {"SS": ["a"]},
        }}),
    )
    .await;
    router
}

/// Every `AttributeValue` type an update operator refuses, as `(the NAME this clause spells it
/// with, the mixed-case word the model's member documentation uses for it, a value of that
/// type)`.
///
/// The mixed-case word is carried beside each row so the assertion can state that it is NOT
/// what the clause publishes: the two renderings differ for every type here.
fn refused_types() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("STRING", "String", json!({"S": "text"})),
        ("BINARY", "Binary", json!({"B": "AQI="})),
        ("MAP", "Map", json!({"M": {"inner": {"S": "v"}}})),
        ("LIST", "List", json!({"L": [{"S": "v"}]})),
        ("NULL", "Null", json!({"NULL": true})),
        ("BOOL", "Boolean", json!({"BOOL": true})),
    ]
}

/// The clause, without the envelope the operation counts it in, for `operator` given an
/// operand of `type_name` held to `type_set`.
fn clause(operator: &str, type_name: &str, type_set: &str) -> String {
    format!(
        "Incorrect operand type for operator or function; operator: {operator}, operand type: \
         {type_name}, typeSet: {type_set}"
    )
}

/// The set a refusal names: the ADD-operand set for a type that names it whichever operator
/// refused it — a STRING here, and a NUMBER, which this suite's types do not include — and
/// otherwise the refusing operator's own set.
fn type_set(operator: &str, type_name: &str) -> &'static str {
    if operator == "ADD" || type_name == "STRING" {
        "ALLOWED_FOR_ADD_OPERAND"
    } else {
        "ALLOWED_FOR_DELETE_OPERAND"
    }
}

#[tokio::test]
async fn a_refused_value_operand_names_its_type_in_upper_case() {
    let router = seeded().await;

    for operator in ["ADD", "DELETE"] {
        // A path the operator COULD be applied to, so a row is refused for its operand's type
        // and for nothing else.
        let path = if operator == "ADD" { "n" } else { "ss" };
        for (type_name, documented_word, operand) in refused_types() {
            let case = format!("{operator} {path} an operand of type {type_name}");
            let (status, body) = call(
                &router,
                "UpdateItem",
                json!({
                    "TableName": TABLE,
                    "Key": key(),
                    "UpdateExpression": format!("{operator} {path} :v"),
                    "ExpressionAttributeValues": {":v": operand.clone()},
                }),
            )
            .await;
            let expected = format!(
                "1 validation error detected: Invalid UpdateExpression: {}",
                clause(operator, type_name, type_set(operator, type_name))
            );
            let stated = message(&body);
            assert_eq!(
                (status, error_code(&body).as_str(), stated.clone()),
                (400, "ValidationException", expected.clone()),
                "case {case:?}: expected {expected:?}, got {status} with {body}"
            );
            assert!(
                !stated.contains(&format!("operand type: {documented_word},")),
                "case {case:?}: expected the upper-case name, got the documented word in \
                 {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_vocabulary_does_not_depend_on_the_surface_that_carried_the_expression() {
    let router = seeded().await;

    // The transactional write reads the same expression through the same reader, so it states
    // the same clause — carried by the CANCELLATION REASON of the action that stated it. One
    // row per type whose name differs most from the documented word.
    for (type_name, operator, path, operand) in [
        ("BOOL", "ADD", "n", json!({"BOOL": true})),
        ("NULL", "DELETE", "ss", json!({"NULL": true})),
        ("STRING", "DELETE", "ss", json!({"S": "x"})),
    ] {
        let case = format!("a transactional {operator} of a {type_name}");
        let (status, body) = call(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [{"Update": {
                "TableName": TABLE,
                "Key": key(),
                "UpdateExpression": format!("{operator} {path} :v"),
                "ExpressionAttributeValues": {":v": operand},
            }}]}),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "TransactionCanceledException"),
            "case {case:?}: expected the action cancelled, got {status} with {body}"
        );
        let stated = body["CancellationReasons"][0]["Message"]
            .as_str()
            .unwrap_or("<no reason>")
            .to_string();
        let expected = clause(operator, type_name, type_set(operator, type_name));
        assert!(
            stated.contains(&expected),
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn the_clause_about_a_function_operand_keeps_the_union_member_tag() {
    let router = seeded().await;

    // The boundary: the OTHER operand-type clause — the one about an operand a function or a
    // comparator cannot take — spells the type with the tag the `AttributeValue` union names
    // that member with, so the vocabulary above belongs to the value-operand clause alone.
    let (status, body) = call(
        &router,
        "UpdateItem",
        json!({
            "TableName": TABLE,
            "Key": key(),
            "UpdateExpression": "SET fresh = :v",
            "ConditionExpression": "begins_with(pk, :m)",
            "ExpressionAttributeValues": {":v": {"S": "x"}, ":m": {"M": {"a": {"S": "b"}}}},
        }),
    )
    .await;
    let stated = message(&body);
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"begins_with given a map\": expected 400 ValidationException, got {status} with \
         {body}"
    );
    assert!(
        stated.contains(
            "Incorrect operand type for operator or function; operator or function: \
             begins_with, operand type: M"
        ),
        "case \"begins_with given a map\": expected the union member tag, got {stated:?}"
    );
}

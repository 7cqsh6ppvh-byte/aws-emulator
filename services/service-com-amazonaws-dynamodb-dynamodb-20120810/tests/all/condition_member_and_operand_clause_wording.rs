// SPDX-License-Identifier: CC0-1.0

//! Which WORDS a refusal of a legacy condition member, or of a value operand, is stated in.
//!
//! Three rules are pinned here, each over a TABLE spanning what it generalises over rather
//! than one request:
//!
//! * a value operand outside the closed set of types its update operator accepts is refused
//!   naming the operator, the operand's own type in ONE vocabulary — the type's own name in
//!   UPPER case — and the name of a
//!   value-operand type set — which of the two sets follows the operand's TYPE: a NUMBER or
//!   a STRING names the ADD-operand set whichever operator refused it, and every other type
//!   outside the refusing operator's domain names that operator's own set — whichever
//!   surface carried the expression;
//! * which ENVELOPE a clause about one of the legacy condition members carries follows the
//!   OPERATION and the MEMBER: the comparator of a key condition is stated bare, while the
//!   comparator of a filter map and of the `Expected` map a single-item write states its
//!   intent through are counted in the `<N> validation error(s) detected: ` envelope;
//! * a transactional action list past its `@length` maximum states the member path the
//!   request validator builds, the bound it broke, and the rejected list quoted in the
//!   object rendering this service renders a refused structure value in.
//!
//! The rows vary the operand's type, the operator, the operation carrying it, the member the
//! clause is about and the element count, so no row is the shape of one recorded request.
//! Everything is driven over the wire through the same `MultiServiceRouter` the emulator's
//! front doors use.

use serde_json::{json, Value};

use crate::coral_value_rendering::{transact_get_items, transact_write_items};
use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row addresses: one string partition key.
const TABLE: &str = "ClauseWording";

/// The item every expression row addresses.
fn key() -> Value {
    json!({"pk": {"S": "k1"}})
}

/// The NAME DynamoDB publishes for the domain of the types that may be an `ADD` operand,
/// which is the set a clause names for an operand whose own type names it — a NUMBER or a
/// STRING — whichever operator refused it.
const ADD_TYPE_SET: &str = "ALLOWED_FOR_ADD_OPERAND";

/// The NAME it publishes for the domain of the types that may be a `DELETE` operand, which
/// is the set a `DELETE` clause names for every other type outside that domain.
const DELETE_TYPE_SET: &str = "ALLOWED_FOR_DELETE_OPERAND";

/// The envelope a clause the operation counts carries.
const ENVELOPE: &str = "1 validation error detected: ";

/// A table holding one item that carries a number and a string set, so an `ADD` or a
/// `DELETE` the row sends addresses a path its operator could be applied to and is refused
/// for its OPERAND and nothing else.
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

/// Every `AttributeValue` type NEITHER update operator accepts, as a value of that type,
/// beside the type name an operand-type clause spells it with — the type's own name in upper
/// case — and whether a clause about it names the ADD-operand set whichever operator refused
/// it.
fn operands_outside_both_domains() -> Vec<(&'static str, bool, Value)> {
    vec![
        ("STRING", true, json!({"S": "text"})),
        ("BINARY", false, json!({"B": "AQI="})),
        ("MAP", false, json!({"M": {"inner": {"S": "v"}}})),
        ("LIST", false, json!({"L": [{"S": "v"}]})),
        ("NULL", false, json!({"NULL": true})),
        ("BOOL", false, json!({"BOOL": true})),
    ]
}

/// The whole message such an operand earns.
fn operand_message(operator: &str, operand_type: &str, type_set: &str) -> String {
    format!(
        "{ENVELOPE}Invalid UpdateExpression: Incorrect operand type for operator or function; \
         operator: {operator}, operand type: {operand_type}, typeSet: {type_set}"
    )
}

#[tokio::test]
async fn a_value_operand_outside_its_operator_domain_names_the_set_its_type_names() {
    let router = seeded().await;

    // Every type outside both domains, through both operators, on the path each operator
    // could otherwise be applied to. The type is spelled in one vocabulary either way, and
    // the set the clause names follows the operand's own type.
    for operator in ["ADD", "DELETE"] {
        let path = if operator == "ADD" { "n" } else { "ss" };
        for (type_name, names_the_add_set, operand) in operands_outside_both_domains() {
            let case = format!("{operator} {path} an operand of type {type_name}");
            let (status, body) = call(
                &router,
                "UpdateItem",
                json!({
                    "TableName": TABLE,
                    "Key": key(),
                    "UpdateExpression": format!("{operator} {path} :v"),
                    "ExpressionAttributeValues": {":v": operand},
                }),
            )
            .await;
            let type_set = if operator == "ADD" || names_the_add_set {
                ADD_TYPE_SET
            } else {
                DELETE_TYPE_SET
            };
            let expected = operand_message(operator, type_name, type_set);
            assert_eq!(
                (status, error_code(&body).as_str(), message(&body)),
                (400, "ValidationException", expected.clone()),
                "case {case:?}: expected {expected:?}, got {status} with {body}"
            );
        }
    }

    // A NUMBER is inside `ADD`'s domain and outside `DELETE`'s, so it is the one type whose
    // refusal depends on the operator: `DELETE` names it — against the ADD-operand set, the
    // set a number's own type names — and `ADD` applies it.
    let (status, body) = call(
        &router,
        "UpdateItem",
        json!({
            "TableName": TABLE,
            "Key": key(),
            "UpdateExpression": "DELETE ss :v",
            "ExpressionAttributeValues": {":v": {"N": "3"}},
        }),
    )
    .await;
    let expected = operand_message("DELETE", "NUMBER", ADD_TYPE_SET);
    assert_eq!(
        (status, error_code(&body).as_str(), message(&body)),
        (400, "ValidationException", expected.clone()),
        "case \"DELETE ss an operand of type NUMBER\": expected {expected:?}, got {status} with \
         {body}"
    );
    let applied = ok(
        &router,
        "UpdateItem",
        json!({
            "TableName": TABLE,
            "Key": key(),
            "UpdateExpression": "ADD n :v",
            "ExpressionAttributeValues": {":v": {"N": "3"}},
            "ReturnValues": "UPDATED_NEW",
        }),
    )
    .await;
    assert_eq!(
        applied["Attributes"]["n"],
        json!({"N": "4"}),
        "case \"ADD n an operand of type NUMBER\": expected the operand applied, got {applied}"
    );
}

#[tokio::test]
async fn the_operand_clause_does_not_depend_on_the_surface_that_carried_the_expression() {
    let router = seeded().await;

    // The transactional write reads the same expression through the same reader, so the
    // clause is the same — carried by the CANCELLATION REASON of the action that stated it,
    // which is how a transaction reports a failure of its own action.
    let (status, body) = call(
        &router,
        "TransactWriteItems",
        json!({"TransactItems": [{"Update": {
            "TableName": TABLE,
            "Key": key(),
            "UpdateExpression": "ADD n :v",
            "ExpressionAttributeValues": {":v": {"NULL": true}},
        }}]}),
    )
    .await;
    let stated = body["CancellationReasons"][0]["Message"]
        .as_str()
        .unwrap_or("<no reason>")
        .to_string();
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "TransactionCanceledException"),
        "case \"a transactional ADD of a NULL\": expected the action cancelled, got {status} \
         with {body}"
    );
    assert!(
        stated.contains(
            "Incorrect operand type for operator or function; operator: ADD, operand type: \
             NULL, typeSet: ALLOWED_FOR_ADD_OPERAND"
        ),
        "case \"a transactional ADD of a NULL\": expected the operand-type clause, got {stated:?}"
    );
}

/// The set this service publishes for the legacy combining member: the values the model
/// declares for its enum
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#ConditionalOperator")`).
const CONDITIONAL_OPERATOR_SET: &str = "[AND, OR]";

/// The set it publishes for the legacy comparator.
const COMPARISON_OPERATOR_SET: &str = "[IN, NULL, BETWEEN, LT, NOT_CONTAINS, EQ, GT, NOT_NULL, \
                                       NE, LE, BEGINS_WITH, GE, CONTAINS]";

#[tokio::test]
async fn the_envelope_of_a_legacy_condition_clause_follows_the_operation() {
    let router = seeded().await;

    // Each row: the case, the operation, a request whose legacy comparator is outside its
    // set, and whether that operation counts the clause in the envelope. The comparator of a
    // KEY CONDITION is stated bare — the one legacy map the key-condition code reads itself —
    // while the comparator of a FILTER map, and the one an `Expected` map carries, are
    // counted.
    let rows: Vec<(&str, &str, Value, bool)> = vec![
        (
            "a keyed read's own key condition",
            "Query",
            json!({"TableName": TABLE, "KeyConditions": {
                "pk": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "k1"}]},
            }}),
            false,
        ),
        (
            "a table walk's own filter",
            "Scan",
            json!({"TableName": TABLE, "ScanFilter": {
                "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
            }}),
            true,
        ),
        (
            "a keyed read's own filter",
            "Query",
            json!({"TableName": TABLE,
                   "KeyConditionExpression": "pk = :p",
                   "ExpressionAttributeValues": {":p": {"S": "k1"}},
                   "QueryFilter": {
                       "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
                   }}),
            true,
        ),
        (
            "a single-item delete's expectation",
            "DeleteItem",
            json!({"TableName": TABLE, "Key": key(), "Expected": {
                "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
            }}),
            true,
        ),
        (
            "a single-item put's expectation",
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": "k2"}}, "Expected": {
                "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
            }}),
            true,
        ),
        (
            "a single-item update's expectation",
            "UpdateItem",
            json!({"TableName": TABLE, "Key": key(),
                   "AttributeUpdates": {"c": {"Action": "PUT", "Value": {"S": "z"}}},
                   "Expected": {
                       "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
                   }}),
            true,
        ),
    ];

    for (case, operation, request, counted) in rows {
        let (status, body) = call(&router, operation, request).await;
        let stated = message(&body);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
             {body}"
        );
        assert_eq!(
            stated.starts_with(ENVELOPE),
            counted,
            "case {case:?} ({operation}): expected the envelope to be {counted}, got {stated:?}"
        );
        assert!(
            stated.ends_with(&format!(
                "failed to satisfy constraint: Member must satisfy enum value set: \
                 {COMPARISON_OPERATOR_SET}"
            )),
            "case {case:?} ({operation}): expected the published comparator set, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn the_combining_member_states_the_requirement_alone_outside_the_single_item_delete() {
    let router = seeded().await;

    // Each row: the case, the operation, a request whose `ConditionalOperator` is outside the
    // published set, and the WHOLE message it earns. The combining member is read by the
    // service's own check, which states the requirement alone — counted in the envelope by
    // the writes other than the single-item delete, whose clause names the member and the
    // value it refused.
    let requirement = format!(
        "Failed to satisfy constraint: Member must satisfy enum value set: \
         {CONDITIONAL_OPERATOR_SET}"
    );
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a table walk",
            "Scan",
            json!({"TableName": TABLE, "ConditionalOperator": "XOR", "ScanFilter": {
                "a": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "x"}]},
                "b": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "y"}]},
            }}),
            requirement.clone(),
        ),
        (
            "a single-item put",
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": "k3"}},
                   "ConditionalOperator": "XOR",
                   "Expected": {"a": {"Exists": false}, "b": {"Exists": false}}}),
            format!("{ENVELOPE}{requirement}"),
        ),
        (
            "a single-item delete",
            "DeleteItem",
            json!({"TableName": TABLE, "Key": key(),
                   "ConditionalOperator": "XOR",
                   "Expected": {"a": {"Exists": false}, "b": {"Exists": false}}}),
            format!(
                "{ENVELOPE}Value 'XOR' at 'conditionalOperator' failed to satisfy constraint: \
                 Member must satisfy enum value set: {CONDITIONAL_OPERATOR_SET}"
            ),
        ),
    ];

    for (case, operation, request, expected) in rows {
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body)),
            (400, "ValidationException", expected.clone()),
            "case {case:?} ({operation}): expected {expected:?}, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn a_transactional_action_list_past_its_cap_quotes_the_rejected_list() {
    let router = seeded().await;

    // Both transaction operations declare the same `@length` maximum on the same member, and
    // the rows vary the action the elements state and how far past the bound the list went.
    let cap = 100;
    let rows: Vec<(&str, &str, usize)> = vec![
        ("a transactional read one past the cap", "TransactGetItems", cap + 1),
        ("a transactional read twice the cap", "TransactGetItems", cap * 2),
        ("a transactional write one past the cap", "TransactWriteItems", cap + 1),
        ("a transactional write twice the cap", "TransactWriteItems", cap * 2),
    ];
    for (case, operation, count) in rows {
        let actions: Vec<Value> = (0..count)
            .map(|index| {
                let addressed = json!({"pk": {"S": format!("k{index}")}});
                if operation == "TransactGetItems" {
                    json!({"Get": {"TableName": TABLE, "Key": addressed}})
                } else {
                    json!({"Put": {"TableName": TABLE, "Item": addressed}})
                }
            })
            .collect();
        let rendered = if operation == "TransactGetItems" {
            transact_get_items(&actions)
        } else {
            transact_write_items(&actions)
        };
        let expected = format!(
            "{ENVELOPE}Value '{rendered}' at 'transactItems' failed to satisfy constraint: \
             Member must have length less than or equal to {cap}"
        );
        let (status, body) = call(
            &router,
            operation,
            json!({"TransactItems": Value::Array(actions.clone())}),
        )
        .await;
        let stated = message(&body);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the message {expected:?}, got {stated:?}"
        );
    }
}

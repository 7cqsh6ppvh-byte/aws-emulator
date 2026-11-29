// SPDX-License-Identifier: CC0-1.0

//! Which WORDS a refusal of a legacy condition member, or of a value operand, is stated in.
//!
//! Three rules are pinned here, each over a TABLE spanning what it generalises over rather
//! than one request:
//!
//! * a value operand outside the closed set of types its update operator accepts is refused
//!   naming the operator, the operand's own type and the name of the value-operand domain
//!   the clause is about — the domain that ADMITS that type when either of the two does (a
//!   number is an `ADD` operand and nothing else) and otherwise the domain the refusing
//!   operator required, each domain spelling the type in its own vocabulary — whichever
//!   surface carried the expression;
//! * which ENVELOPE a clause about one of the legacy condition members carries follows the
//!   OPERATION: the two reads that narrow their result with such a member state the clause
//!   bare, while the single-item writes that state their intent through one count it in the
//!   `<N> validation error(s) detected: ` envelope;
//! * a transactional action list past its `@length` maximum states the member the served
//!   operation names and the bound it broke, and echoes nothing of the list.
//!
//! The rows vary the operand's type, the operator, the operation carrying it, the member the
//! clause is about and the element count, so no row is the shape of one recorded request.
//! Everything is driven over the wire through the same `MultiServiceRouter` the emulator's
//! front doors use.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row addresses: one string partition key.
const TABLE: &str = "ClauseWording";

/// The item every expression row addresses.
fn key() -> Value {
    json!({"pk": {"S": "k1"}})
}

/// The NAME DynamoDB publishes for the domain of the types that may be an `ADD` operand,
/// which is the domain a clause names when the operand's type belongs to it — or when `ADD`
/// is the operator that refused the operand.
const ADD_TYPE_SET: &str = "ALLOWED_FOR_ADD_OPERAND";

/// The NAME it publishes for the domain of the types that may be a `DELETE` operand, which
/// is the domain a `DELETE` clause names for a type NEITHER domain admits.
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
/// beside the two type names the two operand-type clauses spell it with: the documented type
/// name in UPPER CASE for the ADD-operand clause and that documented name as written for the
/// DELETE-operand one (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#AttributeValue")`).
fn operands_outside_both_domains() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("STRING", "String", json!({"S": "text"})),
        ("BINARY", "Binary", json!({"B": "AQI="})),
        ("MAP", "Map", json!({"M": {"inner": {"S": "v"}}})),
        ("LIST", "List", json!({"L": [{"S": "v"}]})),
        ("NULL", "Null", json!({"NULL": true})),
        ("BOOL", "Boolean", json!({"BOOL": true})),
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
async fn a_value_operand_outside_its_operator_domain_names_the_domain_the_clause_is_about() {
    let router = seeded().await;

    // Every type outside both domains, through both operators, on the path each operator
    // could otherwise be applied to. A type neither domain admits names the domain of the
    // operator that refused it, in that domain's own vocabulary.
    for operator in ["ADD", "DELETE"] {
        let path = if operator == "ADD" { "n" } else { "ss" };
        for (upper_case, documented, operand) in operands_outside_both_domains() {
            let case = format!("{operator} {path} an operand of type {upper_case}");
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
            let expected = if operator == "ADD" {
                operand_message(operator, upper_case, ADD_TYPE_SET)
            } else {
                operand_message(operator, documented, DELETE_TYPE_SET)
            };
            assert_eq!(
                (status, error_code(&body).as_str(), message(&body)),
                (400, "ValidationException", expected.clone()),
                "case {case:?}: expected {expected:?}, got {status} with {body}"
            );
        }
    }

    // A NUMBER is inside `ADD`'s domain and outside `DELETE`'s, so it is the one type whose
    // refusal depends on the operator: `DELETE` names it — against the ADD-operand domain,
    // the domain a number belongs to — and `ADD` applies it.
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

/// The set this service publishes for the legacy combining member.
const CONDITIONAL_OPERATOR_SET: &str = "[ALL, OR]";

/// The set it publishes for the legacy comparator.
const COMPARISON_OPERATOR_SET: &str = "[IN, NULL, BETWEEN, LT, NOT_CONTAINS, EQ, GT, NOT_NULL, \
                                       NE, LE, BEGINS_WITH, GE, CONTAINS]";

#[tokio::test]
async fn the_envelope_of_a_legacy_condition_clause_follows_the_operation() {
    let router = seeded().await;

    // Each row: the case, the operation, a request whose legacy comparator is outside its
    // set, and whether that operation counts the clause in the envelope. The READS state it
    // bare; the single-item WRITES, which state their intent through the member, count it.
    let rows: Vec<(&str, &str, Value, bool)> = vec![
        (
            "a table walk's own filter",
            "Scan",
            json!({"TableName": TABLE, "ScanFilter": {
                "tag": {"ComparisonOperator": "EQUALS", "AttributeValueList": [{"S": "x"}]},
            }}),
            false,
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
            false,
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
                "Value 'XOR' at 'conditionalOperator' failed to satisfy constraint: Member must \
                 satisfy enum value set: {CONDITIONAL_OPERATOR_SET}"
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
async fn a_transactional_action_list_past_its_cap_echoes_nothing_of_the_list() {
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
    let expected = format!(
        "{ENVELOPE}Value at 'TransactItems' failed to satisfy constraint: Member must have \
         length less than or equal to {cap}"
    );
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
        let (status, body) = call(&router, operation, json!({"TransactItems": actions})).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body)),
            (400, "ValidationException", expected.clone()),
            "case {case:?}: expected {expected:?}, got {status} with {body}"
        );
    }
}

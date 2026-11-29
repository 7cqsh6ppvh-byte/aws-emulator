// SPDX-License-Identifier: CC0-1.0

//! An `UpdateExpression` operand of a type its OPERATOR cannot take, over every
//! operator that takes a value operand and every type one can be given.
//!
//! The rule: a value operand outside the closed set of types its operator accepts is
//! refused 400 `ValidationException` naming the operator, the operand's own type and the
//! name of the value-operand DOMAIN the clause is about — a statement about the REQUEST,
//! so it does not depend on what the item holds at the path, on whether the path holds
//! anything at all, or on which operation carried the expression.
//!
//! The domain a clause names is the one that ADMITS the operand's type when either of the
//! two does, and otherwise the domain the refusing operator held the operand to: a number
//! is a value operand of `ADD` and of nothing else, so a `DELETE` given one states the
//! ADD-operand domain, while a type neither action admits states the domain of the action
//! that refused it. The two vocabularies travel with the domain: the ADD-operand clause
//! spells the type as the documented `AttributeValue` type name in UPPER CASE, one word
//! per part of it, and the DELETE-operand clause spells that documented name as written
//! (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#AttributeValue")`: "An
//! attribute of type String Set" for `SS` is `STRING_SET` or `String Set`, `B` is `BINARY`
//! or `Binary`, `L` is `LIST` or `List`).
//!
//! The two domains come from the model's own doc for that member
//! (`smithy_query(query="doc", shape="com.amazonaws.dynamodb#UpdateItemInput",
//! member="UpdateExpression")`): "The ADD action only supports Number and set data
//! types" and "The DELETE action only supports set data types".
//!
//! Driven as a TABLE over the operators, every `AttributeValue` type (including the ones
//! each operator DOES take, which must be served or refused for the stored type
//! instead), the state of the addressed path, and the two surfaces that read an
//! `UpdateExpression` — `UpdateItem` and `TransactWriteItems` share one expression
//! reader, so the clause cannot differ between them.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, ok};
use crate::table_items::create_active_table;

/// The table every row addresses: one string partition key.
const TABLE: &str = "Operands";

/// The seeded item's key — the path rows that need an existing attribute address.
fn key() -> Value {
    json!({"pk": {"S": "held"}})
}

/// A key no item is stored under, for the rows whose path holds nothing.
fn empty_key() -> Value {
    json!({"pk": {"S": "absent"}})
}

/// The table with one item carrying an attribute of every type an operand could be
/// combined with.
async fn seeded() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {
            "pk": {"S": "held"},
            "n": {"N": "5"},
            "ss": {"SS": ["a", "b"]},
            "ns": {"NS": ["1", "2"]},
            "bs": {"BS": ["AQI="]},
        }}),
    )
    .await;
    router
}

/// One operand type: a value of that type, beside the two names the two value-operand
/// clauses spell it with.
struct OperandType {
    /// The name the ADD-operand clause gives it: the documented type name in UPPER CASE.
    upper_case: &'static str,
    /// The name the DELETE-operand clause gives it: that documented name as written.
    documented: &'static str,
    value: Value,
}

/// Every `AttributeValue` type, as a value of that type: the closure the operand rules
/// are tested over, from the union's own member list
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#AttributeValue")`), each
/// beside the two type NAMES the operand-type clauses spell it with.
fn every_attribute_type() -> Vec<OperandType> {
    vec![
        OperandType {
            upper_case: "STRING",
            documented: "String",
            value: json!({"S": "text"}),
        },
        OperandType {
            upper_case: "NUMBER",
            documented: "Number",
            value: json!({"N": "1"}),
        },
        OperandType {
            upper_case: "BINARY",
            documented: "Binary",
            value: json!({"B": "AQI="}),
        },
        OperandType {
            upper_case: "STRING_SET",
            documented: "String Set",
            value: json!({"SS": ["c"]}),
        },
        OperandType {
            upper_case: "NUMBER_SET",
            documented: "Number Set",
            value: json!({"NS": ["3"]}),
        },
        OperandType {
            upper_case: "BINARY_SET",
            documented: "Binary Set",
            value: json!({"BS": ["AwQ="]}),
        },
        OperandType {
            upper_case: "MAP",
            documented: "Map",
            value: json!({"M": {"inner": {"S": "v"}}}),
        },
        OperandType {
            upper_case: "LIST",
            documented: "List",
            value: json!({"L": [{"S": "v"}]}),
        },
        OperandType {
            upper_case: "NULL",
            documented: "Null",
            value: json!({"NULL": true}),
        },
        OperandType {
            upper_case: "BOOL",
            documented: "Boolean",
            value: json!({"BOOL": true}),
        },
    ]
}

/// The NAME DynamoDB publishes for the domain of the types that may be an `ADD` operand.
const ADD_TYPE_SET: &str = "ALLOWED_FOR_ADD_OPERAND";

/// The NAME it publishes for the domain of the types that may be a `DELETE` operand.
const DELETE_TYPE_SET: &str = "ALLOWED_FOR_DELETE_OPERAND";

/// The CLAUSE AWS states for an operand outside `operator`'s domain, without the envelope
/// the operation counts it in: it names the domain that admits the operand's type when one
/// does — the ADD-operand domain, the only one that admits a type the other refuses — and
/// otherwise the domain `operator` itself requires, spelling the type in that domain's
/// vocabulary.
fn expected_clause(operator: &str, operand: &OperandType) -> String {
    let (operand_type, type_set) = if operator == "ADD" || admitted_by_add(operand) {
        (operand.upper_case, ADD_TYPE_SET)
    } else {
        (operand.documented, DELETE_TYPE_SET)
    };
    format!(
        "Incorrect operand type for operator or function; operator: {operator}, operand type: \
         {operand_type}, typeSet: {type_set}"
    )
}

/// The whole message a single-item write states for such an operand: the clause, counted
/// in the validation envelope and named for the member that carried the expression.
fn expected_message(operator: &str, operand: &OperandType) -> String {
    format!(
        "1 validation error detected: Invalid UpdateExpression: {}",
        expected_clause(operator, operand)
    )
}

/// Whether the ADD-operand domain admits this type: "The ADD action only supports Number
/// and set data types".
fn admitted_by_add(operand: &OperandType) -> bool {
    operators().into_iter().any(|candidate| {
        candidate.keyword == "ADD" && candidate.accepts.contains(&operand.upper_case)
    })
}

/// AWS's fixed sentence for the OTHER operand defect: an operand of a type the operator
/// takes that the type the item holds cannot be combined with. It names neither operand,
/// and `tests/all/validation_message_fidelity.rs` is the suite that spans it; it is
/// stated here only to pin that an in-domain operand never earns the message above.
const CLASS_SENTENCE: &str = "An operand in the update expression has an incorrect data type";

/// Call `operation`, require 400 `ValidationException`, and answer the message.
async fn refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> String {
    let (status, body) = call(router, operation, request.clone()).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation} {request}): expected 400 ValidationException, got {status} \
         with {body}"
    );
    message(&body)
}

/// One operator that takes a value operand: its keyword and the type names it accepts.
struct Operator {
    keyword: &'static str,
    accepts: &'static [&'static str],
}

/// The two update operators whose operand is a value, with the domains the model's
/// `UpdateExpression` doc states for them.
fn operators() -> Vec<Operator> {
    vec![
        Operator {
            keyword: "ADD",
            accepts: &["NUMBER", "STRING_SET", "NUMBER_SET", "BINARY_SET"],
        },
        Operator {
            keyword: "DELETE",
            accepts: &["STRING_SET", "NUMBER_SET", "BINARY_SET"],
        },
    ]
}

#[tokio::test]
async fn an_operand_outside_its_operator_type_set_names_the_operator_and_the_set() {
    let router = seeded().await;

    for operator in operators() {
        for operand in every_attribute_type() {
            // The path is one the operator COULD be applied to — the seeded number for
            // `ADD`, the seeded string set for both — so a row that is refused is
            // refused for its operand's type and for nothing else.
            let path = if operator.keyword == "ADD" && operand.upper_case == "NUMBER" {
                "n"
            } else {
                "ss"
            };
            let case = format!(
                "{} {path} an operand of type {}",
                operator.keyword, operand.upper_case
            );
            let request = json!({
                "TableName": TABLE,
                "Key": key(),
                "UpdateExpression": format!("{} {path} :v", operator.keyword),
                "ExpressionAttributeValues": {":v": operand.value.clone()},
            });
            if operator.accepts.contains(&operand.upper_case) {
                // A type the operator DOES take is not this refusal: it either applies
                // or, where the type the item holds cannot be combined with it, states
                // the class sentence that names neither operand.
                let (status, body) = call(&router, "UpdateItem", request.clone()).await;
                let stated = message(&body);
                assert!(
                    status == 200 || (status == 400 && stated == CLASS_SENTENCE),
                    "case {case:?}: an operand the operator takes either applies or states \
                     the class sentence, got {status} with {body}"
                );
                continue;
            }
            let stated = refusal(&router, &case, "UpdateItem", request).await;
            assert_eq!(
                stated,
                expected_message(operator.keyword, &operand),
                "case {case:?}: expected AWS's operand-type message, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_refusal_does_not_depend_on_the_item_or_the_operation() {
    let router = seeded().await;

    // Each row: the case, the operator, the type it was given, and the request. The rule
    // is about the request, so the message is the same whether the path holds a number, a
    // set, nothing at all, or sits behind a key no item is stored under — and the same
    // whichever operation read the expression. Both operators are driven, so neither
    // clause's vocabulary depends on the item either.
    let rows: Vec<(&str, &str, &str, Value)> = vec![
        (
            "ADD over a stored number",
            "ADD",
            "STRING",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "ADD n :v",
                   "ExpressionAttributeValues": {":v": {"S": "c"}}}),
        ),
        (
            "ADD over a stored string set",
            "ADD",
            "STRING",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "ADD ss :v",
                   "ExpressionAttributeValues": {":v": {"S": "c"}}}),
        ),
        (
            "ADD over an attribute that is not there",
            "ADD",
            "STRING",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "ADD fresh :v",
                   "ExpressionAttributeValues": {":v": {"S": "c"}}}),
        ),
        (
            "ADD over a key that holds no item",
            "ADD",
            "STRING",
            json!({"TableName": TABLE, "Key": empty_key(),
                   "UpdateExpression": "ADD fresh :v",
                   "ExpressionAttributeValues": {":v": {"S": "c"}}}),
        ),
        (
            "DELETE of a binary scalar from a stored binary set",
            "DELETE",
            "BINARY",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "DELETE bs :v",
                   "ExpressionAttributeValues": {":v": {"B": "AQI="}}}),
        ),
        (
            "DELETE of a binary scalar from a stored string set",
            "DELETE",
            "BINARY",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "DELETE ss :v",
                   "ExpressionAttributeValues": {":v": {"B": "AQI="}}}),
        ),
        (
            "DELETE of a list from an attribute that is not there",
            "DELETE",
            "LIST",
            json!({"TableName": TABLE, "Key": key(),
                   "UpdateExpression": "DELETE fresh :v",
                   "ExpressionAttributeValues": {":v": {"L": [{"S": "v"}]}}}),
        ),
        (
            "DELETE of a number from a key that holds no item",
            "DELETE",
            "NUMBER",
            json!({"TableName": TABLE, "Key": empty_key(),
                   "UpdateExpression": "DELETE fresh :v",
                   "ExpressionAttributeValues": {":v": {"N": "3"}}}),
        ),
    ];

    for (case, operator, type_name, request) in rows {
        let operand = operand_of_type(type_name);
        let stated = refusal(&router, case, "UpdateItem", request).await;
        assert_eq!(
            stated,
            expected_message(operator, &operand),
            "case {case:?}: expected AWS's operand-type message, got {stated:?}"
        );
    }

    // The same expression inside a transaction is read by the same expression reader, so
    // it states the same clause — carried by the CANCELLATION REASON of the action that
    // stated it, which is how a transaction reports a failure its own action earned, which
    // is why the clause is matched rather than the whole message.
    for (operator, type_name, expression, operand) in [
        ("ADD", "STRING", "ADD n :v", json!({"S": "c"})),
        ("DELETE", "BINARY", "DELETE bs :v", json!({"B": "AQI="})),
    ] {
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
        let stated = body["CancellationReasons"][0]["Message"]
            .as_str()
            .unwrap_or("<no reason>")
            .to_string();
        assert_eq!(
            (
                status,
                error_code(&body).as_str(),
                body["CancellationReasons"][0]["Code"].as_str(),
            ),
            (400, "TransactionCanceledException", Some("ValidationError")),
            "case a transactional {operator} of a {type_name}: expected the action cancelled, \
             got {status} with {body}"
        );
        let clause = expected_clause(operator, &operand_of_type(type_name));
        assert!(
            stated.contains(&clause),
            "case a transactional {operator} of a {type_name}: expected {clause:?}, got \
             {stated:?}"
        );
    }

    // Nothing was written by any refused row: the seeded item is exactly as it was, and
    // the key that held no item still holds none.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": key(), "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        (read["Item"]["n"].clone(), read["Item"]["bs"].clone()),
        (json!({"N": "5"}), json!({"BS": ["AQI="]})),
        "case a refused operand: the stored values are untouched, got {read}"
    );
    assert_eq!(
        read["Item"].get("fresh"),
        None,
        "case a refused operand: no attribute is created, got {read}"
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

/// The row of [`every_attribute_type`] whose ADD-operand name is `upper_case`.
fn operand_of_type(upper_case: &str) -> OperandType {
    every_attribute_type()
        .into_iter()
        .find(|operand| operand.upper_case == upper_case)
        .unwrap_or_else(|| panic!("no operand type named {upper_case:?}"))
}

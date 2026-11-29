// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal an update operand earns whose type the operator or function it was given
//! to cannot take, driven end to end over this service's own wire protocol.
//!
//! RULE under test: an operand whose type the expression's own TEXT spells — a bound value
//! written in that operand position — is named back beside the operator or function and its
//! `AttributeValue` tag, while an operand whose type the update has to RESOLVE before it
//! knows it earns AWS's fixed class sentence for the update expression, which names neither
//! operand. An operand is resolved, and not spelled, in two ways: it reads a document path,
//! or it is what a FUNCTION CALL evaluates to — `if_not_exists` stands for whichever of its
//! two arguments the item made it choose and `list_append` for the list it built, so the
//! type of either result is settled while the update is applied however the arguments were
//! written (`smithy_query(query="doc", shape="com.amazonaws.dynamodb#UpdateItemInput",
//! member="UpdateExpression")` documents both functions and the `+`/`-` arithmetic that
//! takes their results).
//!
//! The rows differ along what the rule generalises over: the operator or function that
//! could not take the operand (`+`, `-`, `list_append`), the POSITION the operand arrived
//! in, the TYPE it carried, WHICH branch of `if_not_exists` was taken, and how deeply the
//! calls nest. The last test drives the same forms with operands the operator CAN take, so
//! the refusals above are about the type and not about the shape of the expression.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::probe::refusal;
use crate::table_items::create_active_table;

/// The table every row of this suite addresses.
const TABLE: &str = "FunctionResultOperands";

/// AWS's fixed sentence for an update operand whose type the update resolved rather than
/// the expression spelling it: it names neither the operator nor the type.
const RESOLVED_TYPE_MISMATCH: &str =
    "An operand in the update expression has an incorrect data type";

/// The item every row updates: a number to compute with, a string and a map that no
/// arithmetic can take, and a list to append to.
fn stored() -> Value {
    json!({
        "pk": {"S": "one"},
        "n": {"N": "7"},
        "s": {"S": "beta"},
        "m": {"M": {"leaf": {"S": "x"}}},
        "l": {"L": [{"S": "x"}]},
    })
}

/// The emulator with [`TABLE`] in place holding that item.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": stored()}),
    )
    .await;
    router
}

/// One `UpdateItem` stating `expression` with the values it binds, against the stored item.
/// Only the values an expression USES are bound: a value no expression reads is a refusal
/// of its own.
fn update(expression: &str, values: Value) -> Value {
    json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
           "UpdateExpression": expression,
           "ExpressionAttributeValues": values})
}

/// The whole message a refusal about an expression member states: the counted envelope,
/// the member and the clause.
fn enveloped(clause: &str) -> String {
    format!("1 validation error detected: Invalid UpdateExpression: {clause}")
}

/// The clause that names the operator or function and the offending operand's type.
fn named_operand(operator_or_function: &str, datatype: &str) -> String {
    enveloped(&format!(
        "Incorrect operand type for operator or function; operator or function: \
         {operator_or_function}, operand type: {datatype}"
    ))
}

#[tokio::test]
async fn a_function_results_type_is_refused_as_a_resolved_one() {
    let router = seeded().await;

    // Each row: the case, the update whose operand is a function RESULT the enclosing
    // operator cannot take, and the values it binds. They span the enclosing operator, the
    // position the result arrived in, which branch of `if_not_exists` was taken, the type
    // the result carried and one call nested inside another.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a fallback the request spelled, taken because the path holds nothing",
            "SET tally = if_not_exists(absent, :word) + :one",
            json!({":word": {"S": "X"}, ":one": {"N": "1"}}),
        ),
        (
            "the same fallback on the right of a sum",
            "SET tally = :one + if_not_exists(absent, :word)",
            json!({":word": {"S": "X"}, ":one": {"N": "1"}}),
        ),
        (
            "the same fallback subtracted",
            "SET tally = :one - if_not_exists(absent, :word)",
            json!({":word": {"S": "X"}, ":one": {"N": "1"}}),
        ),
        (
            "a fallback the request spelled as a list",
            "SET tally = if_not_exists(absent, :empty) + :one",
            json!({":empty": {"L": []}, ":one": {"N": "1"}}),
        ),
        (
            "a stored string, taken because the path holds one",
            "SET tally = if_not_exists(s, :one) + :one",
            json!({":one": {"N": "1"}}),
        ),
        (
            "a stored map, taken because the path holds one",
            "SET tally = if_not_exists(m, :one) + :one",
            json!({":one": {"N": "1"}}),
        ),
        (
            "a concatenation the request spelled both halves of",
            "SET tally = list_append(:empty, :tail) + :one",
            json!({":empty": {"L": []}, ":tail": {"L": [{"S": "y"}]}, ":one": {"N": "1"}}),
        ),
        (
            "the same concatenation subtracted from",
            "SET tally = list_append(:empty, :tail) - :one",
            json!({":empty": {"L": []}, ":tail": {"L": [{"S": "y"}]}, ":one": {"N": "1"}}),
        ),
        (
            "a concatenation read through a fallback the request spelled",
            "SET tally = list_append(if_not_exists(absent, :empty), :tail) + :one",
            json!({":empty": {"L": []}, ":tail": {"L": [{"S": "y"}]}, ":one": {"N": "1"}}),
        ),
        (
            "two fallbacks the request spelled, one on each side of a sum",
            "SET tally = if_not_exists(absent, :empty) + if_not_exists(gone, :empty)",
            json!({":empty": {"L": []}}),
        ),
    ];

    for (case, expression, values) in rows {
        let stated = refusal(&router, case, "UpdateItem", update(expression, values)).await;
        assert_eq!(
            stated, RESOLVED_TYPE_MISMATCH,
            "case {case:?} ({expression}): expected {RESOLVED_TYPE_MISMATCH:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn an_operand_the_expression_spelled_is_still_named_beside_its_operator() {
    let router = seeded().await;

    // The other half of the rule, over the same operators: a bound value written DIRECTLY
    // in the operand position is the expression's own text, so the clause names the
    // operator or function and the `AttributeValue` tag that value carried.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a string on the left of a sum",
            "SET tally = :word + :one",
            json!({":word": {"S": "X"}, ":one": {"N": "1"}}),
            named_operand("+", "S"),
        ),
        (
            "a string on the right of a difference",
            "SET tally = :one - :word",
            json!({":word": {"S": "X"}, ":one": {"N": "1"}}),
            named_operand("-", "S"),
        ),
        (
            "a list on the left of a sum",
            "SET tally = :empty + :one",
            json!({":empty": {"L": []}, ":one": {"N": "1"}}),
            named_operand("+", "L"),
        ),
        (
            "a string as list_append's second argument",
            "SET l = list_append(l, :word)",
            json!({":word": {"S": "X"}}),
            named_operand("list_append", "S"),
        ),
        (
            "a number as list_append's first argument",
            "SET l = list_append(:one, l)",
            json!({":one": {"N": "1"}}),
            named_operand("list_append", "N"),
        ),
    ];

    for (case, expression, values, expected) in rows {
        let stated = refusal(&router, case, "UpdateItem", update(expression, values)).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({expression}): expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_function_result_of_a_type_the_operator_takes_is_applied() {
    let router = seeded().await;

    // Each row: the case, the update, the values it binds, the attribute it writes and what
    // that attribute must hold afterwards — the same forms as the refused rows, with
    // operands the operator CAN take, so nothing above is refused for the shape of the
    // expression.
    let rows: Vec<(&str, &str, Value, &str, Value)> = vec![
        (
            "a fallback the request spelled, added to",
            "SET viaFallback = if_not_exists(absent, :one) + :one",
            json!({":one": {"N": "1"}}),
            "viaFallback",
            json!({"N": "2"}),
        ),
        (
            "a stored number read through the same call",
            "SET viaStored = if_not_exists(n, :one) + :one",
            json!({":one": {"N": "1"}}),
            "viaStored",
            json!({"N": "8"}),
        ),
        (
            "a difference over the same call",
            "SET viaDifference = if_not_exists(n, :one) - :one",
            json!({":one": {"N": "1"}}),
            "viaDifference",
            json!({"N": "6"}),
        ),
        (
            "a concatenation of two lists the request spelled",
            "SET viaAppend = list_append(:empty, :tail)",
            json!({":empty": {"L": []}, ":tail": {"L": [{"S": "y"}]}}),
            "viaAppend",
            json!({"L": [{"S": "y"}]}),
        ),
        (
            "a concatenation read through a fallback",
            "SET viaNested = list_append(if_not_exists(absent, :empty), :tail)",
            json!({":empty": {"L": []}, ":tail": {"L": [{"S": "y"}]}}),
            "viaNested",
            json!({"L": [{"S": "y"}]}),
        ),
    ];

    for (case, expression, values, attribute, expected) in rows {
        ok(&router, "UpdateItem", update(expression, values)).await;
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}}}),
        )
        .await;
        assert_eq!(
            read["Item"][attribute], expected,
            "case {case:?} ({expression}): expected {attribute} to hold {expected}, got {read}"
        );
    }
}

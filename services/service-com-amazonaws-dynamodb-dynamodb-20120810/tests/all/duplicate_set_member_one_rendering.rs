// SPDX-License-Identifier: CC0-1.0

//! WHICH collection a duplicate-member refusal names, over the SURFACES a set arrives on.
//!
//! The rule under test: a set holds each member once ("the values within a set must be
//! unique", `smithy_query(query="shape", shape="com.amazonaws.dynamodb#AttributeValue")` —
//! the model types `SS`/`NS`/`BS` as plain lists, so the rule lives in service behaviour),
//! and one that does not is refused 400 `ValidationException` naming the collection the
//! service had COLLECTED when it read the repeat. That collection is rendered the SAME way
//! wherever the request carried the set — an attribute of an item a write stores, a value
//! nested inside a list or a map, a key, a condition's operand, a statement's parameter —
//! because what it echoes is a fact of the SET and not of the member that carried it:
//!
//! * `SS`: each member a DOUBLE-QUOTED string, `, `-separated, so two empty-string members
//!   are named `["", ""]`;
//! * `NS`: no members at all;
//! * `BS`: each member base64 and double-quoted, with no space after the comma and the type
//!   appended.
//!
//! Only the FORM the sentence is stated in follows the operation (the
//! `<N> validation error(s) detected: ` envelope or the sentence alone), which
//! `validation_envelope_member_forms.rs` is about; `duplicate_set_member_collections.rs`
//! covers the ORDER the collection is collected in. This suite is about one rendering across
//! the surfaces, with the ITEM surfaces — where the collection used to be echoed unquoted —
//! beside the operand ones.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row addresses: one string partition key, so a set is never a key of the
/// schema except where a row addresses it as one deliberately.
const TABLE: &str = "DuplicateSetSurfaces";

/// The clause every refusal below ends with, after the collection it names.
const CLAUSE: &str = "One or more parameter values were invalid: Input collection ";

/// One set a request carries, and the collection the refusal must name for it — the members
/// collected before the repeat, in that type's own order, rendered as that type renders them.
struct Row {
    case: &'static str,
    value: Value,
    collection: &'static str,
}

/// The rows: the three set types, and what the string form generalises over — how many
/// distinct members precede the repeat, whether the request listed them in order, the member
/// texts themselves (including the empty string, which a non-key attribute may carry, and a
/// multi-byte one).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a string set repeating its only member",
            value: json!({"SS": ["a", "a"]}),
            collection: "[\"a\", \"a\"] ",
        },
        Row {
            case: "a string set whose repeat sits behind an out-of-order member",
            value: json!({"SS": ["z", "a", "a"]}),
            collection: "[\"a\", \"z\", \"a\"] ",
        },
        Row {
            case: "a string set of two empty-string members",
            value: json!({"SS": ["", ""]}),
            collection: "[\"\", \"\"] ",
        },
        Row {
            case: "a string set repeating a multi-byte member",
            value: json!({"SS": ["é", "é"]}),
            collection: "[\"é\", \"é\"] ",
        },
        Row {
            // The number wording names no member at all, and distinctness is decided on the
            // numbers rather than on their texts.
            case: "a number set repeating a member spelled two ways",
            value: json!({"NS": ["1", "1.0"]}),
            collection: "",
        },
        Row {
            case: "a binary set repeating a member",
            value: json!({"BS": ["YWJj", "YWJj"]}),
            collection: "[\"YWJj\",\"YWJj\"]of type BS ",
        },
    ]
}

/// One surface a set arrives on: the operation and the request built around the value.
struct Surface {
    case: &'static str,
    operation: &'static str,
    request: fn(&Value) -> Value,
}

/// The surfaces: the four item-bearing write paths, the value nested inside a list and inside
/// a map of such an item, an expression operand, a statement parameter, and a key.
fn surfaces() -> Vec<Surface> {
    vec![
        Surface {
            case: "an attribute of a single-item put",
            operation: "PutItem",
            request: |value| {
                json!({"TableName": TABLE, "Item": {"pk": {"S": "set"}, "v": value}})
            },
        },
        Surface {
            case: "a set nested inside a list of a put item",
            operation: "PutItem",
            request: |value| {
                json!({"TableName": TABLE,
                       "Item": {"pk": {"S": "set"}, "v": {"L": [{"S": "ok"}, value]}}})
            },
        },
        Surface {
            case: "a set nested inside a map of a put item",
            operation: "PutItem",
            request: |value| {
                json!({"TableName": TABLE,
                       "Item": {"pk": {"S": "set"}, "v": {"M": {"inner": value}}}})
            },
        },
        Surface {
            case: "an attribute of a batched put",
            operation: "BatchWriteItem",
            request: |value| {
                json!({"RequestItems": {TABLE: [{"PutRequest": {"Item": {
                    "pk": {"S": "set"}, "v": value,
                }}}]}})
            },
        },
        Surface {
            case: "an attribute of a transactional put",
            operation: "TransactWriteItems",
            request: |value| {
                json!({"TransactItems": [{"Put": {"TableName": TABLE, "Item": {
                    "pk": {"S": "set"}, "v": value,
                }}}]})
            },
        },
        Surface {
            case: "a value an update stores",
            operation: "UpdateItem",
            request: |value| {
                json!({"TableName": TABLE, "Key": {"pk": {"S": "set"}},
                       "UpdateExpression": "SET v = :v",
                       "ExpressionAttributeValues": {":v": value}})
            },
        },
        Surface {
            case: "a condition operand of a write",
            operation: "PutItem",
            request: |value| {
                json!({"TableName": TABLE, "Item": {"pk": {"S": "set"}},
                       "ConditionExpression": "v = :v",
                       "ExpressionAttributeValues": {":v": value}})
            },
        },
        Surface {
            case: "a filter operand of a read",
            operation: "Scan",
            request: |value| {
                json!({"TableName": TABLE, "FilterExpression": "v = :v",
                       "ExpressionAttributeValues": {":v": value}})
            },
        },
        Surface {
            case: "a parameter of a statement",
            operation: "ExecuteStatement",
            request: |value| {
                json!({"Statement": format!("SELECT * FROM \"{TABLE}\" WHERE v = ?"),
                       "Parameters": [value]})
            },
        },
        Surface {
            case: "the key of a read",
            operation: "GetItem",
            request: |value| json!({"TableName": TABLE, "Key": {"pk": value}}),
        },
    ]
}

/// RULE: every surface names the same collection for the same set.
#[tokio::test]
async fn one_collection_is_named_wherever_the_set_arrived() {
    let router = table().await;

    for row in rows() {
        let expected = format!("{CLAUSE}{}contains duplicates.", row.collection);
        for surface in surfaces() {
            let full = format!("{} as {}", row.case, surface.case);
            let (status, body) = call(
                &router,
                surface.operation,
                (surface.request)(&row.value),
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {full:?}: expected the set rule to refuse the call, got {status} with {body}"
            );
            let stated = message(&body);
            assert!(
                stated.ends_with(&expected),
                "case {full:?}: expected the message to end in {expected:?}, got {stated:?}"
            );
        }
    }
}

/// RULE, stated whole on the surface that carries the counting envelope: the sentence a
/// single-item put states is the envelope, the fixed clause and the collection.
#[tokio::test]
async fn the_put_item_sentence_is_stated_whole() {
    let router = table().await;

    for row in rows() {
        let expected = format!(
            "1 validation error detected: {CLAUSE}{}contains duplicates.",
            row.collection
        );
        let (status, body) = call(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": "set"}, "v": row.value.clone()}}),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", expected.as_str()),
            "case {:?}: expected {expected:?}, got {status} with {body}",
            row.case
        );
        // A refused write stores nothing, so the key the row addressed is still absent.
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "set"}}, "ConsistentRead": true}),
        )
        .await;
        assert!(
            read.get("Item").is_none(),
            "case {:?}: the refused write stored nothing, got {read}",
            row.case
        );
    }
}

/// The other side of the rule: a set whose members are DISTINCT is stored and reads back, so
/// each refusal above is the repeated member and not the set type.
#[tokio::test]
async fn a_set_of_distinct_members_is_stored() {
    let router = table().await;

    for (case, value, member) in [
        ("a string set", json!({"SS": ["a", "b"]}), "SS"),
        ("a string set holding one empty member", json!({"SS": ["", "a"]}), "SS"),
        ("a number set", json!({"NS": ["1", "2"]}), "NS"),
        ("a binary set", json!({"BS": ["YWJj", "YWJk"]}), "BS"),
    ] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": case}, "v": value}}),
        )
        .await;
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": case}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"]["v"][member].as_array().map(Vec::len),
            Some(2),
            "case {case:?}: a set of distinct members is stored whole, got {read}"
        );
    }
}

/// The emulator with [`TABLE`] created and settled.
async fn table() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        }),
    )
    .await;
    describe_when_active(&router, "the table the sets arrive on", TABLE).await;
    router
}

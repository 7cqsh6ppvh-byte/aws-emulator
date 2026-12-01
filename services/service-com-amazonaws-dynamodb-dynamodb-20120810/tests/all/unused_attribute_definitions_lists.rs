// SPDX-License-Identifier: CC0-1.0

//! How a table declaration that defines an attribute NO schema of the table keys on is
//! refused, driven end to end over the wire.
//!
//! THE RULE — `AttributeDefinitions` "describes the key schema for the table and indexes"
//! (`smithy_query(query="operation", operation="CreateTable")`), so every attribute a
//! declaration defines has to be keyed on by a schema of that table: its own primary key,
//! the key of a secondary index, or the vector attribute or search schema of a vector
//! index. A declaration that defines one no schema keys on is refused with a
//! `ValidationException` at HTTP 400, and WHICH sentence it earns follows from how many
//! schemas it declared.
//!
//! A declaration that states NO index has one schema for its definitions to pair up with,
//! the table's own key, so the fact stated is that the two lists do not pair up, by their
//! COUNTS (`Number of attributes in KeySchema does not exactly match number of attributes
//! defined in AttributeDefinitions`, which interpolates nothing). A declaration that states
//! indexes spreads its definitions over several schemas, where no count says which list to
//! change, so it states the two LISTS the caller has to reconcile — every attribute the
//! request DECLARED, and every attribute its schemas KEY ON — rather than naming the entries
//! that are unused, which is the same two-list form the other half of the same
//! reconciliation is reported in (a key attribute the declaration defines nothing for).
//!
//! The rows span what the rule generalises over: whether the declaration states an index at
//! all and of which kind (none, a global secondary index, a local secondary index, both),
//! how many definitions are unused, the names and types of the attributes, and the order
//! they were declared in — the lists are read out of the message as sets, because the ORDER
//! a list is rendered in is neither the request's nor this suite's subject. The controls are
//! the declarations where every definition IS keyed on, which are served and read back
//! through `DescribeTable`.

use serde_json::{json, Value};

use crate::emulator::{
    call, describe_when_active, emulator, error_code, message, ok, reported_lists, sorted_names,
};

/// The opening of the refusal a declaration that states INDEXES earns, which the two lists
/// follow.
const UNUSED_DEFINITIONS: &str = "One or more parameter values were invalid: Some \
                                  AttributeDefinitions are not used. AttributeDefinitions: [";

/// The whole refusal a declaration that states NO index earns: the counts of the two lists
/// do not match, and the sentence interpolates nothing.
const COUNT_MISMATCH: &str = "One or more parameter values were invalid: Number of attributes \
                              in KeySchema does not exactly match number of attributes \
                              defined in AttributeDefinitions";

/// One `KeySchemaElement`.
fn key(name: &str, key_type: &str) -> Value {
    json!({"AttributeName": name, "KeyType": key_type})
}

/// A `CreateTable` body: the table's own key schema, the attribute definitions as
/// `(name, type)` pairs, and the index lists it declares.
fn create_body(
    name: &str,
    keys: &[(&str, &str)],
    definitions: &[(&str, &str)],
    global: Value,
    local: Value,
) -> Value {
    let mut body = json!({
        "TableName": name,
        "BillingMode": "PAY_PER_REQUEST",
        "KeySchema": keys
            .iter()
            .map(|(attribute, key_type)| key(attribute, key_type))
            .collect::<Vec<Value>>(),
        "AttributeDefinitions": definitions
            .iter()
            .map(|(attribute, attribute_type)| json!({"AttributeName": attribute,
                                                      "AttributeType": attribute_type}))
            .collect::<Vec<Value>>(),
    });
    if !global.is_null() {
        body["GlobalSecondaryIndexes"] = global;
    }
    if !local.is_null() {
        body["LocalSecondaryIndexes"] = local;
    }
    body
}

/// One global secondary index over `keys`.
fn global_index(name: &str, keys: &[(&str, &str)]) -> Value {
    json!({
        "IndexName": name,
        "KeySchema": keys
            .iter()
            .map(|(attribute, key_type)| key(attribute, key_type))
            .collect::<Vec<Value>>(),
        "Projection": {"ProjectionType": "KEYS_ONLY"},
    })
}

/// What one row's refusal must say.
#[derive(Clone, Copy, Debug)]
enum Expected {
    /// The counts of the two lists do not match: what a declaration stating NO index earns.
    Counts,
    /// The two lists themselves: the attributes declared, and the attributes keyed on.
    Lists(&'static [&'static str], &'static [&'static str]),
}

/// One row of the refused table: the case, the table it asks for, the body, and what the
/// refusal must say.
type Row = (&'static str, &'static str, Value, Expected);

#[tokio::test]
async fn a_definition_no_schema_keys_on_is_refused_by_the_schemas_declared() {
    let router = emulator();

    let rows: [Row; 5] = [
        (
            "one unused definition, no index declared",
            "one-unused-table",
            create_body(
                "one-unused-table",
                &[("pk", "HASH")],
                &[("pk", "S"), ("spare", "S")],
                Value::Null,
                Value::Null,
            ),
            Expected::Counts,
        ),
        (
            "two unused definitions of different types, no index declared",
            "two-unused-table",
            create_body(
                "two-unused-table",
                &[("pk", "HASH"), ("sk", "RANGE")],
                &[("pk", "S"), ("sk", "N"), ("spare", "N"), ("other", "B")],
                Value::Null,
                Value::Null,
            ),
            Expected::Counts,
        ),
        (
            "an unused definition beside a global secondary index that keys on another",
            "unused-with-gsi-table",
            create_body(
                "unused-with-gsi-table",
                &[("pk", "HASH")],
                &[("pk", "S"), ("tag", "S"), ("spare", "S")],
                json!([global_index("by-tag", &[("tag", "HASH")])]),
                Value::Null,
            ),
            Expected::Lists(&["pk", "tag", "spare"], &["pk", "tag"]),
        ),
        (
            "an unused definition beside a local secondary index",
            "unused-with-lsi-table",
            create_body(
                "unused-with-lsi-table",
                &[("pk", "HASH"), ("sk", "RANGE")],
                &[("pk", "S"), ("sk", "S"), ("note", "N"), ("spare", "S")],
                Value::Null,
                json!([json!({
                    "IndexName": "by-note",
                    "KeySchema": [key("pk", "HASH"), key("note", "RANGE")],
                    "Projection": {"ProjectionType": "ALL"},
                })]),
            ),
            Expected::Lists(&["pk", "sk", "note", "spare"], &["pk", "sk", "note"]),
        ),
        (
            "the unused definition declared FIRST, with both index kinds",
            "unused-first-table",
            create_body(
                "unused-first-table",
                &[("pk", "HASH"), ("sk", "RANGE")],
                &[
                    ("spare", "B"),
                    ("pk", "S"),
                    ("sk", "S"),
                    ("note", "N"),
                    ("tag", "S"),
                ],
                json!([global_index("by-tag", &[("tag", "HASH")])]),
                json!([json!({
                    "IndexName": "by-note",
                    "KeySchema": [key("pk", "HASH"), key("note", "RANGE")],
                    "Projection": {"ProjectionType": "KEYS_ONLY"},
                })]),
            ),
            Expected::Lists(
                &["spare", "pk", "sk", "note", "tag"],
                &["pk", "sk", "note", "tag"],
            ),
        ),
    ];

    for (case, table, body, expected) in rows {
        let (status, answered) = call(&router, "CreateTable", body).await;
        let stated = message(&answered);
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} with {answered}"
        );
        match expected {
            Expected::Counts => assert_eq!(
                stated, COUNT_MISMATCH,
                "case {case:?}: expected the counts stated, got {stated:?}"
            ),
            Expected::Lists(declared, keyed_on) => {
                assert!(
                    stated.starts_with(UNUSED_DEFINITIONS),
                    "case {case:?}: expected the two-list refusal, got {stated:?}"
                );
                assert_eq!(
                    reported_lists(&stated),
                    (sorted_names(declared), sorted_names(keyed_on)),
                    "case {case:?}: expected the declared attributes and the attributes the \
                     schemas key on, got {stated:?}"
                );
            }
        }
        // A refused declaration creates nothing.
        let (status, said) = call(&router, "DescribeTable", json!({"TableName": table})).await;
        assert_eq!(
            (status, error_code(&said).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: a refused create must write no table, got {status} with {said}"
        );
    }
}

#[tokio::test]
async fn a_declaration_whose_every_definition_is_keyed_on_is_served() {
    let router = emulator();

    // The CONTROLS: the same declarations with the unused entries dropped, which span the
    // same ground — the table's key alone, a global secondary index's key, a local
    // secondary index's key, and both at once.
    let rows: [(&str, &str, Value, &[&str]); 3] = [
        (
            "the table's own key only",
            "served-plain-table",
            create_body(
                "served-plain-table",
                &[("pk", "HASH")],
                &[("pk", "S")],
                Value::Null,
                Value::Null,
            ),
            &["pk"],
        ),
        (
            "a global secondary index's key as well",
            "served-gsi-table",
            create_body(
                "served-gsi-table",
                &[("pk", "HASH")],
                &[("pk", "S"), ("tag", "S")],
                json!([global_index("by-tag", &[("tag", "HASH")])]),
                Value::Null,
            ),
            &["pk", "tag"],
        ),
        (
            "both index kinds, each keying on its own attribute",
            "served-both-table",
            create_body(
                "served-both-table",
                &[("pk", "HASH"), ("sk", "RANGE")],
                &[("pk", "S"), ("sk", "S"), ("note", "N"), ("tag", "S")],
                json!([global_index("by-tag", &[("tag", "HASH")])]),
                json!([json!({
                    "IndexName": "by-note",
                    "KeySchema": [key("pk", "HASH"), key("note", "RANGE")],
                    "Projection": {"ProjectionType": "ALL"},
                })]),
            ),
            &["pk", "sk", "note", "tag"],
        ),
    ];

    for (case, table, body, declared) in rows {
        ok(&router, "CreateTable", body).await;
        let described = describe_when_active(&router, case, table).await;
        let mut reported: Vec<String> = described["AttributeDefinitions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|definition| {
                definition["AttributeName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        reported.sort();
        assert_eq!(
            reported,
            sorted_names(declared),
            "case {case:?}: expected the declaration to be stored whole, got {described}"
        );
    }
}

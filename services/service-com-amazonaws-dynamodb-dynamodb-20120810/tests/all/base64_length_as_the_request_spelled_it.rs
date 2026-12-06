// SPDX-License-Identifier: CC0-1.0

//! The LENGTH a blob's undecodable base64 text is refused with, over every member that can
//! carry one.
//!
//! RULE — a blob is carried as base64 text (`smithy_query(query="shape",
//! shape="com.amazonaws.dynamodb#AttributeValue")`: the `B` datatype targets
//! `BinaryAttributeValue`, a blob, with no constraint trait on it, so the text is read by the
//! protocol's own deserializer rather than by modelled validation). Text that encodes no whole
//! group of bytes is refused before any handler runs — HTTP 400 under the protocol's own
//! `SerializationException`, with the reason under the capitalized `Message` member — and the
//! one variable part of that sentence is a LENGTH: the number of characters of the text
//! EXACTLY as the request body spelled it, counted before any character is skipped and before
//! anything is decoded. So a client that reads the number off the message is reading a count
//! of the characters it sent, and can line it up against its own request; a count of what is
//! left after the text is normalised points at nothing the request carried.
//!
//! The rows span what the rule generalises over: which operation and which member carry the
//! text (an item's attribute, a set member, an element of a list, a value inside a map, the
//! key a read or a write addresses, a legacy `Expected` value, a legacy `AttributeUpdates`
//! value, an expression value, a batched write), which characters the text weaves through the
//! groups (none, spaces, tabs, CR/LF, punctuation, leading and trailing runs), and how far the
//! characters that carry the bytes fall short of a whole group. One row per text, and the
//! length asserted is always the whole text's own — including the rows where the text's own
//! length is a multiple of four while the characters carrying the bytes are not.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, ok};
use crate::table_items::create_active_table;

/// The table every row of this suite addresses, keyed by one string attribute.
const TABLE: &str = "BlobLengths";

/// The error class a value this service could not read into the modelled input is refused
/// with, as the wire spells it.
const SERIALIZATION_EXCEPTION: &str = "com.amazon.coral.service#SerializationException";

/// The sentence such a refusal states, over the length the text as sent is.
fn stated_length(characters: usize) -> String {
    format!("Base64 encoded length is expected a multiple of 4 bytes but found: {characters}")
}

/// One row: the text a body carries where a blob is modelled, and where it carries it.
struct Row {
    /// What the row is about, named in every assertion it drives.
    case: &'static str,
    /// The operation whose body carries the text.
    operation: &'static str,
    /// The text, exactly as the body spells it.
    text: &'static str,
    /// How many characters that text is — the length the refusal must state.
    characters: usize,
    /// How many of them carry bytes, which is what makes the text undecodable and is NOT the
    /// number the refusal states.
    significant: usize,
    /// The body that carries the text at the position the row is about.
    body: fn(&str) -> Value,
}

/// Every position a blob can stand in, each carrying text that encodes no whole group.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an attribute of an item, a space woven between two groups",
            operation: "PutItem",
            text: "aGV sbG8",
            characters: 8,
            significant: 7,
            body: |text| json!({"TableName": TABLE, "Item": {"pk": {"S": "a"}, "b": {"B": text}}}),
        },
        Row {
            case: "a member of a binary set, line breaks woven through it",
            operation: "PutItem",
            text: "aGVs\nbG8h\nY",
            characters: 11,
            significant: 9,
            body: |text| {
                json!({"TableName": TABLE, "Item": {"pk": {"S": "a"}, "s": {"BS": [text]}}})
            },
        },
        Row {
            case: "an element of a list, punctuation woven through it",
            operation: "PutItem",
            text: "aG#Vs!bG8",
            characters: 9,
            significant: 7,
            body: |text| {
                json!({"TableName": TABLE,
                       "Item": {"pk": {"S": "a"}, "l": {"L": [{"B": text}]}}})
            },
        },
        Row {
            case: "a value inside a map, a carriage return and a line feed in it",
            operation: "PutItem",
            text: "YWJj\r\nYQ",
            characters: 8,
            significant: 6,
            body: |text| {
                json!({"TableName": TABLE,
                       "Item": {"pk": {"S": "a"}, "m": {"M": {"k": {"B": text}}}}})
            },
        },
        Row {
            case: "the key a read addresses, a single character padded with spaces",
            operation: "GetItem",
            text: "  Y  ",
            characters: 5,
            significant: 1,
            body: |text| json!({"TableName": TABLE, "Key": {"pk": {"B": text}}}),
        },
        Row {
            case: "the key a write addresses, tabs around two characters",
            operation: "UpdateItem",
            text: "\tQ Q\t",
            characters: 5,
            significant: 2,
            body: |text| {
                json!({"TableName": TABLE, "Key": {"pk": {"B": text}},
                       "AttributeUpdates": {"b": {"Action": "DELETE"}}})
            },
        },
        Row {
            case: "a legacy Expected value, spaces between the groups",
            operation: "UpdateItem",
            text: "QUJD QUJD Q",
            characters: 11,
            significant: 9,
            body: |text| {
                json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}},
                       "Expected": {"b": {"Value": {"B": text}}},
                       "AttributeUpdates": {"c": {"Action": "DELETE"}}})
            },
        },
        Row {
            case: "a legacy AttributeUpdates value, a trailing space run",
            operation: "UpdateItem",
            text: "QUJDQ   ",
            characters: 8,
            significant: 5,
            body: |text| {
                json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}},
                       "AttributeUpdates": {"b": {"Action": "PUT", "Value": {"B": text}}}})
            },
        },
        Row {
            case: "an expression value of an update, a space woven in",
            operation: "UpdateItem",
            text: "QUJD QUJDQ",
            characters: 10,
            significant: 9,
            body: |text| {
                json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}},
                       "UpdateExpression": "SET b = :v",
                       "ExpressionAttributeValues": {":v": {"B": text}}})
            },
        },
        Row {
            case: "an expression value of a read, no formatting at all",
            operation: "Query",
            text: "QUJDQ",
            characters: 5,
            significant: 5,
            body: |text| {
                json!({"TableName": TABLE, "KeyConditionExpression": "pk = :v",
                       "ExpressionAttributeValues": {":v": {"B": text}}})
            },
        },
        Row {
            case: "a legacy Expected value of a delete, a tab inside a group",
            operation: "DeleteItem",
            text: "QU\tJ",
            characters: 4,
            significant: 3,
            body: |text| {
                json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}},
                       "Expected": {"b": {"Value": {"B": text}}}})
            },
        },
        Row {
            case: "a batched write's item, punctuation and a space woven in",
            operation: "BatchWriteItem",
            text: "QU*JD Q",
            characters: 7,
            significant: 5,
            body: |text| {
                json!({"RequestItems":
                       {TABLE: [{"PutRequest": {"Item": {"pk": {"S": "a"},
                                                         "b": {"B": text}}}}]}})
            },
        },
    ]
}

#[tokio::test]
async fn the_length_an_undecodable_blob_is_refused_with_is_the_texts_own() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    for row in rows() {
        let case = row.case;
        let text = row.text;
        assert_eq!(
            text.chars().count(),
            row.characters,
            "case {case:?}: the row's own length must be the text's ({text:?})"
        );
        let (status, refused) = call(&router, row.operation, (row.body)(text)).await;
        assert_eq!(
            (
                status,
                refused
                    .get("__type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ),
            (400, SERIALIZATION_EXCEPTION),
            "case {case:?} ({text:?}): expected the text to decode to no blob, got {status} and \
             {refused}"
        );
        let expected = stated_length(row.characters);
        assert_eq!(
            refused.get("Message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?} ({text:?}): expected {expected:?} — the whole text's length, not the \
             {} characters that carry bytes — got {refused}",
            row.significant
        );
    }

    // Nothing of a refused request was read, so nothing of it was applied.
    let scanned = ok(&router, "Scan", json!({"TableName": TABLE})).await;
    assert_eq!(
        scanned["Count"],
        json!(0),
        "case \"after the refusals\": a refused write applied nothing, got {scanned}"
    );
}

#[tokio::test]
async fn text_whose_characters_do_encode_whole_groups_is_served_through_its_formatting() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The CONTROL for the rule above: the count the refusal states is the whole text's, while
    // WHETHER the text is refused at all is decided by the characters that carry the bytes. So
    // text whose own length is no multiple of four is still served when those characters are a
    // whole number of groups — and the bytes stored are the ones they decode to.
    for (case, text, canonical) in [
        ("a space between two groups", "aGVs bG8h", "aGVsbG8h"),
        ("a line break and a tab woven in", "aG\tVs\nbG8h", "aGVsbG8h"),
        ("punctuation around the groups", "#aGVsbG8h!", "aGVsbG8h"),
    ] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": case}, "b": {"B": text}}}),
        )
        .await;
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": case}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"]["b"],
            json!({"B": canonical}),
            "case {case:?} ({text:?}): expected the bytes its alphabet characters decode to, got \
             {read}"
        );
    }
}

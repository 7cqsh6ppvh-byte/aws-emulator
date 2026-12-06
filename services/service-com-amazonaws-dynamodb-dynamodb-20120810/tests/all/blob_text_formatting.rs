// SPDX-License-Identifier: CC0-1.0

//! The FORMATTING a base64 text standing where a blob is modelled may carry.
//!
//! RULE — a blob is carried as base64 text (`smithy_query(query="shape",
//! shape="com.amazonaws.dynamodb#AttributeValue")`: the `B` datatype targets
//! `BinaryAttributeValue`, a blob), and a base64 encoding is made of the 64 characters of the
//! alphabet and the padding that completes its last group. Every OTHER character carries none of
//! the bytes — the line breaks a wrapped encoding is split on, the spaces and tabs a
//! pretty-printed one is laid out with, and any other character standing between the groups —
//! so such characters are skipped and the bytes of the rest are the value. Two consequences,
//! both asserted here:
//!
//! * one payload encoded cleanly and the same payload encoded with those characters woven
//!   through it are ONE value: the same bytes are stored and the same canonical text is read
//!   back, wherever a blob stands;
//! * because they are one value, they are EQUAL wherever this service compares blobs — a binary
//!   set listing both lists one member twice, which is the refusal a set with a repeated member
//!   earns.
//!
//! Which text decodes to no bytes at all is then decided by the SIGNIFICANT characters — text
//! whose alphabet characters are not a whole number of groups encodes nothing, whatever
//! formatting stands between them — while the length such a refusal STATES is the length of
//! the text as the request carried it, formatting included, which is the count a client can
//! line up against the text it sent (the sibling suite [`crate::payload_slot_and_blob_text`]
//! pins that sentence for text carrying no formatting at all).
//!
//! The rows span the characters woven in (space, tab, CR/LF, punctuation, leading and trailing
//! runs), where the text stands (an attribute, a member of a binary set, inside a list and
//! inside a map, a key), and the padding the encoding carries (none, one character, two).

use serde_json::{json, Value};

use crate::emulator::{call, emulator, ok};
use crate::table_items::create_active_table;

/// The table every row of this suite addresses.
const TABLE: &str = "Blobs";

/// The error class a value this service could not read into the modelled input is refused
/// with, as the wire spells it.
const SERIALIZATION_EXCEPTION: &str = "com.amazon.coral.service#SerializationException";

/// One payload every row of the first case encodes, and the CANONICAL text of it: every row
/// stores the same bytes, so what is read back is this text whatever the row sent.
const CLEAN: &str = "aGVsbG8h";

#[tokio::test]
async fn base64_formatting_characters_carry_none_of_the_bytes_a_blob_decodes_to() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    /// One row: the text the body carries where a blob is modelled.
    struct Row {
        case: &'static str,
        text: &'static str,
    }
    // Every row encodes the SAME payload: the clean text, and that text with characters the
    // alphabet does not carry woven through it.
    let rows = &[
        Row {
            case: "the clean encoding",
            text: CLEAN,
        },
        Row {
            case: "a space between two groups",
            text: "aGVs bG8h",
        },
        Row {
            case: "a line break between two groups",
            text: "aGVs\nbG8h",
        },
        Row {
            case: "a carriage return and a line feed, as a wrapped encoding carries",
            text: "aGVs\r\nbG8h",
        },
        Row {
            case: "a tab inside a group",
            text: "aG\tVsbG8h",
        },
        Row {
            case: "punctuation woven through the groups",
            text: "aGV#sbG8!h*",
        },
        Row {
            case: "whitespace before and after the whole text",
            text: "  aGVsbG8h\n",
        },
    ];
    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let key = format!("item-{at}");
        // The text stands in every position a blob can: an attribute of its own, a member of a
        // binary set, an element of a list and the value of a map entry.
        ok(
            &router,
            "PutItem",
            json!({
                "TableName": TABLE,
                "Item": {
                    "pk": {"S": key},
                    "b": {"B": row.text},
                    "s": {"BS": [row.text]},
                    "l": {"L": [{"B": row.text}]},
                    "m": {"M": {"inner": {"B": row.text}}},
                },
            }),
        )
        .await;
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": key}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"]["b"],
            json!({"B": CLEAN}),
            "case {case:?}: the bytes stored are the ones the alphabet characters decode to, \
             got {read}"
        );
        assert_eq!(
            read["Item"]["s"],
            json!({"BS": [CLEAN]}),
            "case {case:?}: so are a binary set's own members, got {read}"
        );
        assert_eq!(
            read["Item"]["l"],
            json!({"L": [{"B": CLEAN}]}),
            "case {case:?}: so is a blob inside a list, got {read}"
        );
        assert_eq!(
            read["Item"]["m"],
            json!({"M": {"inner": {"B": CLEAN}}}),
            "case {case:?}: so is one inside a map, got {read}"
        );
    }
}

#[tokio::test]
async fn an_encoding_that_carries_padding_decodes_through_its_formatting_too() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The rows differ along how much PADDING the encoding carries — a whole group needs none,
    // one byte short needs one character, two bytes short needs two — because the padding is
    // part of the encoding and the formatting around it is not.
    let rows: &[(&str, &str, &str)] = &[
        ("no padding", "YWJj", "YW Jj"),
        ("one padding character", "YWI=", "YWI ="),
        ("two padding characters", "YQ==", "YQ\n=\n="),
    ];
    for (case, clean, formatted) in rows {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE,
                   "Item": {"pk": {"S": clean}, "b": {"B": formatted}}}),
        )
        .await;
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": clean}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"]["b"],
            json!({"B": clean}),
            "case {case:?}: expected the bytes {clean:?} encodes, got {read}"
        );
    }
}

#[tokio::test]
async fn a_binary_set_listing_two_encodings_of_one_payload_lists_one_member_twice() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // Two members that differ ONLY in the characters the alphabet does not carry are one
    // member of the set, so the set lists it twice — which is the duplicate-member refusal,
    // naming the members as they are re-encoded from the bytes they decoded to.
    let (status, refused) = call(
        &router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {"pk": {"S": "twin"}, "s": {"BS": [CLEAN, "aGVs\nbG8h"]}},
        }),
    )
    .await;
    let stated = refused
        .get("message")
        .or_else(|| refused.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        status, 400,
        "case \"two encodings of one payload\": expected the set to be refused, got {status} \
         and {refused}"
    );
    let duplicates = format!(
        "One or more parameter values were invalid: Input collection \
         [\"{CLEAN}\",\"{CLEAN}\"]of type BS contains duplicates."
    );
    assert!(
        stated.contains(&duplicates),
        "case \"two encodings of one payload\": expected {duplicates:?}, got {refused}"
    );
    assert_eq!(
        held(&router, "twin").await,
        None,
        "case \"two encodings of one payload\": the refused write stored nothing"
    );

    // The CONTROL: two DISTINCT payloads, one of them carrying that formatting, are two
    // members — so the set is stored and holds both, canonically encoded.
    ok(
        &router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {"pk": {"S": "pair"}, "s": {"BS": [CLEAN, "YWJ\tj"]}},
        }),
    )
    .await;
    let mut members: Vec<String> = held(&router, "pair")
        .await
        .unwrap_or_else(|| panic!("the two-member set must have been stored"))["s"]["BS"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    members.sort();
    assert_eq!(
        members,
        vec!["YWJj".to_string(), CLEAN.to_string()],
        "case \"two payloads, one formatted\": expected both members, canonically encoded"
    );
}

#[tokio::test]
async fn the_length_a_blobs_refusal_states_is_the_length_of_the_text_as_it_arrived() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The formatting characters carry none of the bytes, so WHETHER the text decodes is
    // decided by the characters that do; the length the refusal states is the whole text's
    // own. The rows differ along how much formatting they carry, where it stands, how far the
    // significant characters fall short — and whether the text's own length is a multiple of
    // four while its significant characters are not.
    let rows: &[(&str, &str, usize)] = &[
        ("one significant character short, a space woven in", "aGV sbG8", 8),
        ("one significant character over, line breaks woven in", "aGVs\nbG8h\nY", 11),
        ("a single significant character, padded with spaces", "  Y  ", 5),
        ("a single significant character between two tabs", "\tY\t", 3),
        ("punctuation woven through characters that fall short", "aG#Vs!bG8", 9),
        ("no formatting at all, two characters", "YQ", 2),
    ];
    for (case, text, characters) in rows {
        let (status, refused) = call(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": "short"}, "b": {"B": text}}}),
        )
        .await;
        assert_eq!(
            (
                status,
                refused.get("__type").and_then(Value::as_str).unwrap_or_default()
            ),
            (400, SERIALIZATION_EXCEPTION),
            "case {case:?}: expected the text to decode to no blob, got {status} and {refused}"
        );
        assert_eq!(
            refused.get("Message").and_then(Value::as_str),
            Some(
                format!(
                    "Base64 encoded length is expected a multiple of 4 bytes but found: \
                     {characters}"
                )
                .as_str()
            ),
            "case {case:?}: expected the length of the text as it arrived, got {refused}"
        );
    }
    let scanned = ok(&router, "Scan", json!({"TableName": TABLE})).await;
    assert_eq!(
        scanned["Count"],
        json!(0),
        "case \"after the undecodable texts\": a refused write applied nothing, got {scanned}"
    );
}

/// What the table holds for `key`, read consistently — `None` for a key holding no item.
async fn held(router: &smithy_server_runtime::MultiServiceRouter, key: &str) -> Option<Value> {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": key}}, "ConsistentRead": true}),
    )
    .await;
    read.get("Item").filter(|item| !item.is_null()).cloned()
}

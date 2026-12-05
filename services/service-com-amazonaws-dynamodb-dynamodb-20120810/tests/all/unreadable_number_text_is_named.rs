// SPDX-License-Identifier: CC0-1.0

//! The sentence a text that denotes NO NUMBER earns, and the ONE template it is stated
//! through.
//!
//! The rule, one level above the recorded case (a `BatchWriteItem` whose delete key carried an
//! `N` of no characters):
//!
//! > A text an `N` carries that cannot be read as a number at all is refused with
//! > `ValidationException` stating "The parameter cannot be converted to a numeric value: "
//! > followed by the text the request sent. The separator and the text follow the sentence
//! > WHATEVER the text is, so the sentence keeps one shape across every such text — a text of
//! > no characters included, which leaves the sentence ending in the separator rather than
//! > taking a shape of its own.
//!
//! The rows differ along what the rule generalises over: the FORM the unreadable text takes (no
//! characters at all, whitespace, a word, a sign with no digits, two decimal points, a
//! hexadecimal spelling, an exponent with no mantissa, a thousands separator and a
//! not-a-number word), and the SURFACE the text arrives through — an item attribute of a write,
//! a key of a read and of a write, and an expression value of a query — because the rule is the
//! numeric domain's rather than one operation's. Which ENVELOPE a surface states its clause in
//! is that surface's own, so each surface carries its own and the whole message is asserted.
//!
//! Every call goes over the wire through the real router, and the control — a text that IS a
//! number — is served on every surface, so nothing here passes by refusing everything.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row addresses: a string partition key and a NUMBER sort key, so a number
/// can arrive as a key as well as as an attribute.
const TABLE: &str = "UnreadableNumberTexts";

/// The envelope a clause about a value an item-API MEMBER carried is stated inside; a clause
/// about a value an expression carried is stated on its own.
const ENVELOPE: &str = "1 validation error detected: ";

/// The sentence, and the separator that introduces the text it could not convert.
const NOT_NUMERIC: &str = "The parameter cannot be converted to a numeric value";

/// The clause `text` earns: the sentence, the separator, and the text as the request sent it.
fn conversion_clause(text: &str) -> String {
    format!("{NOT_NUMERIC}: {text}")
}

/// An emulator holding one active table.
async fn seeded() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "N"},
            ],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(&router, "the unreadable-number table", TABLE).await;
    router
}

/// The forms a text that denotes no number at all takes.
fn unreadable_texts() -> Vec<(&'static str, String)> {
    vec![
        // The recorded case: a text of NO characters, which leaves nothing after the
        // separator.
        ("no characters at all", String::new()),
        ("a single space", " ".to_string()),
        ("a word", "abc".to_string()),
        ("a sign with no digits", "-".to_string()),
        ("two decimal points", "1.2.3".to_string()),
        ("a hexadecimal spelling", "0x10".to_string()),
        ("an exponent with no mantissa", "e2".to_string()),
        ("a thousands separator", "1,000".to_string()),
        ("the not-a-number word", "NaN".to_string()),
    ]
}

/// One surface a number arrives through: the operation, the request built around the `N` text,
/// and whether that surface states its clause inside the per-member validation envelope.
struct Surface {
    case: &'static str,
    operation: &'static str,
    request: fn(&str) -> Value,
    enveloped: bool,
}

/// A key naming the table's two key attributes, with `sk` carrying `text`.
fn key_with(text: &str) -> Value {
    json!({"pk": {"S": "unreadable"}, "sk": {"N": text}})
}

/// An item whose `v` attribute carries `text`, under a well-formed key.
fn item_with(text: &str) -> Value {
    json!({"pk": {"S": "unreadable"}, "sk": {"N": "1"}, "v": {"N": text}})
}

fn surfaces() -> Vec<Surface> {
    vec![
        Surface {
            case: "an item attribute of PutItem",
            operation: "PutItem",
            request: |text| json!({"TableName": TABLE, "Item": item_with(text)}),
            enveloped: true,
        },
        Surface {
            case: "a key of GetItem",
            operation: "GetItem",
            request: |text| json!({"TableName": TABLE, "Key": key_with(text)}),
            enveloped: false,
        },
        Surface {
            case: "a key of DeleteItem",
            operation: "DeleteItem",
            request: |text| json!({"TableName": TABLE, "Key": key_with(text)}),
            enveloped: true,
        },
        Surface {
            case: "an expression value of a Query key condition",
            operation: "Query",
            request: |text| {
                json!({
                    "TableName": TABLE,
                    "KeyConditionExpression": "pk = :p AND sk = :s",
                    "ExpressionAttributeValues": {
                        ":p": {"S": "unreadable"},
                        ":s": {"N": text},
                    },
                })
            },
            enveloped: false,
        },
    ]
}

/// RULE: every text that denotes no number earns the one sentence, with the separator and the
/// text after it — whatever the text is and whichever surface carried it.
#[tokio::test]
async fn a_text_that_denotes_no_number_is_named_after_the_one_sentence() {
    let router = seeded().await;

    for surface in surfaces() {
        for (form, text) in unreadable_texts() {
            let case = format!("{} carrying {form}", surface.case);
            let (status, answered) = call(&router, surface.operation, (surface.request)(&text)).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?}: a text that is no number is refused, got {status} with \
                 {answered}"
            );
            let clause = conversion_clause(&text);
            let expected = match surface.enveloped {
                true => format!("{ENVELOPE}{clause}"),
                false => clause,
            };
            let stated = message(&answered);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?} with {answered}"
            );
        }
    }
}

/// The control: a text that IS a number is served on every one of those surfaces, so the
/// refusals above are about the text and not about the request around it.
#[tokio::test]
async fn a_text_that_is_a_number_is_served_on_every_surface() {
    let router = seeded().await;

    for surface in surfaces() {
        let case = format!("{} carrying a number", surface.case);
        let (status, answered) = call(&router, surface.operation, (surface.request)("1")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a well-formed number is served, got {status} with {answered}"
        );
    }
}

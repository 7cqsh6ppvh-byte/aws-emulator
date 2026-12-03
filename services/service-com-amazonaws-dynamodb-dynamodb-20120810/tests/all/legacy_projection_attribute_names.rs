// SPDX-License-Identifier: CC0-1.0

//! WHAT a read may list in the legacy `AttributesToGet`: an attribute NAME, held to the one
//! rule every attribute name a request carries is held to.
//!
//! RULE: an element of `AttributesToGet` is an attribute name — the member targets
//! `AttributeNameList`, a list of `AttributeName` (`smithy_query(query="shape",
//! shape="com.amazonaws.dynamodb#AttributeNameList")` gives `@length` min 1 over members of
//! `@length` 0..65535) — so a name of no bytes names no attribute for the read to report and a
//! name past the bound is no name at all: either is refused `ValidationException` (HTTP 400)
//! with that rule's own sentence, `Empty attribute name` for the first and the ceiling's
//! sentence for the second, stated bare because a READ states a clause about a value it was
//! pointed at outside the counting envelope. A name INSIDE the bound is served, and the read
//! reports the attribute it names.
//!
//! The rows are a TABLE spanning what the rule generalises over: HOW the name breaks the rule
//! or satisfies it (no bytes at all, one character, exactly the modelled maximum, one byte past
//! it) and WHICH read surface carried it (`GetItem`, `Query`, `Scan`, `BatchGetItem`, each
//! being a reader whose projection the legacy member states). Every request goes over the wire
//! (`POST /` with `X-Amz-Target: DynamoDB_20120810.<Operation>`) through the same
//! `MultiServiceRouter` the emulator's front doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row reads.
const TABLE: &str = "LegacyProjectionNames";

/// The longest an attribute NAME may be, in bytes (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#AttributeName")` gives `@length` 0..65535).
const MAX_ATTRIBUTE_NAME_BYTES: usize = 65535;

/// AWS's fixed sentence for a name of no bytes at all: no variable part.
const EMPTY_NAME: &str = "Empty attribute name";

/// AWS's sentence for a name past the bound: the first size that is too large, with no member
/// path and nothing of the name it refused.
fn too_large() -> String {
    format!(
        "Attribute name is too large, must be less than {} bytes",
        MAX_ATTRIBUTE_NAME_BYTES + 1
    )
}

/// The head of a message: a refusal that echoed a 64 KB value back is no text to print whole.
fn head_of(text: &str) -> String {
    let head: String = text.chars().take(160).collect();
    if head.len() < text.len() {
        format!("{head}… [{} bytes]", text.len())
    } else {
        head
    }
}

/// The emulator holding that table with one item in it, whose attributes are what a served
/// projection reports.
async fn seeded() -> MultiServiceRouter {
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
    describe_when_active(&router, "the projection table", TABLE).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "p"}, "note": {"S": "n"}}}),
    )
    .await;
    router
}

/// Every read surface one name is driven through: the surface's name, the operation, and the
/// request stating its projection as `AttributesToGet` over `name`.
fn surfaces(name: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "GetItem",
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}}, "AttributesToGet": [name]}),
        ),
        (
            "Query",
            "Query",
            json!({"TableName": TABLE,
                   "KeyConditions": {"pk": {"ComparisonOperator": "EQ",
                                            "AttributeValueList": [{"S": "p"}]}},
                   "AttributesToGet": [name]}),
        ),
        (
            "Scan",
            "Scan",
            json!({"TableName": TABLE, "AttributesToGet": [name]}),
        ),
        (
            "BatchGetItem",
            "BatchGetItem",
            json!({"RequestItems": {TABLE: {"Keys": [{"pk": {"S": "p"}}],
                                            "AttributesToGet": [name]}}}),
        ),
    ]
}

#[tokio::test]
async fn a_projected_name_outside_the_bound_is_refused_on_every_read_that_lists_one() {
    let router = seeded().await;

    // The rows differ along HOW the name breaks the rule: no bytes at all, one byte past the
    // bound in ASCII, and one byte past it spelled in two-byte characters, so the unit the
    // bound is counted in is pinned as BYTES rather than characters.
    for (case, name, sentence) in [
        ("an empty name", String::new(), EMPTY_NAME.to_string()),
        (
            "one ASCII byte past the bound",
            "m".repeat(MAX_ATTRIBUTE_NAME_BYTES + 1),
            too_large(),
        ),
        (
            // 'é' is two bytes in UTF-8, so half as many characters reach the same byte count.
            "one byte past the bound in two-byte characters",
            "é".repeat(MAX_ATTRIBUTE_NAME_BYTES / 2 + 1),
            too_large(),
        ),
    ] {
        for (surface, operation, request) in surfaces(&name) {
            let case = format!("{case}: {surface}");
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException, got {status} with {code:?} \
                 {head:?}",
                code = error_code(&body),
                head = head_of(&message(&body))
            );
            assert_eq!(
                head_of(&message(&body)),
                head_of(&sentence),
                "case {case:?}: expected the sentence for the rule the name broke, got {got:?}",
                got = head_of(&message(&body))
            );
        }
    }
}

#[tokio::test]
async fn a_projected_name_inside_the_bound_is_served_by_every_read_that_lists_one() {
    let router = seeded().await;

    // The rows differ along the LENGTH a name inside the bound takes: one character, the
    // stored attribute's own name, and exactly the modelled maximum — a name the item does
    // not carry reports no attribute rather than refusing the read.
    for (case, name, reported) in [
        ("one character", "a".to_string(), false),
        ("the stored attribute's name", "note".to_string(), true),
        (
            "a name of exactly the bound",
            "m".repeat(MAX_ATTRIBUTE_NAME_BYTES),
            false,
        ),
    ] {
        for (surface, operation, request) in surfaces(&name) {
            let case = format!("{case}: {surface}");
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a name inside the bound is served, got {status} with {head:?}",
                head = head_of(&message(&body))
            );
            // What the read REPORTS is the projection it was given: the one attribute the
            // name addresses where the item carries it, and nothing at all where it does not.
            let item = match surface {
                "GetItem" => body["Item"].clone(),
                "BatchGetItem" => body["Responses"][TABLE][0].clone(),
                _ => body["Items"][0].clone(),
            };
            let carried = item.get(&name).is_some();
            assert_eq!(
                carried, reported,
                "case {case:?}: expected the projected attribute to be reported={reported}, got \
                 {head:?}",
                head = head_of(&item.to_string())
            );
            assert!(
                item.get("pk").is_none(),
                "case {case:?}: a projection reports only what it named, got {head:?}",
                head = head_of(&item.to_string())
            );
        }
    }
}

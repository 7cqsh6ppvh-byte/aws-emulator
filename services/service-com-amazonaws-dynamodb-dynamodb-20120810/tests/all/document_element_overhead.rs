// SPDX-License-Identifier: CC0-1.0

//! What ONE element nested in a document costs the bytes a write is weighed by.
//!
//! RULE: an item's size is the bytes its attribute names and values hold, and a `L` or `M`
//! value holds "3 bytes of overhead, plus the size of each element or key-value pair" with
//! ONE byte of overhead per element on top of the stored value (the Developer Guide's "Item
//! sizes and formats", under which a map entry also carries the bytes of the name that
//! addresses it). So a document of `n` elements costs `3 + n` bytes beside the elements
//! themselves, and that total is what BOTH surfaces that weigh an item read: the capacity a
//! write consumes — one unit per 1 KB, rounded up — and the documented 400 KB item ceiling
//! ("Service, Account, and Table Quotas": "The maximum item size in DynamoDB is 400 KB").
//!
//! The suites are TABLES over what the rule generalises over: how many elements the document
//! holds, whether it is a list or a map, how long its elements and its entry names are, and
//! how deeply the documents nest — each row's expectation computed from the rule rather than
//! from one recorded figure. The ceiling is then read off the service by driving the item
//! whose charged size is exactly the quota and the one element past it, which is where a
//! per-element byte of difference shows as an accept turning into a refusal.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, message, ok};

/// The table every row writes into: one string partition key, on demand, so nothing here is
/// about provisioned capacity.
const SIZED: &str = "DocumentElements";

/// How many bytes one write capacity unit covers: "one write capacity unit represents one
/// write per second for an item up to 1 KB in size".
const WRITE_UNIT_BYTES: i64 = 1024;

/// The documented item-size quota.
const ITEM_QUOTA: i64 = 400 * 1024;

/// AWS's sentence for an item a write carries that crosses that quota.
const TOO_LARGE: &str = "Item size has exceeded the maximum allowed size";

/// The three bytes of overhead a document itself costs, whatever it holds.
const DOCUMENT_OVERHEAD: i64 = 3;

/// The one byte of overhead each of its elements costs beside the element's own bytes.
const ELEMENT_OVERHEAD: i64 = 1;

async fn table(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": SIZED,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(router, "the sized table", SIZED).await;
}

/// The capacity units a `PutItem` of `item` reported consuming.
async fn write_units(router: &MultiServiceRouter, case: &str, item: Value) -> f64 {
    let answered = ok(
        router,
        "PutItem",
        json!({
            "TableName": SIZED,
            "Item": item,
            "ReturnConsumedCapacity": "TOTAL",
        }),
    )
    .await;
    answered["ConsumedCapacity"]["CapacityUnits"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: no ConsumedCapacity.CapacityUnits in {answered}"))
}

/// A list of `elements` strings of `each` characters.
fn list_of(elements: usize, each: usize) -> Value {
    let element = "a".repeat(each);
    json!({"L": (0..elements).map(|_| json!({"S": element})).collect::<Vec<Value>>()})
}

/// A map of `entries` entries, each named by `name_len` characters and holding a string of
/// `each` characters.
fn map_of(entries: usize, name_len: usize, each: usize) -> Value {
    let element = "a".repeat(each);
    let mut held = Map::new();
    for at in 0..entries {
        // Names of one length, distinct in their trailing characters, so every entry is a
        // separate entry and all of them cost the same name bytes.
        let name = format!("{at:0>name_len$}");
        held.insert(name, json!({"S": element}));
    }
    json!({"M": Value::Object(held)})
}

/// One row of the capacity table: the case, the key the item is written at, the document the
/// item carries under the attribute `doc`, and the bytes that document holds by the rule.
struct Document {
    case: &'static str,
    key: &'static str,
    held: Value,
    /// The bytes the VALUE costs: the document's own overhead, one byte per element, and the
    /// elements (and, for a map, the names that address them).
    value_bytes: i64,
}

fn document_rows() -> Vec<Document> {
    vec![
        Document {
            case: "an empty list",
            key: "l0",
            held: list_of(0, 2),
            value_bytes: DOCUMENT_OVERHEAD,
        },
        Document {
            case: "a one-element list",
            key: "l1",
            held: list_of(1, 2),
            value_bytes: DOCUMENT_OVERHEAD + ELEMENT_OVERHEAD + 2,
        },
        Document {
            case: "a 500-element list of two-byte strings",
            key: "l500",
            held: list_of(500, 2),
            value_bytes: DOCUMENT_OVERHEAD + 500 * (ELEMENT_OVERHEAD + 2),
        },
        Document {
            case: "a 1500-element list of two-byte strings",
            key: "l1500",
            held: list_of(1500, 2),
            value_bytes: DOCUMENT_OVERHEAD + 1500 * (ELEMENT_OVERHEAD + 2),
        },
        Document {
            case: "a 300-element list of 20-byte strings",
            key: "l300",
            held: list_of(300, 20),
            value_bytes: DOCUMENT_OVERHEAD + 300 * (ELEMENT_OVERHEAD + 20),
        },
        Document {
            case: "a one-entry map named by one character",
            key: "m1",
            held: map_of(1, 1, 2),
            value_bytes: DOCUMENT_OVERHEAD + (ELEMENT_OVERHEAD + 1 + 2),
        },
        Document {
            case: "a 400-entry map named by three characters",
            key: "m400",
            held: map_of(400, 3, 2),
            value_bytes: DOCUMENT_OVERHEAD + 400 * (ELEMENT_OVERHEAD + 3 + 2),
        },
        Document {
            case: "a list of lists, each of two elements",
            key: "nested",
            held: json!({"L": (0..200)
                .map(|_| list_of(2, 2))
                .collect::<Vec<Value>>()}),
            // The outer list's own overhead and one byte per inner list, each of which costs
            // its own overhead and one byte per element beside the elements.
            value_bytes: DOCUMENT_OVERHEAD
                + 200 * (ELEMENT_OVERHEAD + DOCUMENT_OVERHEAD + 2 * (ELEMENT_OVERHEAD + 2)),
        },
    ]
}

/// RULE over the capacity a write consumes: the item's bytes are its key attribute, the
/// document attribute's name and the document itself, and the units are that total over 1 KB
/// rounded up.
#[tokio::test]
async fn the_capacity_a_write_consumes_counts_one_byte_per_document_element() {
    let router = emulator();
    table(&router).await;

    for row in document_rows() {
        // The item is the key attribute and the document, so its bytes are the key's name and
        // value, the document attribute's name, and the document's own bytes.
        let item_bytes = ("pk".len() + row.key.len() + "doc".len()) as u64
            + u64::try_from(row.value_bytes).expect("a document of a bounded size");
        let expected = item_bytes.div_ceil(u64::try_from(WRITE_UNIT_BYTES).expect("1 KB"));
        let item = json!({"pk": {"S": row.key}, "doc": row.held});
        let units = write_units(&router, row.case, item).await;
        assert_eq!(
            units,
            expected as f64,
            "case {:?}: an item of {item_bytes} bytes must consume {expected} capacity \
             unit(s), got {units}",
            row.case
        );
    }
}

/// How many characters each element of the ceiling probe holds, and what one element of it
/// therefore costs.
const CEILING_ELEMENT_CHARS: i64 = 20;
const CEILING_ELEMENT_BYTES: i64 = ELEMENT_OVERHEAD + CEILING_ELEMENT_CHARS;

/// RULE at the documented ceiling: the item charged exactly 400 KB is stored and the one
/// element past it is refused, which is where one byte per element shows.
///
/// The probe is built from the rule: the key's bytes, the attribute name, the document's own
/// overhead and `n` elements add up to the quota EXACTLY for the accepted row, so an item
/// counted with any other per-element overhead would not land on it.
#[tokio::test]
async fn the_item_ceiling_counts_one_byte_per_document_element() {
    let router = emulator();
    table(&router).await;

    // `pk` (2) + the key value + `doc` (3) + the document's 3 bytes + n elements = the quota.
    let elements = (ITEM_QUOTA - 2 - 1 - 3 - DOCUMENT_OVERHEAD) / CEILING_ELEMENT_BYTES;
    let key_chars = ITEM_QUOTA - 2 - 3 - DOCUMENT_OVERHEAD - elements * CEILING_ELEMENT_BYTES;
    assert!(
        key_chars >= 1,
        "the probe needs at least a one-character key, got {key_chars}"
    );
    let key = "k".repeat(usize::try_from(key_chars).expect("a small key"));
    let elements = usize::try_from(elements).expect("a bounded element count");

    // At the quota: stored.
    let at = json!({
        "pk": {"S": key.clone()},
        "doc": list_of(elements, usize::try_from(CEILING_ELEMENT_CHARS).expect("a small element")),
    });
    let (status, body) = call(
        &router,
        "PutItem",
        json!({"TableName": SIZED, "Item": at}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"an item charged exactly {ITEM_QUOTA} bytes\": expected it stored, got {status} \
         with {body}"
    );

    // One element more: refused, and the item at that key stays as it was stored.
    let past = json!({
        "pk": {"S": key.clone()},
        "doc": list_of(elements + 1, usize::try_from(CEILING_ELEMENT_CHARS).expect("a small element")),
    });
    let (status, body) = call(
        &router,
        "PutItem",
        json!({"TableName": SIZED, "Item": past}),
    )
    .await;
    assert_eq!(
        (status, message(&body).as_str()),
        (400, TOO_LARGE),
        "case \"one element past the quota\": expected the over-size refusal, got {status} with \
         {body}"
    );

    let read = ok(
        &router,
        "GetItem",
        json!({
            "TableName": SIZED,
            "Key": {"pk": {"S": key}},
            "ProjectionExpression": "pk",
            "ConsistentRead": true,
        }),
    )
    .await;
    assert_eq!(
        read["Item"]["pk"]["S"].as_str().map(str::len),
        Some(key_chars as usize),
        "case \"one element past the quota\": the refused write must leave the stored item \
         alone, got {read}"
    );
}

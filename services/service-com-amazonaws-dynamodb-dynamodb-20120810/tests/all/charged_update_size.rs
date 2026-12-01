// SPDX-License-Identifier: CC0-1.0

//! What an `UpdateItem` is CHARGED for beside the item it leaves behind: the locations an
//! arithmetic clause reads, and the bytes a document element costs.
//!
//! Two rules, each asserted over a set of inputs rather than one example:
//!
//! 1. an arithmetic assignment (`SET g = p + q`) has to READ both of its operands before it
//!    can store anything, so each operand it names is part of what the request asked for and
//!    is charged the bytes it holds — leaving the key, and whatever else the change never
//!    names, as the untouched part charged at its floor
//!    (`crate::state::UNTOUCHED_PORTION_FLOOR_BYTES`). Two consequences a caller can read off
//!    the boundary: the largest operand such a write may carry does NOT move while the
//!    addressed key stays under that floor, and it DOES move by the operand attributes' own
//!    name bytes — which an `ExpressionAttributeNames` alias does not shrink, because what is
//!    charged is the attribute the alias resolves to;
//! 2. every element nested in a document costs one byte beside what ADDRESSES it, and that
//!    address is charged exactly once: a map entry is addressed by its NAME, which the
//!    document stores and the item is charged for, while a list element is addressed by an
//!    INDEX the document stores nothing of, so the index the request names is charged as part
//!    of what that request asked for. So an assignment whose target reaches into a document
//!    tops out below a plain assignment's ceiling by what the document it builds costs plus
//!    that address, and an assignment into a one-element list and one into a one-entry map
//!    keyed by one character move the ceiling by the same amount.
//!
//! Both are read off the ceiling the documented 400 KB item quota puts on one update
//! ("Service, Account, and Table Quotas": "The maximum item size in DynamoDB is 400 KB"),
//! which is the only surface that reports them: the write one byte past it is refused HTTP
//! 400 `ValidationException` with AWS's sentence for an update, and the write at it is
//! stored. Every ceiling below is BISECTED out of the service rather than written down, and
//! each row is held to the difference the rule predicts from the first row's.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, message, ok};

use service_com_amazonaws_dynamodb_dynamodb_20120810::state::UNTOUCHED_PORTION_FLOOR_BYTES;

/// The table every row of this suite writes into: one string partition key, on demand, so
/// nothing here is about provisioned capacity.
const SIZED: &str = "ChargedUpdates";

/// The documented item-size quota, which is what every ceiling below is measured against.
const ITEM_QUOTA: usize = 400 * 1024;

/// AWS's sentence for an update whose resulting item crosses that quota.
const TOO_LARGE: &str = "Item size to update has exceeded the maximum allowed size";

/// An operand length every row of this suite admits, and one no row can: the bisection
/// starts from this pair, having checked both ends. Both sit within a few hundred bytes of
/// the quota, so a ceiling is found in a handful of probes rather than a hot run of them.
const SURELY_ADMITTED: usize = ITEM_QUOTA - 300;
const SURELY_REFUSED: usize = ITEM_QUOTA + 50;

/// The key one probe writes at: the row's own letter, the probe's number, and whatever
/// padding the LENGTH this row is about needs — so every probe of a row addresses a key of
/// the same length and no two probes share a partition key.
fn probe_key(row: char, probe: usize, len: usize) -> String {
    let head = format!("{row}{probe:02}");
    format!("{head}{}", "z".repeat(len.saturating_sub(head.len())))
}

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

/// One probe: seed the item at `key` with the attributes the clause reads, then state
/// `expression` with an operand of `operand_len` bytes, and answer the HTTP status and the
/// refusal message.
async fn probe(
    router: &MultiServiceRouter,
    case: &str,
    key: &str,
    seed: &Map<String, Value>,
    expression: &str,
    names: Option<&Value>,
    operand_len: usize,
) -> (u16, String) {
    let mut item = seed.clone();
    item.insert("pk".to_string(), json!({"S": key}));
    ok(
        router,
        "PutItem",
        json!({"TableName": SIZED, "Item": Value::Object(item)}),
    )
    .await;
    let mut request = json!({
        "TableName": SIZED,
        "Key": {"pk": {"S": key}},
        "UpdateExpression": expression,
        "ExpressionAttributeValues": {":v": {"S": "x".repeat(operand_len)}},
    });
    if let Some(names) = names {
        request["ExpressionAttributeNames"] = names.clone();
    }
    let (status, body) = call(router, "UpdateItem", request).await;
    assert!(
        status == 200 || status == 400,
        "case {case:?}: an update is either served or refused, got {status} with {body}"
    );
    (status, message(&body))
}

/// The largest `:v` this row's update is admitted with, bisected over the two probes the
/// ceiling sits between — so the figure is read off the SERVICE rather than written down.
///
/// Each probe writes at its own partition key, of the length this row is about, so no key
/// takes two of these writes and the per-key throughput a 400 KB write spends is not what
/// the bisection measures. The key the LAST accepted probe wrote at is answered beside the
/// ceiling, so a caller can read the item that write left behind.
async fn ceiling(
    router: &MultiServiceRouter,
    case: &str,
    row: char,
    key_len: usize,
    seed: &Map<String, Value>,
    expression: &str,
    names: Option<&Value>,
) -> (usize, String) {
    let mut probes = 0usize;
    let next_key = |probes: &mut usize| {
        *probes += 1;
        probe_key(row, *probes, key_len)
    };
    let admitted_key = next_key(&mut probes);
    let (status, body) = probe(
        router,
        case,
        &admitted_key,
        seed,
        expression,
        names,
        SURELY_ADMITTED,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: an operand {SURELY_ADMITTED} bytes long is under the quota and must be \
         served, got {status} with {body:?}"
    );
    let refused_key = next_key(&mut probes);
    let (status, refusal) = probe(
        router,
        case,
        &refused_key,
        seed,
        expression,
        names,
        SURELY_REFUSED,
    )
    .await;
    assert_eq!(
        (status, refusal.as_str()),
        (400, TOO_LARGE),
        "case {case:?}: an operand {SURELY_REFUSED} bytes long is past the quota and must be \
         refused with AWS's sentence"
    );
    let (mut accepted, mut refused) = (SURELY_ADMITTED, SURELY_REFUSED);
    let mut accepted_at = admitted_key;
    while refused - accepted > 1 {
        let probing = accepted + (refused - accepted) / 2;
        let key = next_key(&mut probes);
        let (status, refusal) = probe(router, case, &key, seed, expression, names, probing).await;
        if status == 200 {
            accepted = probing;
            accepted_at = key;
        } else {
            assert_eq!(
                refusal, TOO_LARGE,
                "case {case:?}: a refused update states AWS's sentence, got {refusal:?}"
            );
            refused = probing;
        }
    }
    (accepted, accepted_at)
}

/// What the part of the item a change never names is charged: its own bytes once they fill
/// the floor, and the floor while they do not — which is the rule the arithmetic rows below
/// read the key through.
fn untouched_charge(bytes: usize) -> usize {
    bytes.max(usize::try_from(UNTOUCHED_PORTION_FLOOR_BYTES).unwrap_or(0))
}

/// One row of the arithmetic table: how long the key is spelled, what the operands are
/// called, and whether the expression names them through an alias.
struct Arithmetic {
    case: &'static str,
    /// The letter the keys of this row's probes begin with.
    row: char,
    key_len: usize,
    operand_name_len: usize,
    aliased: bool,
}

fn arithmetic_rows() -> Vec<Arithmetic> {
    let mut rows = Vec::new();
    // The key spelled with 3, 8 and 19 bytes — every one of them leaving the untouched part
    // under its floor — crossed with operand names of 1, 10 and 25 bytes.
    for (position, key_len) in [3usize, 8, 19].into_iter().enumerate() {
        for (name_position, name_len) in [1usize, 10, 25].into_iter().enumerate() {
            rows.push(Arithmetic {
                case: "a key under the floor",
                row: (b'a' + u8::try_from(position * 3 + name_position).unwrap_or(0)) as char,
                key_len,
                operand_name_len: name_len,
                aliased: false,
            });
        }
    }
    // A key spelled with enough bytes to fill that floor: from there the key's own bytes are
    // what the untouched part is charged, so the ceiling drops with them.
    rows.push(Arithmetic {
        case: "a key past the floor",
        row: 'y',
        key_len: 40,
        operand_name_len: 10,
        aliased: false,
    });
    // ...and the longest pair of names reached through an alias, which must not shrink what
    // they cost.
    rows.push(Arithmetic {
        case: "operands reached through an alias",
        row: 'w',
        key_len: 8,
        operand_name_len: 25,
        aliased: true,
    });
    rows
}

#[tokio::test]
async fn an_arithmetic_clause_is_charged_the_operands_it_reads_and_not_a_short_key() {
    let router = emulator();
    table(&router).await;

    // What each row's ceiling must be, as the rule states it: the quota less the attributes
    // the request addresses — the target `g` with the one-digit number it computes, the two
    // operands it reads, and `v`'s own name — less what the untouched part (the key) is
    // charged, less the frame the arithmetic clause carries. The frame and the addressed
    // attributes other than the operands are the same in every row, so they are read off the
    // FIRST row rather than written down, and every other row is held to the difference the
    // rule predicts.
    let mut baseline: Option<(usize, usize)> = None;
    for row in arithmetic_rows() {
        let (left, right) = (
            "p".repeat(row.operand_name_len),
            "q".repeat(row.operand_name_len),
        );
        let case = format!(
            "{}: key {} bytes, operands {} bytes{}",
            row.case,
            row.key_len,
            row.operand_name_len,
            if row.aliased { ", aliased" } else { "" }
        );
        let mut seed = Map::new();
        seed.insert("g".to_string(), json!({"N": "0"}));
        seed.insert(left.clone(), json!({"N": "0"}));
        seed.insert(right.clone(), json!({"N": "0"}));
        let (expression, names) = if row.aliased {
            (
                "SET v = :v, g = #p + #q".to_string(),
                Some(json!({"#p": left.clone(), "#q": right.clone()})),
            )
        } else {
            (format!("SET v = :v, g = {left} + {right}"), None)
        };
        let (reached, accepted_at) = ceiling(
            &router,
            &case,
            row.row,
            row.key_len,
            &seed,
            &expression,
            names.as_ref(),
        )
        .await;

        // The operands are charged the bytes they hold — each one's name and the one-digit
        // number in it — and the key is charged as the untouched part is.
        let charged = 2 * (row.operand_name_len + 1) + untouched_charge("pk".len() + row.key_len);
        match baseline {
            None => baseline = Some((reached, charged)),
            Some((first_ceiling, first_charged)) => {
                let expected = first_ceiling + first_charged - charged;
                assert_eq!(
                    reached, expected,
                    "case {case:?}: the operands the clause reads and the key's own charge \
                     come to {charged} bytes against the first row's {first_charged}, so the \
                     ceiling must be {expected}, got {reached}"
                );
            }
        }

        // ...and the item the accepted write left behind is the one a read reports, with the
        // number the clause computed in it.
        let stored = ok(
            &router,
            "GetItem",
            json!({
                "TableName": SIZED,
                "Key": {"pk": {"S": accepted_at.clone()}},
                "ConsistentRead": true,
            }),
        )
        .await;
        assert_eq!(
            (
                stored["Item"]["v"]["S"].as_str().map(str::len),
                stored["Item"]["g"]["N"].as_str(),
            ),
            (Some(reached), Some("0")),
            "case {case:?}: the accepted write must be the stored item, got {stored}"
        );
    }
}

/// One row of the document table: the target the assignment reaches, the document the item
/// already holds there, and what the write costs beside the operand — 3 bytes for the
/// document itself, plus each element's own bytes, plus one byte per element, plus the bytes
/// that ADDRESS the element the write reaches: a map entry's name, which the document stores,
/// and a list index, which it does not and which the REQUEST is charged for instead
/// (`crate::update_target_path_charge` is the suite for that half of the rule).
struct Document {
    case: &'static str,
    attribute: &'static str,
    target: &'static str,
    held: Value,
    /// The bytes the attribute costs beside the operand the write stores in it.
    overhead: usize,
}

fn document_rows() -> Vec<Document> {
    vec![
        Document {
            case: "a plain assignment",
            attribute: "v",
            target: "v",
            held: json!({"S": "z"}),
            // The attribute's own name and nothing else.
            overhead: 1,
        },
        Document {
            case: "a one-element list",
            attribute: "d",
            target: "d[0]",
            held: json!({"L": [{"S": "z"}]}),
            // name 1 + document 3 + one element's byte 1 + the index that addresses it 1.
            overhead: 1 + 3 + 1 + 1,
        },
        Document {
            case: "a two-element list, writing the first",
            attribute: "d",
            target: "d[0]",
            held: json!({"L": [{"S": "z"}, {"S": "z"}]}),
            // name 1 + document 3 + two elements' bytes 2 + the element left in place 1 +
            // the index that addresses the one written 1.
            overhead: 1 + 3 + 2 + 1 + 1,
        },
        Document {
            case: "a map entry named by one character",
            attribute: "m",
            target: "m.x",
            held: json!({"M": {"x": {"S": "z"}}}),
            // name 1 + document 3 + the entry's name and its byte 2.
            overhead: 1 + 3 + 2,
        },
        Document {
            case: "a map entry named by three characters",
            attribute: "m",
            target: "m.abc",
            held: json!({"M": {"abc": {"S": "z"}}}),
            // name 1 + document 3 + the entry's name and its byte 4.
            overhead: 1 + 3 + 4,
        },
        Document {
            case: "a map beside an entry the write leaves alone",
            attribute: "m",
            target: "m.x",
            held: json!({"M": {"x": {"S": "z"}, "y": {"S": "z"}}}),
            // name 1 + document 3 + two entries named by one character 4 + the entry left
            // in place 1.
            overhead: 1 + 3 + 4 + 1,
        },
    ]
}

#[tokio::test]
async fn a_document_element_costs_one_byte_beside_what_addresses_it() {
    let router = emulator();
    table(&router).await;

    // The plain assignment's ceiling is the one every other row is a difference from, read
    // off the service exactly as they are. Every row addresses one attribute and leaves the
    // same key untouched, so what tells the ceilings apart is the document each target
    // builds.
    let mut plain: Option<(usize, usize)> = None;
    for (position, row) in document_rows().into_iter().enumerate() {
        let case = format!("{} ({})", row.case, row.target);
        let mut seed = Map::new();
        seed.insert(row.attribute.to_string(), row.held.clone());
        let expression = format!("SET {} = :v", row.target);
        let (reached, _) = ceiling(
            &router,
            &case,
            (b'A' + u8::try_from(position).unwrap_or(0)) as char,
            6,
            &seed,
            &expression,
            None,
        )
        .await;
        match plain {
            None => plain = Some((reached, row.overhead)),
            Some((plain_ceiling, plain_overhead)) => {
                let expected = plain_ceiling + plain_overhead - row.overhead;
                assert_eq!(
                    reached, expected,
                    "case {case:?}: a target costing {} bytes beside its operand must top out \
                     {} bytes under the plain assignment's {plain_ceiling}, so at {expected}, \
                     got {reached}",
                    row.overhead,
                    row.overhead - plain_overhead
                );
            }
        }
    }
}

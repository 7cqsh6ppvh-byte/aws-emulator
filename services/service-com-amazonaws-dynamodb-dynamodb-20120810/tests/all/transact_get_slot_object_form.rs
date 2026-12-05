// SPDX-License-Identifier: CC0-1.0

//! The whole `Responses` BODY a transactional read answers with, driven end to end over the
//! wire.
//!
//! RULE under test: the optional `Item` member of an `ItemResponse` holds the map that slot's
//! read projected to, and each reader of that envelope states for itself when there is no member
//! at all. `TransactGetItems` carries it only where its get came to at least one PAIR — "If a
//! requested item could not be retrieved, the corresponding ItemResponse object is Null, or if
//! the requested item has no projected attributes, the corresponding ItemResponse object is an
//! empty Map" (`TransactGetItems$Responses`) names the `ItemResponse` OBJECT in both halves — so
//! a slot whose key held no item and a slot whose projection named no location of the item it
//! FOUND are alike the object with nothing in it. The PartiQL read transaction instead carries
//! the member wherever its statement MATCHED a row, so one transaction answers both slot shapes
//! at once and each reader is read on its own rule.
//!
//! The suites beside this one pin each shape per reader
//! (`transactional_item_response_presence`, `item_response_projected_pairs`,
//! `item_response_item_is_pair_backed`); what is pinned HERE is the BODY a client parses —
//! every slot of one answer, in request order, compared whole rather than member by member —
//! over the three shapes, their positions, and both readers.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses: one string partition key, named in lower case so a
/// PartiQL statement can address it unquoted.
const TABLE: &str = "slotobjectform";

/// The emulator holding that table with two items in it, so a slot can be read beside another
/// one — "Transaction requests cannot include multiple operations on one item".
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for item in [
        json!({"pk": {"S": "seed"}, "note": {"S": "hello"}}),
        json!({"pk": {"S": "other"}, "note": {"S": "hello"}}),
    ] {
        ok(&router, "PutItem", json!({"TableName": TABLE, "Item": item})).await;
    }
    router
}

/// One read of the transaction: the partition it addresses and the attributes it projects.
struct Read {
    partition: &'static str,
    projection: &'static str,
}

/// The `Responses` a transactional GET of `reads` reports.
async fn transacted(router: &MultiServiceRouter, reads: &[Read]) -> Value {
    let elements: Vec<Value> = reads
        .iter()
        .map(|read| {
            json!({"Get": {
                "TableName": TABLE,
                "Key": {"pk": {"S": read.partition}},
                "ProjectionExpression": read.projection,
            }})
        })
        .collect();
    ok(router, "TransactGetItems", json!({"TransactItems": elements})).await["Responses"].clone()
}

/// The `Responses` the equivalent PartiQL read transaction reports.
async fn selected(router: &MultiServiceRouter, reads: &[Read]) -> Value {
    let statements: Vec<Value> = reads
        .iter()
        .map(|read| {
            json!({"Statement": format!(
                "SELECT {} FROM {TABLE} WHERE pk = '{}'",
                read.projection, read.partition
            )})
        })
        .collect();
    ok(
        router,
        "ExecuteTransaction",
        json!({"TransactStatements": statements}),
    )
    .await["Responses"]
        .clone()
}

#[tokio::test]
async fn one_answer_carries_every_slot_shape_in_request_order() {
    let router = seeded().await;

    let pairs = json!({"Item": {"note": {"S": "hello"}}});
    // The slot each reader reports for an item that was FOUND and projected to no pair: nothing
    // at all in the `TransactGetItems` object, and the member holding the map with nothing in it
    // in the PartiQL read transaction's.
    let unproductive = json!({});
    let empty_map = json!({"Item": {}});
    // Each row: the reads, the whole body `TransactGetItems` must answer with, and the whole body
    // the PartiQL read transaction must answer with — one rule per reader, read over one set of
    // reads.
    let rows: Vec<(&str, Vec<Read>, Value, Value)> = vec![
        (
            "pairs, an empty projection and a key that holds nothing",
            vec![
                Read { partition: "other", projection: "note" },
                Read { partition: "seed", projection: "absent" },
                Read { partition: "gone", projection: "note" },
            ],
            json!([pairs.clone(), unproductive.clone(), {}]),
            json!([pairs.clone(), empty_map.clone(), {}]),
        ),
        (
            "a key that holds nothing, an empty projection and pairs",
            vec![
                Read { partition: "gone", projection: "note" },
                Read { partition: "seed", projection: "absent" },
                Read { partition: "other", projection: "note" },
            ],
            json!([{}, unproductive.clone(), pairs.clone()]),
            json!([{}, empty_map.clone(), pairs.clone()]),
        ),
        (
            "an empty projection between two keys that hold nothing",
            vec![
                Read { partition: "gone", projection: "note" },
                Read { partition: "seed", projection: "absent" },
                Read { partition: "missing", projection: "absent" },
            ],
            json!([{}, unproductive, {}]),
            json!([{}, empty_map, {}]),
        ),
        (
            "one read alone, which came to its pair",
            vec![Read { partition: "seed", projection: "note" }],
            json!([pairs.clone()]),
            json!([pairs]),
        ),
    ];

    for (case, reads, in_get, in_statement) in &rows {
        for (reader, answered, expected) in [
            ("TransactGetItems", transacted(&router, reads).await, in_get),
            (
                "ExecuteTransaction",
                selected(&router, reads).await,
                in_statement,
            ),
        ] {
            assert_eq!(
                answered, *expected,
                "case {case:?} ({reader}): expected the body {expected}, got {answered}"
            );
        }
    }

    // The reads above reported projections; none of them narrowed the store or minted an item
    // at a key that held none.
    let whole = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "seed"}}}),
    )
    .await;
    assert_eq!(
        whole["Item"],
        json!({"pk": {"S": "seed"}, "note": {"S": "hello"}}),
        "the projected reads must leave the stored item whole, got {whole}"
    );
    let absent = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "gone"}}}),
    )
    .await;
    assert_eq!(
        absent.get("Item"),
        None,
        "the read must not mint the item its slot reported nothing for, got {absent}"
    );
}

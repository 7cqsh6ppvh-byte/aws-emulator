// SPDX-License-Identifier: CC0-1.0

//! That the TWO readers which answer in the `ItemResponse` envelope each answer on the slot rule
//! they state, driven end to end over the wire.
//!
//! RULE under test: `smithy_query(query="shape", shape="ItemResponse")` is one OPTIONAL `Item`
//! member and nothing else, so the object with nothing in it is the object whose member is
//! absent — and which reads answer with it is each reader's own rule. `TransactGetItems` answers
//! the empty object wherever its get came to no PAIR: "If a requested item could not be
//! retrieved, the corresponding ItemResponse object is Null, or if the requested item has no
//! projected attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`) names that object in both halves, so a key that held no item
//! and an item whose projection named no location of it are the same answer. `ExecuteTransaction`
//! instead carries the member wherever its `SELECT` MATCHED a row, holding the map with nothing
//! in it where it selected none. So the two readers agree on the pairs and on the key that holds
//! nothing, and answer the found-but-unprojected read differently, by rule.
//!
//! Each reader's own axis is driven by a suite of its own — every reason a get comes to no
//! pair and the position of such a get among its neighbours by
//! `transactional_item_response_presence`, the PartiQL rows by `item_response_projected_pairs`
//! — and what a reader whose answer IS the projected map does instead (`GetItem`,
//! `BatchGetItem` and the list elements of `Query` and `Scan`) by
//! `projected_item_member_absence`. What is pinned HERE is only which object each envelope
//! reader answers with, over rows that differ in how many of the named attributes the item
//! holds (none, one of two, all) and in whether the key addressed holds an item at all.
//!
//! Each reader's own axis is driven by a suite of its own — every reason a get comes to no
//! pair and the position of such a get among its neighbours by
//! `transactional_item_response_presence`, the PartiQL rows by `item_response_projected_pairs`
//! — and what a reader whose answer IS the projected map does instead (`GetItem`,
//! `BatchGetItem` and the list elements of `Query` and `Scan`) by
//! `projected_item_member_absence`. What is pinned HERE is only which object each envelope
//! reader answers with, over rows that differ in how many of the named attributes the item
//! holds (none, one of two, all) and in whether the key addressed holds an item at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table both readers below address: one string partition key, named in lower case so a
/// PartiQL statement can address it unquoted.
const TABLE: &str = "envelopereaders";

/// The item the projections are applied to.
fn stored_item() -> Value {
    json!({"pk": {"S": "seed"}, "note": {"S": "hello"}, "tally": {"N": "3"}})
}

/// The emulator holding that table and that item.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": stored_item()}),
    )
    .await;
    router
}

/// One row: the case, the attributes both readers are asked for, the partition they address,
/// and the whole `ItemResponse` object each must report — one per reader, because the two slot
/// rules part company on an item that was found and projected to no pair.
struct Row {
    case: &'static str,
    attributes: &'static str,
    partition: &'static str,
    in_get: Value,
    in_statement: Value,
}

/// The rows, over how many of the named attributes the addressed item holds.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "none of the named attributes",
            attributes: "absent",
            partition: "seed",
            in_get: json!({}),
            in_statement: json!({"Item": {}}),
        },
        Row {
            case: "none of two named attributes",
            attributes: "absent, vanished",
            partition: "seed",
            in_get: json!({}),
            in_statement: json!({"Item": {}}),
        },
        Row {
            case: "an attribute of a key that holds no item",
            attributes: "note",
            partition: "nothing",
            in_get: json!({}),
            in_statement: json!({}),
        },
        Row {
            case: "one of two named attributes",
            attributes: "note, absent",
            partition: "seed",
            in_get: json!({"Item": {"note": {"S": "hello"}}}),
            in_statement: json!({"Item": {"note": {"S": "hello"}}}),
        },
        Row {
            case: "both named attributes",
            attributes: "note, tally",
            partition: "seed",
            in_get: json!({"Item": {"note": {"S": "hello"}, "tally": {"N": "3"}}}),
            in_statement: json!({"Item": {"note": {"S": "hello"}, "tally": {"N": "3"}}}),
        },
    ]
}

#[tokio::test]
async fn each_reader_of_the_item_response_envelope_reports_its_own_object() {
    let router = seeded().await;

    for row in rows() {
        let got = ok(
            &router,
            "TransactGetItems",
            json!({"TransactItems": [{"Get": {
                "TableName": TABLE,
                "Key": {"pk": {"S": row.partition}},
                "ProjectionExpression": row.attributes,
            }}]}),
        )
        .await;
        let selected = ok(
            &router,
            "ExecuteTransaction",
            json!({"TransactStatements": [{"Statement": format!(
                "SELECT {} FROM {TABLE} WHERE pk = '{}'",
                row.attributes, row.partition
            )}]}),
        )
        .await;
        for (reader, answered, expected) in [
            ("TransactGetItems", &got, row.in_get.clone()),
            ("ExecuteTransaction", &selected, row.in_statement.clone()),
        ] {
            assert_eq!(
                answered["Responses"],
                json!([expected.clone()]),
                "case {:?} ({reader}): expected the responses [{expected}], got {answered}",
                row.case,
            );
        }
    }

    // Neither reader narrows what the store holds, so the item the empty maps above were
    // read from is still whole.
    let whole = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "seed"}}}),
    )
    .await;
    assert_eq!(
        whole["Item"],
        stored_item(),
        "the projected reads must leave the stored item whole, got {whole}"
    );
}

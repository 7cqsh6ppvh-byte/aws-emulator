// SPDX-License-Identifier: CC0-1.0

//! The two readers that report an `ItemResponse` are pinned on the one rule both state: a
//! transactional get and a PartiQL read transaction, driven end to end over the wire.
//!
//! RULE under test: what an `ItemResponse` carries is one optional `Item` member and nothing
//! else (`smithy_query(query="shape", shape="ItemResponse")`), holding the MAP the read
//! projected to — and WHEN the member is there is a fact of the KEY that read addressed, not of
//! the reader: "If a requested item could not be retrieved, the corresponding ItemResponse
//! object is Null, or if the requested item has no projected attributes, the corresponding
//! ItemResponse object is an empty Map" (`TransactGetItems$Responses`), so a key that held no
//! item reports the object with nothing in it, while an item that WAS retrieved reports the
//! member — holding the map with nothing in it when the projection named no location of it. So
//! the two readers AGREE on every slot outcome — pairs, a found item the projection named nothing
//! of, and a key that held no item — which is what this suite pins, so neither reader can drift
//! onto a rule of its own.
//!
//! Each half is pinned on its own beside this file — `transactional_item_response_presence`
//! over every reason a GET comes to no pair and every position such a get can take, and
//! `item_response_projected_pairs` over the PartiQL statements — which is what leaves this
//! one assertion to make: that the two readers answer the same reads the same way.
//!
//! The rows differ along what the rule generalises over: what the element came to (an
//! attribute the item does not hold, a key that holds no item), and the case where it does
//! come to a pair, so the agreement is read for every answer.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table both readers address: one string partition key, named in lower case so a PartiQL
/// statement can address it unquoted.
const TABLE: &str = "agreeing_pairs";

/// The emulator holding that table with one item in it.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    ok(
        &router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {"pk": {"S": "seed"}, "note": {"S": "hello"}},
        }),
    )
    .await;
    router
}

/// The `Responses` list a transactional GET of `key` under `projection` reports.
async fn transactional_get(
    router: &MultiServiceRouter,
    key: &str,
    projection: &str,
) -> Value {
    let answered = ok(
        router,
        "TransactGetItems",
        json!({
            "TransactItems": [{
                "Get": {
                    "TableName": TABLE,
                    "Key": {"pk": {"S": key}},
                    "ProjectionExpression": projection,
                },
            }],
        }),
    )
    .await;
    answered["Responses"].clone()
}

/// The `Responses` list the equivalent PartiQL read transaction reports.
async fn partiql_read(router: &MultiServiceRouter, key: &str, projection: &str) -> Value {
    let answered = ok(
        router,
        "ExecuteTransaction",
        json!({
            "TransactStatements": [{
                "Statement": format!("SELECT {projection} FROM {TABLE} WHERE pk = '{key}'"),
            }],
        }),
    )
    .await;
    answered["Responses"].clone()
}

#[tokio::test]
async fn each_reader_reports_the_item_response_the_one_rule_calls_for() {
    let router = seeded().await;

    // (case, the key, the projection, what TransactGetItems reports, what the PartiQL read
    // transaction reports)
    for (case, key, projection, transactional_expected, partiql_expected) in [
        (
            "a projection naming an attribute the item does not hold",
            "seed",
            "absent",
            json!([{"Item": {}}]),
            json!([{"Item": {}}]),
        ),
        (
            "a key the table holds no item for",
            "absent",
            "note",
            json!([{}]),
            json!([{}]),
        ),
        (
            "a projection naming an attribute the item does hold",
            "seed",
            "note",
            json!([{"Item": {"note": {"S": "hello"}}}]),
            json!([{"Item": {"note": {"S": "hello"}}}]),
        ),
    ] {
        let transactional = transactional_get(&router, key, projection).await;
        let partiql = partiql_read(&router, key, projection).await;
        assert_eq!(
            transactional, transactional_expected,
            "case {case:?}: TransactGetItems must report {transactional_expected:?}, got \
             {transactional}"
        );
        assert_eq!(
            partiql, partiql_expected,
            "case {case:?}: the PartiQL read transaction must report {partiql_expected:?}, got \
             {partiql}"
        );
    }

    // Neither read narrowed what the store holds.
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
}

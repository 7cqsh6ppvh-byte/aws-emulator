// SPDX-License-Identifier: CC0-1.0

//! Testing whether a key holds an item through a PROJECTING transactional read, driven end
//! to end over the wire.
//!
//! RULE under test: the `Item` member of an `ItemResponse` is the MAP the read projected to
//! and is there exactly where the read RETRIEVED an item — "If a requested item could not be
//! retrieved, the corresponding ItemResponse object is Null, or if the requested item has no
//! projected attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`) is about the ItemResponse OBJECT, and
//! `smithy_query(query="shape", shape="ItemResponse")` is one OPTIONAL `Item` and nothing
//! else). So an item the projection named something of reports those pairs, an item whose
//! projection named nothing of it reports the member holding the map with nothing in it, and a
//! key that held no item reports the slot with nothing in it. A client asking "does this key
//! hold an item" therefore cannot read the ATTRIBUTES off a PROJECTING slot: it asks a read that
//! projects the whole item.
//!
//! The rows span the three reads the shape answers — an item carrying the projected attribute,
//! an item carrying none of it, and a key holding no item — over what varies between them:
//! the projection (one attribute, several, the whole item), the key schema the item is
//! addressed by (a partition key alone and a partition key with a sort key), and the
//! position of each answer in the transaction, since every slot is decided on its own.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{describe_when_active, emulator, ok};

/// The table with a composite key, so the probe is read for a key schema of two elements as
/// well as one. Named in lower case so a statement can address it unquoted.
const PAIRED: &str = "probe_paired";

/// The table keyed by a partition key alone.
const SOLO: &str = "probe_solo";

/// Create `name` with `keys` and wait out the transition the clock owes it.
async fn table(router: &MultiServiceRouter, name: &str, keys: &[&str]) {
    let key_schema: Vec<Value> = keys
        .iter()
        .enumerate()
        .map(|(at, attribute)| {
            json!({"AttributeName": attribute,
                   "KeyType": if at == 0 { "HASH" } else { "RANGE" }})
        })
        .collect();
    let definitions: Vec<Value> = keys
        .iter()
        .map(|attribute| json!({"AttributeName": attribute, "AttributeType": "S"}))
        .collect();
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": key_schema,
            "AttributeDefinitions": definitions,
        }),
    )
    .await;
    describe_when_active(router, name, name).await;
}

/// The emulator holding both tables: in each, one item that carries `attr` and one that does
/// not.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    table(&router, PAIRED, &["pk", "sk"]).await;
    table(&router, SOLO, &["pk"]).await;
    for item in [
        json!({"pk": {"S": "with"}, "sk": {"S": "one"}, "attr": {"S": "v1"},
               "other": {"N": "7"}}),
        json!({"pk": {"S": "without"}, "sk": {"S": "one"}, "other": {"N": "7"}}),
    ] {
        ok(&router, "PutItem", json!({"TableName": PAIRED, "Item": item})).await;
    }
    for item in [
        json!({"pk": {"S": "with"}, "attr": {"S": "v1"}}),
        json!({"pk": {"S": "without"}}),
    ] {
        ok(&router, "PutItem", json!({"TableName": SOLO, "Item": item})).await;
    }
    router
}

/// One statement of a read transaction over `table`, projecting `projection` at the key
/// `partition` names.
fn statement(table: &str, projection: &str, partition: &str) -> Value {
    let clause = if table == PAIRED {
        format!("WHERE pk = '{partition}' AND sk = 'one'")
    } else {
        format!("WHERE pk = '{partition}'")
    };
    json!({"Statement": format!("SELECT {projection} FROM {table} {clause}")})
}

/// The `Responses` a read transaction of `statements` reports.
async fn responses(router: &MultiServiceRouter, statements: Vec<Value>) -> Value {
    let answered = ok(
        router,
        "ExecuteTransaction",
        json!({"TransactStatements": statements}),
    )
    .await;
    answered["Responses"].clone()
}

#[tokio::test]
async fn a_projecting_read_transaction_reports_the_member_its_read_decides() {
    let router = seeded().await;

    // Each row: the table, the projection, and the three answers it must earn — for the item
    // that carries the projected attribute, the item that carries none of it, and the key
    // that holds no item.
    for (case, source, projection, carried) in [
        (
            "one projected attribute, composite key",
            PAIRED,
            "attr",
            json!({"attr": {"S": "v1"}}),
        ),
        (
            "one projected attribute, partition key alone",
            SOLO,
            "attr",
            json!({"attr": {"S": "v1"}}),
        ),
        (
            "two projected attributes, one of which no item holds",
            PAIRED,
            "attr, vanished",
            json!({"attr": {"S": "v1"}}),
        ),
    ] {
        let answered = responses(
            &router,
            vec![
                statement(source, projection, "with"),
                statement(source, projection, "without"),
                statement(source, projection, "absent"),
            ],
        )
        .await;
        assert_eq!(
            answered,
            json!([{"Item": carried}, {"Item": {}}, {}]),
            "case {case:?}: expected the hit to carry its pairs, the item that projected nothing \
             the empty Item map, and the key that held nothing the slot with nothing in it, got \
             {answered}"
        );
    }

    // The order of the slots decides nothing: each `ItemResponse` "corresponds to the
    // TransactGetItem object in the same position".
    let answered = responses(
        &router,
        vec![
            statement(PAIRED, "attr", "absent"),
            statement(PAIRED, "attr", "without"),
            statement(SOLO, "attr", "with"),
        ],
    )
    .await;
    assert_eq!(
        answered,
        json!([{}, {"Item": {}}, {"Item": {"attr": {"S": "v1"}}}]),
        "the slots are answered in the order the statements were sent, got {answered}"
    );

    // `SELECT *` over the same keys reports the whole item for the stored row, so the sparse
    // row and the key that holds nothing ARE told apart by whichever read is asked.
    let answered = responses(
        &router,
        vec![
            statement(SOLO, "*", "without"),
            statement(SOLO, "*", "absent"),
        ],
    )
    .await;
    assert_eq!(
        answered,
        json!([{"Item": {"pk": {"S": "without"}}}, {}]),
        "SELECT * reports the stored item wherever the key held one, got {answered}"
    );
}

#[tokio::test]
async fn the_probe_reads_leave_the_store_as_it_was() {
    let router = seeded().await;

    responses(
        &router,
        vec![
            statement(SOLO, "attr", "without"),
            statement(PAIRED, "attr", "absent"),
        ],
    )
    .await;
    // A read that came to no projected pair still read an item that is there, and read-only:
    // the key whose slot reported nothing still holds exactly what was stored, and the key
    // that held nothing still holds nothing.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": SOLO, "Key": {"pk": {"S": "without"}}}),
    )
    .await;
    assert_eq!(
        read["Item"],
        json!({"pk": {"S": "without"}}),
        "the probe must leave the stored item whole, got {read}"
    );
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": PAIRED, "Key": {"pk": {"S": "absent"}, "sk": {"S": "one"}}}),
    )
    .await;
    assert_eq!(
        read.get("Item"),
        None,
        "the probe must not mint the item it reported absent, got {read}"
    );
}

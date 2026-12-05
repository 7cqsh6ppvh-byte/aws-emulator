// SPDX-License-Identifier: CC0-1.0

//! WHICH fact decides that an `ItemResponse` carries its `Item` member, driven end to end over
//! the wire: the slot's OWN read, not its neighbours.
//!
//! RULE under test: the one optional `Item` member of an `ItemResponse`
//! (`smithy_query(query="shape",shape="ItemResponse")`) holds the map that slot's read
//! projected to, and each reader of that envelope states for itself when there is no member at
//! all. A `TransactGetItems` slot carries the member only where its get came to at least one
//! PAIR — "If a requested item could not be retrieved, the corresponding ItemResponse object is
//! Null, or if the requested item has no projected attributes, the corresponding ItemResponse
//! object is an empty Map" (`TransactGetItems$Responses`) names the `ItemResponse` OBJECT in
//! both halves, and that object holds nothing but the one member — so a key that held no item
//! and an item whose projection named no location of it are the same empty slot. The PartiQL
//! read transaction instead carries the member wherever its statement MATCHED a row, holding the
//! map with nothing in it where the projection selected nothing. The single-item reader states
//! what each read came TO in its own member ("If there is no matching item, GetItem does not
//! return any data and there will be no Item element in the response"), so it is the reference
//! the map in every slot is held to.
//!
//! The rows differ along what the rule generalises over: what the key holds (an item with the
//! projected attribute, an item without it, no item at all), the FORM of the projection that
//! comes to nothing (a missing attribute, a path into a map, a path past the end of a list, a
//! path through a scalar, no projection at all), how many slots the transaction carries and in
//! which position such a slot sits, and both readers that answer in this envelope
//! (`TransactGetItems` and the PartiQL read transaction).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses, named in lower case so a statement can address it
/// unquoted.
const TABLE: &str = "itemmemberfollowskey";

/// The item the projections are applied to: attributes of several shapes, so a path can come to
/// nothing inside a map, past the end of a list and through a scalar.
fn stored_item(partition: &str) -> Value {
    json!({
        "pk": {"S": partition},
        "note": {"S": "hello"},
        "doc": {"M": {"leaf": {"S": "deep"}}},
        "parts": {"L": [{"S": "zero"}, {"S": "one"}]},
    })
}

/// The emulator holding that table with two items in it: "Transaction requests cannot include
/// multiple operations on one item", so a slot read BESIDE another addresses its own key.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for partition in ["seed", "other"] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": stored_item(partition)}),
        )
        .await;
    }
    router
}

/// One row: the key a slot addresses, the projection it states (`None` for a read that states
/// none), and the `Item` member the SINGLE-ITEM reader must report for it.
struct Row {
    case: &'static str,
    partition: &'static str,
    projection: Option<&'static str>,
    reported: Option<Value>,
}

impl Row {
    /// The `Item` member a `TransactGetItems` slot must report for this row: the map the read
    /// projected to wherever it holds at least one pair, and nothing at all wherever the get came
    /// to no pair — the key that held no item and the item the projection named no location of
    /// alike — whose whole `ItemResponse` is then the object with nothing in it.
    fn in_get_envelope(&self) -> Option<Value> {
        self.reported
            .clone()
            .filter(|map| map.as_object().is_some_and(|pairs| !pairs.is_empty()))
    }

    /// The `Item` member a PartiQL read transaction's slot must report for this row: the map the
    /// read projected to wherever the key HELD an item — the one with nothing in it included —
    /// and nothing at all for a key that held none. The same map the single-item reader reports,
    /// which is why this is that member as it stands.
    fn in_statement_envelope(&self) -> Option<Value> {
        self.reported.clone()
    }
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an item whose projection names an attribute it holds",
            partition: "seed",
            projection: Some("note"),
            reported: Some(json!({"note": {"S": "hello"}})),
        },
        Row {
            case: "an item read with no projection at all",
            partition: "other",
            projection: None,
            reported: Some(stored_item("other")),
        },
        Row {
            case: "an item whose projection names an attribute it does not hold",
            partition: "seed",
            projection: Some("absent"),
            reported: Some(json!({})),
        },
        Row {
            case: "an item whose projection steps into a map that holds nothing there",
            partition: "seed",
            projection: Some("doc.gap"),
            reported: Some(json!({})),
        },
        Row {
            case: "an item whose projection steps past the end of a stored list",
            partition: "seed",
            projection: Some("parts[9]"),
            reported: Some(json!({})),
        },
        Row {
            case: "an item whose projection steps through a scalar",
            partition: "seed",
            projection: Some("note.gap"),
            reported: Some(json!({})),
        },
        Row {
            case: "a key that holds no item",
            partition: "nothing",
            projection: Some("note"),
            reported: None,
        },
        Row {
            case: "a key that holds no item, read with a projection naming nothing",
            partition: "nothing",
            projection: Some("absent"),
            reported: None,
        },
    ]
}

/// The `Get` element a row submits.
fn element(row: &Row) -> Value {
    let mut get = json!({"TableName": TABLE, "Key": {"pk": {"S": row.partition}}});
    if let Some(projection) = row.projection {
        get["ProjectionExpression"] = Value::String(projection.to_string());
    }
    json!({"Get": get})
}

/// The `Item` member the SINGLE-ITEM reader reports for a row: the reference every slot is held
/// to.
async fn single_item_member(router: &MultiServiceRouter, row: &Row) -> Option<Value> {
    let mut request = json!({
        "TableName": TABLE,
        "Key": {"pk": {"S": row.partition}},
        "ConsistentRead": true,
    });
    if let Some(projection) = row.projection {
        request["ProjectionExpression"] = Value::String(projection.to_string());
    }
    ok(router, "GetItem", request).await.get("Item").cloned()
}

/// The `Responses` a `TransactGetItems` over `elements` reports.
async fn transacted(router: &MultiServiceRouter, elements: Vec<Value>) -> Value {
    ok(
        router,
        "TransactGetItems",
        json!({"TransactItems": elements}),
    )
    .await["Responses"]
        .clone()
}

#[tokio::test]
async fn every_slot_reports_the_member_its_own_read_decides() {
    let router = seeded().await;

    for row in rows() {
        // The contrast: the single-item reader, over the same key and the same projection.
        let reference = single_item_member(&router, &row).await;
        assert_eq!(
            reference, row.reported,
            "case {:?}: GetItem must report Item {:?}, got {reference:?}",
            row.case, row.reported
        );

        let responses = transacted(&router, vec![element(&row)]).await;
        assert_eq!(
            responses.as_array().map(Vec::len),
            Some(1),
            "case {:?}: one ItemResponse per element, got {responses}",
            row.case
        );
        let in_envelope = row.in_get_envelope();
        assert_eq!(
            responses[0].get("Item").cloned(),
            in_envelope,
            "case {:?} (TransactGetItems): expected Item {in_envelope:?}, got {responses}",
            row.case,
        );
        // The envelope carries that one member and nothing else, and a key that held no item is
        // the object with nothing in it.
        assert_eq!(
            responses[0].as_object().map(serde_json::Map::len),
            Some(usize::from(in_envelope.is_some())),
            "case {:?} (TransactGetItems): expected the ItemResponse to carry {} member(s), got \
             {responses}",
            row.case,
            usize::from(in_envelope.is_some())
        );
    }
}

#[tokio::test]
async fn a_slot_reports_its_own_member_whatever_its_neighbours_report() {
    let router = seeded().await;

    // Each row read BESIDE a slot that comes to a pair, in both orders: an `ItemResponse`
    // "corresponds to the TransactGetItem object in the same position", so one slot's outcome
    // changes nothing about its neighbour's member.
    let neighbour = Row {
        case: "the neighbour, which comes to its pair",
        partition: "other",
        projection: Some("note"),
        reported: Some(json!({"note": {"S": "hello"}})),
    };
    for row in rows() {
        if row.partition == neighbour.partition {
            continue;
        }
        for (case, elements, at, other) in [
            (
                format!("{} first", row.case),
                vec![element(&row), element(&neighbour)],
                0usize,
                1usize,
            ),
            (
                format!("{} last", row.case),
                vec![element(&neighbour), element(&row)],
                1usize,
                0usize,
            ),
        ] {
            let responses = transacted(&router, elements).await;
            assert_eq!(
                responses.as_array().map(Vec::len),
                Some(2),
                "case {case:?}: one ItemResponse per element, got {responses}"
            );
            assert_eq!(
                responses[at].get("Item").cloned(),
                row.in_get_envelope(),
                "case {case:?}: expected Item {:?} at {at}, got {responses}",
                row.in_get_envelope()
            );
            assert_eq!(
                responses[other].get("Item").cloned(),
                neighbour.in_get_envelope(),
                "case {case:?}: the neighbouring slot reports its own projection, got \
                 {responses}"
            );
        }
    }
}

#[tokio::test]
async fn the_partiql_read_transaction_reports_its_own_slot_rule() {
    let router = seeded().await;

    // The other reader of this envelope states its own slot rule: a statement whose key held no
    // item carries no member at all, while one whose key held an item carries the map it
    // selected — the empty one included.
    for row in rows() {
        let projection = row.projection.unwrap_or("*");
        let answered = ok(
            &router,
            "ExecuteTransaction",
            json!({"TransactStatements": [{"Statement": format!(
                "SELECT {projection} FROM {TABLE} WHERE pk = '{}'",
                row.partition
            )}]}),
        )
        .await;
        assert_eq!(
            answered["Responses"][0].get("Item").cloned(),
            row.in_statement_envelope(),
            "case {:?} (ExecuteTransaction): expected Item {:?}, got {answered}",
            row.case,
            row.in_statement_envelope()
        );
    }
}

#[tokio::test]
async fn the_transactional_reads_leave_every_addressed_key_as_it_was() {
    let router = seeded().await;

    for row in rows() {
        transacted(&router, vec![element(&row)]).await;
    }
    // A read reports what a projection came to: it neither narrows a stored item nor mints one
    // at a key that held none.
    for partition in ["seed", "other"] {
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": partition}},
                   "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"],
            stored_item(partition),
            "case {partition:?}: the projected reads must leave the stored item whole, got \
             {read}"
        );
    }
    let absent = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "nothing"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        absent.get("Item"),
        None::<&Value>,
        "the read must not mint the item its slot reported nothing for, got {absent}"
    );
}

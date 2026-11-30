// SPDX-License-Identifier: CC0-1.0

//! That an `Item` a transactional read reports is the MAP the read projected to, driven end
//! to end over the wire.
//!
//! RULE under test: the `Item` member of an `ItemResponse`
//! (`smithy_query(query="shape", shape="ItemResponse")` — one optional `Item` targeting
//! `AttributeMap` and nothing else) is reported for every read, holding what that read
//! projected: "Each ItemResponse object contains a Map of the name-value pairs that are the
//! projected attributes of the requested item [...] or if the requested item has no projected
//! attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`). So a read that came to pairs reports exactly those pairs,
//! and a read that came to none — a key holding no item, or a projection naming no location of
//! the item it found — reports the map with nothing in it: a client indexing `Responses` finds
//! a map in every slot and reads what is IN it.
//!
//! What is pinned here is the INVARIANT, over rows that differ along what the rule
//! generalises over: why the read came to no pair (an attribute the item does not hold, a
//! path into a map that holds nothing there, a path past the end of a stored list, a path
//! through a scalar, a key holding no item), how many gets the transaction carries and in
//! which positions such a get sits (alone, two of them together, beside a get that does come
//! to pairs), and both readers that answer in that envelope (`TransactGetItems` and the
//! PartiQL read transaction).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses: one string partition key, named in lower case so a
/// PartiQL statement can address it unquoted.
const TABLE: &str = "pairbackeditem";

/// The item the projections are applied to: attributes of several shapes, so a path can come
/// to nothing inside a map, past the end of a list and through a scalar.
fn stored_item() -> Value {
    json!({
        "pk": {"S": "seed"},
        "note": {"S": "hello"},
        "doc": {"M": {"leaf": {"S": "deep"}}},
        "parts": {"L": [{"S": "zero"}, {"S": "one"}]},
    })
}

/// A second item under its own key: "Transaction requests cannot include multiple operations
/// on one item", so a get read BESIDE another one has to address a different item.
fn neighbour_item() -> Value {
    json!({"pk": {"S": "other"}, "note": {"S": "hello"}})
}

/// The emulator holding that table and those two items.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for item in [stored_item(), neighbour_item()] {
        ok(&router, "PutItem", json!({"TableName": TABLE, "Item": item})).await;
    }
    router
}

/// One `Get` element: the partition it addresses and the attributes it projects.
fn get(partition: &str, projection: &str) -> Value {
    json!({"Get": {
        "TableName": TABLE,
        "Key": {"pk": {"S": partition}},
        "ProjectionExpression": projection,
    }})
}

/// The `Responses` a transactional get of `elements` reports.
async fn transacted(router: &MultiServiceRouter, elements: Vec<Value>) -> Value {
    let answered = ok(
        router,
        "TransactGetItems",
        json!({"TransactItems": elements}),
    )
    .await;
    answered["Responses"].clone()
}

/// The `Item` reported at `at`, and `None` where that slot carried no member.
fn item_at(responses: &Value, at: usize) -> Option<Value> {
    responses[at].get("Item").cloned()
}

/// Every slot of `responses` carries the one member the shape declares, holding a map: the
/// pairs the read came to, or nothing at all where it came to none.
fn assert_pair_backed(case: &str, responses: &Value, empty_item_slots: &[usize]) {
    let slots = responses
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Responses list, got {responses}"));
    for (at, slot) in slots.iter().enumerate() {
        let members = slot.as_object().unwrap_or_else(|| {
            panic!("case {case:?}: slot {at} must be an ItemResponse object, got {slot}")
        });
        assert!(
            members.keys().all(|member| member == "Item"),
            "case {case:?}: slot {at} may carry only the Item member, got {slot}"
        );
        let pairs = members
            .get("Item")
            .and_then(Value::as_object)
            .unwrap_or_else(|| {
                panic!("case {case:?}: slot {at} must report an Item map, got {slot}")
            });
        assert_eq!(
            pairs.is_empty(),
            empty_item_slots.contains(&at),
            "case {case:?}: slot {at} reports an Item with {} pair(s) in it, got {slot}",
            pairs.len()
        );
    }
}

#[tokio::test]
async fn a_get_that_projected_no_pair_reports_the_empty_item() {
    let router = seeded().await;

    // Why the get's projection came to nothing OF THE ITEM IT FOUND, each form on its own.
    for (case, element) in [
        ("an attribute the item does not hold", get("seed", "absent")),
        (
            "a path into a map that holds nothing there",
            get("seed", "doc.gap"),
        ),
        (
            "a path past the end of a stored list",
            get("seed", "parts[9]"),
        ),
        (
            "a path through a scalar, which holds no member",
            get("seed", "note.gap"),
        ),
        (
            "several paths that all come to nothing",
            get("seed", "absent, doc.gap, parts[9]"),
        ),
    ] {
        let responses = transacted(&router, vec![element]).await;
        assert_eq!(
            responses,
            json!([{"Item": {}}]),
            "case {case:?}: expected one ItemResponse carrying the empty Item, got {responses}"
        );
        assert_pair_backed(case, &responses, &[0]);
    }
}

#[tokio::test]
async fn a_get_whose_key_held_no_item_reports_the_empty_item() {
    let router = seeded().await;

    // Nothing was retrieved, so there are no projected attributes and the member is reported
    // empty — whatever the get asked for of the item that was not there.
    for (case, element) in [
        ("a key that holds no item", get("absent", "note")),
        (
            "a key that holds no item, projected with a path naming nothing",
            get("absent", "doc.gap"),
        ),
    ] {
        let responses = transacted(&router, vec![element]).await;
        assert_eq!(
            responses,
            json!([{"Item": {}}]),
            "case {case:?}: expected one ItemResponse carrying the empty Item, got {responses}"
        );
        assert_pair_backed(case, &responses, &[0]);
    }
}

#[tokio::test]
async fn a_get_that_came_to_pairs_reports_exactly_those_pairs() {
    let router = seeded().await;

    for (case, element, expected) in [
        (
            "an attribute the item holds",
            get("seed", "note"),
            json!({"note": {"S": "hello"}}),
        ),
        (
            "one path that comes to a pair beside two that do not",
            get("seed", "absent, note, parts[9]"),
            json!({"note": {"S": "hello"}}),
        ),
        (
            "a path into a map that does name a member",
            get("seed", "doc.leaf"),
            json!({"doc": {"M": {"leaf": {"S": "deep"}}}}),
        ),
        (
            "a path at an index the stored list holds",
            get("seed", "parts[1]"),
            json!({"parts": {"L": [{"S": "one"}]}}),
        ),
    ] {
        let responses = transacted(&router, vec![element]).await;
        assert_eq!(
            item_at(&responses, 0),
            Some(expected.clone()),
            "case {case:?}: expected Item {expected}, got {responses}"
        );
        assert_pair_backed(case, &responses, &[]);
    }
}

#[tokio::test]
async fn every_slot_of_a_transaction_is_decided_by_its_own_read() {
    let router = seeded().await;

    // Several gets in one transaction: each `ItemResponse` "corresponds to the
    // TransactGetItem object in the same position", so a slot that projected nothing neither
    // takes its neighbour's member nor lends it one.
    let matching = json!({"note": {"S": "hello"}});
    for (case, elements, expected, empty_item_slots) in [
        (
            "two gets that both projected no pair",
            vec![get("seed", "absent"), get("other", "vanished")],
            json!([{"Item": {}}, {"Item": {}}]),
            &[0, 1][..],
        ),
        (
            "a get without pairs before one with them",
            vec![get("seed", "absent"), get("other", "note")],
            json!([{"Item": {}}, {"Item": matching.clone()}]),
            &[0][..],
        ),
        (
            "a get without pairs after one with them",
            vec![get("other", "note"), get("seed", "parts[9]")],
            json!([{"Item": matching.clone()}, {"Item": {}}]),
            &[1][..],
        ),
        (
            "a missing key, a missed projection and a get with pairs",
            vec![
                get("absent", "note"),
                get("seed", "doc.gap"),
                get("other", "note"),
            ],
            json!([{"Item": {}}, {"Item": {}}, {"Item": matching.clone()}]),
            &[0, 1][..],
        ),
    ] {
        let responses = transacted(&router, elements.clone()).await;
        assert_eq!(
            responses.as_array().map(Vec::len),
            Some(elements.len()),
            "case {case:?}: one ItemResponse per element, got {responses}"
        );
        assert_eq!(
            responses, expected,
            "case {case:?}: expected the responses {expected}, got {responses}"
        );
        assert_pair_backed(case, &responses, empty_item_slots);
    }
}

#[tokio::test]
async fn the_partiql_read_transaction_decides_the_member_the_same_way() {
    let router = seeded().await;

    // The rule is a fact of the `ItemResponse` shape, so the other reader that answers in it
    // reports the same object for the same read.
    for (case, projection, partition, expected, empty_item_slots) in [
        (
            "an attribute the item does not hold",
            "absent",
            "seed",
            json!([{"Item": {}}]),
            &[0][..],
        ),
        (
            "a key that holds no item",
            "note",
            "absent",
            json!([{"Item": {}}]),
            &[0][..],
        ),
        (
            "an attribute the item holds",
            "note",
            "seed",
            json!([{"Item": {"note": {"S": "hello"}}}]),
            &[][..],
        ),
        (
            "the whole item",
            "*",
            "other",
            json!([{"Item": {"pk": {"S": "other"}, "note": {"S": "hello"}}}]),
            &[][..],
        ),
    ] {
        let answered = ok(
            &router,
            "ExecuteTransaction",
            json!({"TransactStatements": [{"Statement": format!(
                "SELECT {projection} FROM {TABLE} WHERE pk = '{partition}'"
            )}]}),
        )
        .await;
        let responses = answered["Responses"].clone();
        assert_eq!(
            responses, expected,
            "case {case:?}: expected the responses {expected}, got {answered}"
        );
        assert_pair_backed(case, &responses, empty_item_slots);
    }
}

#[tokio::test]
async fn the_transactional_reads_leave_the_stored_items_whole() {
    let router = seeded().await;

    transacted(
        &router,
        vec![
            get("seed", "absent"),
            get("other", "doc.gap"),
            get("absent", "note"),
        ],
    )
    .await;
    // A read reports what a projection came to; a slot that reported nothing neither narrowed
    // the stored item nor minted one at the key that held none.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "seed"}}}),
    )
    .await;
    assert_eq!(
        read["Item"],
        stored_item(),
        "the projected reads must leave the stored item whole, got {read}"
    );
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "absent"}}}),
    )
    .await;
    assert_eq!(
        read.get("Item"),
        None,
        "the read must not mint the item its slot reported nothing for, got {read}"
    );
}

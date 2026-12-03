// SPDX-License-Identifier: CC0-1.0

//! What the presence of a transactional slot's `Item` member SAYS: whether the key that slot
//! addressed held an item at all, driven end to end over the wire.
//!
//! RULE under test: an `ItemResponse` carries one optional `Item` and nothing else
//! (`smithy_query(query="shape", shape="ItemResponse")`), and the envelope states two different
//! conditions through it — "If a requested item could not be retrieved, the corresponding
//! ItemResponse object is Null, or if the requested item has no projected attributes, the
//! corresponding ItemResponse object is an empty Map" (`TransactGetItems$Responses`). So the
//! member is there exactly where the slot's key HELD an item, holding the map that slot's read
//! projected to — the one with nothing in it where the projection named no location of the item
//! it found — and the slot of a key that held none is the object with nothing in it. A client
//! reading the slots positionally can therefore tell "the key holds nothing" from "the item is
//! there and said nothing about what I asked for", which is the only existence signal a
//! transactional read gives.
//!
//! What this suite pins is that EQUIVALENCE — the member is present if and only if the key holds
//! an item — asserted against the store itself rather than against a table of expected bodies:
//! each row's key is read with `GetItem` first, and the slot's member is required to be there
//! exactly where that read found an item. The rows span what the rule generalises over:
//!
//! * what the key holds: an item carrying the projected attribute, an item carrying none of it,
//!   and no item at all;
//! * the FORM of a projection that comes to nothing: a top-level attribute the item does not
//!   hold, that attribute behind an alias, a path into a map that holds nothing there, a path
//!   past the end of a stored list, and a path through a scalar;
//! * whether the read projects at all, so a slot that reports the whole item is read beside the
//!   narrowed ones;
//! * the POSITION of each slot in the transaction, since an `ItemResponse` "corresponds to the
//!   TransactGetItem object in the same position": every row is read alone, first and last;
//! * and both readers that answer in that envelope — `TransactGetItems` and the PartiQL read
//!   transaction — so neither can take a rule of its own.
//!
//! Every read here is a reporting call, so the store is read back afterwards: no slot that
//! reported nothing may have minted an item, and no narrowed read may have narrowed what is
//! stored.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses, named in lower case so a PartiQL statement can address
/// it unquoted.
const TABLE: &str = "slotmemberexistence";

/// The item each projection is applied to: attributes of several shapes, so a path can come to
/// nothing inside a map, past the end of a list and through a scalar.
fn carrying_item(partition: &str) -> Value {
    json!({
        "pk": {"S": partition},
        "note": {"S": "hello"},
        "doc": {"M": {"leaf": {"S": "deep"}}},
        "parts": {"L": [{"S": "zero"}, {"S": "one"}]},
    })
}

/// An item under its own key that carries NONE of the attributes the rows project, so a read of
/// it finds an item and projects nothing from it.
fn sparse_item(partition: &str) -> Value {
    json!({"pk": {"S": partition}, "other": {"N": "7"}})
}

/// The partition every row that needs a neighbour reads beside its own: "Transaction requests
/// cannot include multiple operations on one item", so a slot read beside another addresses its
/// own key.
const NEIGHBOUR: &str = "neighbour";

/// The emulator holding that table with three items in it: the one the projections are applied
/// to, a sparse one, and the neighbour every pair is read beside.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for item in [
        carrying_item("carrying"),
        sparse_item("sparse"),
        carrying_item(NEIGHBOUR),
    ] {
        ok(&router, "PutItem", json!({"TableName": TABLE, "Item": item})).await;
    }
    router
}

/// One row: the key a slot addresses and the projection it states (`None` for a read that states
/// none).
struct Row {
    case: &'static str,
    partition: &'static str,
    projection: Option<&'static str>,
    /// The aliases the projection is stated through, where it is stated through any.
    names: Option<Value>,
}

/// The rows, over what the key holds and the form of a projection that comes to nothing.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an item read with no projection at all",
            partition: "carrying",
            projection: None,
            names: None,
        },
        Row {
            case: "an item whose projection names an attribute it holds",
            partition: "carrying",
            projection: Some("note"),
            names: None,
        },
        Row {
            case: "an item whose projection names an attribute it does not hold",
            partition: "carrying",
            projection: Some("absent"),
            names: None,
        },
        Row {
            case: "that attribute behind an alias",
            partition: "carrying",
            projection: Some("#a"),
            names: Some(json!({"#a": "absent"})),
        },
        Row {
            case: "an item whose projection steps into a map that holds nothing there",
            partition: "carrying",
            projection: Some("doc.gap"),
            names: None,
        },
        Row {
            case: "an item whose projection steps past the end of a stored list",
            partition: "carrying",
            projection: Some("parts[9]"),
            names: None,
        },
        Row {
            case: "an item whose projection steps through a scalar",
            partition: "carrying",
            projection: Some("note.gap"),
            names: None,
        },
        Row {
            case: "an item carrying none of the attributes the read projects",
            partition: "sparse",
            projection: Some("note"),
            names: None,
        },
        Row {
            case: "a key that holds no item",
            partition: "nothing",
            projection: Some("note"),
            names: None,
        },
        Row {
            case: "a key that holds no item, read with no projection at all",
            partition: "nothing",
            projection: None,
            names: None,
        },
        Row {
            case: "a key that holds no item, read with a projection naming nothing",
            partition: "nothing",
            projection: Some("absent"),
            names: None,
        },
    ]
}

/// The `Get` element a row submits.
fn element(row: &Row) -> Value {
    let mut get = json!({"TableName": TABLE, "Key": {"pk": {"S": row.partition}}});
    if let Some(projection) = row.projection {
        get["ProjectionExpression"] = Value::String(projection.to_string());
    }
    if let Some(names) = row.names.clone() {
        get["ExpressionAttributeNames"] = names;
    }
    json!({"Get": get})
}

/// The statement the PartiQL read transaction states a row's read as: the attribute list a
/// `Get` projects, or `*` for a read that projects nothing. Aliases a `Get` declares are spelled
/// into the statement, which names attributes directly.
fn statement(row: &Row) -> Value {
    let projection = match (row.projection, row.names.as_ref()) {
        (Some(_), Some(_)) => "absent",
        (Some(projection), None) => projection,
        (None, _) => "*",
    };
    json!({"Statement": format!(
        "SELECT {projection} FROM {TABLE} WHERE pk = '{}'",
        row.partition
    )})
}

/// Whether the store holds an item at `partition`, read through the single-item reader: "If
/// there is no matching item, GetItem does not return any data and there will be no Item element
/// in the response" (`GetItem`), which is the fact the slot's member has to follow.
async fn holds_an_item(router: &MultiServiceRouter, partition: &str) -> bool {
    ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": partition}},
               "ConsistentRead": true}),
    )
    .await
    .get("Item")
    .is_some()
}

/// The `Responses` of a transactional GET of `elements`.
async fn transacted(router: &MultiServiceRouter, elements: Vec<Value>) -> Value {
    ok(
        router,
        "TransactGetItems",
        json!({"TransactItems": elements}),
    )
    .await["Responses"]
        .clone()
}

/// The `Responses` of the equivalent PartiQL read transaction.
async fn selected(router: &MultiServiceRouter, statements: Vec<Value>) -> Value {
    ok(
        router,
        "ExecuteTransaction",
        json!({"TransactStatements": statements}),
    )
    .await["Responses"]
        .clone()
}

/// Assert the slot at `at` carries its `Item` member exactly where `held` says the key held an
/// item, and that it carries no other member whichever way it fell.
fn assert_member_follows_the_key(case: &str, responses: &Value, at: usize, held: bool) {
    let slot = &responses[at];
    let members = slot
        .as_object()
        .unwrap_or_else(|| panic!("case {case}: slot {at} must be an ItemResponse, got {slot}"));
    assert!(
        members.keys().all(|member| member == "Item"),
        "case {case}: an ItemResponse carries only the Item member, got {slot}"
    );
    assert_eq!(
        members.contains_key("Item"),
        held,
        "case {case}: expected the Item member to be {} at slot {at}, got {slot}",
        if held { "present" } else { "absent" }
    );
    if held {
        assert!(
            members["Item"].is_object(),
            "case {case}: the Item member holds the map the read projected to, got {slot}"
        );
    }
}

#[tokio::test]
async fn a_slot_carries_its_item_member_exactly_where_its_key_held_one() {
    let router = seeded().await;

    // The neighbour's slot, which always comes to its pair, so the member of a row read beside
    // it is its own.
    let neighbour = Row {
        case: "the neighbour, which comes to its pair",
        partition: NEIGHBOUR,
        projection: Some("note"),
        names: None,
    };

    for row in rows() {
        let held = holds_an_item(&router, row.partition).await;

        // Alone, and then beside the neighbour in both positions.
        for (position, elements, statements, at, other) in [
            (
                "alone",
                vec![element(&row)],
                vec![statement(&row)],
                0usize,
                None,
            ),
            (
                "first of two",
                vec![element(&row), element(&neighbour)],
                vec![statement(&row), statement(&neighbour)],
                0,
                Some(1usize),
            ),
            (
                "last of two",
                vec![element(&neighbour), element(&row)],
                vec![statement(&neighbour), statement(&row)],
                1,
                Some(0usize),
            ),
        ] {
            let expected_slots = elements.len();
            for (reader, responses) in [
                ("TransactGetItems", transacted(&router, elements).await),
                ("ExecuteTransaction", selected(&router, statements).await),
            ] {
                let case = format!("{} ({position}, {reader})", row.case);
                assert_eq!(
                    responses.as_array().map(Vec::len),
                    Some(expected_slots),
                    "case {case}: one ItemResponse per element, got {responses}"
                );
                assert_member_follows_the_key(&case, &responses, at, held);
                if let Some(other) = other {
                    // The neighbour's key holds an item, so its slot carries its own pair
                    // whatever the row beside it reported.
                    assert_eq!(
                        responses[other]["Item"],
                        json!({"note": {"S": "hello"}}),
                        "case {case}: the neighbouring slot reports its own projection, got \
                         {responses}"
                    );
                }
            }
        }
    }

    // None of those reads changed what the store holds: the items are whole, and no key that
    // held nothing was minted an item by being read.
    for partition in ["carrying", NEIGHBOUR] {
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": partition}},
                   "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read["Item"],
            carrying_item(partition),
            "case {partition:?}: the projected reads must leave the stored item whole, got {read}"
        );
    }
    let sparse = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "sparse"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        sparse["Item"],
        sparse_item("sparse"),
        "case \"sparse\": the projected reads must leave the stored item whole, got {sparse}"
    );
    assert!(
        !holds_an_item(&router, "nothing").await,
        "the reads must not mint the item their slots reported nothing for"
    );
}

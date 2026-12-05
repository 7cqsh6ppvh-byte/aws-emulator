// SPDX-License-Identifier: CC0-1.0

//! The BODY `TransactGetItems` answers for a get that produced no attribute, driven end to end
//! over the wire.
//!
//! RULE under test: a `TransactGetItems` slot carries its one optional `Item` member only where
//! that get produced at least one name-value pair; wherever it produced none the slot is the
//! `ItemResponse` object with nothing in it. "If a requested item could not be retrieved, the
//! corresponding ItemResponse object is Null, or if the requested item has no projected
//! attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`) names the `ItemResponse` OBJECT in both halves, and
//! `smithy_query(query="shape", shape="ItemResponse")` is one OPTIONAL `Item` member and nothing
//! else — so the object with nothing in it is the object whose member is absent, and a key that
//! held no item and an item whose projection named no location of it are the SAME answer. The
//! member's PRESENCE is therefore this reader's whole report that the get was productive, which
//! is what a client reading the slots positionally tests.
//!
//! The rows span what the rule generalises over: WHY the get produced nothing (a key that holds
//! no item, a top-level attribute the item does not hold, that attribute behind an alias, a
//! nested document path that resolves to nothing, a list index past the end of a stored list, a
//! path through a scalar, several such paths at once), BESIDE the gets that do produce something
//! (one attribute, a nested path that resolves, an index the list holds, the whole item read with
//! no projection at all), and how many such slots a transaction carries and in which position
//! they sit (alone, two of them together, mixed with productive ones, in either order) — because
//! each `ItemResponse` "corresponds to the TransactGetItem object in the same position".
//!
//! The PartiQL read transaction answers the same envelope under its own, different slot rule —
//! there a statement that MATCHED a row keeps the member holding the map with nothing in it — so
//! the last test below is the guard that this reader's rule was not applied to that one.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses, named in lower case so a PartiQL statement can address
/// it unquoted.
const TABLE: &str = "unproductiveslot";

/// The item the projections are applied to: attributes of several shapes, so a path can resolve
/// to nothing inside a document, past the end of a list and through a scalar.
fn stored_item(partition: &str) -> Value {
    json!({
        "pk": {"S": partition},
        "note": {"S": "hello"},
        "doc": {"M": {"leaf": {"S": "deep"}}},
        "parts": {"L": [{"S": "zero"}, {"S": "one"}]},
    })
}

/// The emulator holding that table with two items in it: "Transaction requests cannot include
/// multiple operations on one item", so a slot read beside another addresses its own key.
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

/// One read of the transaction: the key it addresses, the projection it states (`None` for a get
/// that states none) and the aliases that projection is stated through.
#[derive(Clone)]
struct Read {
    partition: &'static str,
    projection: Option<&'static str>,
    names: Option<Value>,
}

impl Read {
    /// A get that produces nothing, or one that produces a pair, written without aliases.
    fn of(partition: &'static str, projection: &'static str) -> Self {
        Read {
            partition,
            projection: Some(projection),
            names: None,
        }
    }

    /// The `Get` element this read submits.
    fn element(&self) -> Value {
        let mut get = json!({"TableName": TABLE, "Key": {"pk": {"S": self.partition}}});
        if let Some(projection) = self.projection {
            get["ProjectionExpression"] = Value::String(projection.to_string());
        }
        if let Some(names) = self.names.clone() {
            get["ExpressionAttributeNames"] = names;
        }
        json!({"Get": get})
    }
}

/// Every reason a get of this table produces no name-value pair.
fn unproductive() -> Vec<(&'static str, Read)> {
    vec![
        ("a key that holds no item", Read::of("nothing", "note")),
        (
            "a key that holds no item, projected on an attribute no item holds",
            Read::of("nothing", "absent"),
        ),
        (
            "a key that holds no item, read with no projection at all",
            Read {
                partition: "nothing",
                projection: None,
                names: None,
            },
        ),
        (
            "an attribute the stored item does not hold",
            Read::of("seed", "absent"),
        ),
        (
            "that attribute behind an alias",
            Read {
                partition: "seed",
                projection: Some("#a"),
                names: Some(json!({"#a": "absent"})),
            },
        ),
        (
            "a nested document path that resolves to nothing",
            Read::of("seed", "doc.nope"),
        ),
        (
            "a list index past the end of a stored list",
            Read::of("seed", "parts[9]"),
        ),
        (
            "a path through a scalar, which holds no member",
            Read::of("seed", "note.nope"),
        ),
        (
            "several paths that all resolve to nothing",
            Read::of("seed", "absent, doc.nope, parts[9]"),
        ),
    ]
}

/// The gets that DO produce something, each with the `Item` its slot must carry.
fn productive() -> Vec<(&'static str, Read, Value)> {
    vec![
        (
            "an attribute the stored item holds",
            Read::of("other", "note"),
            json!({"note": {"S": "hello"}}),
        ),
        (
            "a nested document path that does resolve",
            Read::of("other", "doc.leaf"),
            json!({"doc": {"M": {"leaf": {"S": "deep"}}}}),
        ),
        (
            "a list index the stored list holds",
            Read::of("other", "parts[1]"),
            json!({"parts": {"L": [{"S": "one"}]}}),
        ),
        (
            "the whole item, read with no projection at all",
            Read {
                partition: "other",
                projection: None,
                names: None,
            },
            stored_item("other"),
        ),
    ]
}

/// The `Responses` a `TransactGetItems` over `reads` reports.
async fn transacted(router: &MultiServiceRouter, reads: &[Read]) -> Value {
    let elements: Vec<Value> = reads.iter().map(Read::element).collect();
    ok(
        router,
        "TransactGetItems",
        json!({"TransactItems": elements}),
    )
    .await["Responses"]
        .clone()
}

#[tokio::test]
async fn a_get_that_produced_nothing_is_the_slot_with_nothing_in_it() {
    let router = seeded().await;

    for (case, read) in unproductive() {
        let responses = transacted(&router, &[read]).await;
        assert_eq!(
            responses,
            json!([{}]),
            "case {case:?}: expected the body [{{}}], got {responses}"
        );
    }
}

#[tokio::test]
async fn a_get_that_produced_a_pair_still_carries_its_item() {
    let router = seeded().await;

    for (case, read, expected) in productive() {
        let responses = transacted(&router, &[read]).await;
        assert_eq!(
            responses,
            json!([{"Item": expected.clone()}]),
            "case {case:?}: expected the slot to carry Item {expected}, got {responses}"
        );
    }
}

#[tokio::test]
async fn two_unproductive_gets_in_one_transaction_are_both_empty() {
    let router = seeded().await;

    // The rule is per ENTRY, not per call: a second unproductive get in the same transaction is
    // its own empty slot. Each addresses its own key, so the pair is a legal transaction.
    for (case, read) in unproductive() {
        let beside = Read::of("other", "vanished");
        let responses = transacted(&router, &[read, beside]).await;
        assert_eq!(
            responses,
            json!([{}, {}]),
            "case {case:?}: expected both slots empty, got {responses}"
        );
    }
}

#[tokio::test]
async fn a_mixed_transaction_keeps_every_slot_in_request_order() {
    let router = seeded().await;

    // An `ItemResponse` "corresponds to the TransactGetItem object in the same position", so a
    // productive get keeps its pairs beside an empty slot, in either order.
    for (case, read) in unproductive() {
        for (productive_case, produced, expected) in productive() {
            let case = format!("{case} beside {productive_case}");
            let first = transacted(&router, &[read.clone(), produced.clone()]).await;
            assert_eq!(
                first,
                json!([{}, {"Item": expected.clone()}]),
                "case {case:?} (empty first): expected the empty slot then Item {expected}, got \
                 {first}"
            );
            let last = transacted(&router, &[produced, read.clone()]).await;
            assert_eq!(
                last,
                json!([{"Item": expected.clone()}, {}]),
                "case {case:?} (empty last): expected Item {expected} then the empty slot, got \
                 {last}"
            );
        }
    }
}

#[tokio::test]
async fn the_partiql_read_transaction_keeps_its_own_slot_rule() {
    let router = seeded().await;

    // The regression guard: the other reader of this envelope still reports the member, holding
    // the map with nothing in it, for a row it MATCHED and selected nothing of — and still
    // reports no member at all for a key that matched none.
    for (case, projection, partition, expected) in [
        (
            "a row that matched and selected nothing",
            "absent",
            "seed",
            json!([{"Item": {}}]),
        ),
        (
            "a key that matched no row",
            "note",
            "nothing",
            json!([{}]),
        ),
        (
            "a row whose selection came to a pair",
            "note",
            "seed",
            json!([{"Item": {"note": {"S": "hello"}}}]),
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
        assert_eq!(
            answered["Responses"], expected,
            "case {case:?}: expected the body {expected}, got {answered}"
        );
    }
}

#[tokio::test]
async fn the_empty_slots_leave_every_addressed_key_as_it_was() {
    let router = seeded().await;

    for (_, read) in unproductive() {
        transacted(&router, &[read]).await;
    }
    // Reporting the empty slot neither narrows the item the get read nor mints one at the key
    // that held none.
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
            "case {partition:?}: the reads must leave the stored item whole, got {read}"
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
        None,
        "the reads must not mint the item an empty slot reported nothing for, got {absent}"
    );
}

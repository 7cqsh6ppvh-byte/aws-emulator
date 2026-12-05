// SPDX-License-Identifier: CC0-1.0

//! What each SLOT of a transactional read says about its own key, driven end to end over the
//! wire for every composition of outcomes a three-slot transaction can have.
//!
//! RULE under test: the optional `Item` member of an `ItemResponse` holds the map that slot's
//! read projected to, and which reads leave it out is each reader's own rule. `TransactGetItems`
//! carries it exactly where the get came to at least one PAIR — "If a requested item could not be
//! retrieved, the corresponding ItemResponse object is Null, or if the requested item has no
//! projected attributes, the corresponding ItemResponse object is an empty Map"
//! (`TransactGetItems$Responses`) names the `ItemResponse` OBJECT in both halves, and
//! `smithy_query(query="shape", shape="ItemResponse")` is one OPTIONAL `Item` and nothing else —
//! so a sparse hit and an absent key are the same empty slot there. The PartiQL read transaction
//! carries it wherever its statement MATCHED a row, so the sparse hit keeps the member holding
//! the map with nothing in it. In both the MAP is what the single-item reader projected for the
//! same key — `GetItem` is the reference for the pairs and for the absence alike.
//!
//! What is pinned here is the INVARIANT per slot, over rows that span EVERY composition of
//! the three outcomes across three slots (27 of them) — so no position, neighbour or count
//! changes what a slot reports — and both readers that answer in that envelope
//! (`TransactGetItems` and the PartiQL read transaction). Each slot addresses a key of its
//! own, because "Transaction requests cannot include multiple operations on one item".

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::table_items::create_active_table;

/// The table every read below addresses, named in lower case so a PartiQL statement can
/// address it unquoted.
const TABLE: &str = "slotoutcomes";

/// The attribute every read projects, which only the `Hit` items hold.
const PROJECTED: &str = "attr";

/// How many slots each transaction carries: enough for a slot to sit first, in the middle and
/// last beside any pair of neighbours.
const SLOTS: usize = 3;

/// What one slot's key holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// An item that holds the projected attribute.
    Hit,
    /// An item that does not hold it, so the projection names no location of it.
    Sparse,
    /// No item at all.
    Absent,
}

impl Outcome {
    /// The three outcomes, in one place so the compositions below span all of them.
    const ALL: [Outcome; 3] = [Outcome::Hit, Outcome::Sparse, Outcome::Absent];

    /// The partition key a slot at `position` addresses for this outcome: one key per
    /// (outcome, position) pair, so no two slots of a transaction address one item.
    fn key(self, position: usize) -> String {
        let kind = match self {
            Outcome::Hit => "hit",
            Outcome::Sparse => "sparse",
            Outcome::Absent => "absent",
        };
        format!("{kind}-{position}")
    }
}

/// The emulator holding that table, with an item under every `Hit` and `Sparse` key the
/// compositions address and nothing under the `Absent` ones.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for position in 0..SLOTS {
        for item in [
            json!({"pk": {"S": Outcome::Hit.key(position)},
                   PROJECTED: {"S": "v1"}, "other": {"N": "7"}}),
            json!({"pk": {"S": Outcome::Sparse.key(position)}, "other": {"N": "7"}}),
        ] {
            ok(&router, "PutItem", json!({"TableName": TABLE, "Item": item})).await;
        }
    }
    router
}

/// Every composition of `SLOTS` outcomes: 3^3 rows, each naming what every position holds.
fn compositions() -> Vec<Vec<Outcome>> {
    let mut rows: Vec<Vec<Outcome>> = vec![Vec::new()];
    for _ in 0..SLOTS {
        rows = rows
            .into_iter()
            .flat_map(|row| {
                Outcome::ALL.into_iter().map(move |outcome| {
                    let mut grown = row.clone();
                    grown.push(outcome);
                    grown
                })
            })
            .collect();
    }
    rows
}

/// The `Item` member the SINGLE-ITEM reader reports for `key` under the same projection: the
/// reference every slot is held to.
async fn single_item_member(router: &MultiServiceRouter, key: &str) -> Option<Value> {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": key}},
               "ProjectionExpression": PROJECTED}),
    )
    .await;
    read.get("Item").cloned()
}

/// The `Responses` a `TransactGetItems` over `keys` reports.
async fn transacted(router: &MultiServiceRouter, keys: &[String]) -> Value {
    let elements: Vec<Value> = keys
        .iter()
        .map(|key| {
            json!({"Get": {"TableName": TABLE, "Key": {"pk": {"S": key}},
                           "ProjectionExpression": PROJECTED}})
        })
        .collect();
    ok(
        router,
        "TransactGetItems",
        json!({"TransactItems": elements}),
    )
    .await["Responses"]
        .clone()
}

/// The `Responses` the equivalent PartiQL read transaction reports.
async fn selected(router: &MultiServiceRouter, keys: &[String]) -> Value {
    let statements: Vec<Value> = keys
        .iter()
        .map(|key| {
            json!({"Statement": format!("SELECT {PROJECTED} FROM {TABLE} WHERE pk = '{key}'")})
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

/// What each slot of a `TransactGetItems` answer must carry, over the members the single-item
/// reader reported: the same map wherever it holds at least one pair, and no member at all
/// wherever the read came to none — a sparse hit and a key that held nothing alike.
fn in_get_envelope(reported: &[Option<Value>]) -> Vec<Option<Value>> {
    reported
        .iter()
        .map(|member| {
            member
                .clone()
                .filter(|map| map.as_object().is_some_and(|pairs| !pairs.is_empty()))
        })
        .collect()
}

/// What each slot of a PartiQL read transaction's answer must carry: the same map the single-item
/// reader reported, the one with nothing in it included, and no member at all for a key that held
/// no item.
fn in_statement_envelope(reported: &[Option<Value>]) -> Vec<Option<Value>> {
    reported.to_vec()
}

#[tokio::test]
async fn every_slot_reports_the_pairs_its_own_read_projected() {
    let router = seeded().await;

    for row in compositions() {
        let case = format!("{row:?}");
        let keys: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(position, outcome)| outcome.key(position))
            .collect();

        // The reference answer per slot, from the reader whose `Item` member states those
        // same two facts.
        let mut expected: Vec<Option<Value>> = Vec::with_capacity(keys.len());
        for key in &keys {
            expected.push(single_item_member(&router, key).await);
        }
        // The outcomes the row names ARE what the store holds: a hit projects its pair, a
        // sparse item projects the map with nothing in it, and an absent key reports no
        // member — read off the reference reader rather than assumed.
        for (position, outcome) in row.iter().enumerate() {
            let want = match outcome {
                Outcome::Hit => Some(json!({PROJECTED: {"S": "v1"}})),
                Outcome::Sparse => Some(json!({})),
                Outcome::Absent => None,
            };
            assert_eq!(
                expected[position], want,
                "case {case:?}: GetItem must answer {want:?} for slot {position}, got {:?}",
                expected[position]
            );
        }

        for (reader, responses, reference) in [
            (
                "TransactGetItems",
                transacted(&router, &keys).await,
                in_get_envelope(&expected),
            ),
            (
                "ExecuteTransaction",
                selected(&router, &keys).await,
                in_statement_envelope(&expected),
            ),
        ] {
            let slots = responses.as_array().cloned().unwrap_or_default();
            assert_eq!(
                slots.len(),
                keys.len(),
                "case {case:?} ({reader}): one ItemResponse per element, got {responses}"
            );
            for (position, slot) in slots.iter().enumerate() {
                assert_eq!(
                    slot.get("Item").cloned(),
                    reference[position],
                    "case {case:?} ({reader}): slot {position} expected {:?}, got {responses}",
                    reference[position]
                );
                // The envelope carries that one member and nothing else.
                assert!(
                    slot.as_object()
                        .is_some_and(|members| members.keys().all(|member| member == "Item")),
                    "case {case:?} ({reader}): slot {position} may carry only Item, got {slot}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_slot_reads_leave_every_addressed_key_as_it_was() {
    let router = seeded().await;

    let keys: Vec<String> = Outcome::ALL
        .into_iter()
        .enumerate()
        .map(|(position, outcome)| outcome.key(position))
        .collect();
    transacted(&router, &keys).await;
    selected(&router, &keys).await;

    // A read reports what a projection came to: the sparse item is still whole and the key
    // that held nothing still holds nothing, whichever reader asked.
    let whole = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": Outcome::Sparse.key(1)}}}),
    )
    .await;
    assert_eq!(
        whole["Item"],
        json!({"pk": {"S": Outcome::Sparse.key(1)}, "other": {"N": "7"}}),
        "the reads must leave the stored item whole, got {whole}"
    );
    let empty = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": Outcome::Absent.key(2)}}}),
    )
    .await;
    assert_eq!(
        empty.get("Item"),
        None,
        "the reads must not mint the item a slot reported absent, got {empty}"
    );
}

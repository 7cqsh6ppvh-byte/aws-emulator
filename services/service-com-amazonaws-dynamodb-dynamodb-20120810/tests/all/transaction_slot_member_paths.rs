// SPDX-License-Identifier: CC0-1.0

//! WHICH SLOT of a transaction's item list a constraint clause names, driven end to end
//! over this service's own wire protocol.
//!
//! RULE under test: the transactional surfaces state a violation of a bound their model
//! declares by naming the member the way the model spells it on the wire, with no value
//! echoed, and they name the ENTRY that member belongs to by its INDEX in the
//! `TransactItems` list the request sent — so the first entry is `0`
//! (`smithy_query(query="operation", operation="TransactGetItems,TransactWriteItems")`:
//! `TransactItems` is a list, and the `TableName` inside each entry targets `TableArn`
//! with `@length` 1..1024).
//!
//! The CONTRAST is the second form these operations state a per-entry diagnosis in: the
//! table-name form — a name outside 3..255 characters or outside the name pattern, which no
//! declared bound covers — is stated by the request validator's own lowerCamel path with the
//! rejected value echoed, and that form names the entry by its 1-based POSITION. So the two
//! forms are not two spellings of one path: they count the entries differently, and each
//! row below is read beside the other form for the same entry.
//!
//! The rows differ along what the rule generalises over: the operation, the ACTION an entry
//! states (`TransactWriteItems` models four of them), the POSITION of the offending entry,
//! and the length of the list it sits in.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{emulator, ok};
use crate::probe::refusal;
use crate::table_items::create_active_table;

/// The table every entry addresses.
const TABLE: &str = "TxnSlots";

/// A `TableName` one character past the 1024 the model admits, which is the violation the
/// validating walk reports.
fn past_the_declared_maximum() -> String {
    "t".repeat(1025)
}

/// A `TableName` inside that bound but past the 255 characters a table NAME may carry,
/// which is the diagnosis the handler words in the other form.
fn past_the_name_form() -> String {
    "t".repeat(256)
}

/// The emulator with [`TABLE`] in place holding one item per key the rows address.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    for key in ["one", "two", "three"] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {"pk": {"S": key}}}),
        )
        .await;
    }
    router
}

/// A `TransactGetItems` entry reading `key` from `table`.
fn get_entry(table: &str, key: &str) -> Value {
    json!({"Get": {"TableName": table, "Key": {"pk": {"S": key}}}})
}

/// One `TransactWriteItems` entry per action the model declares, addressing `table`, with
/// the action's name as the model spells it on the wire and as the validator's path spells
/// it.
fn write_entries(table: &str, key: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "Put",
            "put",
            json!({"Put": {"TableName": table, "Item": {"pk": {"S": key}}}}),
        ),
        (
            "Delete",
            "delete",
            json!({"Delete": {"TableName": table, "Key": {"pk": {"S": key}}}}),
        ),
        (
            "Update",
            "update",
            json!({"Update": {"TableName": table, "Key": {"pk": {"S": key}},
                              "UpdateExpression": "SET note = :n",
                              "ExpressionAttributeValues": {":n": {"S": "a"}}}}),
        ),
        (
            "ConditionCheck",
            "conditionCheck",
            json!({"ConditionCheck": {"TableName": table, "Key": {"pk": {"S": key}},
                                      "ConditionExpression": "attribute_exists(pk)"}}),
        ),
    ]
}

/// The whole message a clause in the WIRE form states: the counted envelope, the member
/// path and the bound, with nothing echoed.
fn wire_form(path: &str, bound: usize) -> String {
    format!(
        "1 validation error detected: Value at '{path}' failed to satisfy constraint: Member \
         must have length less than or equal to {bound}"
    )
}

/// The whole message the other form states for the same member: the validator's path with
/// the rejected value echoed.
fn echoing_form(path: &str, value: &str, bound: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{path}' failed to satisfy \
         constraint: Member must have length less than or equal to {bound}"
    )
}

#[tokio::test]
async fn a_transactional_read_names_the_slot_by_its_index() {
    let router = seeded().await;
    let name = past_the_declared_maximum();
    let keys = ["one", "two", "three"];

    // The offending entry at each position of a three-entry list, so the index the clause
    // states is read off the list rather than assumed.
    for position in 1..=keys.len() {
        let mut entries: Vec<Value> = keys.iter().map(|key| get_entry(TABLE, key)).collect();
        entries[position - 1] = get_entry(&name, keys[position - 1]);
        let expected = wire_form(
            &format!("TransactItems.{}.member.Get.TableName", position - 1),
            1024,
        );
        let case = format!("a 1025-character TableName at position {position}");
        let stated = refusal(
            &router,
            &case,
            "TransactGetItems",
            json!({"TransactItems": entries}),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_transactional_write_names_the_slot_whichever_action_it_states() {
    let router = seeded().await;
    let name = past_the_declared_maximum();

    for (member, _, entry) in write_entries(&name, "one") {
        // The same entry at the first and at the second position, behind an entry of the
        // table itself, so the index moves with the entry and not with the action.
        for position in [1_usize, 2] {
            let mut entries = vec![
                json!({"Put": {"TableName": TABLE, "Item": {"pk": {"S": "two"}}}}),
                json!({"Put": {"TableName": TABLE, "Item": {"pk": {"S": "three"}}}}),
            ];
            entries[position - 1] = entry.clone();
            let expected = wire_form(
                &format!("TransactItems.{}.member.{member}.TableName", position - 1),
                1024,
            );
            let case = format!("a 1025-character TableName in a {member} at position {position}");
            let stated = refusal(
                &router,
                &case,
                "TransactWriteItems",
                json!({"TransactItems": entries}),
            )
            .await;
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_table_name_form_still_names_the_slot_by_its_position() {
    let router = seeded().await;
    let name = past_the_name_form();

    // The CONTRAST, over the same entries and the same positions: a name inside the
    // declared bound but past the 255 characters a table name may carry is stated in the
    // validator's own form, which counts the entries from one.
    for position in [1_usize, 2] {
        let mut entries = vec![get_entry(TABLE, "one"), get_entry(TABLE, "two")];
        entries[position - 1] = get_entry(&name, "three");
        let expected = echoing_form(
            &format!("transactItems.{position}.member.get.tableName"),
            &name,
            255,
        );
        let case = format!("a 256-character TableName at position {position}");
        let stated = refusal(
            &router,
            &case,
            "TransactGetItems",
            json!({"TransactItems": entries}),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    for (_, path_member, entry) in write_entries(&name, "one") {
        let entries = vec![
            json!({"Put": {"TableName": TABLE, "Item": {"pk": {"S": "two"}}}}),
            entry,
        ];
        let expected = echoing_form(
            &format!("transactItems.2.member.{path_member}.tableName"),
            &name,
            255,
        );
        let case = format!("a 256-character TableName in a {path_member} at position 2");
        let stated = refusal(
            &router,
            &case,
            "TransactWriteItems",
            json!({"TransactItems": entries}),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn every_slot_of_a_well_formed_transaction_is_still_served() {
    let router = seeded().await;

    // The same lists with every `TableName` inside both bounds are SERVED, so the clauses
    // above are about the name that broke one and not about the shape of the request.
    let entries: Vec<Value> = ["one", "two", "three"]
        .iter()
        .map(|key| get_entry(TABLE, key))
        .collect();
    let read = ok(
        &router,
        "TransactGetItems",
        json!({"TransactItems": entries}),
    )
    .await;
    assert_eq!(
        read["Responses"][2]["Item"]["pk"],
        json!({"S": "three"}),
        "case a well-formed transactional read: expected the third entry's item, got {read}"
    );
}

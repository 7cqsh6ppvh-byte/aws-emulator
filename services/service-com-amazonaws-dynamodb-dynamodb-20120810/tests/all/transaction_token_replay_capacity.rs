// SPDX-License-Identifier: CC0-1.0

//! What a `ClientRequestToken` REPLAY of a write transaction is billed.
//!
//! "The initial `TransactWriteItems` call returns the amount of write capacity units
//! consumed in making the changes. Subsequent `TransactWriteItems` calls with the same client
//! token return the number of read capacity units consumed in reading the item"
//! (`TransactWriteItems$ClientRequestToken`): a replay applies nothing, so what it costs is
//! the transactional READ of the items the transaction addressed — two read units per 4 KB of
//! each item, rounded up per item and summed per table — and not the write figures the call
//! that committed reported.
//!
//! The rows span the 4 KB read unit and the 1 KB write unit, so one item size is charged one
//! read unit beside several write units and a larger one is charged more of both; the
//! multi-action rows pin the per-item rounding (a sum over items, not one rounding over the
//! transaction) and the minimum a read of a key holding nothing is never below.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, ok};

/// The table every row of this suite writes: one partition key, on-demand, so nothing here
/// depends on a provisioned budget.
const TABLE: &str = "ReplayCapacity";

/// One row: an item of `payload` bytes, the write figure the committing call reports and the
/// read figure its replay is billed.
struct Row {
    case: &'static str,
    key: &'static str,
    payload: usize,
    /// Twice the write units the item costs, since "transactional write requests require two
    /// write capacity units".
    committed: f64,
    /// Twice the read units the item costs, rounded up per 4 KB.
    replayed: f64,
}

/// The item sizes, each comfortably inside its unit bucket so the few bytes of attribute
/// name and key value in the stored item cannot move a row across a boundary.
const ROWS: &[Row] = &[
    Row {
        case: "an item well inside one read unit and one write unit",
        key: "r0",
        payload: 100,
        committed: 2.0,
        replayed: 2.0,
    },
    Row {
        case: "an item over one write unit and inside one read unit",
        key: "r1",
        payload: 1_400,
        committed: 4.0,
        replayed: 2.0,
    },
    Row {
        case: "an item at three write units and still one read unit",
        key: "r2",
        payload: 3_000,
        committed: 6.0,
        replayed: 2.0,
    },
    Row {
        case: "an item over the first read unit",
        key: "r3",
        payload: 5_000,
        committed: 10.0,
        replayed: 4.0,
    },
    Row {
        case: "an item over the second read unit",
        key: "r4",
        payload: 9_000,
        committed: 18.0,
        replayed: 6.0,
    },
];

#[tokio::test]
async fn a_token_replay_is_billed_the_transactional_read_of_the_items_it_addressed() {
    let router = emulator_with_table().await;

    for row in ROWS {
        let case = row.case;
        let request = json!({
            "TransactItems": [{"Put": {
                "TableName": TABLE,
                "Item": {"pk": {"S": row.key}, "p": {"S": "x".repeat(row.payload)}},
            }}],
            "ClientRequestToken": format!("token-{}", row.key),
            "ReturnConsumedCapacity": "TOTAL",
        });
        let committed = ok(&router, "TransactWriteItems", request.clone()).await;
        assert_eq!(
            arm(&committed, "WriteCapacityUnits"),
            Some(row.committed),
            "case {case:?}: the committing call reports the transactional WRITE, got {committed}"
        );
        assert_eq!(
            arm(&committed, "CapacityUnits"),
            Some(row.committed),
            "case {case:?}: the aggregate is that same figure, got {committed}"
        );
        assert_eq!(
            arm(&committed, "ReadCapacityUnits"),
            None,
            "case {case:?}: a committed transaction spends no read capacity, got {committed}"
        );

        let replayed = ok(&router, "TransactWriteItems", request).await;
        assert_eq!(
            arm(&replayed, "ReadCapacityUnits"),
            Some(row.replayed),
            "case {case:?}: the replay reports the transactional READ of that item, got {replayed}"
        );
        assert_eq!(
            arm(&replayed, "CapacityUnits"),
            Some(row.replayed),
            "case {case:?}: the replay's aggregate is its read figure, got {replayed}"
        );
        assert_eq!(
            arm(&replayed, "WriteCapacityUnits"),
            None,
            "case {case:?}: the replay applies nothing, so it spends no write capacity, got \
             {replayed}"
        );
    }
}

#[tokio::test]
async fn a_replay_sums_the_read_of_every_item_the_transaction_addressed() {
    let router = emulator_with_table().await;
    // One key already holds an item, so the transaction below can DELETE it: after the
    // transaction that key holds nothing, and a read of it is charged the minimum a read is
    // never below — one read unit, doubled.
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "gone"}, "p": {"S": "x".repeat(5_000)}}}),
    )
    .await;

    let request = json!({
        "TransactItems": [
            {"Put": {"TableName": TABLE,
                     "Item": {"pk": {"S": "kept"}, "p": {"S": "x".repeat(5_000)}}}},
            {"Delete": {"TableName": TABLE, "Key": {"pk": {"S": "gone"}}}},
            {"Put": {"TableName": TABLE,
                     "Item": {"pk": {"S": "small"}, "p": {"S": "x".repeat(100)}}}},
        ],
        "ClientRequestToken": "token-multi",
        "ReturnConsumedCapacity": "INDEXES",
    });
    let committed = ok(&router, "TransactWriteItems", request.clone()).await;
    // 10 for the 5 KB put, 10 for the delete of the 5 KB item it removed, 2 for the small
    // put — the write figures, which the replay must NOT repeat.
    assert_eq!(
        arm(&committed, "WriteCapacityUnits"),
        Some(22.0),
        "case \"three actions\": the committing call reports the writes it made, got {committed}"
    );

    let replayed = ok(&router, "TransactWriteItems", request).await;
    // 4 for the 5 KB item, 2 for the key the delete left empty, 2 for the small item: each
    // item rounded up on its own and then summed.
    assert_eq!(
        arm(&replayed, "ReadCapacityUnits"),
        Some(8.0),
        "case \"three actions\": the replay reads each item and sums the figures, got {replayed}"
    );
    // `INDEXES` asks for the per-table breakdown as well: a replay READ the table's items and
    // touched no index, so the table's own arm carries the whole figure and no index arm is
    // reported.
    let entry = &replayed["ConsumedCapacity"][0];
    assert_eq!(
        entry["Table"],
        json!({"CapacityUnits": 8.0, "ReadCapacityUnits": 8.0}),
        "case \"three actions\": the table's arm carries the read figure, got {replayed}"
    );
    assert!(
        entry.get("GlobalSecondaryIndexes").is_none()
            && entry.get("LocalSecondaryIndexes").is_none(),
        "case \"three actions\": a replay reaches no index, got {replayed}"
    );

    // And the replay really applied nothing: the key the transaction deleted is still gone
    // and the items it wrote are stored once, with the values it wrote.
    let (status, read) = call(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "gone"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        (status, read.get("Item").is_none()),
        (200, true),
        "case \"three actions\": the deleted key stays empty across the replay, got {read}"
    );
    let kept = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "kept"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        kept["Item"]["pk"],
        json!({"S": "kept"}),
        "case \"three actions\": the item the transaction wrote is still there, got {kept}"
    );
}

#[tokio::test]
async fn a_replay_asking_for_no_capacity_detail_reports_none() {
    let router = emulator_with_table().await;
    let request = json!({
        "TransactItems": [{"Put": {
            "TableName": TABLE,
            "Item": {"pk": {"S": "quiet"}, "p": {"S": "x".repeat(1_400)}},
        }}],
        "ClientRequestToken": "token-quiet",
    });
    let committed = ok(&router, "TransactWriteItems", request.clone()).await;
    let replayed = ok(&router, "TransactWriteItems", request).await;
    for (case, answered) in [("the commit", &committed), ("the replay", &replayed)] {
        assert!(
            answered.get("ConsumedCapacity").is_none(),
            "case {case:?}: a request that asks for no capacity detail is answered none, got \
             {answered}"
        );
    }
}

/// The emulator with [`TABLE`] created and settled `ACTIVE`.
async fn emulator_with_table() -> smithy_server_runtime::MultiServiceRouter {
    let router = crate::emulator::emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(&router, "the table under test", TABLE).await;
    router
}

/// One arm of the single `ConsumedCapacity` entry a transaction over one table reports.
fn arm(answered: &Value, member: &str) -> Option<f64> {
    answered["ConsumedCapacity"][0].get(member).and_then(Value::as_f64)
}

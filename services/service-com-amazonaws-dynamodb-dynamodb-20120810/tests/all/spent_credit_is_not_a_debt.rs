// SPDX-License-Identifier: CC0-1.0

//! WHAT a write the credit behind a provisioned table could not cover costs the writes
//! AFTER it.
//!
//! RULE: the credit behind a provisioned table is capacity that went UNUSED — "DynamoDB
//! currently retains up to 300 seconds (5 minutes) of unused read and write capacity"
//! (DynamoDB Developer Guide, "Using burst capacity effectively") — so a table never holds
//! more than that window's worth of its rate, and a request arriving while it still has
//! capacity is SERVED and charged what it consumed, however many units that is. What such a
//! draw costs the requests after it follows whether any credit of that rate could EVER have
//! covered it:
//!
//! * a draw the window's worth could have covered leaves the DEFICIT it was short of, so the
//!   request arriving on it is refused `ProvisionedThroughputExceededException` (HTTP 400, a
//!   modelled error of every data-plane write — `smithy_query(query="operation",
//!   operation="PutItem")`) with the fixed sentence the Developer Guide states for that quota,
//!   and it stores nothing;
//! * a draw PAST that window's worth is one no amount of waiting would ever have admitted, so
//!   it spends the credit to nothing and nothing beyond it: the write after it is served too,
//!   because refusing it would mean an item of that size could never be written to such a
//!   table at all.
//!
//! The rows are a TABLE spanning what the rule generalises over: the surface the write arrives
//! on (the item API's put and its update, a PartiQL statement, a transaction, a PartiQL
//! transaction), and which side of the window's worth the item sits on — because the credit is
//! a property of the TABLE and not of the surface that spends it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The fixed sentence a request past the throughput its table is provisioned for is refused
/// with, as the Developer Guide states it for that quota.
const THROUGHPUT_EXCEEDED: &str = "The level of configured provisioned throughput for the \
                                   table was exceeded. Consider increasing your provisioning \
                                   level with the UpdateTable API.";

/// How many seconds of its rate a provisioned table's credit can ever hold ("DynamoDB
/// currently retains up to 300 seconds (5 minutes) of unused read and write capacity").
const BURST_SECONDS: usize = 300;

/// The bytes one write capacity unit covers: "one write request unit represents one write for
/// an item up to 1 KB in size" (Developer Guide, "Read/write capacity mode").
const WRITE_UNIT_BYTES: usize = 1024;

/// The write units every table here is provisioned for, so the most credit it can ever hold is
/// [`BURST_SECONDS`] units.
const WRITE_UNITS: i64 = 1;

/// An item PAST what this rate's window could ever hold: one unit per kilobyte, so these bytes
/// cost more units than [`BURST_SECONDS`] of the rate.
const OVERSIZED_BYTES: usize = (BURST_SECONDS + 72) * WRITE_UNIT_BYTES;

/// An item the window's worth COULD have covered, on every surface a row drives it through:
/// a transactional write of an item is charged twice what a single-item write of it is, so the
/// figure is held well inside the window to keep every row's draw one the credit could have
/// covered.
const COVERABLE_BYTES: usize = 100 * WRITE_UNIT_BYTES;

/// The ample READ capacity beside the one write unit under test: what a row measures is the
/// WRITE credit, so the reads it checks the stored items with must not meet a ceiling of their
/// own.
const READ_UNITS: i64 = 4000;

/// One write surface: the operation and request that writes an item of `payload` bytes at
/// `key`.
type Write = fn(&str, &str, usize) -> (&'static str, Value);

/// A `PutItem` of one item of `payload` bytes.
fn put(table: &str, key: &str, payload: usize) -> (&'static str, Value) {
    (
        "PutItem",
        json!({"TableName": table,
               "Item": {"pk": {"S": key}, "payload": {"S": "x".repeat(payload)}}}),
    )
}

/// An `UpdateItem` that writes the same item through a `SET` clause.
fn update(table: &str, key: &str, payload: usize) -> (&'static str, Value) {
    (
        "UpdateItem",
        json!({"TableName": table, "Key": {"pk": {"S": key}},
               "UpdateExpression": "SET payload = :p",
               "ExpressionAttributeValues": {":p": {"S": "x".repeat(payload)}}}),
    )
}

/// A PartiQL `INSERT` of the same item.
fn statement(table: &str, key: &str, payload: usize) -> (&'static str, Value) {
    (
        "ExecuteStatement",
        json!({"Statement": format!("INSERT INTO \"{table}\" VALUE {{'pk': ?, 'payload': ?}}"),
               "Parameters": [{"S": key}, {"S": "x".repeat(payload)}]}),
    )
}

/// A transactional write of the same item.
fn transaction(table: &str, key: &str, payload: usize) -> (&'static str, Value) {
    (
        "TransactWriteItems",
        json!({"TransactItems": [{"Put": {
            "TableName": table,
            "Item": {"pk": {"S": key}, "payload": {"S": "x".repeat(payload)}},
        }}]}),
    )
}

/// A PartiQL transaction writing the same item.
fn statement_transaction(table: &str, key: &str, payload: usize) -> (&'static str, Value) {
    (
        "ExecuteTransaction",
        json!({"TransactStatements": [{
            "Statement": format!("INSERT INTO \"{table}\" VALUE {{'pk': ?, 'payload': ?}}"),
            "Parameters": [{"S": key}, {"S": "x".repeat(payload)}],
        }]}),
    )
}

/// Every surface a write of this suite arrives on.
const SURFACES: &[(&str, Write)] = &[
    ("the item API's put", put),
    ("the item API's update", update),
    ("a PartiQL statement", statement),
    ("a transaction", transaction),
    ("a PartiQL transaction", statement_transaction),
];

/// Create a table provisioned for [`WRITE_UNITS`] write units and wait out the `CREATING`
/// span the clock owes it.
async fn one_unit_table(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": READ_UNITS,
                                      "WriteCapacityUnits": WRITE_UNITS},
        }),
    )
    .await;
    describe_when_active(router, name, name).await;
}

/// Whether `table` holds an item at `key`, read back through a strongly consistent `GetItem`.
async fn holds(router: &MultiServiceRouter, table: &str, key: &str) -> bool {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": table, "Key": {"pk": {"S": key}}, "ConsistentRead": true}),
    )
    .await;
    read.get("Item").is_some()
}

#[tokio::test]
async fn a_draw_no_credit_of_the_rate_could_cover_is_served_whatever_the_credit_holds() {
    for (at, (case, write)) in SURFACES.iter().enumerate() {
        let router = emulator();
        let table = format!("Oversized{at}");
        one_unit_table(&router, &table).await;

        // Three of them, back to back: each costs more units than the whole window could ever
        // hold, so each is served out of whatever credit stands behind the table — the one
        // after a draw that spent it included.
        for slot in 0..3 {
            let key = format!("k{slot}");
            let (operation, request) = write(&table, &key, OVERSIZED_BYTES);
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: write {slot} of an item past what this rate's window could \
                 ever hold must be served, got {status} with {code:?} {stated:?}",
                code = error_code(&body),
                stated = message(&body)
            );
            assert!(
                holds(&router, &table, &key).await,
                "case {case:?}: the served write {slot} is stored"
            );
        }
    }
}

#[tokio::test]
async fn a_draw_the_window_could_have_covered_leaves_the_deficit_it_was_short_of() {
    for (at, (case, write)) in SURFACES.iter().enumerate() {
        let router = emulator();
        let table = format!("Coverable{at}");
        one_unit_table(&router, &table).await;

        // The first write is served out of the credit the table had accrued, and charged what
        // it consumed — a draw this rate's window could have covered, so what it was short of
        // is a deficit.
        let (operation, request) = write(&table, "first", COVERABLE_BYTES);
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first write of a provisioned table is served, got {status} with \
             {code:?}",
            code = error_code(&body)
        );
        assert!(
            holds(&router, &table, "first").await,
            "case {case:?}: the served write is stored"
        );

        // The one arriving on that deficit is refused, with the quota's own sentence, and
        // stores nothing.
        let (operation, request) = write(&table, "second", COVERABLE_BYTES);
        let (status, refused) = call(&router, operation, request).await;
        assert_eq!(
            (status, error_code(&refused).as_str(), message(&refused)),
            (
                400,
                "ProvisionedThroughputExceededException",
                THROUGHPUT_EXCEEDED.to_string()
            ),
            "case {case:?}: the write arriving on the deficit is throttled with the \
             provisioning sentence, got {status}"
        );
        assert!(
            !holds(&router, &table, "second").await,
            "case {case:?}: the throttled write stored nothing"
        );
    }
}

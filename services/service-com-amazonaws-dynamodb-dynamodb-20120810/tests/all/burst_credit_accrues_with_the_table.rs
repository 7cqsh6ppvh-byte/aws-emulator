// SPDX-License-Identifier: CC0-1.0

//! WHEN a provisioned table's burst credit exists: it ACCRUES with the table rather than
//! standing behind its first request in full.
//!
//! RULE: the credit behind a provisioned table is the capacity that went UNUSED — "DynamoDB
//! currently retains up to 300 seconds (5 minutes) of unused read and write capacity"
//! (DynamoDB Developer Guide, "Using burst capacity effectively") — and a second before the
//! table existed provisioned nothing for it to leave unused, so what a table holds is its
//! provisioned rate over the time it has existed, capped at that window. The window is a
//! CEILING on the credit, not a balance a table opens with: a run that asks for fewer units
//! than the window could ever hold is therefore still refused in part on a table that has only
//! just been created, with `ProvisionedThroughputExceededException` (HTTP 400, a modelled error
//! of every data-plane operation — `smithy_query(query="operation", operation="PutItem")`)
//! carrying the fixed sentence the Developer Guide states for that quota and the
//! `ThrottlingReason` of the ceiling that bound. Each request a ceiling turned down counts one
//! into that table's `AWS/DynamoDB` `ThrottledRequests` series under the `{TableName,
//! Operation}` pair, which is what a back-pressure alarm reads. Part of each run IS served:
//! the credit accrued before it arrived is real ([`super::provisioned_burst_allowance`] holds
//! the other half of the rule).
//!
//! The rows are a TABLE spanning what the rule generalises over: the operation each request is
//! made with, which half of the throughput it spends, the units the table is provisioned for,
//! the bytes of one item (and so the units one request costs) and how many requests the run
//! makes. EVERY row's run asks for fewer units than its rate's window could hold, which is
//! what makes the refusal a statement about accrual rather than about the window.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, dynamodb_series_sum, emulator_with_cloudwatch, error_code, message,
    ok, REGION,
};

/// How many seconds of its rate a provisioned table's credit can ever hold ("DynamoDB
/// currently retains up to 300 seconds (5 minutes) of unused read and write capacity").
const BURST_SECONDS: usize = 300;

/// The bytes one WRITE capacity unit covers, and one READ capacity unit for a strongly
/// consistent read: "one write request unit represents one write for an item up to 1 KB in
/// size" and "one read request unit represents one strongly consistent read request … for an
/// item up to 4 KB in size" (Developer Guide, "Read/write capacity mode").
const WRITE_UNIT_BYTES: usize = 1024;
const READ_UNIT_BYTES: usize = 4 * 1024;

/// The fixed sentence a request past the throughput its table is provisioned for is refused
/// with, as the Developer Guide states it for that quota: fixed text, with no value from the
/// request or from state in it.
const THROUGHPUT_EXCEEDED: &str = "The level of configured provisioned throughput for the \
                                   table was exceeded. Consider increasing your \
                                   provisioning level with the UpdateTable API.";

/// Ample capacity for the half of the throughput a row does not measure, so the only ceiling a
/// row can reach is the one it names.
const AMPLE_UNITS: i64 = 40_000;

/// One row: the operation the run is made with, the rate behind the half of the throughput it
/// spends, the units one request costs and how many requests it makes.
struct Row {
    case: &'static str,
    /// The operation every request of the run is made with.
    operation: &'static str,
    /// The units per second the half under test is provisioned for.
    units: usize,
    /// The capacity units ONE request of the run costs.
    cost: usize,
    /// How many requests the run makes. `cost * requests` is under [`Row::ceiling`] for every
    /// row.
    requests: usize,
}

impl Row {
    /// Whether this row's requests spend READ capacity; everything else spends the other half.
    fn reads(&self) -> bool {
        self.operation == "GetItem"
    }

    /// The MOST the credit behind this row's rate could ever hold: that rate over the whole
    /// documented window.
    fn ceiling(&self) -> usize {
        self.units * BURST_SECONDS
    }

    /// The units the whole run asks for — under [`Row::ceiling`], so a table that opened with
    /// the window's worth of credit would serve the run whole.
    fn asked(&self) -> usize {
        self.cost * self.requests
    }

    /// The bytes of the one non-key attribute of each item, so that one request costs
    /// [`Row::cost`] units: the top of the unit band that cost names, since a read or a write
    /// of a given size is charged per whole unit it fills.
    fn payload(&self) -> usize {
        let unit = if self.reads() {
            READ_UNIT_BYTES
        } else {
            WRITE_UNIT_BYTES
        };
        // One byte short of the band's top leaves room for the key and the attribute name the
        // stored item carries beside the payload.
        self.cost * unit - unit / 2
    }

    /// The `ThrottlingReason$reason` the ceiling of that half states: "the throttling reason
    /// follows a specific format: ResourceType + OperationType + LimitType".
    fn reason(&self) -> &'static str {
        if self.reads() {
            "TableReadProvisionedThroughputExceeded"
        } else {
            "TableWriteProvisionedThroughputExceeded"
        }
    }
}

/// The rows: the recorded burst's own shape (240 one-unit writes on a one-unit table) and the
/// same rule over the other write verbs, a larger item, a higher rate and the read direction.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one write unit, 240 one-unit PutItems",
            operation: "PutItem",
            units: 1,
            cost: 1,
            requests: 240,
        },
        Row {
            case: "one write unit, 120 two-unit PutItems",
            operation: "PutItem",
            units: 1,
            cost: 2,
            requests: 120,
        },
        Row {
            case: "two write units, 400 one-unit PutItems",
            operation: "PutItem",
            units: 2,
            cost: 1,
            requests: 400,
        },
        Row {
            case: "one write unit, 240 one-unit UpdateItems",
            operation: "UpdateItem",
            units: 1,
            cost: 1,
            requests: 240,
        },
        Row {
            case: "one write unit, 200 one-unit DeleteItems",
            operation: "DeleteItem",
            units: 1,
            cost: 1,
            requests: 200,
        },
        Row {
            case: "one read unit, 240 one-unit GetItems",
            operation: "GetItem",
            units: 1,
            cost: 1,
            requests: 240,
        },
    ]
}

/// Create the table a row runs against — provisioned for its rate on the half under test and
/// amply on the other — and wait out its `CREATING` span.
async fn table_for(router: &MultiServiceRouter, name: &str, row: &Row) {
    let units = i64::try_from(row.units).unwrap_or(1);
    let (read, write) = if row.reads() {
        (units, AMPLE_UNITS)
    } else {
        (AMPLE_UNITS, units)
    };
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": read, "WriteCapacityUnits": write},
        }),
    )
    .await;
    describe_when_active(router, name, name).await;
}

/// The request slot `slot` of a row's run makes against `table`.
fn request_at(row: &Row, table: &str, slot: usize) -> Value {
    let key = format!("k{slot}");
    let payload = "x".repeat(row.payload());
    match row.operation {
        "PutItem" => json!({"TableName": table,
                            "Item": {"pk": {"S": key}, "payload": {"S": payload}}}),
        "UpdateItem" => json!({"TableName": table, "Key": {"pk": {"S": key}},
                               "UpdateExpression": "SET payload = :p",
                               "ExpressionAttributeValues": {":p": {"S": payload}}}),
        "DeleteItem" => json!({"TableName": table, "Key": {"pk": {"S": key}}}),
        // The read row reads ONE item, so every request of the run costs the same.
        "GetItem" => json!({"TableName": table, "Key": {"pk": {"S": "read"}},
                            "ConsistentRead": true}),
        other => panic!("this suite makes no {other} request"),
    }
}

/// The `{TableName, Operation}` pair a throttled request is counted under.
fn pair(table: &str, operation: &str) -> Value {
    json!([{"Name": "TableName", "Value": table},
           {"Name": "Operation", "Value": operation}])
}

#[tokio::test]
async fn a_burst_inside_the_window_is_refused_by_a_table_that_accrued_less_than_it() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = emulator_with_cloudwatch();
        let table = format!("Accrued{index}");
        table_for(&router, &table, &row).await;
        // The read row's one item, written against the ample write capacity beside the read
        // ceiling under test.
        if row.reads() {
            ok(
                &router,
                "PutItem",
                json!({"TableName": &table,
                       "Item": {"pk": {"S": "read"}, "payload": {"S": "x".repeat(row.payload())}}}),
            )
            .await;
        }

        let mut served = 0usize;
        let mut turned_down = 0usize;
        let mut first_refusal: Option<(String, Value)> = None;
        for slot in 0..row.requests {
            let (status, answered) = call(&router, row.operation, request_at(&row, &table, slot))
                .await;
            if status == 200 {
                served += 1;
                continue;
            }
            turned_down += 1;
            if first_refusal.is_none() {
                first_refusal = Some((format!("k{slot}"), answered));
            }
        }

        // The run asked for fewer units than this rate's window could ever hold, and the table
        // had accrued only what went unused since it was created — so part of it is refused.
        assert!(
            turned_down > 0,
            "case {case:?}: a run of {} units — under the {} units this rate's window could \
             ever hold — must still be refused in part by a table that accrued only the \
             capacity it left unused since it was created, all {served} requests were served",
            row.asked(),
            row.ceiling()
        );
        // And part of it is SERVED: the credit accrued before the run arrived is real.
        assert!(
            served > 0,
            "case {case:?}: the credit a table accrued before the run funds part of it, all {} \
             requests were turned down",
            turned_down
        );

        // Each refusal is the modelled one, with the quota's own sentence and the ceiling that
        // bound.
        let (key, answered) = first_refusal.expect("a row that was refused in part has a refusal");
        assert_eq!(
            (error_code(&answered).as_str(), message(&answered)),
            (
                "ProvisionedThroughputExceededException",
                THROUGHPUT_EXCEEDED.to_string()
            ),
            "case {case:?}: a request past the throughput the table is provisioned for is \
             refused with the provisioning sentence, got {answered}"
        );
        assert_eq!(
            answered["ThrottlingReasons"],
            json!([{"reason": row.reason(),
                    "resource": format!("arn:aws:dynamodb:{REGION}:000000000000:table/{table}")}]),
            "case {case:?}: the refusal names the ceiling that bound and the table it bound on, \
             got {answered}"
        );

        // Every request the ceiling turned down counts ONE into the series a back-pressure
        // alarm reads, under the pair of this table and this operation.
        let counted = dynamodb_series_sum(&router, "ThrottledRequests", pair(&table, row.operation))
            .await;
        assert!(
            (counted - turned_down as f64).abs() < f64::EPSILON,
            "case {case:?}: the ThrottledRequests series counts one per request the ceiling \
             turned down, {turned_down} were turned down and it reports {counted}"
        );

        // A refused WRITE stored nothing: the item its first refusal addressed is not there.
        if !row.reads() && row.operation != "DeleteItem" {
            let stored = ok(
                &router,
                "GetItem",
                json!({"TableName": &table, "Key": {"pk": {"S": &key}},
                       "ConsistentRead": true}),
            )
            .await;
            assert!(
                stored.get("Item").is_none(),
                "case {case:?}: a refused write leaves nothing behind, {key} reads back as {stored}"
            );
        }
    }
}

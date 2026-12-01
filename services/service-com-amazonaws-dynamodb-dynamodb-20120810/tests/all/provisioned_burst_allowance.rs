// SPDX-License-Identifier: CC0-1.0

//! The burst credit a PROVISIONED table that has consumed nothing holds.
//!
//! RULE: "DynamoDB currently retains up to 300 seconds (5 minutes) of unused read and write
//! capacity" (DynamoDB Developer Guide, "Using burst capacity effectively") — so what stands
//! behind a table is the capacity it has left UNUSED, accumulated at its provisioned rate over
//! the time it has existed and held at no more than that window's worth of it. Such credit is
//! a burst and not a per-second gate: a run arriving on a table that has consumed nothing is
//! SERVED out of it — a single request costing several times the rate included — each one
//! charged what it consumed into the table's own `AWS/DynamoDB` consumed-capacity series,
//! which is the series a utilisation alarm and the Application Auto Scaling target tracking
//! built on one measure. It is also BOUNDED: once the credit is spent a request is refused
//! `ProvisionedThroughputExceededException`, and the credit then refills at the rate, so a
//! request made after the wait is served again. What the window caps is the credit a table can
//! ever hold; a table only seconds old has accrued seconds of it, which is why a burst far
//! shorter than the window's worth is still refused in part
//! ([`super::burst_credit_accrues_with_the_table`]).
//!
//! The rows are a TABLE spanning what the rule generalises over: which half of the throughput
//! the run spends, the units the table is provisioned for (so the credit is a different figure
//! per row), and the units ONE request of the run costs (so the number of requests the credit
//! funds is not the credit).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, dynamodb_series_sum, emulator_with_cloudwatch, error_code, ok,
};

/// How many seconds of its provisioned rate a table's credit holds at most: "DynamoDB
/// currently retains up to 300 seconds (5 minutes) of unused read and write capacity".
const BURST_SECONDS: usize = 300;

/// The bytes one WRITE capacity unit covers: "one write request unit represents one write for
/// an item up to 1 KB in size" (Developer Guide, "Read/write capacity mode").
const WRITE_UNIT_BYTES: usize = 1024;

/// The bytes one READ capacity unit covers for a STRONGLY consistent read: "one read request
/// unit represents one strongly consistent read request … for an item up to 4 KB in size"
/// (same page).
const READ_UNIT_BYTES: usize = 4 * 1024;

/// Ample capacity for the half of the throughput a row does not measure, so the only ceiling
/// a row can reach is the one it names.
const AMPLE_UNITS: i64 = 40_000;

/// One row: which half of the throughput the run spends, the rate behind that half, and what
/// one request of the run costs.
struct Row {
    case: &'static str,
    /// Whether the run spends READ capacity; every other row spends the other half.
    reads: bool,
    /// The units per second the half under test is provisioned for.
    units: usize,
    /// The capacity units ONE request of the run costs.
    cost: usize,
}

impl Row {
    /// The MOST the credit behind this row's rate can ever hold: that rate over the whole
    /// window it accumulates over.
    fn ceiling(&self) -> usize {
        self.units * BURST_SECONDS
    }

    /// How many requests of this row that ceiling would fund — the length of a run no credit
    /// this rate can hold could ever serve whole.
    fn requests_past_the_ceiling(&self) -> usize {
        self.ceiling() / self.cost + PAST_THE_CEILING
    }

    /// The bytes of the one non-key attribute each request of this row reads or writes, so
    /// that the request costs [`Row::cost`] units: the top of the unit band that cost names,
    /// since a read or a write of a given size is charged per whole unit it fills.
    fn payload(&self) -> usize {
        let unit = if self.reads {
            READ_UNIT_BYTES
        } else {
            WRITE_UNIT_BYTES
        };
        // One byte short of the band's top leaves room for the key and the attribute name,
        // which the stored item carries beside the payload.
        self.cost * unit - unit / 2
    }

    /// The metric the half of the throughput this row spends is counted under.
    fn metric(&self) -> &'static str {
        if self.reads {
            "ConsumedReadCapacityUnits"
        } else {
            "ConsumedWriteCapacityUnits"
        }
    }
}

/// The rows: both halves of the throughput, two rates, and request costs from the one-unit
/// minimum to a four-unit item.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one read unit, one-unit reads",
            reads: true,
            units: 1,
            cost: 1,
        },
        Row {
            case: "two read units, two-unit reads",
            reads: true,
            units: 2,
            cost: 2,
        },
        Row {
            case: "one read unit, four-unit reads",
            reads: true,
            units: 1,
            cost: 4,
        },
        Row {
            case: "one write unit, one-unit writes",
            reads: false,
            units: 1,
            cost: 1,
        },
        Row {
            case: "one write unit, four-unit writes",
            reads: false,
            units: 1,
            cost: 4,
        },
    ]
}

/// Create the table a row runs against, provisioned for its rate on the half under test and
/// amply on the other, and wait out its `CREATING` span.
async fn table_for(router: &MultiServiceRouter, name: &str, row: &Row) {
    let units = i64::try_from(row.units).unwrap_or(1);
    let (read, write) = if row.reads {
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
fn request_at(row: &Row, table: &str, slot: usize) -> (&'static str, Value) {
    if row.reads {
        // Every read of the run reads the SAME item, so each request of the row costs the
        // same.
        return (
            "GetItem",
            json!({"TableName": table, "Key": {"pk": {"S": "read"}}, "ConsistentRead": true}),
        );
    }
    (
        "PutItem",
        json!({"TableName": table,
               "Item": {"pk": {"S": format!("k{slot}")},
                        "payload": {"S": "x".repeat(row.payload())}}}),
    )
}

/// The dimension set a table's own consumed-capacity series is published under: the table
/// alone.
fn table_dimensions(table: &str) -> Value {
    json!([{"Name": "TableName", "Value": table}])
}

/// How far past the requests the credit's own ceiling would fund a run goes, so a run every
/// ceiling turns down in part is always reached.
const PAST_THE_CEILING: usize = 8;

/// How long the refill poll below may take before the suite calls the credit stuck, and how
/// long it waits between attempts. Generous slack over the seconds a rate of one unit needs to
/// refill one request's worth: a loaded machine is not a defect, and what the bound is for is
/// that the wait ENDS.
const REFILL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);
const REFILL_POLL: std::time::Duration = std::time::Duration::from_millis(100);

#[tokio::test]
async fn a_provisioned_table_serves_the_credit_it_accrued_and_refuses_past_it() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = emulator_with_cloudwatch();
        let table = format!("Burst{index}");
        table_for(&router, &table, &row).await;
        // The one item every read row reads, written against the ample write capacity beside
        // the read ceiling under test.
        if row.reads {
            ok(
                &router,
                "PutItem",
                json!({"TableName": &table,
                       "Item": {"pk": {"S": "read"}, "payload": {"S": "x".repeat(row.payload())}}}),
            )
            .await;
        }
        let before = dynamodb_series_sum(&router, row.metric(), table_dimensions(&table)).await;

        let mut served = 0usize;
        let mut turned_down = 0usize;
        for slot in 0..row.requests_past_the_ceiling() {
            let (operation, body) = request_at(&row, &table, slot);
            let (status, answered) = call(&router, operation, body).await;
            if status == 200 {
                served += 1;
                continue;
            }
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ProvisionedThroughputExceededException"),
                "case {case:?}: request {slot} was turned down by something other than the \
                 throughput ceiling, got {status} with {answered}"
            );
            turned_down += 1;
            // The run goes on past the first refusal: what the row measures is that the credit
            // funded part of it, not where it stopped.
        }

        // The credit a table that has consumed nothing holds stands behind the run: every row
        // is served in part, including the rows whose SINGLE request costs several times the
        // rate — such a request is served out of accumulated credit rather than refused for
        // being larger than one second of the rate.
        assert!(
            served > 0,
            "case {case:?}: the credit behind a table that has consumed nothing funds requests \
             of {} units, all {turned_down} of them were turned down",
            row.cost
        );
        // And it is BOUNDED by the window it accumulates over: a run asking for more than that
        // ceiling is turned down in part, so the credit is a credit and not an absence of one.
        assert!(
            turned_down > 0,
            "case {case:?}: a run asking for more than the {}-unit ceiling of this rate must be \
             turned down in part, all {served} of its requests were served",
            row.ceiling()
        );
        // Every served request counted what it consumed into the series a utilisation alarm
        // reads, so that series carries the whole burst and not just the rate.
        let after = dynamodb_series_sum(&router, row.metric(), table_dimensions(&table)).await;
        let charged = after - before;
        let funded = (served * row.cost) as f64;
        assert!(
            charged >= funded,
            "case {case:?}: the {} series must report the {funded} units the credit funded, it \
             moved by {charged}",
            row.metric()
        );

        // The spent credit REFILLS at the rate in force: a request repeated after the wait is
        // served again. The loop waits for that CONDITION rather than for a span of the clock.
        let started = std::time::Instant::now();
        let mut last = Value::Null;
        let mut refilled = false;
        while started.elapsed() < REFILL_DEADLINE {
            let (operation, body) = request_at(&row, &table, row.requests_past_the_ceiling());
            let (status, answered) = call(&router, operation, body).await;
            if status == 200 {
                refilled = true;
                break;
            }
            last = answered;
            tokio::time::sleep(REFILL_POLL).await;
        }
        assert!(
            refilled,
            "case {case:?}: a request of {} units must be served again once the rate has \
             refilled the credit, it was still refused with {last}",
            row.cost
        );
    }
}

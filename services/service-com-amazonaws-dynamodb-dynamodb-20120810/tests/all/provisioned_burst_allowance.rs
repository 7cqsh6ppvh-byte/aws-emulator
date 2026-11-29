// SPDX-License-Identifier: CC0-1.0

//! The burst allowance a PROVISIONED table that has consumed nothing holds.
//!
//! RULE: "DynamoDB currently retains up to 300 seconds (5 minutes) of unused read and write
//! capacity" (DynamoDB Developer Guide, "Using burst capacity effectively") — so what a
//! table has behind it is that window's worth of its provisioned rate MINUS whatever it has
//! spent, and a table nothing has read or written has left every unit of the window unused
//! and so holds the whole allowance. A run of requests arriving on such a table is therefore
//! SERVED until the allowance is spent, each one charged what it consumed into the table's
//! own `AWS/DynamoDB` consumed-capacity series — which is the series a utilisation alarm, and
//! the Application Auto Scaling target tracking built on one, measure — and only then is a
//! request refused `ProvisionedThroughputExceededException`. A table funded by the rate alone
//! could absorb no burst at all and could never report more than that rate over a period,
//! which would pin every utilisation reading of a loaded table at 100% of its provisioning.
//!
//! The rows are a TABLE spanning what the rule generalises over: which half of the throughput
//! the run spends, the units the table is provisioned for (so the allowance is a different
//! figure per row), and the units ONE request of the run costs (so the number of requests the
//! allowance funds is not the allowance).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, dynamodb_series_sum, emulator_with_cloudwatch, error_code, ok,
};

/// How many seconds of its provisioned rate a table's allowance holds at most: "DynamoDB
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
    /// The units the whole allowance of this row's rate holds.
    fn allowance(&self) -> usize {
        self.units * BURST_SECONDS
    }

    /// How many requests of this row that allowance funds.
    fn funded_requests(&self) -> usize {
        self.allowance() / self.cost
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

/// The period the consumed-capacity series is summed over by a utilisation alarm on a
/// provisioned table, in seconds: the rate over ONE such period is the whole of what a table
/// funded by its rate alone could ever report, which would read as 100% utilisation however
/// much load arrived.
const UTILISATION_PERIOD_SECONDS: usize = 60;

/// The dimension set a table's own consumed-capacity series is published under: the table
/// alone.
fn table_dimensions(table: &str) -> Value {
    json!([{"Name": "TableName", "Value": table}])
}

/// How far past the requests the allowance funds a run goes: enough that a run which was
/// never turned down would have to have been funded twice over, so a bounded allowance is
/// always reached and an unbounded one is always reported.
const PAST_THE_ALLOWANCE: usize = 8;

#[tokio::test]
async fn a_table_that_has_consumed_nothing_serves_its_whole_burst_allowance() {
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
        let funded = row.funded_requests();
        let before = dynamodb_series_sum(&router, row.metric(), table_dimensions(&table)).await;

        let mut served = 0usize;
        let mut turned_down = 0usize;
        for slot in 0..funded * 2 + PAST_THE_ALLOWANCE {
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
            // The run goes on past the first refusal: what the row measures is how much of it
            // the allowance funded, not where it stopped.
        }

        // The allowance a table that has consumed nothing holds funds every one of those
        // requests: a table funded by its rate alone would have served a handful.
        assert!(
            served >= funded,
            "case {case:?}: the whole {}-unit allowance funds {funded} requests of {} units, \
             only {served} were served",
            row.allowance(),
            row.cost
        );
        // And it is BOUNDED: a run asking for twice what the allowance holds is turned down
        // in part, so the allowance is an allowance and not an absence of one.
        assert!(
            turned_down > 0,
            "case {case:?}: a run asking for twice the {}-unit allowance must be turned down \
             in part, all {served} of its requests were served",
            row.allowance()
        );
        // Every served request counted what it consumed into the series a utilisation alarm
        // reads, so that series reports the burst rather than the rate: the units the
        // allowance funded are all in it.
        let after = dynamodb_series_sum(&router, row.metric(), table_dimensions(&table)).await;
        let charged = after - before;
        let allowance = row.allowance() as f64;
        assert!(
            charged >= allowance,
            "case {case:?}: the {} series must report the {allowance} units the allowance \
             funded, it moved by {charged}",
            row.metric()
        );
        // Which is MORE than the rate alone could deliver over the period a utilisation alarm
        // sums that series over: the burst is what lets such an alarm measure how far past the
        // provisioning the load really went rather than reading 100% of it whatever arrived.
        let rate_over_a_period = (row.units * UTILISATION_PERIOD_SECONDS) as f64;
        assert!(
            charged > rate_over_a_period,
            "case {case:?}: a burst must report more than the {rate_over_a_period} units the \
             rate alone covers over a {UTILISATION_PERIOD_SECONDS}-second period, the {} \
             series moved by {charged}",
            row.metric()
        );
    }
}

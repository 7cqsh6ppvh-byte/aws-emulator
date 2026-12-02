// SPDX-License-Identifier: CC0-1.0

//! The UNIT the throughput series this service publishes carry.
//!
//! The rule under test: every `AWS/DynamoDB` datapoint this service publishes declares the
//! `StandardUnit` its figure is measured in, so a client that filters a read on that unit
//! resolves the series — a number of capacity units, like every other tally of things, is
//! published as `Count`. A datapoint published with no unit reads as having none at all, so a
//! `GetMetricStatistics` naming `Unit=Count` finds nothing and the dashboards and alarms built
//! on the unit cannot resolve the series.
//!
//! The catalog spans what the rule generalises over: which half of the throughput a request
//! spends, which surface it spends it through, which capacity mode the table is in, and
//! whether the figure lands in the table's own series or in a global secondary index's — not
//! one operation against one table.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::emulator::{describe_when_active, emulator_with_cloudwatch, ok, ok_cloudwatch};

/// The namespace Amazon DynamoDB publishes a table's own metrics under.
const NAMESPACE: &str = "AWS/DynamoDB";

/// The metric that counts read capacity units.
const CONSUMED_READ: &str = "ConsumedReadCapacityUnits";

/// The metric that counts write capacity units.
const CONSUMED_WRITE: &str = "ConsumedWriteCapacityUnits";

/// The `StandardUnit` a number of things is published in
/// (`MetricDatum$Unit`, whose value set holds it).
const COUNT_UNIT: &str = "Count";

/// The `StandardUnit` value that stands for "no unit", which is what a datapoint published
/// without one reads as — the value this suite must never see on a capacity series.
const NO_UNIT: &str = "None";

/// The dimension that names the table a series belongs to.
const TABLE_NAME: &str = "TableName";

/// The dimension that names the global secondary index a series belongs to.
const GLOBAL_SECONDARY_INDEX_NAME: &str = "GlobalSecondaryIndexName";

/// The global secondary index each table of this suite declares, so an index series is
/// published beside the table's own.
const INDEX: &str = "by-group";

/// How close two capacity figures must be to be the same figure.
const TOLERANCE: f64 = 1e-9;

/// One row: a request, and the series its consumption lands in.
struct Row {
    case: &'static str,
    /// The table's capacity mode, which decides nothing about the unit — the figure is a
    /// number of capacity units either way.
    billing_mode: &'static str,
    /// The operation the request is made with.
    operation: &'static str,
    /// Whether the request spends READ capacity; a write spends the other half.
    reads: bool,
    /// Whether the write also lands in the global secondary index's own series, which only a
    /// write of an indexed attribute does.
    charges_the_index: bool,
}

/// The catalog: both halves of the throughput, the item, batch and statement surfaces, both
/// capacity modes, and the index series beside the table's.
const ROWS: &[Row] = &[
    Row {
        case: "a provisioned table's write, through PutItem",
        billing_mode: "PROVISIONED",
        operation: "PutItem",
        reads: false,
        charges_the_index: true,
    },
    Row {
        case: "a provisioned table's read, through GetItem",
        billing_mode: "PROVISIONED",
        operation: "GetItem",
        reads: true,
        charges_the_index: false,
    },
    Row {
        case: "a provisioned table's read, through Query",
        billing_mode: "PROVISIONED",
        operation: "Query",
        reads: true,
        charges_the_index: false,
    },
    Row {
        case: "an on-demand table's write, through UpdateItem",
        billing_mode: "PAY_PER_REQUEST",
        operation: "UpdateItem",
        reads: false,
        charges_the_index: true,
    },
    Row {
        case: "an on-demand table's write, through BatchWriteItem",
        billing_mode: "PAY_PER_REQUEST",
        operation: "BatchWriteItem",
        reads: false,
        charges_the_index: true,
    },
    Row {
        case: "an on-demand table's read, through Scan",
        billing_mode: "PAY_PER_REQUEST",
        operation: "Scan",
        reads: true,
        charges_the_index: false,
    },
    Row {
        case: "an on-demand table's read, through ExecuteStatement",
        billing_mode: "PAY_PER_REQUEST",
        operation: "ExecuteStatement",
        reads: true,
        charges_the_index: false,
    },
];

#[tokio::test]
async fn every_consumed_capacity_datapoint_is_published_in_the_count_unit() {
    let router = emulator_with_cloudwatch();
    // Every table is created first and then waited on, so the one creation span they share is
    // waited out once rather than once per row.
    for (index, row) in ROWS.iter().enumerate() {
        create_table(&router, &table_name(index), row.billing_mode).await;
    }
    for (index, row) in ROWS.iter().enumerate() {
        describe_when_active(&router, row.case, &table_name(index)).await;
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let table = table_name(index);
        // The item every read row reads back, written before the request under test.
        ok(
            &router,
            "PutItem",
            json!({"TableName": table, "Item": item("a")}),
        )
        .await;
        drive(&router, row, &table).await;

        let metric = if row.reads {
            CONSUMED_READ
        } else {
            CONSUMED_WRITE
        };
        let mut series: Vec<(&str, Vec<Value>)> = vec![(TABLE_NAME, dimensions(&table, None))];
        if row.charges_the_index {
            series.push((
                GLOBAL_SECONDARY_INDEX_NAME,
                dimensions(&table, Some(INDEX)),
            ));
        }
        for (described, dimensions) in series {
            // Every datapoint of the series declares the unit its figure is measured in.
            let points = datapoints(&router, metric, &dimensions, None).await;
            assert!(
                !points.is_empty(),
                "case {case:?}: expected the {metric} series under {described} to carry a \
                 datapoint for the request, got none"
            );
            let units: Vec<String> = points
                .iter()
                .map(|(unit, _)| unit.clone())
                .collect();
            assert!(
                units.iter().all(|unit| unit == COUNT_UNIT),
                "case {case:?}: expected every {metric} datapoint under {described} to carry \
                 unit {COUNT_UNIT:?}, got {units:?}"
            );

            // And a read FILTERED on that unit resolves the same series, which is what a
            // dashboard or an alarm built on the unit does.
            let filtered = datapoints(&router, metric, &dimensions, Some(COUNT_UNIT)).await;
            let filtered_sum = total(&filtered);
            let whole_sum = total(&points);
            assert!(
                filtered_sum > 0.0 && (filtered_sum - whole_sum).abs() < TOLERANCE,
                "case {case:?}: expected the {COUNT_UNIT} filter over {metric} under \
                 {described} to report the whole {whole_sum} the series holds, got \
                 {filtered_sum}"
            );
            // While a read filtered on "no unit" resolves nothing: "CloudWatch does not
            // perform unit conversions", so a unit-filtered read answers only the datapoints
            // published with that unit.
            let unitless = datapoints(&router, metric, &dimensions, Some(NO_UNIT)).await;
            assert!(
                unitless.is_empty(),
                "case {case:?}: expected the {NO_UNIT} filter over {metric} under {described} \
                 to report no datapoint, got {unitless:?}"
            );
        }
    }
}

/// The table name of the row at `index`.
fn table_name(index: usize) -> String {
    format!("ccu-{index:02}")
}

/// One item of this suite's schema, carrying the indexed attribute so a write of it charges
/// the index's series too.
fn item(key: &str) -> Value {
    json!({"pk": {"S": key}, "gk": {"S": "group"}, "payload": {"S": "x"}})
}

/// Make the request one row describes against `table`, through the surface it names.
async fn drive(router: &MultiServiceRouter, row: &Row, table: &str) {
    let body = match row.operation {
        "PutItem" => json!({"TableName": table, "Item": item("b")}),
        "GetItem" => json!({"TableName": table, "Key": {"pk": {"S": "a"}}}),
        "Query" => json!({
            "TableName": table,
            "KeyConditionExpression": "pk = :pk",
            "ExpressionAttributeValues": {":pk": {"S": "a"}},
        }),
        "UpdateItem" => json!({
            "TableName": table,
            "Key": {"pk": {"S": "u"}},
            "UpdateExpression": "SET gk = :gk",
            "ExpressionAttributeValues": {":gk": {"S": "group"}},
        }),
        "BatchWriteItem" => json!({
            "RequestItems": {table: [{"PutRequest": {"Item": item("c")}}]},
        }),
        "Scan" => json!({"TableName": table}),
        "ExecuteStatement" => json!({"Statement": format!("SELECT * FROM \"{table}\"")}),
        other => panic!("case {:?}: this suite makes no {other} request", row.case),
    };
    ok(router, row.operation, body).await;
}

/// Create one table in `billing_mode`, with a global secondary index over the attribute every
/// item of this suite carries.
async fn create_table(router: &MultiServiceRouter, name: &str, billing_mode: &str) {
    let mut body = json!({
        "TableName": name,
        "AttributeDefinitions": [
            {"AttributeName": "pk", "AttributeType": "S"},
            {"AttributeName": "gk", "AttributeType": "S"},
        ],
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
        "BillingMode": billing_mode,
        "GlobalSecondaryIndexes": [{
            "IndexName": INDEX,
            "KeySchema": [{"AttributeName": "gk", "KeyType": "HASH"}],
            "Projection": {"ProjectionType": "ALL"},
        }],
    });
    if billing_mode == "PROVISIONED" {
        let throughput = json!({"ReadCapacityUnits": 100, "WriteCapacityUnits": 100});
        body["ProvisionedThroughput"] = throughput.clone();
        body["GlobalSecondaryIndexes"][0]["ProvisionedThroughput"] = throughput;
    }
    ok(router, "CreateTable", body).await;
}

/// The dimension set one series is published under, as `GetMetricStatistics` names it.
fn dimensions(table: &str, index: Option<&str>) -> Vec<Value> {
    let mut named = vec![json!({"Name": TABLE_NAME, "Value": table})];
    if let Some(index) = index {
        named.push(json!({"Name": GLOBAL_SECONDARY_INDEX_NAME, "Value": index}));
    }
    named
}

/// The `(Unit, Sum)` of every datapoint one series holds, over a window wide enough for
/// everything this suite published, optionally filtered on `unit`.
async fn datapoints(
    router: &MultiServiceRouter,
    metric: &str,
    dimensions: &[Value],
    unit: Option<&str>,
) -> Vec<(String, f64)> {
    /// How far either side of now the window reaches: generous, so nothing a suite published
    /// falls outside it whatever the host's clock was doing.
    const WINDOW_SECS: f64 = 3600.0;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64();
    let mut body = json!({
        "Namespace": NAMESPACE,
        "MetricName": metric,
        "Dimensions": dimensions,
        "StartTime": now - WINDOW_SECS,
        "EndTime": now + WINDOW_SECS,
        "Period": 60,
        "Statistics": ["Sum"],
    });
    if let Some(unit) = unit {
        body["Unit"] = json!(unit);
    }
    let answered = ok_cloudwatch(router, "GetMetricStatistics", body).await;
    answered["Datapoints"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|point| {
            (
                point["Unit"].as_str().unwrap_or_default().to_string(),
                point["Sum"].as_f64().unwrap_or_default(),
            )
        })
        .collect()
}

/// The whole `Sum` a set of datapoints holds.
fn total(points: &[(String, f64)]) -> f64 {
    points.iter().map(|(_, sum)| *sum).sum()
}

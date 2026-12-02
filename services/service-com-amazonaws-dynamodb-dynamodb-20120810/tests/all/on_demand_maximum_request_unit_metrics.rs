// SPDX-License-Identifier: CC0-1.0

//! The maximum request units an ON-DEMAND resource is capped at, as CloudWatch carries it.
//!
//! The rule under test: a resource in the on-demand capacity mode that configures a maximum
//! number of request units publishes that maximum as the `AWS/DynamoDB` metrics
//! `OnDemandMaxReadRequestUnits` and `OnDemandMaxWriteRequestUnits` — the table itself under
//! `{TableName}` alone, and each global secondary index that carries a maximum of its own
//! under `{TableName, GlobalSecondaryIndexName}` — carrying the figure in force on that
//! resource, so a capacity dashboard and an alarm on the configured ceiling can resolve it.
//! Each half of the throughput is an independent setting ("you must specify
//! `MaxReadRequestUnits`, `MaxWriteRequestUnits`, or both" — the `OnDemandThroughput` doc), so
//! a half nobody capped publishes no series rather than one reading the value that REMOVES a
//! maximum; and a PROVISIONED resource has no such setting at all, which is how the documented
//! distinction between the two capacity modes is read off CloudWatch.
//!
//! The catalog spans what the rule generalises over: which halves of the throughput are
//! capped, at which figures, the capacity mode the table is in, whether the maximum belongs to
//! the table or to an index of it, and a maximum an `UpdateTable` then moves — rather than one
//! table at one ceiling.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::emulator::{describe_when_active, emulator_with_cloudwatch, ok, ok_cloudwatch};

/// The namespace Amazon DynamoDB publishes a table's own metrics under.
const NAMESPACE: &str = "AWS/DynamoDB";

/// The metric that reports the maximum read request units a resource is capped at.
const MAX_READ: &str = "OnDemandMaxReadRequestUnits";

/// The metric that reports the maximum write request units it is capped at.
const MAX_WRITE: &str = "OnDemandMaxWriteRequestUnits";

/// The dimension that names the table a series belongs to.
const TABLE_NAME: &str = "TableName";

/// The dimension that names the global secondary index a series belongs to.
const GLOBAL_SECONDARY_INDEX_NAME: &str = "GlobalSecondaryIndexName";

/// The global secondary index the rows that declare one carry.
const INDEX: &str = "by-group";

/// The value a request sends to REMOVE a maximum, which is also what a description reports for
/// a half that has none: "to remove the maximum `OnDemandThroughput` that is currently set on
/// your table, set the value of `MaxReadRequestUnits` to -1"
/// (`OnDemandThroughput$MaxReadRequestUnits`). No series may ever carry it.
const NO_CEILING: i64 = -1;

/// How close two figures must be to be the same figure: both sides are whole numbers of
/// request units.
const TOLERANCE: f64 = 1e-9;

/// A read/write pair of maximum request units, each half optional.
type Maximums = (Option<i64>, Option<i64>);

/// One row of the catalog: a table, how it was created, what was then done to it, and the
/// figures each of its series must carry afterwards.
struct Row {
    case: &'static str,
    /// `true` creates the table on demand; `false` creates it with provisioned throughput.
    on_demand: bool,
    /// The maximums the table is CREATED with.
    created: Maximums,
    /// The maximums a global secondary index of its own is created with, for a row that
    /// declares one.
    index: Option<Maximums>,
    /// The maximums an `UpdateTable` then asks for, for a row that makes one.
    updated: Option<Maximums>,
    /// Every figure the table's own `{TableName}` read series must carry, and no other. Empty
    /// for a resource with no read maximum, whose series does not exist.
    read_values: &'static [i64],
    /// The same for its write series.
    write_values: &'static [i64],
}

/// The catalog.
const ROWS: &[Row] = &[
    Row {
        case: "an on-demand table capped in both halves",
        on_demand: true,
        created: (Some(100), Some(200)),
        index: None,
        updated: None,
        read_values: &[100],
        write_values: &[200],
    },
    Row {
        case: "an on-demand table capped at the smallest maximum a request may set",
        on_demand: true,
        created: (Some(1), Some(1)),
        index: None,
        updated: None,
        read_values: &[1],
        write_values: &[1],
    },
    Row {
        case: "an on-demand table capped in reads alone",
        on_demand: true,
        created: (Some(50), None),
        index: None,
        updated: None,
        read_values: &[50],
        write_values: &[],
    },
    Row {
        case: "an on-demand table capped in writes alone",
        on_demand: true,
        created: (None, Some(7)),
        index: None,
        updated: None,
        read_values: &[],
        write_values: &[7],
    },
    Row {
        case: "an on-demand table nobody capped",
        on_demand: true,
        created: (None, None),
        index: None,
        updated: None,
        read_values: &[],
        write_values: &[],
    },
    Row {
        case: "a provisioned table, which configures no maximum",
        on_demand: false,
        created: (None, None),
        index: None,
        updated: None,
        read_values: &[],
        write_values: &[],
    },
    Row {
        case: "a maximum raised by an update",
        on_demand: true,
        created: (Some(10), Some(10)),
        index: None,
        updated: Some((Some(4_000), None)),
        read_values: &[10, 4_000],
        write_values: &[10],
    },
    Row {
        case: "a maximum lowered by an update, the other half left where it was",
        on_demand: true,
        created: (Some(300), Some(300)),
        index: None,
        updated: Some((None, Some(20))),
        read_values: &[300],
        write_values: &[20, 300],
    },
    Row {
        case: "a maximum a later update removes",
        on_demand: true,
        created: (Some(60), Some(60)),
        index: None,
        updated: Some((Some(NO_CEILING), None)),
        read_values: &[60],
        write_values: &[60],
    },
    Row {
        case: "an on-demand table whose global secondary index is capped of its own",
        on_demand: true,
        created: (None, None),
        index: Some((Some(25), Some(35))),
        updated: None,
        read_values: &[],
        write_values: &[],
    },
    Row {
        case: "a capped table whose capped index is capped differently",
        on_demand: true,
        created: (Some(80), Some(90)),
        index: Some((Some(5), Some(6))),
        updated: None,
        read_values: &[80],
        write_values: &[90],
    },
];

#[tokio::test]
async fn the_on_demand_maximum_series_carry_the_ceiling_configured_on_each_resource() {
    let router = emulator_with_cloudwatch();
    // Every table is created first and then waited on, so the one creation span they share is
    // waited out once rather than once per row.
    for (index, row) in ROWS.iter().enumerate() {
        create(&router, row, &table_name(index)).await;
    }
    for (index, row) in ROWS.iter().enumerate() {
        describe_when_active(&router, row.case, &table_name(index)).await;
    }
    for (index, row) in ROWS.iter().enumerate() {
        if let Some(target) = row.updated {
            update(&router, &table_name(index), target).await;
        }
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let table = table_name(index);

        // WHAT the table's own series carry: the figures it has been capped at, and no other.
        for (metric, values) in [(MAX_READ, row.read_values), (MAX_WRITE, row.write_values)] {
            let carried = carried_values(&router, metric, &table, None).await;
            assert_carries(case, metric, &table, &carried, values);
        }

        // An index's ceiling is the index's own and no part of its table's, which the figures
        // above already pin: a table capped at nothing publishes nothing even though its index
        // is capped.
        if let Some((read, write)) = row.index {
            for (metric, units) in [(MAX_READ, read), (MAX_WRITE, write)] {
                let carried = carried_values(&router, metric, &table, Some(INDEX)).await;
                let expected: Vec<i64> = units.into_iter().collect();
                assert_carries(
                    case,
                    metric,
                    &format!("{table}/{INDEX}"),
                    &carried,
                    &expected,
                );
            }
        }
    }
}

/// The issue's own shape, end to end: the maximum a create configured, read back through the
/// series the metric is published under, and the figure the table itself reports for it.
#[tokio::test]
async fn the_latest_maximum_is_the_one_the_table_reports() {
    let router = emulator_with_cloudwatch();
    let case = "an on-demand table with a configured maximum";
    let table = "odm-reported";
    create(
        &router,
        &Row {
            case,
            on_demand: true,
            created: (Some(100), Some(100)),
            index: None,
            updated: None,
            read_values: &[],
            write_values: &[],
        },
        table,
    )
    .await;
    let described = describe_when_active(&router, case, table).await;
    for (metric, member) in [
        (MAX_READ, "MaxReadRequestUnits"),
        (MAX_WRITE, "MaxWriteRequestUnits"),
    ] {
        let reported = described["OnDemandThroughput"][member]
            .as_f64()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the table reported no {member} in {described}")
            });
        let carried = carried_values(&router, metric, table, None).await;
        let latest = carried
            .last()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the {metric} series to carry a datapoint, got none")
            })
            .1;
        assert!(
            (latest - reported).abs() < TOLERANCE,
            "case {case:?}: expected the latest {metric} Maximum to be the {reported} units the \
             table reports, got {latest} over {carried:?}"
        );
    }
}

/// The table name of the row at `index`.
fn table_name(index: usize) -> String {
    format!("odm-{index:02}")
}

/// Hold one series to the figures it must carry: every datapoint carries one of them, the
/// lowest and highest are the lowest and highest of them, and none is the value that REMOVES a
/// maximum. An empty expectation is a series that must not exist at all.
fn assert_carries(
    case: &str,
    metric: &str,
    described: &str,
    carried: &[(f64, f64)],
    values: &[i64],
) {
    if values.is_empty() {
        assert!(
            carried.is_empty(),
            "case {case:?}: expected {metric} of {described:?} to report no datapoint, got \
             {carried:?}"
        );
        return;
    }
    assert!(
        !carried.is_empty(),
        "case {case:?}: expected {metric} of {described:?} to carry {values:?}, got no datapoint"
    );
    let admissible: Vec<f64> = values.iter().map(|units| *units as f64).collect();
    for (minimum, maximum) in carried {
        for (statistic, figure) in [("Minimum", minimum), ("Maximum", maximum)] {
            assert!(
                admissible
                    .iter()
                    .any(|value| (value - figure).abs() < TOLERANCE),
                "case {case:?}: expected every {statistic} of {metric} of {described:?} to be \
                 one of the {values:?} units it was capped at, got {figure}"
            );
        }
    }
    let lowest = carried
        .iter()
        .map(|(minimum, _)| *minimum)
        .fold(f64::MAX, f64::min);
    let highest = carried
        .iter()
        .map(|(_, maximum)| *maximum)
        .fold(f64::MIN, f64::max);
    let expected_lowest = admissible.iter().copied().fold(f64::MAX, f64::min);
    let expected_highest = admissible.iter().copied().fold(f64::MIN, f64::max);
    assert!(
        (lowest - expected_lowest).abs() < TOLERANCE,
        "case {case:?}: expected the lowest {metric} figure of {described:?} to be \
         {expected_lowest}, got {lowest} over {carried:?}"
    );
    assert!(
        (highest - expected_highest).abs() < TOLERANCE,
        "case {case:?}: expected the highest {metric} figure of {described:?} to be \
         {expected_highest}, got {highest} over {carried:?}"
    );
}

/// Create the table one row describes, in the capacity mode and at the ceilings it names.
async fn create(router: &MultiServiceRouter, row: &Row, name: &str) {
    let mut body = json!({
        "TableName": name,
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
    });
    if row.on_demand {
        body["BillingMode"] = json!("PAY_PER_REQUEST");
        if let Some(throughput) = on_demand_throughput(row.created) {
            body["OnDemandThroughput"] = throughput;
        }
    } else {
        body["BillingMode"] = json!("PROVISIONED");
        body["ProvisionedThroughput"] =
            json!({"ReadCapacityUnits": 5, "WriteCapacityUnits": 5});
    }
    if let Some(maximums) = row.index {
        body["AttributeDefinitions"] = json!([
            {"AttributeName": "pk", "AttributeType": "S"},
            {"AttributeName": "gk", "AttributeType": "S"},
        ]);
        let mut index = json!({
            "IndexName": INDEX,
            "KeySchema": [{"AttributeName": "gk", "KeyType": "HASH"}],
            "Projection": {"ProjectionType": "ALL"},
        });
        if let Some(throughput) = on_demand_throughput(maximums) {
            index["OnDemandThroughput"] = throughput;
        }
        body["GlobalSecondaryIndexes"] = json!([index]);
    }
    ok(router, "CreateTable", body).await;
}

/// Move one table's maximums to `target`.
async fn update(router: &MultiServiceRouter, name: &str, target: Maximums) -> Value {
    let body = json!({
        "TableName": name,
        "OnDemandThroughput": on_demand_throughput(target)
            .expect("a row that updates names at least one half"),
    });
    ok(router, "UpdateTable", body).await
}

/// The `OnDemandThroughput` member naming the halves a row states, or `None` for a row that
/// names neither — a table nobody caps carries no such member at all.
fn on_demand_throughput((read, write): Maximums) -> Option<Value> {
    (read.is_some() || write.is_some()).then(|| {
        let mut throughput = json!({});
        if let Some(read) = read {
            throughput["MaxReadRequestUnits"] = json!(read);
        }
        if let Some(write) = write {
            throughput["MaxWriteRequestUnits"] = json!(write);
        }
        throughput
    })
}

/// The `(Minimum, Maximum)` of every datapoint one series holds, oldest first, over a window
/// wide enough for everything this suite published.
async fn carried_values(
    router: &MultiServiceRouter,
    metric: &str,
    table: &str,
    index: Option<&str>,
) -> Vec<(f64, f64)> {
    /// How far either side of now the window reaches: generous, so nothing a suite published
    /// falls outside it whatever the host's clock was doing.
    const WINDOW_SECS: f64 = 3600.0;

    let mut dimensions = vec![json!({"Name": TABLE_NAME, "Value": table})];
    if let Some(index) = index {
        dimensions.push(json!({"Name": GLOBAL_SECONDARY_INDEX_NAME, "Value": index}));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64();
    let answered = ok_cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": now - WINDOW_SECS,
            "EndTime": now + WINDOW_SECS,
            "Period": 60,
            "Statistics": ["Minimum", "Maximum"],
        }),
    )
    .await;
    let mut points: Vec<(f64, f64, f64)> = answered["Datapoints"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|point| {
            (
                point["Timestamp"].as_f64().unwrap_or_default(),
                point["Minimum"].as_f64().unwrap_or_default(),
                point["Maximum"].as_f64().unwrap_or_default(),
            )
        })
        .collect();
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    points
        .into_iter()
        .map(|(_, minimum, maximum)| (minimum, maximum))
        .collect()
}

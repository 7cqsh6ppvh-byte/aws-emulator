// SPDX-License-Identifier: CC0-1.0

//! The Performance Insights SOURCE DB INSTANCE converges to its terminal status through
//! WHATEVER reporting call the client polls with, and the whole Performance Insights surface
//! that is scoped by a `DbiResourceId` answers for it once it has.
//!
//! RULE: the status transitions this service owes are materialised by the CLOCK and written
//! by any reporting call of the service, so an accepted `CreateDBInstance` — answered in the
//! transient `creating` status — converges to `available` within a client-sized wait whatever
//! report the client reads it through, and nothing but reports is needed to get there. Which
//! report is immaterial: a describe addressed to the instance by identifier, one scoped by
//! the `db-instance-id` or `dbi-resource-id` filter, and the region-wide report all settle
//! the same owed transition and answer the same status. Once settled, the status stays put
//! (a report moves nothing that was not already due), the instance keeps every value its
//! create decided — its minted `DbiResourceId` above all — and the three Performance
//! Insights reads a client scopes by that id (`GetResourceMetrics`,
//! `ListAvailableResourceMetrics`, `ListAvailableResourceDimensions`) are served for it.
//!
//! This suite lives beside the router because the flow spans three services: Amazon EC2 owns
//! the VPC, the subnets and the security group the instance is placed in, Amazon RDS mints
//! the instance and its resource id, and Performance Insights answers for that id. The
//! placement and the Performance Insights call are the sibling suite's
//! ([`crate::pi_source_db_instance_reaches_available`], which spans the CREATE SHAPES the
//! same rule holds over) rather than a second copy of them; what this suite varies is the
//! REPORT the wait is performed through.
//!
//! The span a provisioning instance is owed is deliberately NON-ZERO — a caller reading
//! straight after the create still observes `creating` — so what is pinned here is
//! CONVERGENCE in bounded time, never an instant answer: every wait is a poll loop over a
//! reporting call under a generous deadline, and nothing asserts on how long the host took.
//!
//! Sources: `smithy_query(query="doc", shape="DBInstance", member="DBInstanceStatus")` on the
//! rds model ("Specifies the current state of this database"),
//! `smithy_query(query="doc", shape="DescribeDBInstancesMessage", member="Filters")` for the
//! filter names a describe may be scoped by, and
//! `smithy_query(query="operation", operation="GetResourceMetrics,ListAvailableResourceMetrics,ListAvailableResourceDimensions")`
//! on the pi model for the members each read requires.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::pi_source_db_instance_reaches_available::{allocate_placement, pi, Placement, CREATING};
use crate::query_wire::{blocks_of, element, opt_element};
use crate::rds_cluster_lifecycle_calls::{build_router, served, DEADLINE, LOOK, STATUS_AVAILABLE};

/// The shape the recorded Performance Insights client provisions its source instance with:
/// the class, the allocation, the storage type and the retention period.
const CLASS: &str = "db.t3.medium";
const STORAGE_GIB: &str = "20";
const STORAGE_TYPE: &str = "gp2";
const RETENTION: &str = "7";

/// The master user every instance below is created with, and its password: test credentials,
/// and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-42";

/// The reporting call a client polls the provisioning instance through.
#[derive(Debug, Clone, Copy)]
enum PollBy {
    /// `DescribeDBInstances(DBInstanceIdentifier=…)` — the recorded flow.
    Identifier,
    /// `DescribeDBInstances` scoped by the `db-instance-id` filter.
    InstanceIdFilter,
    /// `DescribeDBInstances` scoped by the `dbi-resource-id` filter, i.e. by the very handle
    /// Performance Insights addresses the data source by.
    ResourceIdFilter,
    /// The region-wide `DescribeDBInstances`, which names no instance at all.
    RegionReport,
}

/// One row: the reporting call the wait is performed through, and the instance it waits on.
struct ReportCase {
    case: &'static str,
    identifier: &'static str,
    /// The engine the instance runs — varied across the rows because the rule is about the
    /// clock and the report, not about what the instance runs.
    engine: &'static str,
    poll_by: PollBy,
}

/// The rows span what the rule generalises over: the REPORT the client polls with. Every row
/// creates the recorded source shape (Performance Insights on, `gp2` storage, a retention
/// period of 7, placed in a caller-created DB subnet group with a VPC security group), so the
/// only thing that differs is which reporting call materialises the owed transition.
const REPORT_CASES: &[ReportCase] = &[
    ReportCase {
        case: "polled by DBInstanceIdentifier, the recorded flow",
        identifier: "emu-pi-report-identifier",
        engine: "mysql",
        poll_by: PollBy::Identifier,
    },
    ReportCase {
        case: "polled through the db-instance-id filter",
        identifier: "emu-pi-report-instance-filter",
        engine: "mysql",
        poll_by: PollBy::InstanceIdFilter,
    },
    ReportCase {
        case: "polled through the dbi-resource-id filter",
        identifier: "emu-pi-report-resource-filter",
        engine: "postgres",
        poll_by: PollBy::ResourceIdFilter,
    },
    ReportCase {
        case: "polled through the region-wide report",
        identifier: "emu-pi-report-region",
        engine: "mariadb",
        poll_by: PollBy::RegionReport,
    },
];

/// `CreateDBInstance` for one row, answered with its XML body.
async fn create_source_instance(
    router: &MultiServiceRouter,
    row: &ReportCase,
    placement: &Placement,
) -> String {
    served(
        router,
        row.case,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", row.identifier),
            ("Engine", row.engine),
            ("DBInstanceClass", CLASS),
            ("AllocatedStorage", STORAGE_GIB),
            ("StorageType", STORAGE_TYPE),
            ("MasterUsername", MASTER_USER),
            ("MasterUserPassword", MASTER_PASSWORD),
            ("BackupRetentionPeriod", "0"),
            ("MultiAZ", "false"),
            ("PubliclyAccessible", "false"),
            ("EnablePerformanceInsights", "true"),
            ("PerformanceInsightsRetentionPeriod", RETENTION),
            ("DBSubnetGroupName", placement.subnet_group.as_str()),
            (
                "VpcSecurityGroupIds.VpcSecurityGroupId.1",
                placement.security_group.as_str(),
            ),
        ],
    )
    .await
}

/// Read the instance through the row's reporting call, answered with the whole XML body.
async fn report(
    router: &MultiServiceRouter,
    case: &str,
    poll_by: PollBy,
    identifier: &str,
    resource_id: &str,
) -> String {
    match poll_by {
        PollBy::Identifier => {
            served(
                router,
                case,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", identifier)],
            )
            .await
        }
        PollBy::InstanceIdFilter => {
            served(
                router,
                case,
                "DescribeDBInstances",
                &[
                    ("Filters.Filter.1.Name", "db-instance-id"),
                    ("Filters.Filter.1.Values.Value.1", identifier),
                ],
            )
            .await
        }
        PollBy::ResourceIdFilter => {
            served(
                router,
                case,
                "DescribeDBInstances",
                &[
                    ("Filters.Filter.1.Name", "dbi-resource-id"),
                    ("Filters.Filter.1.Values.Value.1", resource_id),
                ],
            )
            .await
        }
        PollBy::RegionReport => served(router, case, "DescribeDBInstances", &[]).await,
    }
}

/// The `DBInstance` block of a report that names `identifier`, or `None` when the report
/// carries no such instance.
pub(crate) fn instance_block(body: &str, identifier: &str) -> Option<String> {
    blocks_of(body, "DBInstance")
        .into_iter()
        .find(|block| opt_element(block, "DBInstanceIdentifier").as_deref() == Some(identifier))
        .map(str::to_string)
}

/// Poll the row's reporting call until the instance it reports is `available`, answering the
/// `DBInstance` block it then carries.
///
/// A poll loop on a REPORTING call under a generous deadline: what ends the wait is the
/// CONDITION, never a fixed sleep, and the elapsed time is asserted on nowhere.
async fn await_available_through(
    router: &MultiServiceRouter,
    row: &ReportCase,
    resource_id: &str,
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = report(router, row.case, row.poll_by, row.identifier, resource_id).await;
        let block = instance_block(&body, row.identifier);
        let reported = block
            .as_deref()
            .and_then(|block| opt_element(block, "DBInstanceStatus"))
            .unwrap_or_default();
        if reported == STATUS_AVAILABLE {
            return block.expect("the block the settled status was read from");
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the instance {:?} must reach {STATUS_AVAILABLE:?} through {:?}, last \
             reported {reported:?} in {body}",
            row.case,
            row.identifier,
            row.poll_by,
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Seconds since the Unix epoch, for the Performance Insights time window below.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs()
}

/// The three Performance Insights reads a client scopes by a settled instance's
/// `DbiResourceId`: each must be served for it, and each must answer about the resource the
/// request named.
async fn pi_reads_the_settled_source(router: &MultiServiceRouter, case: &str, resource_id: &str) {
    let now = unix_now();
    let (status, metrics) = pi(
        router,
        "GetResourceMetrics",
        json!({
            "ServiceType": "RDS",
            "Identifier": resource_id,
            "MetricQueries": [{"Metric": "db.load.avg"}],
            "StartTime": now - 300,
            "EndTime": now,
            "PeriodInSeconds": 60,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetResourceMetrics must be served for the settled source, got {status} \
         with {metrics}"
    );
    assert_eq!(
        metrics.get("Identifier").and_then(Value::as_str),
        Some(resource_id),
        "case {case:?}: expected GetResourceMetrics to answer about {resource_id:?}, got {metrics}"
    );
    let series: Vec<&str> = metrics
        .get("MetricList")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("Key")
                        .and_then(|key| key.get("Metric"))
                        .and_then(Value::as_str)
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        series,
        vec!["db.load.avg"],
        "case {case:?}: expected one series for the queried metric, got {metrics}"
    );

    let (status, published) = pi(
        router,
        "ListAvailableResourceMetrics",
        json!({
            "ServiceType": "RDS",
            "Identifier": resource_id,
            "MetricTypes": ["db"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListAvailableResourceMetrics must be served for the settled source, got \
         {status} with {published}"
    );
    // The `db` metric type is "DB load metrics": the engine's own counters, each named
    // `db.<category>.<variable>` and described with its unit. The Active Session History load
    // series (`db.load`, `db.sampledload`) is the DIMENSIONAL metric, which
    // `ListAvailableResourceDimensions` enumerates, so it is in no counter catalog — a decision,
    // not mere presence, and the same one whatever engine the settled source runs.
    let published_metrics: Vec<Value> = published
        .get("Metrics")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        !published_metrics.is_empty(),
        "case {case:?}: expected the published db metrics of the settled source, got {published}"
    );
    for entry in &published_metrics {
        let metric = entry.get("Metric").and_then(Value::as_str).unwrap_or_default();
        assert!(
            metric.starts_with("db.")
                && metric != "db.load"
                && metric != "db.sampledload"
                && entry.get("Description").and_then(Value::as_str).is_some()
                && entry.get("Unit").and_then(Value::as_str).is_some(),
            "case {case:?}: expected a described db counter with a unit, and not the dimensional \
             load series, got {entry}"
        );
    }

    let (status, dimensions) = pi(
        router,
        "ListAvailableResourceDimensions",
        json!({
            "ServiceType": "RDS",
            "Identifier": resource_id,
            "Metrics": ["db.load"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListAvailableResourceDimensions must be served for the settled source, \
         got {status} with {dimensions}"
    );
    let groups: Vec<String> = dimensions
        .get("MetricDimensions")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("Groups").and_then(Value::as_array))
                .flatten()
                .filter_map(|group| group.get("Group").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert!(
        groups.contains(&"db.sql".to_string()),
        "case {case:?}: expected the dimension groups of the settled source, got {groups:?}"
    );
}

#[tokio::test]
async fn a_source_instance_settles_through_whatever_report_a_client_polls_with() {
    let router = build_router();

    for (index, row) in REPORT_CASES.iter().enumerate() {
        let placement = allocate_placement(&router, row.case, index).await;
        let created = create_source_instance(&router, row, &placement).await;
        let answered = element(&created, "DBInstanceStatus");
        assert_eq!(
            answered, CREATING,
            "case {:?}: expected the create to be answered in {CREATING:?} — the span a \
             provisioning instance is owed is not zero — got {answered:?} in {created}",
            row.case
        );
        // The handle Performance Insights addresses the data source by, minted by the create.
        let minted_resource_id = element(&created, "DbiResourceId");

        // The wait a client performs before it uses the instance, through THIS row's report.
        let settled = await_available_through(&router, row, &minted_resource_id).await;

        // What the settled instance reports: the id it was minted with and every monitoring
        // setting its create decided — the promotion changed none of them.
        assert_eq!(
            element(&settled, "DbiResourceId"),
            minted_resource_id,
            "case {:?}: expected the settled instance to keep its minted DbiResourceId \
             {minted_resource_id:?}, got {settled}",
            row.case
        );
        for (member, expected) in [
            ("PerformanceInsightsEnabled", "true"),
            ("PerformanceInsightsRetentionPeriod", RETENTION),
            ("StorageType", STORAGE_TYPE),
            ("AllocatedStorage", STORAGE_GIB),
            ("Engine", row.engine),
        ] {
            let reported = element(&settled, member);
            assert_eq!(
                reported, expected,
                "case {:?}: expected {member} {expected:?} on the settled instance, got \
                 {reported:?} in {settled}",
                row.case
            );
        }

        // A report moves nothing that was not already due: the next read — through the one
        // report every row shares — answers the same settled status.
        let again = served(
            &router,
            row.case,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", row.identifier)],
        )
        .await;
        let reported = element(&again, "DBInstanceStatus");
        assert_eq!(
            reported, STATUS_AVAILABLE,
            "case {:?}: an available instance must stay available, got {reported:?} in {again}",
            row.case
        );

        // And the Performance Insights surface scoped by that id answers for it.
        pi_reads_the_settled_source(&router, row.case, &minted_resource_id).await;
    }
}

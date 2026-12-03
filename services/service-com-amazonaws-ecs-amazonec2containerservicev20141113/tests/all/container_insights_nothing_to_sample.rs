// SPDX-License-Identifier: CC0-1.0

//! WHAT a Container Insights collection publishes for a cluster that holds little or nothing,
//! read back the way a client discovers a namespace: through CloudWatch's own `ListMetrics`.
//!
//! The rule under test:
//!
//! > A Container Insights datapoint is a READING of something: a cluster's counts are read off
//! > the records it holds, and the utilization, traffic and storage figures beside them are
//! > aggregates over the RUNNING TASKS of that cluster, service or task definition family. So a
//! > collection publishes a figure only where it had something to sample for it — an aggregate
//! > over tasks exists only while at least one task is running, and a cluster holding no task,
//! > no service and no registered container instance publishes no datapoint and no performance
//! > log document at all. `ListMetrics` "list[s] the specified metrics", i.e. the metric
//! > identities something has actually published, so for such a cluster it answers an empty
//! > list however long a client watches, and the cluster's series opens with the first thing
//! > there is to report on.
//!
//! The rows span what the rule generalises over: WHAT the cluster holds when the collection
//! reads it — nothing at all, a registered container instance but no task, and a task that is
//! running — which is exactly what decides whether a figure has a sample.
//!
//! Each row runs on its own emulator, so nothing another row created can be what a row reads.
//! Nothing here reaches into a state struct: the cluster, the capacity, the revision and the
//! service are created through Amazon ECS's own API, the series are read back through
//! CloudWatch's OWN `ListMetrics` and the performance log group through CloudWatch Logs' OWN
//! `DescribeLogGroups`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cloudwatch, emulator_with_cloudwatch_and_logs, logs, ok, register_capacity};

/// The namespace Amazon ECS publishes Container Insights metrics in and the dimension every
/// cluster-level metric of it carries — spelled out here rather than imported, so a wrong
/// constant in the implementation cannot make a test pass.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";

/// The setting that turns Container Insights on, by the name the model gives it
/// (`ClusterSettingName`), and the value the rows write.
const CONTAINER_INSIGHTS: &str = "containerInsights";
const ENABLED: &str = "enabled";

/// The CLUSTER-level metrics read off the RECORDS a cluster holds: the three counts
/// `DescribeClusters` reports, which exist as soon as there is a record to count.
///
/// SOURCE: the CloudWatch User Guide's "Amazon ECS Container Insights metrics" table, the rows
/// whose dimension set is `ClusterName` and whose quantity is a count.
const RECORD_COUNTS: [&str; 3] = ["ContainerInstanceCount", "ServiceCount", "TaskCount"];

/// And the cluster-level metrics that are AGGREGATES over the cluster's running tasks: the
/// figures a collection has nothing to sample for while no task of the cluster is running.
///
/// SOURCE: the same table, the rows whose dimension set is `ClusterName` and whose quantity is
/// measured off the tasks' containers. The `EphemeralStorage` pair of that table is not among
/// them: it exists only for tasks whose placement gave them ephemeral storage, which an EC2
/// placement — the one every row of this suite makes — does not.
const TASK_AGGREGATES: [&str; 8] = [
    "CpuReserved",
    "CpuUtilized",
    "MemoryReserved",
    "MemoryUtilized",
    "NetworkRxBytes",
    "NetworkTxBytes",
    "StorageReadBytes",
    "StorageWriteBytes",
];

/// The image the running row's container names, and a program that stays up, so the task that
/// is running is running while the series are read.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";
const STAYS_UP: &str = "while true; do sleep 1; done";

/// How often a poll re-reads, and how long one keeps trying before it gives up. Generous: a
/// collection is owed on the clock, this suite runs beside every other test of the workspace,
/// and every poll stops the instant its own condition holds.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(180);

/// How many further looks a row takes at a namespace it expects to stay as it is. Together
/// with [`POLL_INTERVAL`] a window far longer than the spacing between two collections, so an
/// absence a row asserts is one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 40;

/// What one row's cluster HOLDS when the collection reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// No task, no service, no registered container instance.
    Nothing,
    /// One registered container instance, and no task.
    Capacity,
    /// One registered container instance and a service keeping one task running on it.
    ARunningTask,
}

/// One row: the cluster it creates, what that cluster holds, and what the namespace must report
/// for it — the counts read off its records, and the aggregates over its running tasks.
struct Row {
    case: &'static str,
    cluster: &'static str,
    holds: Holds,
    /// Whether the three counts of [`RECORD_COUNTS`] are published for the cluster.
    counts: bool,
    /// Whether the aggregates of [`TASK_AGGREGATES`] are.
    aggregates: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a brand-new cluster that holds nothing",
        cluster: "insights-sample-empty",
        holds: Holds::Nothing,
        counts: false,
        aggregates: false,
    },
    Row {
        case: "a cluster holding capacity but running no task",
        cluster: "insights-sample-capacity",
        holds: Holds::Capacity,
        counts: true,
        aggregates: false,
    },
    Row {
        case: "a cluster running one task",
        cluster: "insights-sample-running",
        holds: Holds::ARunningTask,
        counts: true,
        aggregates: true,
    },
];

/// RULE: a figure is published only where the collection had something to sample for it.
#[tokio::test]
async fn a_collection_publishes_only_what_it_has_something_to_sample_for() {
    for row in ROWS {
        let case = row.case;
        // Each row's own emulator: nothing another row's cluster holds can be what this row
        // reads.
        let router = emulator_with_cloudwatch_and_logs();
        set_up(&router, row).await;

        // What the row expects to be listed for the cluster's own dimension, in name order.
        let mut expected: Vec<String> = Vec::new();
        if row.counts {
            expected.extend(RECORD_COUNTS.iter().map(|metric| (*metric).to_string()));
        }
        if row.aggregates {
            expected.extend(TASK_AGGREGATES.iter().map(|metric| (*metric).to_string()));
        }
        expected.sort();

        // The series the row expects have to APPEAR, because a collection is owed on the clock
        // rather than taken by this read; the ones it does not expect have to stay away, which
        // only repeated looks can show.
        let deadline = Instant::now() + POLL_BUDGET;
        while !expected.is_empty() {
            let listed = cluster_metrics(&router, row.cluster).await;
            if expected.iter().all(|metric| listed.contains(metric)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {expected:?} among the metrics listed for the \
                 cluster's own dimension, got {listed:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        for _ in 0..QUIET_LOOKS {
            tokio::time::sleep(POLL_INTERVAL).await;
            let listed = cluster_metrics(&router, row.cluster).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: expected exactly {expected:?} listed for the cluster's own \
                 dimension and nothing a collection had no sample for, got {listed:?}"
            );
            // And nothing at all of the namespace carries the cluster, under any dimension
            // set, while there is nothing to sample for it — which is what a client
            // discovering the cluster's series reads.
            if expected.is_empty() {
                let any = listed_metrics(&router, row.cluster).await;
                assert!(
                    any.is_empty(),
                    "case {case:?}: expected no metric of the namespace for a cluster nothing \
                     has published for, got {any:?}"
                );
            }
        }

        // The other half of what a collection produces follows the same rule: the performance
        // log group of a cluster nothing was collected for does not exist either.
        let group = performance_group(row.cluster);
        let held = insights_log_groups(&router).await.contains(&group);
        match expected.is_empty() {
            true => assert!(
                !held,
                "case {case:?}: expected no performance log group {group} for a cluster \
                 nothing was collected for"
            ),
            false => {
                let deadline = Instant::now() + POLL_BUDGET;
                loop {
                    let groups = insights_log_groups(&router).await;
                    if groups.contains(&group) {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "case {case:?}: expected the performance log group {group}, got \
                         {groups:?}"
                    );
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            }
        }
    }
}

/// Create the cluster one row asks for, with Container Insights on, and put into it exactly
/// what the row says it holds.
async fn set_up(router: &MultiServiceRouter, row: &Row) {
    ok(
        router,
        "CreateCluster",
        json!({
            "clusterName": row.cluster,
            "settings": [{ "name": CONTAINER_INSIGHTS, "value": ENABLED }],
        }),
        row.case,
    )
    .await;
    if row.holds == Holds::Nothing {
        return;
    }
    register_capacity(router, row.cluster, row.case).await;
    if row.holds == Holds::Capacity {
        return;
    }
    // A service rather than a standalone task: "the service scheduler ... replaces tasks that
    // fail or stop" (`CreateService`), so the task it places keeps running for as long as the
    // row reads.
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.cluster,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                // A container that reserves CPU and memory, so the cluster has quantities of
                // each to report its task's usage against
                // (`ContainerDefinition$cpu`/`$memory`).
                "cpu": 128,
                "memory": 128,
                "essential": true,
                "command": ["sh", "-c", STAYS_UP],
            }],
        }),
        row.case,
    )
    .await;
    ok(
        router,
        "CreateService",
        json!({
            "cluster": row.cluster,
            "serviceName": row.cluster,
            "taskDefinition": row.cluster,
            "desiredCount": 1,
            "launchType": "EC2",
        }),
        row.case,
    )
    .await;
}

/// The metric names CloudWatch lists for one cluster's dimension of the namespace, in name
/// order — every metric that carries the dimension, whatever else it carries beside it
/// ("[i]f you specify one dimension name and a metric has that dimension and also other
/// dimensions, it will be returned", `ListMetricsInput$Dimensions`).
async fn listed_metrics(router: &MultiServiceRouter, cluster: &str) -> Vec<String> {
    named_metrics(router, cluster, |_| true).await
}

/// The same, cut to the metrics whose dimension set is the cluster's dimension ALONE — the
/// cluster-level series, as against the per-service and per-family ones a running task also
/// feeds.
async fn cluster_metrics(router: &MultiServiceRouter, cluster: &str) -> Vec<String> {
    named_metrics(router, cluster, |dimensions| dimensions.len() == 1).await
}

/// The ONE listing both of the readers above take: the namespace's metrics carrying the
/// cluster's dimension, kept where `of_dimensions` holds of the dimension set each carries,
/// named in name order.
async fn named_metrics(
    router: &MultiServiceRouter,
    cluster: &str,
    of_dimensions: impl Fn(&[Value]) -> bool,
) -> Vec<String> {
    let listed = cloudwatch(
        router,
        "ListMetrics",
        json!({
            "Namespace": NAMESPACE,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": cluster }],
        }),
    )
    .await;
    let mut names: Vec<String> = metrics(&listed)
        .iter()
        .filter(|metric| {
            metric["Dimensions"]
                .as_array()
                .is_some_and(|set| of_dimensions(set))
        })
        .filter_map(|metric| metric["MetricName"].as_str().map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The `Metrics` one `ListMetrics` answer carries.
fn metrics(listed: &Value) -> Vec<Value> {
    listed["Metrics"].as_array().cloned().unwrap_or_default()
}

/// The performance log group Container Insights keeps for one cluster, by the naming it keeps
/// them under — spelled out here rather than imported.
fn performance_group(cluster: &str) -> String {
    format!("/aws/ecs/containerinsights/{cluster}/performance")
}

/// The names of the log groups CloudWatch Logs holds under the Container Insights prefix.
async fn insights_log_groups(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = logs(
        router,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": "/aws/ecs/containerinsights/" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DescribeLogGroups to answer 200, got {status} with {body}"
    );
    body["logGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["logGroupName"].as_str().map(str::to_string))
        .collect()
}

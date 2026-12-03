// SPDX-License-Identifier: CC0-1.0

//! The FIRST Container Insights collection a write of a cluster's settings owes, and who owes
//! it.
//!
//! The rule under test:
//!
//! > A write of `Cluster$settings` that turns Container Insights ON for a cluster
//! > (`UpdateClusterSettings`, "Modifies the settings to use for a cluster";
//! > `UpdateCluster$settings`, "The cluster settings for your cluster") opens the series Amazon
//! > ECS publishes for that cluster, and the collection interval makes the first collection due
//! > whether or not anybody calls Amazon ECS again — so the `ECS/ContainerInsights` datapoints
//! > of the cluster's own dimension and the performance log group kept for it appear to a client
//! > that, having made the write, watches CloudWatch and CloudWatch Logs rather than Amazon ECS.
//!
//! That is the half a client actually exercises: the write and then a dashboard. A collection
//! that waits for the next Amazon ECS call is a series that never opens for such a client,
//! however correct the value the cluster carries.
//!
//! The rows span what the rule generalises over: WHICH operation writes the settings — both of
//! the two that write `Cluster$settings` — and WHICH of the values that turn the setting on it
//! writes (`enabled` and `enhanced`, the two the setting's own documentation names for using
//! Container Insights).
//!
//! Each row runs on its own emulator, so no Amazon ECS call another row makes can be what woke
//! the clock. Nothing here reaches into a state struct: the cluster is created and written
//! through this service's own API, and every datapoint and log group is read back through
//! CloudWatch's OWN `GetMetricStatistics`/`ListMetrics` and CloudWatch Logs' OWN
//! `DescribeLogGroups` — the same stores a client's `PutMetricData` and `CreateLogGroup` write
//! into.
//!
//! Each row's cluster holds ONE registered container instance before the write, because a
//! collection publishes only what it has something to sample for: what this suite is about is
//! WHO owes the first collection, not what an empty cluster reports (which is the subject of
//! `container_insights_nothing_to_sample`).

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cloudwatch, emulator_with_cloudwatch_and_logs, logs, ok, register_capacity};

/// The namespace Amazon ECS publishes Container Insights metrics in, the dimension every
/// cluster-level metric of it carries, the metric this suite reads and the unit a count is
/// published in — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make a test pass.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";
const TASK_COUNT: &str = "TaskCount";
const COUNT_UNIT: &str = "Count";

/// The setting the rows write, by the name the model gives it (`ClusterSettingName`).
const CONTAINER_INSIGHTS: &str = "containerInsights";

/// How often a poll re-reads, and how long one keeps trying before it gives up. Generous: the
/// first collection is owed a spacing after the write, this suite runs beside every other test
/// of the workspace, and every poll stops the instant its own condition holds.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// How many further looks the row takes at the namespace BEFORE the write. Together with
/// [`POLL_INTERVAL`] a window far longer than the spacing a published series takes, so the
/// emptiness asserted there is one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 40;

/// One row: the operation that writes the cluster's settings, the request it builds for the
/// cluster it writes, and the value it writes.
struct Row {
    case: &'static str,
    cluster: &'static str,
    operation: &'static str,
    value: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "UpdateClusterSettings writes enabled",
        cluster: "insights-settings-enabled",
        operation: "UpdateClusterSettings",
        value: "enabled",
    },
    Row {
        case: "UpdateClusterSettings writes enhanced",
        cluster: "insights-settings-enhanced",
        operation: "UpdateClusterSettings",
        value: "enhanced",
    },
    Row {
        case: "UpdateCluster writes enabled",
        cluster: "insights-cluster-enabled",
        operation: "UpdateCluster",
        value: "enabled",
    },
    Row {
        case: "UpdateCluster writes enhanced",
        cluster: "insights-cluster-enhanced",
        operation: "UpdateCluster",
        value: "enhanced",
    },
];

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The datapoints CloudWatch holds for one cluster's `TaskCount`, read the way the Container
/// Insights consumer of a cluster reads it: the cluster dimension alone, at the one-minute
/// period.
async fn task_count(router: &MultiServiceRouter, cluster: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let answered = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": TASK_COUNT,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": cluster }],
            "StartTime": now - 1_200.0,
            "EndTime": now + 1_200.0,
            "Period": 60,
            "Statistics": ["Maximum", "SampleCount"],
        }),
    )
    .await;
    answered["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The metric names CloudWatch lists for one cluster's dimension of the namespace.
async fn listed_metrics(router: &MultiServiceRouter, cluster: &str) -> Vec<String> {
    let listed = cloudwatch(
        router,
        "ListMetrics",
        json!({
            "Namespace": NAMESPACE,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": cluster }],
        }),
    )
    .await;
    listed["Metrics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|metric| metric["MetricName"].as_str().map(str::to_string))
        .collect()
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

/// RULE: the write that turns the setting on is what owes the first collection, so the series
/// and the performance log group appear with NO further Amazon ECS call.
#[tokio::test]
async fn a_settings_write_that_turns_the_setting_on_owes_the_first_collection() {
    for row in ROWS {
        let case = row.case;
        // Each row's own emulator: nothing another row calls can be what woke this clock.
        let router = emulator_with_cloudwatch_and_logs();
        // A cluster the setting is explicitly OFF for, so the write below is the only thing
        // that can open its series.
        ok(
            &router,
            "CreateCluster",
            json!({
                "clusterName": row.cluster,
                "settings": [{ "name": CONTAINER_INSIGHTS, "value": "disabled" }],
            }),
            case,
        )
        .await;
        // Something for the collection to sample: a cluster holding no task, no service and no
        // registered container instance has nothing to report on, so one registration is what
        // makes the series this row watches for a series there is to publish.
        register_capacity(&router, row.cluster, case).await;
        for _ in 0..QUIET_LOOKS {
            tokio::time::sleep(POLL_INTERVAL).await;
            let listed = listed_metrics(&router, row.cluster).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected no series before the write, got {listed:?}"
            );
            let groups = insights_log_groups(&router).await;
            assert!(
                groups.is_empty(),
                "case {case:?}: expected no performance log group before the write, got \
                 {groups:?}"
            );
        }

        // The write — and the LAST Amazon ECS call this row makes.
        let written = ok(
            &router,
            row.operation,
            json!({
                "cluster": row.cluster,
                "settings": [{ "name": CONTAINER_INSIGHTS, "value": row.value }],
            }),
            case,
        )
        .await;
        assert_eq!(
            written["cluster"]["settings"],
            json!([{ "name": CONTAINER_INSIGHTS, "value": row.value }]),
            "case {case:?}: expected the write to report the value it wrote, got {written}"
        );

        // From here on the client watches CloudWatch and CloudWatch Logs only: the collection
        // that fills them is one the clock owes, not one the next Amazon ECS call takes.
        let deadline = Instant::now() + POLL_BUDGET;
        let points = loop {
            let points = task_count(&router, row.cluster).await;
            if !points.is_empty() {
                break points;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected a {TASK_COUNT} datapoint with no further Amazon ECS \
                 call, got {points:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        // What the collection reports is the count the cluster holds — no task of its own —
        // in the unit a count of resources is published in.
        for point in &points {
            assert_eq!(
                point["Maximum"].as_f64(),
                Some(0.0),
                "case {case:?}: expected the count of the cluster's own running tasks, got \
                 {point}"
            );
            assert_eq!(
                point["Unit"], json!(COUNT_UNIT),
                "case {case:?}: expected {TASK_COUNT} in {COUNT_UNIT}, got {point}"
            );
        }
        let listed = listed_metrics(&router, row.cluster).await;
        assert!(
            listed.iter().any(|metric| metric == TASK_COUNT),
            "case {case:?}: expected {TASK_COUNT} among the cluster's listed metrics, got \
             {listed:?}"
        );
        // And the other half of what a collection produces: the log group a consumer of the
        // cluster's performance log subscribes to.
        let group = performance_group(row.cluster);
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let groups = insights_log_groups(&router).await;
            if groups.contains(&group) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the performance log group {group} with no further \
                 Amazon ECS call, got {groups:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

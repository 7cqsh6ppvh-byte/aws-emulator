// SPDX-License-Identifier: CC0-1.0

//! The enabled-versus-disabled CONTRAST of a cluster's Container Insights telemetry, driven by
//! the tasks a SERVICE maintains rather than by a standalone launch.
//!
//! The rule under test:
//!
//! > A cluster whose `containerInsights` setting turns Container Insights ON publishes
//! > cluster-level detailed metrics into the `ECS/ContainerInsights` namespace for its own
//! > `ClusterName` dimension — `TaskCount` among them, in the `Count` unit — measured from the
//! > tasks the cluster actually holds, whoever placed them: a service "runs and maintains your
//! > desired number of tasks from a specified task definition" (`CreateService`), so the tasks
//! > its scheduler holds are counted exactly as a standalone launch's are. A sibling cluster
//! > whose setting turns Container Insights OFF, running the same revision under the same kind
//! > of service for the same period, publishes no such series at all — so the two are
//! > DISTINGUISHABLE, which is the whole point of the setting.
//!
//! The rows span what the rule generalises over: WHICH value the cluster's setting carries
//! (`enabled`, `enhanced`, `disabled`) and therefore whether it collects — the published values
//! of `ClusterSettingName`'s `containerInsights`
//! (`smithy_query(query="doc",shape="ClusterSetting",member="value")`).
//!
//! What is this suite's own: the count is driven by a Fargate SERVICE of `desiredCount` 1 on
//! each cluster, and the enabled and the disabled cluster are read in the SAME run, so the
//! contrast is read rather than inferred from two runs. The emptiness of the silent cluster is
//! gated on the publishing cluster's own series having been collected AGAIN since — a condition,
//! not a span — so a window in which nothing was published cannot pass for one in which nothing
//! was owed.
//!
//! Nothing here reaches into a state struct: the clusters, the revision and the services are
//! created through Amazon ECS's own API, the counts are read back through `DescribeServices`,
//! and every datapoint through CloudWatch's own `GetMetricStatistics`/`ListMetrics`.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloudwatch, count, emulator_with_cloudwatch_and_logs, list, ok,
    poll_until,
};

/// The namespace Amazon ECS publishes Container Insights metrics in, the dimension every
/// cluster-level metric of it carries, the metric this suite reads and the unit a count is
/// published in — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make a test pass.
///
/// SOURCE: the CloudWatch User Guide's "Amazon ECS Container Insights metrics" table, the rows
/// whose dimension set is `ClusterName`.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";
const TASK_COUNT: &str = "TaskCount";
const COUNT_UNIT: &str = "Count";

/// The setting whose value the rows span, by the name the model gives it
/// (`ClusterSettingName`).
const CONTAINER_INSIGHTS: &str = "containerInsights";

/// The image every container below names, and the program it runs: a wait with nothing else to
/// do, which is how a container of a maintained service stays up.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const STAYS_UP: [&str; 3] = ["sh", "-c", "sleep 1800"];

/// The count every row's service wants, and the count its cluster's series therefore reports.
const DESIRED: i64 = 1;

/// One row: a cluster of its own, the `containerInsights` value its create names, and whether
/// that value makes it publish.
struct Row {
    case: &'static str,
    cluster: &'static str,
    family: &'static str,
    setting: &'static str,
    publishes: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a cluster created with containerInsights enabled",
        cluster: "insights-differential-enabled",
        family: "insightsdiffenabled",
        setting: "enabled",
        publishes: true,
    },
    Row {
        case: "a cluster created with containerInsights enhanced",
        cluster: "insights-differential-enhanced",
        family: "insightsdiffenhanced",
        setting: "enhanced",
        publishes: true,
    },
    Row {
        case: "the sibling cluster created with containerInsights disabled",
        cluster: "insights-differential-disabled",
        family: "insightsdiffdisabled",
        setting: "disabled",
        publishes: false,
    },
];

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Every `TaskCount` datapoint CloudWatch holds for one cluster, read the way a client reads
/// it: the cluster dimension alone, at the one-minute period those series are published at.
async fn task_count_datapoints(router: &MultiServiceRouter, cluster: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let stats = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": TASK_COUNT,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": cluster }],
            "StartTime": now - 600.0,
            "EndTime": now + 600.0,
            "Period": 60,
            "Statistics": ["Maximum", "SampleCount"],
        }),
    )
    .await;
    stats["Datapoints"].as_array().cloned().unwrap_or_default()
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

/// How many OBSERVATIONS one cluster's `TaskCount` series holds in the window read: one per
/// collection taken, which is what grows while the collection goes on.
async fn observations(router: &MultiServiceRouter, cluster: &str) -> f64 {
    task_count_datapoints(router, cluster)
        .await
        .iter()
        .filter_map(|point| point["SampleCount"].as_f64())
        .sum()
}

/// Create one row's cluster, register the Fargate revision it runs and create the service that
/// maintains one task of it.
async fn set_up(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    ok(
        router,
        "CreateCluster",
        json!({
            "clusterName": row.cluster,
            "settings": [{ "name": CONTAINER_INSIGHTS, "value": row.setting }],
        }),
        case,
    )
    .await;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "command": STAYS_UP,
            }],
        }),
        case,
    )
    .await;
    let mut network = awsvpc_network_configuration();
    network["awsvpcConfiguration"]["assignPublicIp"] = json!("ENABLED");
    ok(
        router,
        "CreateService",
        json!({
            "cluster": row.cluster,
            "serviceName": row.family,
            "taskDefinition": row.family,
            "desiredCount": DESIRED,
            "launchType": "FARGATE",
            "networkConfiguration": network,
        }),
        case,
    )
    .await;
}

/// The `containerInsights` value `DescribeClusters` reports for one row's cluster.
async fn reported_setting(router: &MultiServiceRouter, row: &Row) -> Option<String> {
    let body = ok(
        router,
        "DescribeClusters",
        json!({ "clusters": [row.cluster], "include": ["SETTINGS"] }),
        row.case,
    )
    .await;
    let cluster = list(&body, "clusters", row.case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {:?}: expected the cluster back, got {body}", row.case));
    cluster["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|setting| setting["name"] == json!(CONTAINER_INSIGHTS))
        .and_then(|setting| setting["value"].as_str().map(str::to_string))
}

/// Wait until one row's service holds the task it wants, so the count the series carries has
/// something to count on EVERY cluster — the publishing ones and the silent one alike.
async fn await_converged(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let settled = poll_until(
        case,
        "the service to hold the task it wants",
        || {
            ok(
                router,
                "DescribeServices",
                json!({ "cluster": row.cluster, "services": [row.family] }),
                case,
            )
        },
        |body| {
            body["services"][0]["runningCount"] == json!(DESIRED)
                && body["services"][0]["pendingCount"] == json!(0)
        },
    )
    .await;
    let service = list(&settled, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {settled}"));
    assert_eq!(
        count(&service, "desiredCount", case),
        DESIRED,
        "case {case:?}: the converged service still wants the count it was asked for, got \
         {service}"
    );
}

/// Assert one cluster publishes NOTHING of the namespace.
async fn assert_silent(router: &MultiServiceRouter, row: &Row, when: &str) {
    let case = row.case;
    let points = task_count_datapoints(router, row.cluster).await;
    assert!(
        points.is_empty(),
        "case {case:?}: expected no {TASK_COUNT} datapoint for {} {when}, got {points:?}",
        row.cluster
    );
    let listed = listed_metrics(router, row.cluster).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: expected no series at all for {} {when}, got {listed:?}",
        row.cluster
    );
}

/// RULE: the `containerInsights` value a cluster carries decides whether the tasks its SERVICE
/// maintains are published as cluster-level detailed metrics — and a sibling cluster the
/// setting is off for publishes none of them.
#[tokio::test]
async fn only_the_insights_enabled_cluster_publishes_the_task_count_of_its_service() {
    let router = emulator_with_cloudwatch_and_logs();

    // Every row is set up up front, so the clock-owed work of all of them falls due together
    // rather than one row's budget after another's.
    for row in ROWS {
        set_up(&router, row).await;
    }
    for row in ROWS {
        await_converged(&router, row).await;
        let reported = reported_setting(&router, row).await;
        assert_eq!(
            reported.as_deref(),
            Some(row.setting),
            "case {:?}: expected the cluster to report {CONTAINER_INSIGHTS} {:?}, got {reported:?}",
            row.case,
            row.setting
        );
    }

    // The publishing clusters report the count of the task their service holds.
    for row in ROWS.iter().filter(|row| row.publishes) {
        let case = row.case;
        let answered = poll_until(
            case,
            &format!("a {TASK_COUNT} datapoint of the one task the service holds"),
            || async { json!(task_count_datapoints(&router, row.cluster).await) },
            |points| {
                points
                    .as_array()
                    .is_some_and(|points| {
                        points
                            .iter()
                            .any(|point| point["Maximum"].as_f64() == Some(DESIRED as f64))
                    })
            },
        )
        .await;
        let points = answered.as_array().cloned().unwrap_or_default();
        for point in &points {
            assert_eq!(
                point["Unit"],
                json!(COUNT_UNIT),
                "case {case:?}: expected {TASK_COUNT} in {COUNT_UNIT}, got {point}"
            );
            // The cluster holds the one task its service wants, so no observation of it may
            // read higher.
            let maximum = point["Maximum"].as_f64().unwrap_or(f64::INFINITY);
            assert!(
                maximum <= DESIRED as f64,
                "case {case:?}: a {TASK_COUNT} datapoint of {} must not exceed the {DESIRED} \
                 task(s) its service holds, got {point}",
                row.cluster
            );
        }
        let listed = listed_metrics(&router, row.cluster).await;
        assert!(
            listed.iter().any(|metric| metric == TASK_COUNT),
            "case {case:?}: expected {TASK_COUNT} among the series listed for {}, got {listed:?}",
            row.cluster
        );
    }

    // And the silent clusters publish nothing — read once now, and again once a publishing
    // cluster's own series has been collected AGAIN since, which is what makes the second read a
    // window the publisher was running through rather than one it had not reached yet.
    for row in ROWS.iter().filter(|row| !row.publishes) {
        assert_silent(&router, row, "while its sibling collects").await;
    }
    let collecting = ROWS
        .iter()
        .find(|row| row.publishes)
        .expect("the table holds a publishing cluster");
    let before = observations(&router, collecting.cluster).await;
    poll_until(
        collecting.case,
        "the collecting cluster's series to be collected again",
        || async { json!(observations(&router, collecting.cluster).await) },
        |held| held.as_f64().is_some_and(|held| held > before),
    )
    .await;
    for row in ROWS.iter().filter(|row| !row.publishes) {
        assert_silent(&router, row, "after a further collection of its sibling").await;
    }
}

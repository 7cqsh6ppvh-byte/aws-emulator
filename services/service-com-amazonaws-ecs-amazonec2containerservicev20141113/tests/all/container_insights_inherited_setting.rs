// SPDX-License-Identifier: CC0-1.0

//! The Container Insights telemetry of a cluster whose `containerInsights` value it never
//! named itself.
//!
//! The rule under test:
//!
//! > What decides whether a cluster publishes Container Insights telemetry — the
//! > `ECS/ContainerInsights` series for its own dimension and the Container Insights
//! > performance log group kept for it — is the `containerInsights` value the CLUSTER carries,
//! > whatever put it there: the value its create named, the account setting its create
//! > captured when it named none (`ClusterSetting$value`: "If a cluster value is specified, it
//! > will override the `containerInsights` value set with PutAccountSetting or
//! > PutAccountSettingDefault"), or the value a later `UpdateClusterSettings` wrote
//! > ("Modifies the settings to use for a cluster"). A cluster carrying a value that turns
//! > Container Insights on publishes, and one carrying a value that turns it off publishes
//! > nothing at all.
//!
//! The rows span what the rule generalises over: WHERE the effective value comes from (the
//! create request, the account default captured at create time, a later update) and WHICH of
//! the setting's values it is (`enabled`, `enhanced`, `disabled`).
//!
//! Nothing here reaches into a state struct: the account default is written through this
//! service's own `PutAccountSettingDefault`, the clusters and their tasks are created through
//! its own API, and every datapoint and log group is read back through CloudWatch's OWN
//! `GetMetricStatistics`/`ListMetrics` and CloudWatch Logs' OWN `DescribeLogGroups` — the same
//! stores a client's `PutMetricData` and `CreateLogGroup` write into.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloudwatch, emulator_with_cloudwatch_and_logs, list, logs, ok,
    poll_until, string, ACCOUNT,
};

/// The namespace Amazon ECS publishes Container Insights metrics in, the dimension every
/// cluster-level metric of it carries, the metric this suite reads and the unit a count is
/// published in — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make a test pass.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";
const TASK_COUNT: &str = "TaskCount";
const COUNT_UNIT: &str = "Count";

/// The setting whose value the rows span, by the name the model gives it
/// (`ClusterSettingName`).
const CONTAINER_INSIGHTS: &str = "containerInsights";

/// The image every container below names, and a program that stays up, so a task that is
/// running is running while the series is read.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const STAYS_UP: &str = "while true; do sleep 1; done";

/// How often a quiet window re-reads, and how many further looks a row that expects NO
/// telemetry takes. Together a window far longer than the spacing a published series takes, so
/// an emptiness a row asserts is one that HELD rather than one read too early.
const QUIET_INTERVAL: Duration = Duration::from_millis(50);
const QUIET_LOOKS: usize = 40;

/// One row: the cluster, the account default in force when it is created, the setting its
/// create names, the value a later update writes, and whether it publishes in the end.
struct Row {
    case: &'static str,
    cluster: &'static str,
    family: &'static str,
    /// The `containerInsights` account default put before the cluster is created.
    account_default: &'static str,
    /// The setting the create names, and `None` for a create that names none — which is the
    /// create that captures the account default.
    setting: Option<&'static str>,
    /// What `UpdateClusterSettings` writes afterwards, and `None` for a cluster nothing
    /// updates.
    updated_to: Option<&'static str>,
    /// The value the cluster carries once it is set up, which `DescribeClusters` reports.
    effective: &'static str,
    /// Whether that value turns Container Insights ON for it.
    publishes: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a cluster that names nothing while the account default is enabled",
        cluster: "insights-inherit-enabled",
        family: "insightsinheritenabled",
        account_default: "enabled",
        setting: None,
        updated_to: None,
        effective: "enabled",
        publishes: true,
    },
    Row {
        case: "a cluster that names nothing while the account default is enhanced",
        cluster: "insights-inherit-enhanced",
        family: "insightsinheritenhanced",
        account_default: "enhanced",
        setting: None,
        updated_to: None,
        effective: "enhanced",
        publishes: true,
    },
    Row {
        case: "a cluster that names nothing while the account default is disabled",
        cluster: "insights-inherit-disabled",
        family: "insightsinheritdisabled",
        account_default: "disabled",
        setting: None,
        updated_to: None,
        effective: "disabled",
        publishes: false,
    },
    Row {
        case: "a cluster that names disabled while the account default is enabled",
        cluster: "insights-override-off",
        family: "insightsoverrideoff",
        account_default: "enabled",
        setting: Some("disabled"),
        updated_to: None,
        effective: "disabled",
        publishes: false,
    },
    Row {
        case: "a cluster that named disabled and is then updated to enabled",
        cluster: "insights-updated-on",
        family: "insightsupdatedon",
        account_default: "enabled",
        setting: Some("disabled"),
        updated_to: Some("enabled"),
        effective: "enabled",
        publishes: true,
    },
];

/// The emulator these rows drive: Amazon ECS, CloudWatch — which owns the metric store the
/// series are published into — and CloudWatch Logs — which owns the log group the performance
/// log events are written to — on ONE shared engine, holding the Amazon VPC subnet an `awsvpc`
/// placement of this suite names ([`emulator_with_cloudwatch_and_logs`], the one such harness
/// of these suites).
fn emulator() -> MultiServiceRouter {
    emulator_with_cloudwatch_and_logs()
}

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// What `GetMetricStatistics` answers for one cluster's `TaskCount`, read the way the
/// Container Insights consumer of a cluster reads it: the cluster dimension alone, at the
/// one-minute period.
async fn task_count(router: &MultiServiceRouter, cluster: &str) -> Value {
    let now = epoch_seconds();
    cloudwatch(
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
    .await
}

/// The datapoints one such answer carries.
fn points(answered: &Value) -> Vec<Value> {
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

/// The `containerInsights` value `DescribeClusters` reports for one cluster.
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

/// Put the account default one row asks for, create its cluster, register the Fargate revision
/// it runs and place ONE standalone task of it, answering that task's ARN.
async fn set_up(router: &MultiServiceRouter, row: &Row) -> String {
    // The account default in force at the instant the cluster is created, which is the value a
    // create that names none captures.
    ok(
        router,
        "PutAccountSettingDefault",
        json!({ "name": CONTAINER_INSIGHTS, "value": row.account_default }),
        row.case,
    )
    .await;
    let mut request = json!({ "clusterName": row.cluster });
    if let Some(value) = row.setting {
        request["settings"] = json!([{ "name": CONTAINER_INSIGHTS, "value": value }]);
    }
    ok(router, "CreateCluster", request, row.case).await;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/insights"),
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "command": ["sh", "-c", STAYS_UP],
            }],
        }),
        row.case,
    )
    .await;
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": row.cluster,
            "taskDefinition": row.family,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        row.case,
    )
    .await;
    string(&placed["tasks"][0], "taskArn", row.case)
}

/// Wait for the row's task to be RUNNING, which is the state the count the series carries
/// counts.
async fn await_running(router: &MultiServiceRouter, row: &Row) {
    poll_until(
        row.case,
        "the cluster to hold a running task",
        || {
            ok(
                router,
                "DescribeClusters",
                json!({ "clusters": [row.cluster] }),
                row.case,
            )
        },
        |described| described["clusters"][0]["runningTasksCount"] == json!(1),
    )
    .await;
}

/// RULE: the `containerInsights` value a cluster CARRIES — named, inherited at creation or
/// written by a later update — is what decides whether it publishes Container Insights
/// telemetry.
#[tokio::test]
async fn container_insights_follows_the_value_the_cluster_carries() {
    let router = emulator();
    // Every row is set up first, so the clock-owed placements of all of them fall due together
    // rather than one row's wait after another's.
    for row in ROWS {
        let _ = set_up(&router, row).await;
    }
    for row in ROWS {
        await_running(&router, row).await;
    }

    // The rows nothing updates are graded first, so the quiet window a silent row asserts is a
    // window in which the publisher was running for the rows that DO publish.
    for row in ROWS {
        let case = row.case;
        if row.updated_to.is_some() {
            continue;
        }
        if row.publishes {
            assert_published(&router, row).await;
        } else {
            assert_silent(&router, row).await;
        }
        let reported = reported_setting(&router, row).await;
        assert_eq!(
            reported.as_deref(),
            Some(row.effective),
            "case {case:?}: expected the cluster to report {CONTAINER_INSIGHTS} \
             {:?}, got {reported:?}",
            row.effective
        );
    }

    // A cluster the setting was OFF for is silent while it is off, and starts publishing once
    // an update turns it on — the same rule read through the operation that writes the value.
    for row in ROWS {
        let Some(value) = row.updated_to else {
            continue;
        };
        let case = row.case;
        assert_silent(&router, row).await;
        ok(
            &router,
            "UpdateClusterSettings",
            json!({
                "cluster": row.cluster,
                "settings": [{ "name": CONTAINER_INSIGHTS, "value": value }],
            }),
            case,
        )
        .await;
        let reported = reported_setting(&router, row).await;
        assert_eq!(
            reported.as_deref(),
            Some(row.effective),
            "case {case:?}: expected the update to write {CONTAINER_INSIGHTS} {:?}, \
             got {reported:?}",
            row.effective
        );
        assert_published(&router, row).await;
    }
}

/// The telemetry a publishing cluster owes: a `TaskCount` datapoint reporting its one running
/// task in the unit a count is published in, that metric among the ones listed for its
/// dimension, and the performance log group kept for it.
async fn assert_published(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let answered = poll_until(
        case,
        &format!("a {TASK_COUNT} datapoint of the one running task"),
        || task_count(router, row.cluster),
        |answered| {
            points(answered)
                .iter()
                .any(|point| point["Maximum"].as_f64() == Some(1.0))
        },
    )
    .await;
    let units: Vec<String> = points(&answered)
        .iter()
        .filter_map(|point| point["Unit"].as_str().map(str::to_string))
        .collect();
    assert!(
        units.iter().all(|unit| unit == COUNT_UNIT) && !units.is_empty(),
        "case {case:?}: expected every {TASK_COUNT} datapoint in {COUNT_UNIT}, got {units:?}"
    );
    let listed = listed_metrics(router, row.cluster).await;
    assert!(
        listed.iter().any(|metric| metric == TASK_COUNT),
        "case {case:?}: expected {TASK_COUNT} among the cluster's listed metrics, got {listed:?}"
    );
    let group = performance_group(row.cluster);
    poll_until(
        case,
        &format!("the performance log group {group}"),
        || async { json!(insights_log_groups(router).await) },
        |groups| {
            groups
                .as_array()
                .is_some_and(|groups| groups.iter().any(|held| held == &json!(group)))
        },
    )
    .await;
}

/// The telemetry a cluster the setting is OFF for owes: none at all, asserted over a window,
/// because a datapoint the clock owes would arrive a moment later.
async fn assert_silent(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let group = performance_group(row.cluster);
    for _ in 0..QUIET_LOOKS {
        tokio::time::sleep(QUIET_INTERVAL).await;
        let listed = listed_metrics(router, row.cluster).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no series for the cluster, got {listed:?}"
        );
        let answered = task_count(router, row.cluster).await;
        let datapoints = points(&answered);
        assert!(
            datapoints.is_empty(),
            "case {case:?}: expected no {TASK_COUNT} datapoint, got {datapoints:?}"
        );
        let groups = insights_log_groups(router).await;
        assert!(
            !groups.contains(&group),
            "case {case:?}: expected no performance log group {group}, got {groups:?}"
        );
    }
}

/// The two clusters of the end-of-life test: the one whose delete tombstones it, and a
/// SURVIVING one the setting is on for too — so the publisher is demonstrably still
/// collecting while the deleted one's telemetry is asserted to have stopped.
const DELETED: Row = Row {
    case: "a cluster deleted while Container Insights was on for it",
    cluster: "insights-deleted",
    family: "insightsdeleted",
    account_default: "enabled",
    setting: None,
    updated_to: None,
    effective: "enabled",
    publishes: true,
};

const SURVIVOR: Row = Row {
    case: "the cluster that outlives the deleted one",
    cluster: "insights-survivor",
    family: "insightssurvivor",
    account_default: "enabled",
    setting: Some("enabled"),
    updated_to: None,
    effective: "enabled",
    publishes: true,
};

/// RULE (the same one at the end of a cluster's life): the `containerInsights` value a
/// TOMBSTONE carries decides nothing, because a deleted cluster is no longer a cluster
/// anything collects for — `Cluster$status`: "The cluster has been deleted" — so a
/// performance log group deleted after the cluster is not created again, while a cluster
/// still running keeps publishing.
#[tokio::test]
async fn a_deleted_cluster_collects_nothing_further() {
    let router = emulator();
    let case = DELETED.case;
    let task = set_up(&router, &DELETED).await;
    let _ = set_up(&router, &SURVIVOR).await;
    for row in [&DELETED, &SURVIVOR] {
        await_running(&router, row).await;
        assert_published(&router, row).await;
    }

    // The cluster is released — "You can't delete a cluster that has active tasks" — and then
    // deleted, which leaves the tombstone every reader still sees.
    ok(
        &router,
        "StopTask",
        json!({ "cluster": DELETED.cluster, "task": task }),
        case,
    )
    .await;
    ok(
        &router,
        "DeleteCluster",
        json!({ "cluster": DELETED.cluster }),
        case,
    )
    .await;
    let described = ok(
        &router,
        "DescribeClusters",
        json!({ "clusters": [DELETED.cluster] }),
        case,
    )
    .await;
    assert_eq!(
        described["clusters"][0]["status"],
        json!("INACTIVE"),
        "case {case:?}: expected the delete to leave a tombstone, got {described}"
    );

    // A consumer that has read the deleted cluster's performance log group out drops it, and
    // nothing brings it back.
    let group = performance_group(DELETED.cluster);
    let (status, body) = logs(
        &router,
        "DeleteLogGroup",
        json!({ "logGroupName": group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the log group to be deletable, got {status} with {body}"
    );
    for _ in 0..QUIET_LOOKS {
        tokio::time::sleep(QUIET_INTERVAL).await;
        let groups = insights_log_groups(&router).await;
        assert!(
            !groups.contains(&group),
            "case {case:?}: expected the deleted cluster's performance log group to stay \
             gone, got {groups:?}"
        );
        // ...and the collection is still running all the while, for the cluster that is.
        assert!(
            groups.contains(&performance_group(SURVIVOR.cluster)),
            "case {:?}: expected the surviving cluster to keep its performance log group, \
             got {groups:?}",
            SURVIVOR.case
        );
    }
}

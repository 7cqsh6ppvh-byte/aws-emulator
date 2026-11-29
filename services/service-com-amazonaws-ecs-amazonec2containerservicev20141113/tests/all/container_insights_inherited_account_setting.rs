// SPDX-License-Identifier: CC0-1.0

//! Where a cluster's `containerInsights` value COMES FROM, and that the emission follows it
//! whatever its origin.
//!
//! The rule under test:
//!
//! > `ClusterSetting$value`: "If a cluster value is specified, it will override the
//! > `containerInsights` value set with PutAccountSetting or PutAccountSettingDefault" — so a
//! > create that names no value for the setting captures the account setting in force for the
//! > caller at that instant (the principal's own, else the account-wide default), and that
//! > captured value is the cluster's from then on, whatever later account writes say. Container
//! > Insights publishes for a cluster exactly when the value the cluster CARRIES — the one
//! > `Cluster$settings` reports, whether the create named it, the create inherited it, or a
//! > later `UpdateClusterSettings` wrote it — is one that turns the setting on, so an inherited
//! > `enabled` drives the series and the performance log group exactly as an explicit one does.
//!
//! The rows span what the rule generalises over: where the value comes from (the account-wide
//! default, the caller's own principal setting, the create's own `settings` list, an account
//! that never wrote the setting at all), and which of the values the setting takes it is
//! (`enabled`, `enhanced`, `disabled`).
//!
//! Nothing here reaches into a state struct: the settings are written through
//! `PutAccountSettingDefault`/`PutAccountSetting`, read back through `DescribeClusters`, and
//! the telemetry is read through CloudWatch's OWN `GetMetricStatistics`/`ListMetrics` and
//! CloudWatch Logs' OWN `DescribeLogGroups` — the same stores a client's `PutMetricData` and
//! `PutLogEvents` write into.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, caller_principal, cloudwatch, emulator_with_cloudwatch_and_logs,
    list, logs, ok, register_capacity, string, ACCOUNT,
};

/// The namespace Amazon ECS publishes Container Insights metrics in, the metric this suite
/// reads and the unit a count is published in — spelled out here rather than imported, so a
/// wrong constant in the implementation cannot make a test pass.
const NAMESPACE: &str = "ECS/ContainerInsights";
const TASK_COUNT: &str = "TaskCount";
const COUNT_UNIT: &str = "Count";

/// The dimension every Container Insights metric of a cluster carries.
const CLUSTER_DIMENSION: &str = "ClusterName";

/// The account setting, and the cluster setting, named `containerInsights`
/// (`smithy_query(query="shape", shape="ClusterSettingName")` — the single value that enum
/// holds).
const SETTING: &str = "containerInsights";

/// The image every container below names, and the program it runs: one that stays up, so a
/// task that is running is running while the series is read.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];

/// How often a poll re-reads.
const POLL_INTERVAL: Duration = Duration::from_millis(60);

/// How long a poll keeps trying before it gives up. Generous: the series is published as the
/// clock moves the task it counts, this suite runs beside every other test of the workspace,
/// and every poll stops the instant its own condition holds.
const POLL_BUDGET: Duration = Duration::from_secs(240);

/// How many further looks a row that expects NO series takes. Together with [`POLL_INTERVAL`]
/// a window far longer than the spacing a published series takes, so an emptiness a row
/// asserts is one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 20;

/// How many consecutive looks a group that must stay DELETED is looked for in vain before the
/// rule is satisfied. Longer than [`QUIET_LOOKS`] on purpose: with [`POLL_INTERVAL`] it spans
/// several collections, so a group that is being recreated collection after collection cannot
/// read as absent for the whole window.
const QUIET_LOOKS_AFTER_DELETE: usize = 60;

/// One row: the account state in force when the cluster is created, what the create itself
/// names, and the value the cluster is therefore expected to carry.
struct Row {
    case: &'static str,
    cluster: &'static str,
    /// The account-wide default in force at the create (`PutAccountSettingDefault`), and
    /// `None` for an account that has never written one.
    account_default: Option<&'static str>,
    /// The caller's OWN account setting at the create (`PutAccountSetting`), which overrides
    /// the default for that principal, and `None` when the caller has none.
    principal_setting: Option<&'static str>,
    /// The value the create's own `settings` list names, and `None` for a create that names
    /// nothing — the inheritance this suite is about.
    requested: Option<&'static str>,
    /// The value the cluster is expected to carry afterwards, which `Cluster$settings`
    /// reports.
    effective: &'static str,
    /// Whether Container Insights is therefore ON for it.
    publishes: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the account default is enabled and the create names nothing",
        cluster: "inherits-enabled",
        account_default: Some("enabled"),
        principal_setting: None,
        requested: None,
        effective: "enabled",
        publishes: true,
    },
    Row {
        case: "the account default is enhanced and the create names nothing",
        cluster: "inherits-enhanced",
        account_default: Some("enhanced"),
        principal_setting: None,
        requested: None,
        effective: "enhanced",
        publishes: true,
    },
    Row {
        case: "the account default is enabled and the create names disabled",
        cluster: "overrides-with-disabled",
        account_default: Some("enabled"),
        principal_setting: None,
        requested: Some("disabled"),
        effective: "disabled",
        publishes: false,
    },
    Row {
        case: "the account default is disabled and the create names enabled",
        cluster: "overrides-with-enabled",
        account_default: Some("disabled"),
        principal_setting: None,
        requested: Some("enabled"),
        effective: "enabled",
        publishes: true,
    },
    Row {
        case: "the caller's own setting is enabled over a disabled default",
        cluster: "inherits-principal-enabled",
        account_default: Some("disabled"),
        principal_setting: Some("enabled"),
        requested: None,
        effective: "enabled",
        publishes: true,
    },
    Row {
        case: "the caller's own setting is disabled over an enabled default",
        cluster: "inherits-principal-disabled",
        account_default: Some("enabled"),
        principal_setting: Some("disabled"),
        requested: None,
        effective: "disabled",
        publishes: false,
    },
    Row {
        case: "the account never wrote the setting and the create names nothing",
        cluster: "inherits-documented-default",
        account_default: None,
        principal_setting: None,
        requested: None,
        // The value `ClusterSetting$value` documents for an account that wrote nothing.
        effective: "disabled",
        publishes: false,
    },
];

/// The emulator these rows are driven through: Amazon ECS, CloudWatch — which owns the metric
/// store the series are published into — and CloudWatch Logs — which owns the performance log
/// group — on ONE shared engine ([`crate::ecs_wire::emulator_with_cloudwatch_and_logs`]).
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

/// Every `TaskCount` datapoint CloudWatch holds for one cluster, read the way a client reads
/// it: `Period` 60 over the cluster dimension alone.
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
        "expected CloudWatch Logs DescribeLogGroups to answer 200, got {status} with {body}"
    );
    body["logGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["logGroupName"].as_str().map(str::to_string))
        .collect()
}

/// The performance log group of one cluster, by the naming Container Insights keeps it under
/// — spelled out here rather than imported.
fn performance_group(cluster: &str) -> String {
    format!("/aws/ecs/containerinsights/{cluster}/performance")
}

/// The `containerInsights` value `DescribeClusters` reports for one cluster
/// (`DescribeClusters$include`: the `SETTINGS` field).
async fn reported_setting(
    router: &MultiServiceRouter,
    cluster: &str,
    case: &str,
) -> Option<String> {
    let body = ok(
        router,
        "DescribeClusters",
        json!({ "clusters": [cluster], "include": ["SETTINGS"] }),
        case,
    )
    .await;
    let described = list(&body, "clusters", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the cluster back, got {body}"));
    list(&described, "settings", case)
        .into_iter()
        .find(|setting| setting["name"] == json!(SETTING))
        .map(|setting| string(&setting, "value", case))
}

/// Put the account state one row asks for in force, writing only what the row names: a row
/// that names no account default leaves the account one that never wrote the setting, which is
/// a different state from one written to the documented default.
async fn put_account_state(router: &MultiServiceRouter, row: &Row) {
    if let Some(value) = row.account_default {
        ok(
            router,
            "PutAccountSettingDefault",
            json!({ "name": SETTING, "value": value }),
            row.case,
        )
        .await;
    }
    if let Some(value) = row.principal_setting {
        // No `principalArn`: "You do not need to specify a principalArn value to change your
        // own account settings", which is the principal a create inherits from.
        ok(
            router,
            "PutAccountSetting",
            json!({ "name": SETTING, "value": value }),
            row.case,
        )
        .await;
    }
}

/// Rewrite the account state AFTER a row's cluster was created, to the value that would
/// reverse the row's outcome if anything still read the account settings for that cluster.
///
/// A cluster takes the account setting ONCE, at the create, so this must change nothing about
/// what the cluster carries or publishes.
async fn reverse_account_state(router: &MultiServiceRouter, row: &Row) {
    let reversed = match row.publishes {
        true => "disabled",
        false => "enabled",
    };
    ok(
        router,
        "PutAccountSettingDefault",
        json!({ "name": SETTING, "value": reversed }),
        row.case,
    )
    .await;
    if row.principal_setting.is_some() {
        // The caller holds one, so clearing it is the caller's own call: with it gone the
        // reversed default is what the account setting resolves to for this principal.
        ok(
            router,
            "DeleteAccountSetting",
            json!({ "name": SETTING, "principalArn": caller_principal() }),
            row.case,
        )
        .await;
    }
}

/// Create one row's cluster — naming the setting only where the row does — and give it a
/// service that keeps one task running in it.
///
/// A service rather than a standalone task: "the service scheduler ... replaces tasks that
/// fail or stop" (`CreateService`), so the task it places keeps running for as long as the row
/// reads, and the count the series carries holds still while it is read.
async fn set_up(router: &MultiServiceRouter, row: &Row, family: &str) {
    let mut request = json!({ "clusterName": row.cluster });
    if let Some(value) = row.requested {
        request["settings"] = json!([{ "name": SETTING, "value": value }]);
    }
    ok(router, "CreateCluster", request, row.case).await;
    register_capacity(router, row.cluster, row.case).await;
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "command": STAYS_UP,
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
            "serviceName": family,
            "taskDefinition": family,
            "desiredCount": 1,
            "launchType": "EC2",
        }),
        row.case,
    )
    .await;
}

/// Wait until one cluster's `TaskCount` series reports the one task it holds, and answer the
/// datapoint that reported it.
async fn await_task_count(router: &MultiServiceRouter, cluster: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let points = task_count_datapoints(router, cluster).await;
        if let Some(point) = points
            .iter()
            .find(|point| point["Maximum"].as_f64() == Some(1.0))
        {
            return point.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a {TASK_COUNT} datapoint of 1 for {cluster}, got {points:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// How many OBSERVATIONS the cluster's `TaskCount` series holds in the window read: one per
/// collection taken, which is what grows while the collection goes on.
async fn observations(router: &MultiServiceRouter, cluster: &str) -> f64 {
    task_count_datapoints(router, cluster)
        .await
        .iter()
        .filter_map(|point| point["SampleCount"].as_f64())
        .sum()
}

/// Everything a cluster the setting is ON for owes: the count of its running task, in the unit
/// a count is published in, listed in the namespace, and the performance log group beside it.
async fn assert_publishes(router: &MultiServiceRouter, cluster: &str, case: &str) {
    let point = await_task_count(router, cluster, case).await;
    assert_eq!(
        point["Unit"],
        json!(COUNT_UNIT),
        "case {case:?}: expected {TASK_COUNT} in {COUNT_UNIT} for {cluster}, got {point}"
    );
    let listed = listed_metrics(router, cluster).await;
    assert!(
        listed.iter().any(|metric| metric == TASK_COUNT),
        "case {case:?}: expected {TASK_COUNT} among the series listed for {cluster}, got \
         {listed:?}"
    );
    let wanted = performance_group(cluster);
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let groups = insights_log_groups(router).await;
        if groups.contains(&wanted) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the performance log group {wanted}, got {groups:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert that one cluster publishes NOTHING, over a window rather than at one instant: a
/// datapoint the clock owes would arrive a moment later.
async fn assert_quiet(router: &MultiServiceRouter, cluster: &str, case: &str) {
    for _ in 0..QUIET_LOOKS {
        tokio::time::sleep(POLL_INTERVAL).await;
        let points = task_count_datapoints(router, cluster).await;
        assert!(
            points.is_empty(),
            "case {case:?}: expected no {TASK_COUNT} datapoint for {cluster}, got {points:?}"
        );
        let listed = listed_metrics(router, cluster).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no series at all for {cluster}, got {listed:?}"
        );
        let groups = insights_log_groups(router).await;
        assert!(
            !groups.contains(&performance_group(cluster)),
            "case {case:?}: expected no performance log group for {cluster}, got {groups:?}"
        );
    }
}

/// RULE: a cluster carries the `containerInsights` value its create captured — the one the
/// request named, else the account setting in force for the caller — and it publishes exactly
/// when that value turns the setting on, whichever of the two it came from.
#[tokio::test]
async fn an_inherited_container_insights_value_drives_emission_like_an_explicit_one() {
    for row in ROWS {
        // A fresh engine per row, so one row's account writes cannot reach another's create —
        // and so the row that asks for an account which never wrote the setting gets one.
        let router = emulator();
        let case = row.case;
        put_account_state(&router, row).await;
        set_up(&router, row, "inherited").await;
        // The account state the create read is then rewritten the other way round: nothing
        // below may be answering out of the account settings, because a cluster takes them
        // once, at its create.
        reverse_account_state(&router, row).await;

        assert_eq!(
            reported_setting(&router, row.cluster, case).await.as_deref(),
            Some(row.effective),
            "case {case:?}: expected {SETTING} {:?} for {}",
            row.effective,
            row.cluster
        );
        match row.publishes {
            true => assert_publishes(&router, row.cluster, case).await,
            false => assert_quiet(&router, row.cluster, case).await,
        }
    }
}

/// The Fargate revision a standalone launch of this suite runs: a task size and the `awsvpc`
/// network mode, which a Fargate placement requires, and a program that stays up.
async fn register_fargate_definition(router: &MultiServiceRouter, family: &str, case: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/insights"),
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
}

/// Launch ONE standalone Fargate task of `family` in `cluster`, the way a client that is not
/// running a service launches one, and answer its ARN.
async fn run_fargate_task(
    router: &MultiServiceRouter,
    cluster: &str,
    family: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": family,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the launched task, got {body}"));
    string(task, "taskArn", case)
}

/// Wait until one task reports `RUNNING`, the status the series it is counted by is published
/// for.
async fn await_running(router: &MultiServiceRouter, cluster: &str, task: &str, case: &str) {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let body = ok(
            router,
            "DescribeTasks",
            json!({ "cluster": cluster, "tasks": [task] }),
            case,
        )
        .await;
        let described = list(&body, "tasks", case);
        let status = described
            .first()
            .map(|task| string(task, "lastStatus", case))
            .unwrap_or_default();
        if status == "RUNNING" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {task} to reach RUNNING, got {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE, end to end over the shape a client that turns Container Insights on account-wide
/// uses: two sibling clusters created under one enabled account default, one inheriting it and
/// one overriding it, each running a standalone Fargate task — the inheriting one publishes and
/// the overriding one is silent, and the silence ends only when its own settings are written.
#[tokio::test]
async fn an_account_default_is_inherited_by_a_cluster_and_overridden_by_its_sibling() {
    let router = emulator();
    let case = "an enabled account default with an explicitly disabled sibling";
    ok(
        &router,
        "PutAccountSettingDefault",
        json!({ "name": SETTING, "value": "enabled" }),
        case,
    )
    .await;
    // The create that names NOTHING inherits the default; the one that names `disabled`
    // overrides it ("If a cluster value is specified, it will override the containerInsights
    // value set with PutAccountSetting or PutAccountSettingDefault").
    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": "account-default-inherit" }),
        case,
    )
    .await;
    ok(
        &router,
        "CreateCluster",
        json!({
            "clusterName": "account-default-control",
            "settings": [{ "name": SETTING, "value": "disabled" }],
        }),
        case,
    )
    .await;
    assert_eq!(
        reported_setting(&router, "account-default-inherit", case)
            .await
            .as_deref(),
        Some("enabled"),
        "case {case:?}: expected the inheriting cluster to report the account default"
    );
    assert_eq!(
        reported_setting(&router, "account-default-control", case)
            .await
            .as_deref(),
        Some("disabled"),
        "case {case:?}: expected the sibling to report the value its create named"
    );

    register_fargate_definition(&router, "inheritfargate", case).await;
    for cluster in ["account-default-inherit", "account-default-control"] {
        let task = run_fargate_task(&router, cluster, "inheritfargate", case).await;
        await_running(&router, cluster, &task, case).await;
    }

    // The inheriting cluster's series and performance log group are there...
    assert_publishes(&router, "account-default-inherit", case).await;
    // ...and the sibling that overrode the default has neither, so a client can tell the two
    // settings apart.
    assert_quiet(&router, "account-default-control", case).await;

    // Restoring the account default changes NEITHER cluster: each took the setting once, at
    // its create.
    ok(
        &router,
        "PutAccountSettingDefault",
        json!({ "name": SETTING, "value": "disabled" }),
        case,
    )
    .await;
    assert_eq!(
        reported_setting(&router, "account-default-inherit", case)
            .await
            .as_deref(),
        Some("enabled"),
        "case {case:?}: expected the captured value to survive a later account write"
    );

    // And the repair leg: the sibling starts publishing once its OWN settings say so.
    let repaired = "after UpdateClusterSettings enables the sibling";
    ok(
        &router,
        "UpdateClusterSettings",
        json!({
            "cluster": "account-default-control",
            "settings": [{ "name": SETTING, "value": "enabled" }],
        }),
        repaired,
    )
    .await;
    assert_publishes(&router, "account-default-control", repaired).await;
}

/// RULE: Container Insights COLLECTS at a fixed interval for as long as the setting is on for
/// the cluster, so a cluster whose records have settled goes on publishing with no further call
/// from anybody — what a dashboard or an alarm over the namespace reads between one task
/// transition and the next.
#[tokio::test]
async fn a_collecting_clusters_series_goes_on_being_published_with_no_further_call() {
    let router = emulator();
    // The inheriting row: the value it collects under came from the account default, so this
    // asserts the clock-owed half of the rule for an INHERITED setting too.
    let row = &ROWS[0];
    let case = row.case;
    put_account_state(&router, row).await;
    set_up(&router, row, "inherited").await;
    await_task_count(&router, row.cluster, case).await;

    // What the series holds once, and then what it holds while NO further Amazon ECS call is
    // made: every read below goes to CloudWatch, so a count that grows was collected by the
    // clock rather than by a caller.
    let first = observations(&router, row.cluster).await;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let held = observations(&router, row.cluster).await;
        if held > first {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the collection of {} to go on with no further call, \
             still {held} observation(s) after {first}",
            row.cluster
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: the collection stops where the CLUSTER does — a cluster a delete left as a tombstone
/// has nothing left to measure, so nothing goes on publishing for it and the performance log
/// group a client deletes with it stays deleted.
#[tokio::test]
async fn a_deleted_clusters_collection_stops_and_its_performance_log_group_stays_deleted() {
    let router = emulator();
    let row = &ROWS[0];
    let case = row.case;
    put_account_state(&router, row).await;
    set_up(&router, row, "inherited").await;
    assert_publishes(&router, row.cluster, case).await;

    // Empty the cluster and delete it, the way a client tearing an estate down does: a
    // cluster that still holds an active service or a task wanted RUNNING refuses the delete,
    // so the delete is made again until it is served rather than after a span.
    ok(
        &router,
        "UpdateService",
        json!({ "cluster": row.cluster, "service": "inherited", "desiredCount": 0 }),
        case,
    )
    .await;
    ok(
        &router,
        "DeleteService",
        json!({ "cluster": row.cluster, "service": "inherited" }),
        case,
    )
    .await;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let (status, body) = crate::ecs_wire::answered(
            &router,
            "DeleteCluster",
            json!({ "cluster": row.cluster }),
        )
        .await;
        if status == 200 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the emptied cluster to be deleted, got {status} with \
             {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // The group is deleted inside the loop because a collection taken a moment before the
    // delete may still be landing; what the rule forbids is the group coming back FOREVER, so
    // the loop gives up only once it has been absent for the whole quiet window.
    let group = performance_group(row.cluster);
    let deadline = Instant::now() + POLL_BUDGET;
    let mut absent = 0usize;
    while absent < QUIET_LOOKS_AFTER_DELETE {
        if insights_log_groups(&router).await.contains(&group) {
            absent = 0;
            let (status, body) = logs(
                &router,
                "DeleteLogGroup",
                json!({ "logGroupName": group }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the performance log group to be deletable, got \
                 {status} with {body}"
            );
        } else {
            absent += 1;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the performance log group {group} to stay deleted once \
             the cluster was deleted"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE, the other half: the value a cluster carries is the only thing the emission follows,
/// so a cluster that captured a value the setting is OFF for starts publishing the moment
/// `UpdateClusterSettings` ("Modifies the settings to use for a cluster") writes one it is ON
/// for.
#[tokio::test]
async fn a_cluster_starts_publishing_when_its_own_settings_are_updated() {
    let router = emulator();
    // The account default is ON and the cluster overrides it with an explicit `disabled`: the
    // sibling of an inheriting cluster, and the one a repair has to reach.
    let row = Row {
        case: "an explicitly disabled cluster under an enabled account default",
        cluster: "repaired-cluster",
        account_default: Some("enabled"),
        principal_setting: None,
        requested: Some("disabled"),
        effective: "disabled",
        publishes: false,
    };
    put_account_state(&router, &row).await;
    set_up(&router, &row, "repaired").await;
    assert_quiet(&router, row.cluster, row.case).await;

    let case = "after UpdateClusterSettings turns the setting on";
    let updated = ok(
        &router,
        "UpdateClusterSettings",
        json!({
            "cluster": row.cluster,
            "settings": [{ "name": SETTING, "value": "enabled" }],
        }),
        case,
    )
    .await;
    assert_eq!(
        reported_setting(&router, row.cluster, case).await.as_deref(),
        Some("enabled"),
        "case {case:?}: expected the cluster to carry the written value, got {updated}"
    );
    assert_publishes(&router, row.cluster, case).await;
}

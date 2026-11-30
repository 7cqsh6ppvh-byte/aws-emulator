// SPDX-License-Identifier: CC0-1.0

//! The `AWS/ECS` UTILIZATION series a running service publishes, and the dimension set it is
//! published on.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A service whose scheduler holds at least one `RUNNING` task is measured by Amazon ECS and
//! > publishes its CPU and its memory utilization as the `AWS/ECS` metrics `CPUUtilization`
//! > and `MemoryUtilization` — each a PERCENTAGE, so each datapoint's unit is `Percent` and
//! > every value it reports lies between 0 and 100 — carried on the `ClusterName` +
//! > `ServiceName` dimension PAIR, which is the whole identity of such a series. The same two
//! > metric names on `ClusterName` ALONE are published by nothing, so an alarm over the
//! > cluster-only twin of either receives no data, and a service that holds no running task
//! > publishes neither series.
//!
//! `CreateService` "runs and maintains your desired number of tasks from a specified task
//! definition" and `Service$runningCount` is "The number of tasks in the cluster that are in
//! the RUNNING state", so the tasks a service holds are what the measurement is taken on; the
//! two metric names, their `Percent` unit and the cluster-and-service dimensioning are the ECS
//! developer guide's service utilization, whose formula divides what the tasks of ONE service
//! use by what that service's task definition reserves — a cluster has no such quotient of its
//! own on these two names, which is what tells the two dimension sets apart.
//!
//! The rows span what the rule generalises over: HOW MANY tasks the service holds (one, two,
//! and none at all), WHERE they are placed (a Fargate placement, which gives each task its own
//! elastic network interface, beside an EC2 one on a registered container instance), WHAT their
//! containers do (a program that only waits beside one that keeps working), and the cluster's
//! `containerInsights` setting (off, unset and on — the series is the BASE namespace's, so the
//! setting that decides the Container Insights namespace does not decide this one). A recording
//! of a single `desiredCount=1` Fargate service is ONE row of it.
//!
//! Nothing here reaches into a state struct: the cluster, the revision and the services are
//! created through the ECS front door, the counts read back through `DescribeServices`, and the
//! series read back through CloudWatch's OWN `GetMetricStatistics` and `ListMetrics` — the same
//! store a client's `PutMetricData` writes into.

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cloudwatch, emulator_with_cloudwatch_and_logs, list, ok, register_capacity, AWSVPC_START,
    AWSVPC_SUBNET,
};

/// The namespace a service's own utilization is published in, and the two metric names it
/// carries — spelled out here rather than imported, so a wrong constant in the implementation
/// cannot make this suite pass.
const NAMESPACE: &str = "AWS/ECS";
const CPU_METRIC: &str = "CPUUtilization";
const MEMORY_METRIC: &str = "MemoryUtilization";

/// The two series this suite reads back, which is the whole per-service set of this namespace.
const METRICS: [&str; 2] = [CPU_METRIC, MEMORY_METRIC];

/// The dimension a cluster-level series would carry, and the one a service's series carries
/// beside it.
const CLUSTER_DIMENSION: &str = "ClusterName";
const SERVICE_DIMENSION: &str = "ServiceName";

/// The unit a percentage is published in (`StandardUnit`'s `Percent`), and the range a share of
/// what something was given lies in.
const PERCENT: &str = "Percent";
const LOWEST: f64 = 0.0;
const HIGHEST: f64 = 100.0;

/// The period a per-service series is read at: the cadence Amazon ECS reports these at, and the
/// finest period an alarm over a regular-resolution metric can be evaluated at.
const PERIOD_SECONDS: i64 = 60;

/// The image every container of this suite names.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The two programs the rows run: one that does nothing but WAIT, which is the recorded shape,
/// and one that keeps working — a container's utilization is measured whichever it is.
const WAITS: &str = "sleep 1700";
const KEEPS_WORKING: &str = "while true; do sleep 1; done";

/// How often a poll looks again, and how long one keeps looking. Generous: a series is
/// published as the clock moves the tasks it measures, this suite runs beside every other test
/// of the workspace, and every poll stops the instant its own condition holds.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const POLL_BUDGET: Duration = AWSVPC_START.saturating_add(Duration::from_secs(60));

/// How many further looks a check that expects NO datapoint takes. Together with
/// [`POLL_INTERVAL`] a window far longer than the spacing of a published series, so an
/// emptiness this suite asserts is one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 20;

/// One row: a service, where its tasks are placed, how many it wants, what its container does,
/// and the `containerInsights` value its cluster is created with.
struct Row {
    case: &'static str,
    /// This row's own cluster, so the cluster-only reads of one row see one row's services.
    cluster: &'static str,
    /// The service's name, which is also its task-definition family's.
    service: &'static str,
    /// The `containerInsights` setting the cluster states, and `None` for one that states none.
    insights: Option<&'static str>,
    desired: i64,
    /// A Fargate placement, as against an EC2 one on a registered container instance.
    fargate: bool,
    program: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "one task on Fargate, in a cluster Container Insights is off for",
        cluster: "utilization-fargate-one",
        service: "fargate-one",
        insights: Some("disabled"),
        desired: 1,
        fargate: true,
        program: WAITS,
    },
    Row {
        case: "two tasks on Fargate, whose containers keep working",
        cluster: "utilization-fargate-two",
        service: "fargate-two",
        insights: None,
        desired: 2,
        fargate: true,
        program: KEEPS_WORKING,
    },
    Row {
        case: "one task on EC2, in a cluster Container Insights is on for",
        cluster: "utilization-ec2-one",
        service: "ec2-one",
        insights: Some("enabled"),
        desired: 1,
        fargate: false,
        program: WAITS,
    },
    Row {
        case: "a service that wants no task at all",
        cluster: "utilization-none",
        service: "none",
        insights: Some("disabled"),
        desired: 0,
        fargate: true,
        program: WAITS,
    },
];

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The dimension list a CLUSTER-only series would carry, and the PAIR a service's series does.
fn cluster_dimensions(cluster: &str) -> Value {
    json!([{ "Name": CLUSTER_DIMENSION, "Value": cluster }])
}

fn service_dimensions(cluster: &str, service: &str) -> Value {
    json!([
        { "Name": CLUSTER_DIMENSION, "Value": cluster },
        { "Name": SERVICE_DIMENSION, "Value": service },
    ])
}

/// Every datapoint CloudWatch holds for one series of this namespace, over a window wide
/// enough to carry the stamps a series opens with.
async fn datapoints(router: &MultiServiceRouter, dimensions: Value, metric: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let body = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": now - 1800.0,
            "EndTime": now + 1800.0,
            "Period": PERIOD_SECONDS,
            "Statistics": ["Minimum", "Maximum", "Average", "SampleCount"],
        }),
    )
    .await;
    body["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// Every series of this namespace CloudWatch lists that carries `cluster` as its `ClusterName`,
/// as `(metric name, the dimension set it is published on)`.
///
/// A `ListMetrics` dimension filter matches on the dimension NAME ("If you specify one dimension
/// name and a metric has that dimension and also other dimensions, it will be returned"), so a
/// filter on the cluster answers every series of that cluster, whatever else it carries — which
/// is what makes this read the one that shows WHICH dimension sets exist for it.
async fn listed_series(router: &MultiServiceRouter, cluster: &str) -> Vec<(String, Vec<String>)> {
    let body = cloudwatch(
        router,
        "ListMetrics",
        json!({ "Namespace": NAMESPACE, "Dimensions": cluster_dimensions(cluster) }),
    )
    .await;
    body["Metrics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|metric| {
            let name = metric["MetricName"].as_str()?.to_string();
            let mut dimensions: Vec<String> = metric["Dimensions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|dimension| {
                    let name = dimension["Name"].as_str()?;
                    let value = dimension["Value"].as_str()?;
                    Some(format!("{name}={value}"))
                })
                .collect();
            dimensions.sort();
            Some((name, dimensions))
        })
        .collect()
}

/// Create the cluster, the revision and the service one row describes.
async fn set_up(router: &MultiServiceRouter, row: &Row) {
    let mut cluster = json!({ "clusterName": row.cluster });
    if let Some(value) = row.insights {
        cluster["settings"] = json!([{ "name": "containerInsights", "value": value }]);
    }
    ok(router, "CreateCluster", cluster, row.case).await;

    let mut container = json!({
        "name": "app",
        "image": IMAGE,
        "essential": true,
        "command": ["sh", "-c", row.program],
    });
    let mut definition = json!({ "family": row.service });
    let mut service = json!({
        "cluster": row.cluster,
        "serviceName": row.service,
        "taskDefinition": row.service,
        "desiredCount": row.desired,
    });
    if row.fargate {
        // A Fargate revision sizes the TASK and takes the `awsvpc` network mode, so the
        // reservation the memory percentage is of is the task's own.
        definition["requiresCompatibilities"] = json!(["FARGATE"]);
        definition["networkMode"] = json!("awsvpc");
        definition["cpu"] = json!("256");
        definition["memory"] = json!("512");
        service["launchType"] = json!("FARGATE");
        service["networkConfiguration"] = json!({
            "awsvpcConfiguration": {
                "subnets": [AWSVPC_SUBNET],
                "securityGroups": ["sg-0123456789abcdef0"],
                "assignPublicIp": "ENABLED",
            }
        });
    } else {
        // An EC2 placement needs capacity registered to the cluster, and the container states
        // the reservation such a revision is sized by.
        container["cpu"] = json!(128);
        container["memory"] = json!(128);
        register_capacity(router, row.cluster, row.case).await;
        service["launchType"] = json!("EC2");
    }
    definition["containerDefinitions"] = json!([container]);
    ok(router, "RegisterTaskDefinition", definition, row.case).await;
    ok(router, "CreateService", service, row.case).await;
}

/// Wait until the row's service reports the task count it was asked for, and answer the service
/// as it is then reported.
///
/// The count is the CLOCK's work (the scheduler places the tasks and they start a span later),
/// so this waits for the CONDITION rather than for a span.
async fn running_service(router: &MultiServiceRouter, row: &Row) -> Value {
    let case = row.case;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let described = ok(
            router,
            "DescribeServices",
            json!({ "cluster": row.cluster, "services": [row.service] }),
            case,
        )
        .await;
        assert!(
            list(&described, "failures", case).is_empty(),
            "case {case:?}: expected the service back with no failure, got {described}"
        );
        let service = described["services"][0].clone();
        let running = service["runningCount"].as_i64().unwrap_or_default();
        if running == row.desired || Instant::now() >= deadline {
            assert_eq!(
                running, row.desired,
                "case {case:?}: expected runningCount {}, got {running} in {service}",
                row.desired
            );
            return service;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Wait until both series of the row's service hold a datapoint, and answer them.
async fn published_series(router: &MultiServiceRouter, row: &Row) -> Vec<(&'static str, Vec<Value>)> {
    let case = row.case;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let mut held: Vec<(&'static str, Vec<Value>)> = Vec::new();
        for metric in METRICS {
            let points = datapoints(
                router,
                service_dimensions(row.cluster, row.service),
                metric,
            )
            .await;
            held.push((metric, points));
        }
        let complete = held.iter().all(|(_, points)| !points.is_empty());
        if complete || Instant::now() >= deadline {
            assert!(
                complete,
                "case {case:?}: expected a datapoint of each of {METRICS:?} on the \
                 cluster-and-service pair, got {held:?}"
            );
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert that no datapoint of either metric arrives on `dimensions` for as long as this looks.
async fn stays_empty(router: &MultiServiceRouter, dimensions: Value, what: &str, case: &str) {
    for _ in 0..QUIET_LOOKS {
        for metric in METRICS {
            let points = datapoints(router, dimensions.clone(), metric).await;
            assert!(
                points.is_empty(),
                "case {case:?}: expected no {metric} datapoint {what}, got {points:?}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a service holding a running task publishes both utilization percentages on the
/// cluster-and-service dimension pair, and nothing publishes either of them on the cluster
/// alone or for a service holding no task.
#[tokio::test]
async fn a_running_service_publishes_its_utilization_on_the_cluster_and_service_pair() {
    let router = emulator_with_cloudwatch_and_logs();
    // Every row is set up before any is read, so the clock-owed work of all of them falls due
    // at once rather than one row's budget after another's.
    for row in ROWS {
        set_up(&router, row).await;
    }

    for row in ROWS {
        let case = row.case;
        let service = running_service(&router, row).await;
        assert_eq!(
            service["desiredCount"].as_i64(),
            Some(row.desired),
            "case {case:?}: the service keeps the count the caller asked for, got {service}"
        );

        if row.desired == 0 {
            // "Only while the service HOLDS a running task": a service measured by nothing
            // publishes nothing, on either dimension set.
            stays_empty(
                &router,
                service_dimensions(row.cluster, row.service),
                "for a service holding no running task",
                case,
            )
            .await;
            let listed = listed_series(&router, row.cluster).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected no series at all for such a cluster, got {listed:?}"
            );
            continue;
        }

        // Both percentages arrive, and every datapoint of each is a percentage: published in
        // `Percent`, never below zero and never past a hundred.
        for (metric, points) in published_series(&router, row).await {
            for point in &points {
                assert_eq!(
                    point["Unit"],
                    json!(PERCENT),
                    "case {case:?}: expected {metric} in {PERCENT}, got {point}"
                );
                let sample_count = point["SampleCount"].as_f64().unwrap_or_default();
                assert!(
                    sample_count >= 1.0,
                    "case {case:?}: expected {metric} to aggregate an observation, got {point}"
                );
                for statistic in ["Minimum", "Maximum", "Average"] {
                    let value = point[statistic].as_f64().unwrap_or_else(|| {
                        panic!("case {case:?}: expected a {statistic} for {metric}, got {point}")
                    });
                    assert!(
                        (LOWEST..=HIGHEST).contains(&value),
                        "case {case:?}: expected the {statistic} of {metric} between {LOWEST} \
                         and {HIGHEST}, got {value} in {point}"
                    );
                }
            }
        }

        // ...on the cluster-and-service PAIR, and on no other dimension set of the namespace:
        // the cluster-only twin of each name is published by nothing, which is what leaves an
        // alarm over it without data.
        let wanted: Vec<String> = vec![
            format!("{CLUSTER_DIMENSION}={}", row.cluster),
            format!("{SERVICE_DIMENSION}={}", row.service),
        ];
        let listed = listed_series(&router, row.cluster).await;
        let names: BTreeSet<&str> = listed.iter().map(|(name, _)| name.as_str()).collect();
        for metric in METRICS {
            assert!(
                names.contains(metric),
                "case {case:?}: expected {metric} among the cluster's series, got {listed:?}"
            );
        }
        for (name, dimensions) in &listed {
            assert_eq!(
                dimensions, &wanted,
                "case {case:?}: expected every {NAMESPACE} series of this cluster on the \
                 cluster-and-service pair, got {name} on {dimensions:?}"
            );
        }
        stays_empty(
            &router,
            cluster_dimensions(row.cluster),
            "on the cluster dimension alone",
            case,
        )
        .await;
    }
}

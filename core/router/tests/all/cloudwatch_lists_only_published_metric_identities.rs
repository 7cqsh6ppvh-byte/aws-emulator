// SPDX-License-Identifier: CC0-1.0

//! WHICH metric identities CloudWatch lists: the ones something has actually published a
//! datapoint for, and no others.
//!
//! RULE under test: `ListMetrics` "[l]ist[s] the specified metrics" and "doesn't return
//! information about metrics if those metrics haven't reported data in the past two weeks"
//! (`smithy_query(query="doc",shape="ListMetrics",model_path="services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/smithy-model/com-amazonaws-cloudwatch-graniteserviceversion20100801.json")`),
//! so a metric identity exists only once a datapoint has been reported for it — by a client's
//! `PutMetricData` or by the AWS service that publishes the series itself. Nothing
//! pre-registers a namespace's metric catalogue for a resource: a namespace and dimension set
//! nothing has published for is answered with an empty list however long a client watches, and
//! an identity appears with its FIRST datapoint, under the dimension sets its publisher really
//! publishes it under.
//!
//! What the rows span is what the rule generalises over: WHO publishes (the Amazon ECS
//! Container Insights publisher, and a client calling `PutMetricData`), WHETHER the publisher
//! has anything to report yet (a brand-new cluster that has run no task, a cluster running
//! one, and a cluster whose publisher is switched off) and the SIZE of the dimension set the
//! identity carries (none, one, and a pair).
//!
//! Why this suite lives beside the router: two crates have to agree for the rule to be
//! observable — Amazon ECS owns the cluster, the task and the Container Insights publisher,
//! CloudWatch owns the metric store `PutMetricData` writes and `ListMetrics` reads, and
//! CloudWatch Logs owns the performance log group collected beside the series. Nothing here
//! reaches into a state struct: every resource is created through its own service's front door
//! and every assertion is a wire answer.
//!
//! Every wait polls the CONDITION rather than a span, and each deadline is generous on
//! purpose: it is here so a failure is a failure rather than a hang.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for, and the account the container agent's
/// identity document names.
const REGION: &str = "us-west-2";
const ACCOUNT: &str = "000000000000";

/// The namespace Amazon ECS publishes Container Insights into, and the dimensions its
/// cluster-level and task-level series carry — spelled out here rather than imported, so a
/// wrong constant in an implementation cannot make a test pass.
const NAMESPACE: &str = "ECS/ContainerInsights";
const CLUSTER_DIMENSION: &str = "ClusterName";
const FAMILY_DIMENSION: &str = "TaskDefinitionFamily";

/// The `containerInsights` cluster setting, by the name the model gives it
/// (`ClusterSettingName`).
const CONTAINER_INSIGHTS: &str = "containerInsights";

/// The CLUSTER-level metric set an EC2-placed workload's cluster publishes, under the
/// cluster's dimension ALONE.
///
/// SOURCE: the CloudWatch User Guide's "Amazon ECS Container Insights metrics" table, the rows
/// whose dimension set is `ClusterName`. Its `EphemeralStorage` pair is not among them: that
/// storage exists only for tasks whose placement gave them some, which an EC2 placement — the
/// one every row below makes — does not.
const CLUSTER_METRICS: [&str; 11] = [
    "ContainerInstanceCount",
    "CpuReserved",
    "CpuUtilized",
    "MemoryReserved",
    "MemoryUtilized",
    "NetworkRxBytes",
    "NetworkTxBytes",
    "ServiceCount",
    "StorageReadBytes",
    "StorageWriteBytes",
    "TaskCount",
];

/// The TASK-level metrics the same workload publishes under the cluster-and-family dimension
/// PAIR — the second dimension set of that same table, which is how a dashboard or an alarm
/// selects one workload whatever placed its tasks.
const FAMILY_METRICS: [&str; 8] = [
    "CpuReserved",
    "CpuUtilized",
    "MemoryReserved",
    "MemoryUtilized",
    "NetworkRxBytes",
    "NetworkTxBytes",
    "StorageReadBytes",
    "StorageWriteBytes",
];

/// The image every container below names, and a program that stays up — so a task that is
/// running is still running while the series are read.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";
const STAYS_UP: &str = "while true; do sleep 1; done";

/// How often a poll re-reads what it is waiting on, and how long one keeps trying before it
/// gives up. Generous: a Container Insights collection is owed on the clock rather than taken
/// by a read, this suite runs beside every other test of the workspace, and every poll stops
/// the instant its own condition holds.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(90);

/// How many further looks an assertion of ABSENCE takes. Together with [`POLL_INTERVAL`] a
/// window far longer than the spacing between two collections, so an absence a row asserts is
/// one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 20;

/// One row of the publisher table: the cluster it creates, the `containerInsights` value it is
/// created with, whether it is given capacity and a service keeping a task running, and
/// therefore whether anything is published for it.
struct Row {
    case: &'static str,
    cluster: &'static str,
    setting: &'static str,
    instance: &'static str,
    holds_a_running_task: bool,
    publishes: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a brand-new cluster Container Insights is on for",
        cluster: "listing-insights-brand-new",
        setting: "enabled",
        instance: "i-0a0ffee0c0ffee001",
        holds_a_running_task: false,
        publishes: false,
    },
    Row {
        case: "a cluster Container Insights is off for, running a task",
        cluster: "listing-insights-off",
        setting: "disabled",
        instance: "i-0a0ffee0c0ffee002",
        holds_a_running_task: true,
        publishes: false,
    },
    Row {
        case: "a cluster Container Insights is on for, running a task",
        cluster: "listing-insights-on",
        setting: "enabled",
        instance: "i-0a0ffee0c0ffee003",
        holds_a_running_task: true,
        publishes: true,
    },
    Row {
        case: "a cluster enhanced observability is on for, running a task",
        cluster: "listing-insights-enhanced",
        setting: "enhanced",
        instance: "i-0a0ffee0c0ffee004",
        holds_a_running_task: true,
        publishes: true,
    },
];

/// One row of the client table: the identity a `PutMetricData` call creates, and the value it
/// reports for it.
struct ClientMetric {
    case: &'static str,
    namespace: &'static str,
    metric: &'static str,
    /// The dimension set the identity carries, which the rows span the SIZE of.
    dimensions: &'static [(&'static str, &'static str)],
    value: f64,
}

const CLIENT_METRICS: &[ClientMetric] = &[
    ClientMetric {
        case: "an identity with no dimension at all",
        namespace: "Emulator/ListMetrics",
        metric: "Readiness",
        dimensions: &[],
        value: 1.0,
    },
    ClientMetric {
        case: "an identity of the same name carrying one dimension",
        namespace: "Emulator/ListMetrics",
        metric: "Readiness",
        dimensions: &[("Probe", "alpha")],
        value: 2.0,
    },
    ClientMetric {
        case: "an identity of another namespace carrying a dimension pair",
        namespace: "Emulator/Fleet",
        metric: "QueueDepth",
        dimensions: &[("Queue", "orders"), ("Shard", "0")],
        value: 3.0,
    },
];

/// A metric name of a namespace a row publishes into that NOTHING publishes — so a listing
/// that answers a catalogue rather than what was published is caught.
const NEVER_PUBLISHED: &str = "NeverPublished";

/// One emulator carrying Amazon ECS, CloudWatch and CloudWatch Logs over ONE shared engine,
/// exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// One awsJson call, answered with the HTTP status and the parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
                 /aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that must succeed.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = json_call(
        router,
        "ecs",
        "application/x-amz-json-1.1",
        &format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ECS {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One CloudWatch call that must succeed. CloudWatch's `sigv4Name` is `monitoring`.
async fn cloudwatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let (status, parsed) = json_call(
        router,
        "monitoring",
        "application/x-amz-json-1.0",
        &format!("GraniteServiceVersion20100801.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CloudWatch {operation} to answer 200, got {status} with \
         {parsed}"
    );
    parsed
}

/// One CloudWatch Logs call that must succeed.
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = json_call(
        router,
        "logs",
        "application/x-amz-json-1.1",
        &format!("Logs_20140328.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Logs {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One listed identity, as this suite compares them: the metric's name beside the dimension
/// set it carries, in dimension-name order.
type Identity = (String, Vec<(String, String)>);

/// The identities `ListMetrics` answers for one `Namespace`, optionally cut to those carrying
/// one dimension — "[i]f you specify one dimension name and a metric has that dimension and
/// also other dimensions, it will be returned" (`ListMetricsInput$Dimensions`), which is
/// exactly the discovery call a client watching one resource makes.
async fn listed(
    router: &MultiServiceRouter,
    namespace: &str,
    dimension: Option<(&str, &str)>,
    case: &str,
) -> Vec<Identity> {
    let mut request = json!({ "Namespace": namespace });
    if let Some((name, value)) = dimension {
        request["Dimensions"] = json!([{ "Name": name, "Value": value }]);
    }
    let answer = cloudwatch(router, "ListMetrics", request, case).await;
    let mut identities: Vec<Identity> = answer["Metrics"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|metric| {
            let name = metric["MetricName"].as_str().unwrap_or_default().to_string();
            let mut dimensions: Vec<(String, String)> = metric["Dimensions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|entry| {
                    (
                        entry["Name"].as_str().unwrap_or_default().to_string(),
                        entry["Value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            dimensions.sort();
            (name, dimensions)
        })
        .collect();
    identities.sort();
    identities.dedup();
    identities
}

/// Every identity of the Container Insights namespace carrying one cluster's dimension,
/// whatever it carries beside it.
async fn cluster_identities(
    router: &MultiServiceRouter,
    cluster: &str,
    case: &str,
) -> Vec<Identity> {
    listed(
        router,
        NAMESPACE,
        Some((CLUSTER_DIMENSION, cluster)),
        case,
    )
    .await
}

/// The metric names of those identities whose dimension set is exactly `dimensions`, in name
/// order.
fn named_on(identities: &[Identity], dimensions: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = identities
        .iter()
        .filter(|(_, carried)| carried == dimensions)
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The dimension set a cluster-level series carries, and the pair a task-level one carries.
fn cluster_only(cluster: &str) -> Vec<(String, String)> {
    vec![(CLUSTER_DIMENSION.to_string(), cluster.to_string())]
}

fn cluster_and_family(cluster: &str, family: &str) -> Vec<(String, String)> {
    let mut set = vec![
        (CLUSTER_DIMENSION.to_string(), cluster.to_string()),
        (FAMILY_DIMENSION.to_string(), family.to_string()),
    ];
    set.sort();
    set
}

/// The performance log group Container Insights keeps for one cluster, by the naming it keeps
/// them under — spelled out here rather than imported.
fn performance_group(cluster: &str) -> String {
    format!("/aws/ecs/containerinsights/{cluster}/performance")
}

/// The names of the log groups CloudWatch Logs holds under the Container Insights prefix.
async fn insights_log_groups(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let body = logs(
        router,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": "/aws/ecs/containerinsights/" }),
        case,
    )
    .await;
    body["logGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["logGroupName"].as_str().map(str::to_string))
        .collect()
}

/// Create one row's cluster with the `containerInsights` value it asks for, and read the
/// setting back the way a client confirms it (`DescribeClusters$include`: `SETTINGS`).
async fn create_cluster(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    ecs(
        router,
        "CreateCluster",
        json!({
            "clusterName": row.cluster,
            "settings": [{ "name": CONTAINER_INSIGHTS, "value": row.setting }],
        }),
        case,
    )
    .await;
    let described = ecs(
        router,
        "DescribeClusters",
        json!({ "clusters": [row.cluster], "include": ["SETTINGS"] }),
        case,
    )
    .await;
    let setting = described["clusters"][0]["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"] == json!(CONTAINER_INSIGHTS))
        .map(|entry| entry["value"].clone());
    assert_eq!(
        setting,
        Some(json!(row.setting)),
        "case {case:?}: expected the cluster to report {CONTAINER_INSIGHTS} as {:?}, got \
         {described}",
        row.setting
    );
}

/// Give one row's cluster a registered container instance and a service keeping one task
/// running on it — a service rather than a standalone task, because "the service scheduler
/// ... replaces tasks that fail or stop" (`CreateService`), so the task it places is still
/// running while the series are read.
async fn start_a_task(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let identity = json!({
        "accountId": ACCOUNT,
        "instanceId": row.instance,
        "region": REGION,
        "instanceType": "m5.large",
        "availabilityZone": format!("{REGION}a"),
    })
    .to_string();
    ecs(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": row.cluster,
            "instanceIdentityDocument": identity,
            "instanceIdentityDocumentSignature": "ZXhhbXBsZQ".repeat(35),
        }),
        case,
    )
    .await;
    ecs(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.cluster,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                // A container that reserves CPU and memory, so the cluster has a quantity of
                // each to report its task's usage against
                // (`ContainerDefinition$cpu`/`$memory`).
                "cpu": 128,
                "memory": 128,
                "essential": true,
                "command": ["sh", "-c", STAYS_UP],
            }],
        }),
        case,
    )
    .await;
    ecs(
        router,
        "CreateService",
        json!({
            "cluster": row.cluster,
            "serviceName": row.cluster,
            "taskDefinition": row.cluster,
            "desiredCount": 1,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
}

/// Wait until `DescribeServices` reports the row's service holding its task running.
async fn a_task_is_running(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let described = ecs(
            router,
            "DescribeServices",
            json!({ "cluster": row.cluster, "services": [row.cluster] }),
            case,
        )
        .await;
        let service = described["services"][0].clone();
        if service["runningCount"].as_i64() == Some(1) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the service to hold a running task, last read {service}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert that NOTHING of the Container Insights namespace carries one row's cluster, over a
/// window of looks — and that the cluster has no performance log group either, the other half
/// of what a collection produces.
async fn nothing_is_published_for(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    for _ in 0..QUIET_LOOKS {
        let identities = cluster_identities(router, row.cluster, case).await;
        assert!(
            identities.is_empty(),
            "case {case:?}: expected no metric of {NAMESPACE} for a cluster nothing has \
             published for, got {identities:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let group = performance_group(row.cluster);
    let groups = insights_log_groups(router, case).await;
    assert!(
        !groups.contains(&group),
        "case {case:?}: expected no performance log group {group} for a cluster nothing was \
         collected for, got {groups:?}"
    );
}

/// RULE, for the publisher half: a cluster's Container Insights series exist only once its
/// publisher has something to report, and then carry the documented metric set under the
/// documented dimension sets.
#[tokio::test]
async fn a_clusters_series_open_with_the_first_thing_there_is_to_report_on() {
    let router = emulator();

    // Every row's cluster is created first, and the namespace is read for it straight away:
    // the cluster has run no task, so whatever its setting says, nothing has been published
    // for it.
    for row in ROWS {
        create_cluster(&router, row).await;
        let identities = cluster_identities(&router, row.cluster, row.case).await;
        let case = row.case;
        assert!(
            identities.is_empty(),
            "case {case:?}: expected no metric of {NAMESPACE} for a cluster that has run no \
             task, got {identities:?}"
        );
    }

    // Then what each row holds is started — all of them before any wait, so the placements the
    // clock owes fall due together rather than one row's wait after another's.
    for row in ROWS.iter().filter(|row| row.holds_a_running_task) {
        start_a_task(&router, row).await;
    }

    for row in ROWS {
        let case = row.case;
        if row.holds_a_running_task {
            a_task_is_running(&router, row).await;
        }
        if !row.publishes {
            nothing_is_published_for(&router, row).await;
            continue;
        }

        // The cluster-level set, on the cluster's dimension ALONE: every metric of the
        // documented set and nothing else — no service-level or task-level name folded into
        // it, and no figure the collection had no quantity for.
        let expected: Vec<String> = CLUSTER_METRICS.iter().map(|m| (*m).to_string()).collect();
        let dimensions = cluster_only(row.cluster);
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let identities = cluster_identities(&router, row.cluster, case).await;
            let names = named_on(&identities, &dimensions);
            if expected.iter().all(|metric| names.contains(metric)) {
                assert_eq!(
                    names, expected,
                    "case {case:?}: expected exactly {expected:?} on the cluster's own \
                     dimension, got {names:?}"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {expected:?} on the cluster's own dimension, got \
                 {names:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // ...and the task-level set, on the cluster-and-family PAIR, which is the second
        // dimension set the same figures are published under.
        let expected: Vec<String> = FAMILY_METRICS.iter().map(|m| (*m).to_string()).collect();
        let dimensions = cluster_and_family(row.cluster, row.cluster);
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let identities = cluster_identities(&router, row.cluster, case).await;
            let names = named_on(&identities, &dimensions);
            if expected.iter().all(|metric| names.contains(metric)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {expected:?} on the cluster-and-family dimension \
                 pair {dimensions:?}, got {names:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // The other half of a collection: the performance log group of the cluster it
        // collected for.
        let group = performance_group(row.cluster);
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let groups = insights_log_groups(&router, case).await;
            if groups.contains(&group) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the performance log group {group}, got {groups:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    // And a cluster nothing publishes for stays unlisted even now that OTHER clusters of the
    // same account have filled the namespace: what is listed is what was published for that
    // identity, not what the namespace holds.
    for row in ROWS.iter().filter(|row| !row.publishes) {
        nothing_is_published_for(&router, row).await;
    }
}

/// RULE, for the client half: an identity a client publishes appears with its first datapoint,
/// carrying the dimension set that datapoint carried — and a name nobody published never
/// appears, however full its namespace is.
#[tokio::test]
async fn a_client_published_identity_appears_with_its_first_datapoint() {
    let router = emulator();

    for row in CLIENT_METRICS {
        let case = row.case;
        let dimensions: Vec<(String, String)> = {
            let mut set: Vec<(String, String)> = row
                .dimensions
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect();
            set.sort();
            set
        };
        let identity: Identity = (row.metric.to_string(), dimensions.clone());

        // Before the datapoint, the identity does not exist — and neither does the namespace's
        // catalogue.
        let before = listed(&router, row.namespace, None, case).await;
        assert!(
            !before.contains(&identity),
            "case {case:?}: expected {identity:?} to be listed by nothing before a datapoint \
             was published for it, got {before:?}"
        );

        cloudwatch(
            &router,
            "PutMetricData",
            json!({
                "Namespace": row.namespace,
                "MetricData": [{
                    "MetricName": row.metric,
                    "Dimensions": row.dimensions
                        .iter()
                        .map(|(name, value)| json!({ "Name": name, "Value": value }))
                        .collect::<Vec<Value>>(),
                    "Value": row.value,
                    "Unit": "Count",
                }],
            }),
            case,
        )
        .await;

        // ...and with it, exactly that identity: the same name on the same dimension set.
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            let after = listed(&router, row.namespace, None, case).await;
            if after.contains(&identity) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {identity:?} among the identities of \
                 {} once a datapoint was published for it, got {after:?}",
                row.namespace
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // A name of that namespace nobody published stays absent, so what is listed is what
        // was published rather than a catalogue of the namespace.
        let held = listed(&router, row.namespace, None, case).await;
        assert!(
            held.iter().all(|(name, _)| name != NEVER_PUBLISHED),
            "case {case:?}: expected no {NEVER_PUBLISHED} identity in {}, got {held:?}",
            row.namespace
        );
    }

    // Every identity published above is listed, each under its own namespace and dimension set
    // — one publisher's datapoint creates one identity, not a family of them.
    for row in CLIENT_METRICS {
        let case = row.case;
        let mut dimensions: Vec<(String, String)> = row
            .dimensions
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        dimensions.sort();
        let held = listed(&router, row.namespace, None, case).await;
        assert!(
            held.contains(&(row.metric.to_string(), dimensions.clone())),
            "case {case:?}: expected {:?} on {dimensions:?} to still be listed in {}, got \
             {held:?}",
            row.metric,
            row.namespace
        );
    }
}

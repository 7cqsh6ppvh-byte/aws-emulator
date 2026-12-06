// SPDX-License-Identifier: CC0-1.0

//! The `autoscaling/v2` HORIZONTAL POD AUTOSCALERS a cluster's Kubernetes API
//! server serves, read over the address the cluster itself publishes.
//!
//! The RULE under test: **the API server a cluster publishes serves the
//! `autoscaling/v2` group — its discovery documents, its published schema and its
//! collection — and an autoscaler created there hands its target's replica count to
//! the cluster: the count is the published algorithm's, `ceil[currentReplicas * (
//! currentMetricValue / desiredMetricValue )]`, held between the `minReplicas` and
//! the `maxReplicas` the object states, and it is WRITTEN to the workload
//! `scaleTargetRef` names, so the pods the target runs are the pods of that count.
//! What the cluster measures of a pod is what its containers HOLD: a pod running its
//! containers holds the whole of the request its spec declares for the resource, and
//! a pod whose containers are not running holds none — so a target whose pods run
//! measures above a target utilisation under one hundred percent and is scaled out,
//! and the same target once its containers have ended measures nothing and is scaled
//! back in. A manifest the bounds of the object cannot be read from is refused by
//! admission, and a target the cluster cannot measure or cannot reach is reported on
//! the object's own conditions rather than scaled.**
//!
//! The rows differ along what the rule generalises over: the resource measured (CPU
//! and memory), the kind of target stated (a share of the request and a quantity per
//! pod), where the target value sits relative to what the pods hold (under, at and
//! above it), which bound the count ends up held by (the lower one and the upper
//! one), and — for the admission table — which member of the spec the manifest
//! cannot be read from.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and
//! the nodes the pods are scheduled onto are the ones
//! `kubernetes_cluster_resources.rs` registers on a node group of the cluster. Every
//! wait is for a CONDITION, re-read until it holds or a generous deadline passes;
//! nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_workloads::MAX_REPLICAS_PER_WORKLOAD;

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own pod-start and controller-sync spans,
/// and nothing here measures elapsed time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again. Nothing inside the emulator
/// sleeps for a due instant, so the condition is polled rather than waited for.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace every object of this suite lives in.
const NAMESPACE: &str = "default";

/// The image every pod of this suite runs: a reference no registry this emulator
/// holds answers for, so nothing is decided about the pull and what is measured is
/// what the container's own program and request say.
const IMAGE: &str = "registry.example.com/web:1";

/// The container every pod of this suite declares.
const CONTAINER: &str = "web";

/// The program the target's container runs while it is under load, under the policy
/// that starts a terminated container again — so the pod keeps reporting its
/// containers running, which is what the cluster measures as holding the request.
const RUNNING_PROGRAM: [&str; 3] = ["sh", "-c", "echo served"];

/// The CPU and the memory one container of the target asks for.
const CPU_REQUEST: &str = "100m";
const MEMORY_REQUEST: &str = "64Mi";

/// The path of the autoscaler collection, and of the workload collection its
/// targets live in.
fn autoscalers_path() -> String {
    format!("/apis/autoscaling/v2/namespaces/{NAMESPACE}/horizontalpodautoscalers")
}

fn deployments_path() -> String {
    format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments")
}

/// A Deployment of one replica whose container asks for CPU and memory and whose
/// program keeps running (`keeps_running`) or ends (which is what stopping the load
/// looks like to the cluster).
fn deployment(name: &str, keeps_running: bool) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name },
        "spec": {
            "replicas": 1,
            "selector": { "matchLabels": { "app": name } },
            "template": {
                "metadata": { "labels": { "app": name } },
                "spec": {
                    // The policy decides whether the containers keep running after
                    // their program has ended: "Always" starts a terminated
                    // container again, "Never" does not.
                    "restartPolicy": if keeps_running { "Always" } else { "Never" },
                    "containers": [{
                        "name": CONTAINER,
                        "image": IMAGE,
                        "command": RUNNING_PROGRAM,
                        "resources": {
                            "requests": { "cpu": CPU_REQUEST, "memory": MEMORY_REQUEST },
                        },
                    }],
                },
            },
        },
    })
}

/// One resource metric source: the resource it measures, the kind of target it
/// states and that target's value.
fn resource_metric(resource: &str, target_type: &str, value: Value) -> Value {
    let member = match target_type {
        "Utilization" => "averageUtilization",
        _ => "averageValue",
    };
    json!({
        "type": "Resource",
        "resource": {
            "name": resource,
            "target": { "type": target_type, member: value },
        },
    })
}

/// An autoscaler manifest on the Deployment `target`.
fn autoscaler(name: &str, target: &str, minimum: Option<u64>, maximum: Option<u64>, metrics: Vec<Value>) -> Value {
    let mut manifest = json!({
        "apiVersion": "autoscaling/v2",
        "kind": "HorizontalPodAutoscaler",
        "metadata": { "name": name },
        "spec": {
            "scaleTargetRef": { "apiVersion": "apps/v1", "kind": "Deployment", "name": target },
            "metrics": metrics,
        },
    });
    if let Some(minimum) = minimum {
        manifest["spec"]["minReplicas"] = json!(minimum);
    }
    if let Some(maximum) = maximum {
        manifest["spec"]["maxReplicas"] = json!(maximum);
    }
    manifest
}

/// Create the Deployment `name` and answer the cluster's answer.
async fn create_deployment(config: &Kubeconfig, case: &str, name: &str, keeps_running: bool) -> ApiAnswer {
    dial(
        config,
        case,
        "POST",
        &deployments_path(),
        Some(&deployment(name, keeps_running)),
    )
    .await
}

/// Read one autoscaler back.
async fn read_autoscaler(config: &Kubeconfig, case: &str, name: &str) -> ApiAnswer {
    dial(
        config,
        case,
        "GET",
        &format!("{}/{name}", autoscalers_path()),
        None,
    )
    .await
}

/// Poll the autoscaler `name` until `holds` answers true, and answer the last read;
/// fail naming `what` when the deadline passes first.
async fn autoscaler_until(
    config: &Kubeconfig,
    case: &str,
    name: &str,
    what: &str,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = read_autoscaler(config, case, name).await;
        if holds(&read) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The condition `condition` of the autoscaler `read` reports, and `None` for one it
/// does not report at all.
fn condition(read: &ApiAnswer, condition: &str) -> Option<Value> {
    read.body["status"]["conditions"]
        .as_array()?
        .iter()
        .find(|held| held["type"] == json!(condition))
        .cloned()
}

/// The replica count the Deployment `name` stands at, as a client reads it.
async fn deployment_replicas(config: &Kubeconfig, case: &str, name: &str) -> Value {
    let read = dial(
        config,
        case,
        "GET",
        &format!("{}/{name}", deployments_path()),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the target must be served, got {read:?}"
    );
    read.body["spec"]["replicas"].clone()
}

/// How many pods of the namespace belong to the workload `workload`: the replicas it
/// really runs.
async fn pod_count(config: &Kubeconfig, case: &str, workload: &str) -> usize {
    let listed = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: the namespace's pods must be served, got {listed:?}"
    );
    listed.body["items"]
        .as_array()
        .map(|pods| {
            pods.iter()
                .filter(|pod| {
                    pod["metadata"]["name"]
                        .as_str()
                        .is_some_and(|name| name.starts_with(&format!("{workload}-")))
                })
                .count()
        })
        .unwrap_or_default()
}

/// A cluster with a node group whose two nodes have joined, which is where the pods
/// of this suite run.
async fn cluster_with_nodes(
    name: &str,
) -> (
    smithy_server_runtime::MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    Kubeconfig,
) {
    let (router, engine, config) = published_cluster(name).await;
    active_nodegroup(&router, name, "workers").await;
    register_nodes(
        &engine,
        name,
        "workers",
        &[
            instance("i-0aaa1111aaa1111aa", "us-west-2a", "t3.medium", "10.0.1.11"),
            instance("i-0bbb2222bbb2222bb", "us-west-2b", "m5.large", "10.0.2.22"),
        ],
    );
    (router, engine, config)
}

#[tokio::test]
async fn the_autoscaling_group_is_advertised_and_lists_its_resource() {
    let (_router, _engine, config) = published_cluster("hpa-discovery").await;

    let groups = dial(&config, "the group list", "GET", "/apis", None).await;
    assert_eq!(
        groups.status, 200,
        "the group list must be served, got {groups:?}"
    );
    assert!(
        groups.body["groups"]
            .as_array()
            .unwrap_or_else(|| panic!("the group list carries groups, got {groups:?}"))
            .iter()
            .any(|group| group["name"] == json!("autoscaling")),
        "the group list must advertise autoscaling, got {groups:?}"
    );

    let group = dial(&config, "the autoscaling group", "GET", "/apis/autoscaling", None).await;
    assert_eq!(
        group.status, 200,
        "the group document must be served, got {group:?}"
    );
    assert_eq!(
        group.body["preferredVersion"]["groupVersion"],
        json!("autoscaling/v2"),
        "the group's preferred version is autoscaling/v2, got {group:?}"
    );

    let resources = dial(
        &config,
        "the autoscaling resources",
        "GET",
        "/apis/autoscaling/v2",
        None,
    )
    .await;
    assert_eq!(
        resources.status, 200,
        "the group's resource list must be served, got {resources:?}"
    );
    let row = resources.body["resources"]
        .as_array()
        .and_then(|rows| rows.first())
        .cloned()
        .unwrap_or_else(|| panic!("the list must name the resource, got {resources:?}"));
    assert_eq!(
        row["name"],
        json!("horizontalpodautoscalers"),
        "the group serves the autoscaler resource, got {row:?}"
    );
    assert_eq!(
        row["kind"],
        json!("HorizontalPodAutoscaler"),
        "the resource carries its kind, got {row:?}"
    );
    assert_eq!(
        row["shortNames"],
        json!(["hpa"]),
        "the resource carries the short name a client addresses it by, got {row:?}"
    );
    assert_eq!(
        row["namespaced"],
        json!(true),
        "an autoscaler lives in a namespace, got {row:?}"
    );

    // The schema a validating client reads before it sends a manifest: the published
    // document of the group version carries the kind, tagged with the group, version
    // and kind a client resolves its manifest by.
    let index = dial(&config, "the v3 index", "GET", "/openapi/v3", None).await;
    let url = index.body["paths"]["apis/autoscaling/v2"]["serverRelativeURL"]
        .as_str()
        .unwrap_or_else(|| panic!("the index must publish the document, got {index:?}"))
        .to_string();
    let published = dial(&config, "the autoscaling document", "GET", &url, None).await;
    assert_eq!(
        published.status, 200,
        "the published document must be served, got {published:?}"
    );
    let schema =
        &published.body["components"]["schemas"]["io.k8s.api.autoscaling.v2.HorizontalPodAutoscaler"];
    assert_eq!(
        schema["x-kubernetes-group-version-kind"],
        json!([{ "group": "autoscaling", "version": "v2", "kind": "HorizontalPodAutoscaler" }]),
        "the schema must be tagged with the kind it is for, got {schema}"
    );
}

#[tokio::test]
async fn an_autoscaler_round_trips_and_a_spec_its_bounds_cannot_be_read_from_is_refused() {
    let (_router, _engine, config) = cluster_with_nodes("hpa-admission").await;
    let created = create_deployment(&config, "the target", "web", true).await;
    assert_eq!(
        created.status, 201,
        "case the target: the target Deployment must be created, got {created:?}"
    );

    // (the case, the manifest, the sentence the cluster refuses it with) — one row
    // per member of the spec an autoscaler cannot be read from, each refused with
    // the status an unprocessable manifest earns.
    let cpu_metric = resource_metric("cpu", "Utilization", json!(50));
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a lower bound above the upper one",
            autoscaler("hpa-inverted", "web", Some(3), Some(1), vec![cpu_metric.clone()]),
            "HorizontalPodAutoscaler.autoscaling \"hpa-inverted\" is invalid: spec.maxReplicas: \
             Invalid value: 1: must be greater than or equal to `minReplicas`"
                .to_string(),
        ),
        (
            "a lower bound under the one replica an autoscaler never goes under",
            autoscaler("hpa-zero-min", "web", Some(0), Some(4), vec![cpu_metric.clone()]),
            "HorizontalPodAutoscaler.autoscaling \"hpa-zero-min\" is invalid: spec.minReplicas: \
             Invalid value: 0: must be greater than or equal to 1"
                .to_string(),
        ),
        (
            "no upper bound at all",
            autoscaler("hpa-no-max", "web", Some(1), None, vec![cpu_metric.clone()]),
            "HorizontalPodAutoscaler.autoscaling \"hpa-no-max\" is invalid: spec.maxReplicas: \
             Invalid value: 0: must be greater than 0"
                .to_string(),
        ),
        (
            "an upper bound past the replicas one workload runs",
            autoscaler(
                "hpa-over-bound",
                "web",
                Some(1),
                Some(MAX_REPLICAS_PER_WORKLOAD + 1),
                vec![cpu_metric.clone()],
            ),
            format!(
                "HorizontalPodAutoscaler.autoscaling \"hpa-over-bound\" is invalid: \
                 spec.maxReplicas: Invalid value: {}: must be a count of at most \
                 {MAX_REPLICAS_PER_WORKLOAD}",
                MAX_REPLICAS_PER_WORKLOAD + 1
            ),
        ),
        (
            "no target to scale",
            json!({
                "apiVersion": "autoscaling/v2",
                "kind": "HorizontalPodAutoscaler",
                "metadata": { "name": "hpa-no-target" },
                "spec": { "maxReplicas": 4 },
            }),
            "HorizontalPodAutoscaler.autoscaling \"hpa-no-target\" is invalid: \
             spec.scaleTargetRef.kind: Required value"
                .to_string(),
        ),
        (
            "a target that names no object",
            json!({
                "apiVersion": "autoscaling/v2",
                "kind": "HorizontalPodAutoscaler",
                "metadata": { "name": "hpa-unnamed-target" },
                "spec": {
                    "scaleTargetRef": { "apiVersion": "apps/v1", "kind": "Deployment" },
                    "maxReplicas": 4,
                },
            }),
            "HorizontalPodAutoscaler.autoscaling \"hpa-unnamed-target\" is invalid: \
             spec.scaleTargetRef.name: Required value"
                .to_string(),
        ),
        (
            "a metric source of no stated kind",
            autoscaler("hpa-untyped-metric", "web", Some(1), Some(4), vec![json!({})]),
            "HorizontalPodAutoscaler.autoscaling \"hpa-untyped-metric\" is invalid: \
             spec.metrics[0].type: Required value: must specify a metric source type"
                .to_string(),
        ),
        (
            "a resource metric with no source",
            autoscaler(
                "hpa-sourceless-metric",
                "web",
                Some(1),
                Some(4),
                vec![json!({ "type": "Resource" })],
            ),
            "HorizontalPodAutoscaler.autoscaling \"hpa-sourceless-metric\" is invalid: \
             spec.metrics[0].resource: Required value: must populate information for the given \
             metric source"
                .to_string(),
        ),
        (
            "a utilisation target of no share at all",
            autoscaler(
                "hpa-zero-share",
                "web",
                Some(1),
                Some(4),
                vec![resource_metric("cpu", "Utilization", json!(0))],
            ),
            "HorizontalPodAutoscaler.autoscaling \"hpa-zero-share\" is invalid: \
             spec.metrics[0].resource.target.averageUtilization: Invalid value: must be greater \
             than 0"
                .to_string(),
        ),
        (
            "a metric source of a kind no source has",
            autoscaler(
                "hpa-unknown-kind",
                "web",
                Some(1),
                Some(4),
                vec![json!({ "type": "Memory" })],
            ),
            // The kinds are the ones a metric source states, as the group version
            // declares them (state::kubernetes_autoscaling::METRIC_SOURCE_TYPES).
            "HorizontalPodAutoscaler.autoscaling \"hpa-unknown-kind\" is invalid: \
             spec.metrics[0].type: Unsupported value: \"Memory\": supported values: \
             \"ContainerResource\", \"External\", \"Object\", \"Pods\", \"Resource\""
                .to_string(),
        ),
        (
            "a source of a kind this cluster measures nothing for, with no source in it",
            autoscaler(
                "hpa-sourceless-pods",
                "web",
                Some(1),
                Some(4),
                vec![json!({ "type": "Pods" })],
            ),
            "HorizontalPodAutoscaler.autoscaling \"hpa-sourceless-pods\" is invalid: \
             spec.metrics[0].pods: Required value: must populate information for the given \
             metric source"
                .to_string(),
        ),
    ];
    for (case, manifest, message) in rows {
        let refused = dial(&config, case, "POST", &autoscalers_path(), Some(&manifest)).await;
        assert_eq!(
            refused.status, 422,
            "case {case:?}: expected the unprocessable-manifest status, got {refused:?}"
        );
        assert_eq!(
            refused.body["reason"],
            json!("Invalid"),
            "case {case:?}: expected the Invalid reason, got {refused:?}"
        );
        assert_eq!(
            refused.body["message"],
            json!(message),
            "case {case:?}: expected the sentence {message:?}, got {refused:?}"
        );
        // A manifest admission refused is a manifest the cluster STORED NOTHING of: the name
        // it carried holds no object, which is what a client reading it back finds.
        let name = manifest["metadata"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let read = read_autoscaler(&config, case, &name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused manifest leaves no object under {name:?}, got {read:?}"
        );
    }

    // THE BOUNDS AT THEIR EDGES: an upper bound equal to the lower one, and one at
    // the most replicas a workload of this cluster runs, are both admitted.
    for (case, minimum, maximum) in [
        ("an upper bound equal to the lower one", 1, 1),
        (
            "an upper bound at the most replicas a workload runs",
            1,
            MAX_REPLICAS_PER_WORKLOAD,
        ),
    ] {
        let name = format!("hpa-bound-{maximum}");
        let created = dial(
            &config,
            case,
            "POST",
            &autoscalers_path(),
            Some(&autoscaler(
                &name,
                "web",
                Some(minimum),
                Some(maximum),
                vec![cpu_metric.clone()],
            )),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 Created, got {created:?}"
        );
        assert_eq!(
            created.body["spec"]["maxReplicas"],
            json!(maximum),
            "case {case:?}: the stored spec carries the bound it was created with, got {created:?}"
        );
        let deleted = dial(
            &config,
            case,
            "DELETE",
            &format!("{}/{name}", autoscalers_path()),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: the autoscaler must be given up, got {deleted:?}"
        );
    }

    // THE ROUND TRIP: a created autoscaler reads back on its own path and in the
    // collection, carries the lower bound the server fills in for a manifest that
    // names none, takes a replacement of its bounds, and is gone once deleted.
    let created = dial(
        &config,
        "the round trip",
        "POST",
        &autoscalers_path(),
        Some(&autoscaler("web-hpa", "web", None, Some(4), vec![cpu_metric.clone()])),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case the round trip: expected 201 Created, got {created:?}"
    );
    assert_eq!(
        created.body["kind"],
        json!("HorizontalPodAutoscaler"),
        "case the round trip: the answer is the stored object, got {created:?}"
    );
    assert_eq!(
        created.body["apiVersion"],
        json!("autoscaling/v2"),
        "case the round trip: the object carries its group version, got {created:?}"
    );
    assert_eq!(
        created.body["spec"]["minReplicas"],
        json!(1),
        "case the round trip: the server fills in the lower bound, got {created:?}"
    );
    assert_eq!(
        created.body["spec"]["metrics"][0]["resource"]["name"],
        json!("cpu"),
        "case the round trip: the metrics are stored as submitted, got {created:?}"
    );

    let read = read_autoscaler(&config, "the round trip", "web-hpa").await;
    assert_eq!(
        read.status, 200,
        "case the round trip: the object must read back, got {read:?}"
    );
    assert_eq!(
        read.body["metadata"]["uid"], created.body["metadata"]["uid"],
        "case the round trip: the read reports the object the create minted, got {read:?}"
    );

    let listed = dial(&config, "the round trip", "GET", &autoscalers_path(), None).await;
    assert_eq!(
        listed.status, 200,
        "case the round trip: the collection must be served, got {listed:?}"
    );
    assert_eq!(
        listed.body["kind"],
        json!("HorizontalPodAutoscalerList"),
        "case the round trip: the collection is a list of the kind, got {listed:?}"
    );
    assert!(
        listed.body["items"]
            .as_array()
            .is_some_and(|items| items
                .iter()
                .any(|item| item["metadata"]["name"] == json!("web-hpa"))),
        "case the round trip: the collection carries the object, got {listed:?}"
    );

    let replaced = dial(
        &config,
        "the round trip",
        "PUT",
        &format!("{}/web-hpa", autoscalers_path()),
        Some(&autoscaler(
            "web-hpa",
            "web",
            Some(2),
            Some(6),
            vec![cpu_metric.clone()],
        )),
    )
    .await;
    assert_eq!(
        replaced.status, 200,
        "case the round trip: the replacement must be served, got {replaced:?}"
    );
    assert_eq!(
        replaced.body["spec"]["maxReplicas"],
        json!(6),
        "case the round trip: the replaced bounds read back, got {replaced:?}"
    );

    let deleted = dial(
        &config,
        "the round trip",
        "DELETE",
        &format!("{}/web-hpa", autoscalers_path()),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case the round trip: the delete must be served, got {deleted:?}"
    );
    let gone = read_autoscaler(&config, "the round trip", "web-hpa").await;
    assert_eq!(
        gone.status, 404,
        "case the round trip: a deleted autoscaler is gone, got {gone:?}"
    );
    assert_eq!(
        gone.body["message"],
        // Outside the core group the API server names the resource by its group, the
        // way apimachinery renders a qualified resource.
        json!("horizontalpodautoscalers.autoscaling \"web-hpa\" not found"),
        "case the round trip: the not-found Status names what was addressed, got {gone:?}"
    );
}

#[tokio::test]
async fn an_autoscaler_holds_its_target_at_the_count_the_measurement_computes() {
    let (_router, _engine, config) = cluster_with_nodes("hpa-scaling").await;

    // (the case, the resource measured, the kind of target, its value, the lower
    // bound, the upper bound, the count the target settles at) — the measurement is
    // the whole of the request a running pod's containers hold, so a target under
    // what they hold scales the workload out to the upper bound, one at it leaves
    // the count alone, and one above it holds the workload at the lower bound.
    let rows: [(&str, &str, &str, Value, u64, u64, u64); 7] = [
        (
            "a CPU share under what the pods hold",
            "cpu",
            "Utilization",
            json!(50),
            1,
            4,
            4,
        ),
        (
            "a CPU share at what the pods hold",
            "cpu",
            "Utilization",
            json!(100),
            1,
            4,
            1,
        ),
        (
            // Within the tolerance the autoscaler is published with, so the
            // divergence asks for no move at all.
            "a CPU share within the tolerance of what the pods hold",
            "cpu",
            "Utilization",
            json!(95),
            1,
            4,
            1,
        ),
        (
            "a CPU share above what the pods hold",
            "cpu",
            "Utilization",
            json!(200),
            2,
            6,
            2,
        ),
        (
            "a memory share under what the pods hold",
            "memory",
            "Utilization",
            json!(50),
            1,
            3,
            3,
        ),
        (
            "a CPU quantity per pod under what one pod holds",
            "cpu",
            "AverageValue",
            json!("50m"),
            1,
            4,
            4,
        ),
        (
            "a CPU quantity per pod above what one pod holds",
            "cpu",
            "AverageValue",
            json!("500m"),
            1,
            4,
            1,
        ),
    ];
    for (index, (case, resource, target_type, value, minimum, maximum, settles)) in
        rows.into_iter().enumerate()
    {
        let target = format!("web-{index}");
        let name = format!("{target}-hpa");
        let created = create_deployment(&config, case, &target, true).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the target Deployment must be created, got {created:?}"
        );
        let created = dial(
            &config,
            case,
            "POST",
            &autoscalers_path(),
            Some(&autoscaler(
                &name,
                &target,
                Some(minimum),
                Some(maximum),
                vec![resource_metric(resource, target_type, value)],
            )),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 Created, got {created:?}"
        );

        // The cluster has MEASURED the target's pods first: the autoscaler reports
        // the share of their request they hold, which is all of it while their
        // containers run.
        let measured = autoscaler_until(
            &config,
            case,
            &name,
            "the cluster to report what the target's pods hold",
            |read| {
                read.body["status"]["currentMetrics"][0]["resource"]["current"]
                    ["averageUtilization"]
                    == json!(100)
            },
        )
        .await;
        assert_eq!(
            measured.body["status"]["currentMetrics"][0]["resource"]["name"],
            json!(resource),
            "case {case:?}: the metric names the resource it measured, got {measured:?}"
        );
        let active = condition(&measured, "ScalingActive")
            .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {measured:?}"));
        assert_eq!(
            active["status"],
            json!("True"),
            "case {case:?}: a measured metric leaves the autoscaler active, got {active:?}"
        );
        assert_eq!(
            active["reason"],
            json!("ValidMetricFound"),
            "case {case:?}: expected the reason of a metric that was found, got {active:?}"
        );

        // And then it holds the target at the count the algorithm computes, under
        // the `ScalingLimited` reason the bound that held it carries.
        //
        // Both are polled for together: the count REACHES an upper bound one sync
        // before the recommendation that overshoots it does — the sync that first
        // reports the bound as the count is the one whose recommendation was still
        // inside the bounds — so a read taken on the first answer carrying the
        // count can legitimately still carry `DesiredWithinRange`. Waiting for the
        // pair is waiting for the controller to settle, not relaxing what it must
        // settle on.
        let expected = match settles {
            settles if settles == maximum && maximum > minimum => json!("TooManyReplicas"),
            settles if settles == minimum && minimum > 1 => json!("TooFewReplicas"),
            _ => json!("DesiredWithinRange"),
        };
        let settled = autoscaler_until(
            &config,
            case,
            &name,
            &format!("the autoscaler to settle at {settles} replicas under {expected}"),
            |read| {
                read.body["status"]["desiredReplicas"] == json!(settles)
                    && read.body["status"]["currentReplicas"] == json!(settles)
                    && condition(read, "ScalingLimited")
                        .is_some_and(|limited| limited["reason"] == expected)
            },
        )
        .await;
        assert_eq!(
            deployment_replicas(&config, case, &target).await,
            json!(settles),
            "case {case:?}: the count is written to the target, got {settled:?}"
        );
        // BACKED by the pods: the replicas the count asks for are pods of the
        // namespace, not a number on the object.
        let mut counted = pod_count(&config, case, &target).await;
        let deadline = Instant::now() + DEADLINE;
        while counted != usize::try_from(settles).unwrap_or_default() {
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {settles} pods of {target:?}, got {counted}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
            counted = pod_count(&config, case, &target).await;
        }
        let limited = condition(&settled, "ScalingLimited")
            .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {settled:?}"));
        assert_eq!(
            limited["reason"], expected,
            "case {case:?}: expected the bound that held the count, got {limited:?}"
        );
    }
}

#[tokio::test]
async fn an_autoscaler_scales_its_target_back_in_when_its_pods_stop_holding_the_request() {
    let case = "the load stops";
    let (_router, _engine, config) = cluster_with_nodes("hpa-scale-in").await;
    let created = create_deployment(&config, case, "web", true).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the target Deployment must be created, got {created:?}"
    );
    let created = dial(
        &config,
        case,
        "POST",
        &autoscalers_path(),
        Some(&autoscaler(
            "web-hpa",
            "web",
            Some(1),
            Some(4),
            vec![resource_metric("cpu", "Utilization", json!(50))],
        )),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created, got {created:?}"
    );

    // OUT, while the target's containers run and hold the CPU they asked for.
    let scaled_out = autoscaler_until(
        &config,
        case,
        "web-hpa",
        "the autoscaler to scale the target out to its upper bound",
        |read| read.body["status"]["currentReplicas"] == json!(4),
    )
    .await;
    assert!(
        scaled_out.body["status"]["lastScaleTime"].is_string(),
        "case {case:?}: a scale is reported with the instant it was taken at, got {scaled_out:?}"
    );

    // THE LOAD STOPS: the target's containers end rather than keeping their
    // reservation, which is what the cluster measures as holding nothing.
    let replaced = dial(
        &config,
        case,
        "PUT",
        &format!("{}/web", deployments_path()),
        Some(&deployment("web", false)),
    )
    .await;
    assert_eq!(
        replaced.status, 200,
        "case {case:?}: the replacement must be served, got {replaced:?}"
    );

    // AND BACK IN, to the lower bound: nothing is held, so the algorithm asks for
    // nothing and the bound the object states is what is left.
    let scaled_in = autoscaler_until(
        &config,
        case,
        "web-hpa",
        "the autoscaler to measure nothing and scale the target back in to its lower bound",
        |read| {
            read.body["status"]["currentMetrics"][0]["resource"]["current"]["averageUtilization"]
                == json!(0)
                && read.body["status"]["currentReplicas"] == json!(1)
                && read.body["status"]["desiredReplicas"] == json!(1)
        },
    )
    .await;
    assert_eq!(
        scaled_in.body["status"]["currentMetrics"][0]["resource"]["current"]["averageValue"],
        json!("0"),
        "case {case:?}: pods that hold nothing measure nothing, got {scaled_in:?}"
    );
    assert_eq!(
        deployment_replicas(&config, case, "web").await,
        json!(1),
        "case {case:?}: the count is written back to the target, got {scaled_in:?}"
    );
}

#[tokio::test]
async fn an_autoscaler_reports_a_target_it_cannot_measure_or_cannot_reach() {
    let (_router, _engine, config) = cluster_with_nodes("hpa-unmeasurable").await;

    // A target whose container declares no request for the resource: there is no
    // utilisation to compute for it, so the autoscaler reports that it cannot and
    // the target keeps the count it stands at.
    let without_request = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": "web" },
        "spec": {
            "replicas": 2,
            "selector": { "matchLabels": { "app": "web" } },
            "template": {
                "metadata": { "labels": { "app": "web" } },
                "spec": {
                    "restartPolicy": "Always",
                    "containers": [{
                        "name": CONTAINER,
                        "image": IMAGE,
                        "command": RUNNING_PROGRAM,
                    }],
                },
            },
        },
    });
    let case = "a target that declares no CPU request";
    let created = dial(
        &config,
        case,
        "POST",
        &deployments_path(),
        Some(&without_request),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the target Deployment must be created, got {created:?}"
    );
    let created = dial(
        &config,
        case,
        "POST",
        &autoscalers_path(),
        Some(&autoscaler(
            "web-hpa",
            "web",
            Some(1),
            Some(4),
            vec![resource_metric("cpu", "Utilization", json!(50))],
        )),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created, got {created:?}"
    );
    let read = autoscaler_until(
        &config,
        case,
        "web-hpa",
        "the autoscaler to report that it cannot compute a count",
        |read| condition(read, "ScalingActive").is_some(),
    )
    .await;
    let active = condition(&read, "ScalingActive")
        .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {read:?}"));
    assert_eq!(
        active["status"],
        json!("False"),
        "case {case:?}: an autoscaler that cannot compute a count is not active, got {active:?}"
    );
    assert_eq!(
        active["reason"],
        json!("FailedGetResourceMetric"),
        "case {case:?}: expected the reason of a metric that could not be got, got {active:?}"
    );
    let message = active["message"].as_str().unwrap_or_default().to_string();
    assert!(
        message.starts_with(
            "the HPA was unable to compute the replica count: failed to get cpu utilization: \
             missing request for cpu in container web of Pod web-"
        ),
        "case {case:?}: the sentence names the container and the pod it could not compute for, \
         got {message:?}"
    );
    assert_eq!(
        read.body["status"]["currentMetrics"],
        Value::Null,
        "case {case:?}: nothing was measured, so nothing is reported as measured, got {read:?}"
    );
    assert_eq!(
        deployment_replicas(&config, case, "web").await,
        json!(2),
        "case {case:?}: a target nothing could be measured for keeps its count, got {read:?}"
    );

    // A REQUEST THAT RESERVES NOTHING, over the forms a quantity can be written in:
    // a quantity of none, one below none, and one far larger than anything a cluster
    // holds. None of them is a share the controller can compute a utilisation as, so
    // each is reported the same way as a container that declares no request at all,
    // and the target keeps its count.
    for (case, request) in [
        ("a request of no CPU at all", "0"),
        ("a request below none", "-2e33"),
        ("a request far larger than the cluster", "9e30"),
    ] {
        let target = format!("web-{}", request.replace(['-', '.'], ""));
        let name = format!("{target}-hpa");
        let mut manifest = without_request.clone();
        manifest["metadata"]["name"] = json!(target);
        manifest["spec"]["selector"]["matchLabels"]["app"] = json!(target);
        manifest["spec"]["template"]["metadata"]["labels"]["app"] = json!(target);
        manifest["spec"]["template"]["spec"]["containers"][0]["resources"] =
            json!({ "requests": { "cpu": request } });
        let created = dial(&config, case, "POST", &deployments_path(), Some(&manifest)).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the target Deployment must be created, got {created:?}"
        );
        let created = dial(
            &config,
            case,
            "POST",
            &autoscalers_path(),
            Some(&autoscaler(
                &name,
                &target,
                Some(1),
                Some(4),
                vec![resource_metric("cpu", "Utilization", json!(50))],
            )),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 Created, got {created:?}"
        );
        let read = autoscaler_until(
            &config,
            case,
            &name,
            "the autoscaler to report what it could compute",
            |read| condition(read, "ScalingActive").is_some(),
        )
        .await;
        let active = condition(&read, "ScalingActive")
            .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {read:?}"));
        // A request far larger than the cluster is still a request: the pods hold all
        // of it, so it is measured, and the count the algorithm computes is the one
        // the bounds admit. The two that reserve nothing are not measurable at all.
        let measurable = request == "9e30";
        assert_eq!(
            active["status"],
            json!(if measurable { "True" } else { "False" }),
            "case {case:?}: expected the autoscaler to {}, got {active:?}",
            if measurable {
                "compute a count"
            } else {
                "report that it cannot compute a count"
            }
        );
        if !measurable {
            assert_eq!(
                active["reason"],
                json!("FailedGetResourceMetric"),
                "case {case:?}: expected the reason of a metric that could not be got, got \
                 {active:?}"
            );
            assert_eq!(
                deployment_replicas(&config, case, &target).await,
                json!(2),
                "case {case:?}: a target nothing could be measured for keeps its count, got \
                 {read:?}"
            );
        }
    }

    // A target the cluster cannot reach at all: the autoscaler reports that it could
    // not read the target's scale, and scales nothing.
    let case = "a target the cluster does not hold";
    let created = dial(
        &config,
        case,
        "POST",
        &autoscalers_path(),
        Some(&autoscaler(
            "missing-hpa",
            "absent",
            Some(1),
            Some(4),
            vec![resource_metric("cpu", "Utilization", json!(50))],
        )),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: an autoscaler naming a target that is not there is admitted, got \
         {created:?}"
    );
    let read = autoscaler_until(
        &config,
        case,
        "missing-hpa",
        "the autoscaler to report that it could not read the target's scale",
        |read| condition(read, "AbleToScale").is_some(),
    )
    .await;
    let able = condition(&read, "AbleToScale")
        .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {read:?}"));
    assert_eq!(
        able["status"],
        json!("False"),
        "case {case:?}: a target that cannot be read leaves the autoscaler unable, got {able:?}"
    );
    assert_eq!(
        able["reason"],
        json!("FailedGetScale"),
        "case {case:?}: expected the reason of a scale that could not be got, got {able:?}"
    );
    assert_eq!(
        able["message"],
        json!(
            "the HPA controller was unable to get the target's current scale: \
             deployments/scale.apps \"absent\" not found"
        ),
        "case {case:?}: the sentence names the target it could not read, got {able:?}"
    );

    // A kind this cluster has no scale for at all: a DaemonSet runs one pod per node
    // rather than a count, so there is no scale to read.
    let case = "a kind the cluster has no scale for";
    let created = dial(
        &config,
        case,
        "POST",
        &autoscalers_path(),
        Some(&json!({
            "apiVersion": "autoscaling/v2",
            "kind": "HorizontalPodAutoscaler",
            "metadata": { "name": "daemon-hpa" },
            "spec": {
                "scaleTargetRef": { "apiVersion": "apps/v1", "kind": "DaemonSet", "name": "agent" },
                "minReplicas": 1,
                "maxReplicas": 4,
                "metrics": [resource_metric("cpu", "Utilization", json!(50))],
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the object is admitted, got {created:?}"
    );
    let read = autoscaler_until(
        &config,
        case,
        "daemon-hpa",
        "the autoscaler to report that there is no such scale",
        |read| condition(read, "AbleToScale").is_some(),
    )
    .await;
    let able = condition(&read, "AbleToScale")
        .unwrap_or_else(|| panic!("case {case:?}: expected conditions, got {read:?}"));
    assert_eq!(
        able["message"],
        json!(
            "the HPA controller was unable to get the target's current scale: no matches for \
             kind \"DaemonSet\" in group \"apps\""
        ),
        "case {case:?}: the sentence names the kind it has no scale for, got {able:?}"
    );
}

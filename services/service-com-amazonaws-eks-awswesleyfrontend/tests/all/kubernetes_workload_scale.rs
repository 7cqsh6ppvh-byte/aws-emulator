// SPDX-License-Identifier: CC0-1.0

//! The `scale` SUBRESOURCE of an `apps/v1` workload: the one representation of its
//! replica count a client reads and writes.
//!
//! The RULE under test: a workload that has a replica count serves that count as a
//! `Scale` object under its own path — `spec.replicas` is the count it is to run and
//! `status.replicas` the count it does run — and a write to that path IS the scale:
//! the workload converges onto the count the write names, so the pods it runs and
//! what it reports in its own `status` move with it. A workload that has no replica
//! count of its own (a DaemonSet, which runs one pod per node) has no such path at
//! all.
//!
//! This is the path `kubectl scale` drives: it reads the scale and then writes the
//! new count as a MERGE PATCH of the one member, so both the patch and the
//! replacing write of the whole object are rows of the table.
//!
//! The suites drive the rule over a TABLE whose rows differ along what it
//! generalises over: the resource (a Deployment, which runs its replicas through a
//! ReplicaSet, and a ReplicaSet, which runs them itself), the direction of the move
//! (up, down, to zero and to the same count again), and the verb the client writes
//! with (the merge patch and the replacing write). The refusals are driven over a
//! table too, and each row asserts the workload was left at the count it stood at.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and
//! the cluster and its nodes come from `kubernetes_cluster_resources.rs`.

use std::time::{Duration, Instant};

use serde_json::json;
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_workloads::MAX_REPLICAS_PER_WORKLOAD;

use crate::kubernetes_api::{dial, dial_as, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own, and nothing here measures elapsed
/// time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often the condition is looked at again while waiting for it.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace Kubernetes creates with a cluster, which every case runs in.
const NAMESPACE: &str = "default";

/// The media type `kubectl scale` states when it writes the new count: a patch of
/// the members it changes.
const MERGE_PATCH_MEDIA_TYPE: &str = "application/merge-patch+json";

/// The collection path of one resource of the group.
fn apps_path(resource: &str) -> String {
    format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}")
}

/// One workload's own path.
fn workload_path(resource: &str, name: &str) -> String {
    format!("{}/{name}", apps_path(resource))
}

/// One workload's `scale` path.
fn scale_path(resource: &str, name: &str) -> String {
    format!("{}/scale", workload_path(resource, name))
}

/// A manifest for the workload of kind `kind` named `name`, running `replicas`
/// replicas of one container.
fn workload(kind: &str, name: &str, replicas: u64) -> serde_json::Value {
    let labels = json!({ "app": name });
    json!({
        "apiVersion": "apps/v1",
        "kind": kind,
        "metadata": { "name": name },
        "spec": {
            "replicas": replicas,
            "selector": { "matchLabels": labels },
            "template": {
                "metadata": { "labels": labels },
                "spec": {
                    "containers": [{
                        "name": "web",
                        "image": "public.ecr.aws/docker/library/nginx:1.27",
                    }],
                },
            },
        },
    })
}

/// A cluster with one node group whose two instances have joined, which is where the
/// replicas of these cases are placed.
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

/// The pods of the namespace whose name starts with `<workload>-`: the pods the
/// workload runs.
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
        .map(|items| {
            items
                .iter()
                .filter(|pod| {
                    pod["metadata"]["name"]
                        .as_str()
                        .is_some_and(|name| name.starts_with(&format!("{workload}-")))
                })
                .count()
        })
        .unwrap_or_default()
}

/// Poll the workload's pods until the namespace holds `expected` of them, which is
/// the convergence the scale asked for. The wait is for the CONDITION, so a loaded
/// host only makes it slower.
async fn pods_converge(config: &Kubeconfig, case: &str, workload: &str, expected: usize) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = pod_count(config, case, workload).await;
        if held == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the workload must converge onto {expected} pods, got {held}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The scale of one workload, as a client reads it.
async fn read_scale(config: &Kubeconfig, case: &str, resource: &str, name: &str) -> ApiAnswer {
    dial(config, case, "GET", &scale_path(resource, name), None).await
}

/// RULE: a workload's scale is READ under its own path, reporting the count it is to
/// run beside the count it does run and the selector its replicas match.
#[tokio::test]
async fn a_workloads_scale_reports_the_count_it_runs() {
    let cluster = "scale-read";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;

    // (the case, the resource, its kind, the replica count it is created with) — a
    // Deployment runs its replicas through a ReplicaSet and a ReplicaSet runs them
    // itself, so both are rows.
    let rows: [(&str, &str, &str, u64); 3] = [
        ("a Deployment of one replica", "deployments", "Deployment", 1),
        (
            "a Deployment of several replicas",
            "deployments",
            "Deployment",
            3,
        ),
        ("a ReplicaSet", "replicasets", "ReplicaSet", 2),
    ];
    for (index, (case, resource, kind, replicas)) in rows.into_iter().enumerate() {
        let name = format!("read-{index}");
        let created = dial(
            &config,
            case,
            "POST",
            &apps_path(resource),
            Some(&workload(kind, &name, replicas)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 from the create, got {created:?}"
        );
        pods_converge(&config, case, &name, replicas as usize).await;

        let scale = read_scale(&config, case, resource, &name).await;
        assert_eq!(
            scale.status, 200,
            "case {case:?}: the scale subresource must be served, got {scale:?}"
        );
        assert_eq!(
            scale.body["kind"],
            json!("Scale"),
            "case {case:?}: the object is a Scale, got {scale:?}"
        );
        assert_eq!(
            scale.body["apiVersion"],
            json!("autoscaling/v1"),
            "case {case:?}: a Scale carries the autoscaling group version, got {scale:?}"
        );
        assert_eq!(
            scale.body["metadata"]["name"],
            json!(name),
            "case {case:?}: the scale is named after the workload, got {scale:?}"
        );
        assert_eq!(
            scale.body["metadata"]["namespace"],
            json!(NAMESPACE),
            "case {case:?}: the scale is in the workload's namespace, got {scale:?}"
        );
        assert_eq!(
            scale.body["spec"]["replicas"],
            json!(replicas),
            "case {case:?}: spec.replicas is the count it is to run, got {scale:?}"
        );
        assert_eq!(
            scale.body["status"]["replicas"],
            json!(replicas),
            "case {case:?}: status.replicas is the count it does run, got {scale:?}"
        );
        assert_eq!(
            scale.body["status"]["selector"],
            json!(format!("app={name}")),
            "case {case:?}: the selector is reported in its string form, got {scale:?}"
        );
    }
}

/// RULE: a WRITE to the scale is the scale — whichever verb a client writes it with,
/// the workload converges onto the count and reports it everywhere.
#[tokio::test]
async fn writing_the_scale_converges_the_workload_onto_the_count() {
    let cluster = "scale-write";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;

    // (the case, the verb and media type the client writes with, the count it moves
    // to) — the rows walk one workload up, down, to the same count again and to
    // zero, because the rule is about the count the write names rather than about
    // the direction.
    let rows: [(&str, &str, u64); 5] = [
        ("up, as a merge patch", "PATCH", 3),
        ("up again, as a replacing write", "PUT", 4),
        ("down, as a merge patch", "PATCH", 2),
        ("to the count it already stands at", "PATCH", 2),
        ("to none at all", "PUT", 0),
    ];
    let name = "scaled";
    let created = dial(
        &config,
        "setup",
        "POST",
        &apps_path("deployments"),
        Some(&workload("Deployment", name, 1)),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: expected 201 from the create, got {created:?}"
    );
    pods_converge(&config, "setup", name, 1).await;

    // The generation the workload stands at and the count it stands at, carried
    // from row to row: the generation rises exactly on a write that changes the
    // spec.
    let created_read = dial(&config, "setup", "GET", &workload_path("deployments", name), None).await;
    let mut generations = created_read.body["metadata"]["generation"]
        .as_u64()
        .unwrap_or_else(|| panic!("setup: a created workload carries a generation, got {created_read:?}"));
    let mut stood_at: u64 = 1;

    for (case, method, replicas) in rows {
        let (content_type, body) = match method {
            "PATCH" => (
                MERGE_PATCH_MEDIA_TYPE,
                json!({ "spec": { "replicas": replicas } }),
            ),
            _ => (
                "application/json",
                json!({
                    "kind": "Scale",
                    "apiVersion": "autoscaling/v1",
                    "metadata": { "name": name, "namespace": NAMESPACE },
                    "spec": { "replicas": replicas },
                }),
            ),
        };
        let written = dial_as(
            &config,
            case,
            method,
            &scale_path("deployments", name),
            content_type,
            Some(&body),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: expected 200 from the write, got {written:?}"
        );
        assert_eq!(
            written.body["spec"]["replicas"],
            json!(replicas),
            "case {case:?}: the answer reports the count that was written, got {written:?}"
        );

        // The pods are the backing of that count: the workload really runs them.
        pods_converge(&config, case, name, replicas as usize).await;
        let scale = read_scale(&config, case, "deployments", name).await;
        assert_eq!(
            scale.body["spec"]["replicas"],
            json!(replicas),
            "case {case:?}: a later read reports the written count, got {scale:?}"
        );
        assert_eq!(
            scale.body["status"]["replicas"],
            json!(replicas),
            "case {case:?}: status.replicas counts the pods it runs, got {scale:?}"
        );
        // ...and the workload's OWN representation reports the same count, because
        // there is one replica count rather than two.
        let read = dial(
            &config,
            case,
            "GET",
            &workload_path("deployments", name),
            None,
        )
        .await;
        assert_eq!(
            read.body["spec"]["replicas"],
            json!(replicas),
            "case {case:?}: the workload's own spec carries the written count, got {read:?}"
        );
        assert_eq!(
            read.body["status"]["replicas"],
            // An optional count of a workload's status is left out while it is zero,
            // the way the API server renders one: a Deployment scaled to none
            // reports no `replicas` at all.
            if replicas == 0 {
                serde_json::Value::Null
            } else {
                json!(replicas)
            },
            "case {case:?}: the workload's own status counts the same pods, got {read:?}"
        );
        // THE GENERATION of the spec the write made, which is the one the cluster
        // reports as observed: a client that scaled a workload waits for the two to
        // agree before it reads the status as the status of its own write. A write
        // that moved the count is a new generation; one that stored the count it
        // already stood at is not.
        let generation = read.body["metadata"]["generation"].as_u64().unwrap_or_else(|| {
            panic!("case {case:?}: a workload carries the generation of its spec, got {read:?}")
        });
        assert_eq!(
            read.body["status"]["observedGeneration"],
            json!(generation),
            "case {case:?}: the status reports the generation it was computed from, got {read:?}"
        );
        assert_eq!(
            generation,
            if replicas == stood_at { generations } else { generations + 1 },
            "case {case:?}: expected the generation to rise only on a write that changes the \
             spec, got {read:?}"
        );
        generations = generation;
        stood_at = replicas;
    }
}

/// RULE: a scale this server cannot store is refused, and the workload is left at
/// the count it stood at.
#[tokio::test]
async fn a_scale_the_server_cannot_store_is_refused_and_changes_nothing() {
    let cluster = "scale-refusals";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;

    let name = "guarded";
    let created = dial(
        &config,
        "setup",
        "POST",
        &apps_path("deployments"),
        Some(&workload("Deployment", name, 2)),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: expected 201 from the create, got {created:?}"
    );
    pods_converge(&config, "setup", name, 2).await;
    let stored = read_scale(&config, "setup", "deployments", name).await;
    let revision = stored.body["metadata"]["resourceVersion"].clone();

    // (the case, the verb, the media type, the body, the status it is refused with)
    // — one row per way a scale cannot be stored.
    let rows: [(&str, &str, &str, serde_json::Value, u16); 5] = [
        (
            "a count past the ceiling the store holds",
            "PATCH",
            MERGE_PATCH_MEDIA_TYPE,
            json!({ "spec": { "replicas": MAX_REPLICAS_PER_WORKLOAD + 1 } }),
            422,
        ),
        (
            "a negative count",
            "PATCH",
            MERGE_PATCH_MEDIA_TYPE,
            json!({ "spec": { "replicas": -1 } }),
            422,
        ),
        (
            "a count that is not a number at all",
            "PATCH",
            MERGE_PATCH_MEDIA_TYPE,
            json!({ "spec": { "replicas": "three" } }),
            422,
        ),
        (
            "a patch written in a media type this server does not read",
            "PATCH",
            "application/json-patch+json",
            json!([{ "op": "replace", "path": "/spec/replicas", "value": 3 }]),
            415,
        ),
        (
            "a revision the workload has moved on from",
            "PUT",
            "application/json",
            json!({
                "kind": "Scale",
                "apiVersion": "autoscaling/v1",
                "metadata": { "name": name, "namespace": NAMESPACE, "resourceVersion": "1" },
                "spec": { "replicas": 5 },
            }),
            409,
        ),
    ];
    for (case, method, content_type, body, expected) in rows {
        let answer = dial_as(
            &config,
            case,
            method,
            &scale_path("deployments", name),
            content_type,
            Some(&body),
        )
        .await;
        assert_eq!(
            answer.status, expected,
            "case {case:?}: expected HTTP {expected}, got {answer:?}"
        );
        let scale = read_scale(&config, case, "deployments", name).await;
        assert_eq!(
            scale.body["spec"]["replicas"],
            json!(2),
            "case {case:?}: a refused write leaves the count as it was, got {scale:?}"
        );
        assert_eq!(
            scale.body["metadata"]["resourceVersion"], revision,
            "case {case:?}: a refused write stores nothing, so the revision stands, got {scale:?}"
        );
        assert_eq!(
            pod_count(&config, case, name).await,
            2,
            "case {case:?}: a refused write leaves the pods it runs alone"
        );
    }
}

/// RULE: the scale is a path of the resources that HAVE a replica count. A DaemonSet
/// runs one pod per node, so it has none — and the group's discovery document names
/// exactly the subresources this server serves.
#[tokio::test]
async fn only_a_workload_with_a_replica_count_has_a_scale() {
    let cluster = "scale-surface";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;

    let daemon_set = json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": { "name": "agent" },
        "spec": {
            "selector": { "matchLabels": { "app": "agent" } },
            "template": {
                "metadata": { "labels": { "app": "agent" } },
                "spec": {
                    "containers": [{
                        "name": "agent",
                        "image": "public.ecr.aws/docker/library/busybox:1.36",
                    }],
                },
            },
        },
    });
    let created = dial(
        &config,
        "a DaemonSet",
        "POST",
        &apps_path("daemonsets"),
        Some(&daemon_set),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: expected 201 from the DaemonSet create, got {created:?}"
    );
    let scale = read_scale(&config, "a DaemonSet", "daemonsets", "agent").await;
    assert_eq!(
        scale.status, 404,
        "case \"a DaemonSet\": a workload with no replica count has no scale path, got {scale:?}"
    );

    // The resource list is what a client resolves a subresource against before it
    // addresses one: it names the scale of exactly the resources that serve it.
    let resources = dial(&config, "the apps resources", "GET", "/apis/apps/v1", None).await;
    assert_eq!(
        resources.status, 200,
        "the group's resource list must be served, got {resources:?}"
    );
    let rows = resources.body["resources"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // (the subresource a client addresses, whether this server serves it)
    for (name, served) in [
        ("deployments/scale", true),
        ("replicasets/scale", true),
        ("daemonsets/scale", false),
    ] {
        let found = rows.iter().find(|row| row["name"] == json!(name));
        assert_eq!(
            found.is_some(),
            served,
            "case {name:?}: expected the list to {} name it, got {resources:?}",
            if served { "" } else { "not " }
        );
        if let Some(row) = found {
            assert_eq!(
                row["kind"],
                json!("Scale"),
                "case {name:?}: the subresource's kind is Scale, got {row:?}"
            );
            for verb in ["get", "patch", "update"] {
                assert!(
                    row["verbs"]
                        .as_array()
                        .is_some_and(|verbs| verbs.contains(&json!(verb))),
                    "case {name:?}: expected the verb {verb:?}, got {row:?}"
                );
            }
        }
    }

    // A third segment that is no subresource of this group is no path at all.
    let unknown = dial(
        &config,
        "an unknown subresource",
        "GET",
        &format!("{}/status", workload_path("deployments", "agent")),
        None,
    )
    .await;
    assert_eq!(
        unknown.status, 404,
        "case \"an unknown subresource\": expected 404, got {unknown:?}"
    );
}

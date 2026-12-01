// SPDX-License-Identifier: CC0-1.0

//! The OWNER a pod of a cluster reports: the workload that runs it.
//!
//! The RULE under test: a pod a workload's convergence created reports that workload
//! in its `metadata.ownerReferences` as its CONTROLLER — "owner references ... tell
//! the control plane which objects depend on others", and the object a pod depends on
//! is the one whose convergence created it and whose delete takes it away. A
//! Deployment runs its pods through a ReplicaSet of its current revision, so such a
//! pod names that ReplicaSet and the ReplicaSet names the Deployment: that chain is
//! how a client walks from a pod to the workload it belongs to. A pod a client
//! created itself depends on nothing and reports no owner at all.
//!
//! The suite drives that over a TABLE whose rows differ along what the rule
//! generalises over: the workload the pod belongs to (a Deployment, which owns its
//! pods through a ReplicaSet, a DaemonSet, which runs them itself, and a ReplicaSet a
//! client created itself), and a pod that belongs to no workload.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and
//! the cluster and its nodes come from `kubernetes_cluster_resources.rs`.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::kubernetes_api::{dial, Kubeconfig};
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

/// A workload manifest of kind `kind` named `name`, running one container.
fn workload(kind: &str, name: &str) -> serde_json::Value {
    let labels = json!({ "app": name });
    let mut spec = json!({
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
    });
    // A workload that runs one pod per node has no replica count of its own.
    if kind != "DaemonSet" {
        spec["replicas"] = json!(1);
    }
    json!({
        "apiVersion": "apps/v1",
        "kind": kind,
        "metadata": { "name": name },
        "spec": spec,
    })
}

/// The pods of the namespace whose name begins with `prefix`.
async fn pods_named(config: &Kubeconfig, case: &str, prefix: &str) -> Vec<serde_json::Value> {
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
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|pod| {
            pod["metadata"]["name"]
                .as_str()
                .is_some_and(|name| name.starts_with(prefix))
        })
        .cloned()
        .collect()
}

/// Poll until the namespace holds exactly one pod of `prefix`, and answer it.
async fn one_pod_of(config: &Kubeconfig, case: &str, prefix: &str) -> serde_json::Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = pods_named(config, case, prefix).await;
        if held.len() == 1 {
            return held[0].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one pod of {prefix:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a pod a workload runs names that workload as its controller owner, and the
/// chain from a Deployment's pod leads through the ReplicaSet of its revision.
#[tokio::test]
async fn a_pod_names_the_workload_that_runs_it_as_its_owner() {
    let cluster = "pod-owners";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "workers").await;
    register_nodes(
        &engine,
        cluster,
        "workers",
        &[instance(
            "i-0aaa1111aaa1111aa",
            "us-west-2a",
            "t3.medium",
            "10.0.1.11",
        )],
    );

    // (the case, the resource, the kind, the kind the pod's owner carries) — a
    // Deployment's pods belong to the ReplicaSet of its revision, and the other two
    // workloads run their pods themselves.
    let rows: [(&str, &str, &str, &str); 3] = [
        (
            "a Deployment, which runs its pods through a ReplicaSet",
            "deployments",
            "Deployment",
            "ReplicaSet",
        ),
        (
            "a DaemonSet, which runs one pod per node itself",
            "daemonsets",
            "DaemonSet",
            "DaemonSet",
        ),
        (
            "a ReplicaSet a client created itself",
            "replicasets",
            "ReplicaSet",
            "ReplicaSet",
        ),
    ];
    for (index, (case, resource, kind, owner_kind)) in rows.into_iter().enumerate() {
        let name = format!("owned-{index}");
        let created = dial(
            &config,
            case,
            "POST",
            &format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}"),
            Some(&workload(kind, &name)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 from the create, got {created:?}"
        );
        let pod = one_pod_of(&config, case, &format!("{name}-")).await;
        let owners = pod["metadata"]["ownerReferences"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            owners.len(),
            1,
            "case {case:?}: a pod a workload runs has exactly one owner, got {pod}"
        );
        let owner = owners[0].clone();
        assert_eq!(
            (
                owner["kind"].clone(),
                owner["apiVersion"].clone(),
                owner["controller"].clone(),
                owner["blockOwnerDeletion"].clone(),
            ),
            (json!(owner_kind), json!("apps/v1"), json!(true), json!(true)),
            "case {case:?}: the owner is the workload that manages the pod, got {owner}"
        );
        let owner_name = owner["name"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the owner is named, got {owner}"))
            .to_string();
        // THE OWNER REALLY EXISTS, and the uid the pod names is that object's.
        let read = dial(
            &config,
            case,
            "GET",
            &format!(
                "/apis/apps/v1/namespaces/{NAMESPACE}/{}/{owner_name}",
                format_args!("{}s", owner_kind.to_ascii_lowercase())
            ),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the owner the pod names must be an object the cluster holds, got \
             {read:?}"
        );
        assert_eq!(
            read.body["metadata"]["uid"], owner["uid"],
            "case {case:?}: the uid the pod names is the owner's own, got {read:?}"
        );
        // A DEPLOYMENT'S CHAIN: the ReplicaSet the pod names reports the Deployment
        // it is a revision of, so a client walks pod -> ReplicaSet -> Deployment.
        if kind == "Deployment" {
            let through = read.body["metadata"]["ownerReferences"][0].clone();
            assert_eq!(
                (through["kind"].clone(), through["name"].clone()),
                (json!("Deployment"), json!(name)),
                "case {case:?}: the ReplicaSet must report the Deployment it belongs to, got \
                 {read:?}"
            );
        }
    }

    // A POD A CLIENT CREATED ITSELF depends on no workload, so it names no owner.
    let bare = dial(
        &config,
        "a pod a client created itself",
        "POST",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        Some(&json!({
            "metadata": { "name": "unowned" },
            "spec": {
                "containers": [{
                    "name": "web",
                    "image": "public.ecr.aws/docker/library/nginx:1.27",
                }],
            },
        })),
    )
    .await;
    assert_eq!(
        bare.status, 201,
        "a pod of the namespace must be created, got {bare:?}"
    );
    let read = dial(
        &config,
        "a pod a client created itself",
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods/unowned"),
        None,
    )
    .await;
    assert!(
        read.body["metadata"]["ownerReferences"].is_null(),
        "a pod that belongs to no workload reports no owner, got {read:?}"
    );
}

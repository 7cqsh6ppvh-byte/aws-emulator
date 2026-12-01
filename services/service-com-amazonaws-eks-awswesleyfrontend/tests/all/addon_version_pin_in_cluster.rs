// SPDX-License-Identifier: CC0-1.0

//! The VERSION an add-on install pins, as the cluster's own Kubernetes API serves it.
//!
//! The RULE under test: **the version the control plane reports for an installed add-on
//! is the version running in the cluster. `CreateAddon` with an `addonVersion` the
//! published catalogue offers that cluster drives the add-on to `ACTIVE` with
//! `addon.addonVersion` equal to that pin, the in-cluster workload the add-on owns runs
//! the image tagged with it, and that workload's rollout converges over the nodes the
//! cluster holds — for a DaemonSet one pod per node, every one of them of the pinned
//! revision and ready, so `numberReady`, `updatedNumberScheduled` and
//! `desiredNumberScheduled` all equal the node count.**
//!
//! The rows differ along what the rule generalises over: which add-on is installed (one
//! Amazon EKS bootstraps into every cluster and one it does not), which `apps/v1`
//! resource the add-on's workload is (a DaemonSet that runs per node and a Deployment
//! that runs replicas), and whether the version pinned is the catalogue's default build
//! or another build it offers that cluster.
//!
//! The versions are read out of `DescribeAddonVersions` for the cluster's own Kubernetes
//! version rather than written here, so what is installed is a build the catalogue
//! really offers. Every wait is for a CONDITION, re-read until it holds or a generous
//! deadline passes; nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_lifecycle::{catalog_builds, catalog_default_version, create_addon, describe_addon};
use crate::kubernetes_api::{dial, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans these
/// cases wait out are the service's own, and nothing here measures elapsed time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace the add-ons of these rows are installed into.
const KUBE_SYSTEM: &str = "kube-system";

/// The status an installed add-on settles in.
const ACTIVE: &str = "ACTIVE";

/// One row: the add-on, the `apps/v1` resource its workload is, and the name that
/// workload carries in the add-on namespace.
///
/// SOURCE: what Amazon EKS documents each add-on as installing, which is also the table
/// the service derives the cluster's add-on workloads from.
const ROWS: [(&str, &str, &str); 3] = [
    // The add-on the issue cited: one Amazon EKS bootstraps into every cluster, so the
    // install TAKES OVER a workload that is already running.
    ("kube-proxy", "daemonsets", "kube-proxy"),
    // One it does not bootstrap, whose workload is a DaemonSet as well.
    ("eks-pod-identity-agent", "daemonsets", "eks-pod-identity-agent"),
    // And one whose workload is a Deployment, which runs replicas rather than one pod
    // per node.
    ("metrics-server", "deployments", "metrics-server"),
];

/// How many nodes the cluster of this suite holds, which is what a DaemonSet of it
/// converges over.
const NODES: u64 = 2;

/// The path one workload of the add-on namespace is addressed at.
fn workload_path(resource: &str, name: &str) -> String {
    format!("/apis/apps/v1/namespaces/{KUBE_SYSTEM}/{resource}/{name}")
}

/// One workload of the add-on namespace, read back over the published address.
async fn read_workload(config: &Kubeconfig, case: &str, resource: &str, name: &str) -> Value {
    let read = dial(config, case, "GET", &workload_path(resource, name), None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the add-on's workload must be served, got {read:?}"
    );
    read.body
}

/// The image the one container of `workload` runs.
fn workload_image(case: &str, workload: &Value) -> String {
    workload["spec"]["template"]["spec"]["containers"]
        .as_array()
        .and_then(|containers| containers.first())
        .and_then(|container| container["image"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: expected a container image, got {workload:?}"))
        .to_string()
}

/// The build to PIN for `addon` on `kubernetes_version`: a build the catalogue offers
/// that cluster which is not its default — and the default itself for an add-on that
/// offers only one, which is still a pin a client can ask for.
async fn pinned_build(
    router: &MultiServiceRouter,
    addon: &str,
    kubernetes_version: &str,
) -> (String, bool) {
    let default = catalog_default_version(router, addon, kubernetes_version)
        .await
        .unwrap_or_else(|| panic!("setup {addon:?}: the catalogue publishes a default build"));
    let offered = catalog_builds(router, addon, kubernetes_version).await;
    let other = offered
        .iter()
        .filter_map(|build| build["addonVersion"].as_str())
        .find(|version| *version != default.as_str())
        .map(str::to_string);
    match other {
        Some(version) => (version, false),
        None => (default, true),
    }
}

#[tokio::test]
async fn the_version_an_addon_install_pins_is_the_version_running_in_the_cluster() {
    let cluster = "addon-pin-cluster";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "workers").await;
    register_nodes(
        &engine,
        cluster,
        "workers",
        &[
            instance("i-0fff6666fff6666ff", "us-west-2a", "t3.medium", "10.0.6.11"),
            instance("i-0aaa7777aaa7777aa", "us-west-2b", "t3.medium", "10.0.7.12"),
        ],
    );
    let kubernetes_version = crate::addon_lifecycle::default_cluster_version(&router).await;

    for (addon, resource, workload) in ROWS {
        let (pinned, is_default) = pinned_build(&router, addon, &kubernetes_version).await;
        let case = format!("{addon} pinned to {pinned}{}", if is_default { " (its only build)" } else { "" });
        let case = case.as_str();

        let installed = create_addon(
            &router,
            cluster,
            &serde_json::json!({
                "addonName": addon,
                "addonVersion": pinned,
                // "OVERWRITE" is what a client asks for when the add-on's resources may
                // already be in the cluster, which is the case for a bootstrapped one.
                "resolveConflicts": "OVERWRITE",
            }),
        )
        .await;
        assert_eq!(
            installed.status, 200,
            "case {case:?}: a build the catalogue offers this cluster must install, got \
             {installed:?}"
        );
        assert_eq!(
            installed.body["addon"]["addonVersion"],
            serde_json::json!(pinned),
            "case {case:?}: the install echoes the version it pinned, got {installed:?}"
        );

        // The control plane settles the install, and what it then reports is the pin.
        let deadline = Instant::now() + DEADLINE;
        let described = loop {
            let described = describe_addon(&router, cluster, addon).await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: DescribeAddon must answer, got {described:?}"
            );
            if described.body["addon"]["status"] == serde_json::json!(ACTIVE) {
                break described;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the clock owes this install {ACTIVE}, got {described:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        assert_eq!(
            described.body["addon"]["addonVersion"],
            serde_json::json!(pinned),
            "case {case:?}: the version the control plane reports is the one pinned, got \
             {described:?}"
        );

        // And the cluster runs THAT version: the workload's image is tagged with it, and
        // its rollout converges over the nodes the cluster holds.
        let deadline = Instant::now() + DEADLINE;
        let converged = loop {
            let read = read_workload(&config, case, resource, workload).await;
            let image = workload_image(case, &read);
            let status = read["status"].clone();
            let rolled_out = if resource == "daemonsets" {
                status["desiredNumberScheduled"].as_u64() == Some(NODES)
                    && status["numberReady"].as_u64() == Some(NODES)
                    && status["updatedNumberScheduled"].as_u64() == Some(NODES)
            } else {
                let replicas = status["replicas"].as_u64().unwrap_or_default();
                replicas >= 1
                    && status["readyReplicas"].as_u64() == Some(replicas)
                    && status["updatedReplicas"].as_u64() == Some(replicas)
            };
            if image.ends_with(&format!(":{pinned}")) && rolled_out {
                break read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the image tagged with the pin and the rollout \
                 converged over {NODES} nodes, got image {image:?} and status {status:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        assert!(
            workload_image(case, &converged).contains("/eks/"),
            "case {case:?}: the add-on runs an image out of the Amazon EKS add-on \
             registry, got {converged:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The SELF-MANAGED add-ons Amazon EKS installs into a cluster as it creates it,
//! as the cluster's own Kubernetes API server serves them.
//!
//! The RULE under test: a cluster Amazon EKS provisions runs the default
//! networking add-ons' workloads in the add-on namespace from the instant it is
//! active — no add-on record is filed for them, so `ListAddons` reports none —
//! each at the build the catalog publishes as the DEFAULT for that cluster's
//! Kubernetes version, and each BACKED by the pods of that namespace. A create
//! that asks for none ("If you set this value to False when creating a cluster,
//! the default networking add-ons will not be installed",
//! `CreateCluster$bootstrapSelfManagedAddons`) gets none. `CreateAddon` for one of
//! them TAKES OVER the workload that is already running, so the container's image
//! tag becomes the version the install pinned.
//!
//! The rows differ along what the rule generalises over: which add-on was
//! bootstrapped (all three, of which the issue cited only `kube-proxy`), which
//! resource each one's workload is (a DaemonSet and a Deployment), whether the
//! create asked for them at all, and whether the version a workload runs is the
//! catalog's default or one an install pinned.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with; the
//! add-on names and the versions are read out of the published catalog rather than
//! written here.

use std::time::{Duration, Instant};

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_lifecycle::{catalog_builds, catalog_default_version, create_addon};
use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, kubeconfig_of, poll_until_active, Kubeconfig};
use crate::kubernetes_cluster_resources::{active_nodegroup, instance, published_cluster, register_nodes};
use crate::wire::{call, emulator_with_engine};

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own, and nothing here measures elapsed
/// time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace the default add-ons are installed into, which is the one the
/// catalog publishes for each of them.
const KUBE_SYSTEM: &str = "kube-system";

/// The workload each default networking add-on installs: the add-on's name, the
/// `apps/v1` resource it is, the name it is installed under and the container name
/// inside it.
///
/// SOURCE: what `CreateCluster$bootstrapSelfManagedAddons` names as the default
/// networking add-ons ("vpc-cni, coredns, and kube-proxy"), each with the workload
/// Amazon EKS documents it as installing. `kube-proxy` is the one the issue cited;
/// the other two rows are the ones it did not.
const BOOTSTRAPPED: [(&str, &str, &str); 3] = [
    ("vpc-cni", "daemonsets", "aws-node"),
    ("kube-proxy", "daemonsets", "kube-proxy"),
    ("coredns", "deployments", "coredns"),
];

/// The path one workload of the add-on namespace is addressed at.
fn workload_path(resource: &str, name: &str) -> String {
    format!("/apis/apps/v1/namespaces/{KUBE_SYSTEM}/{resource}/{name}")
}

/// The container image one workload of the cluster runs, and `None` when the
/// cluster does not hold that workload at all.
async fn workload_image(
    config: &Kubeconfig,
    case: &str,
    resource: &str,
    name: &str,
) -> Option<String> {
    let read = dial(config, case, "GET", &workload_path(resource, name), None).await;
    if read.status == 404 {
        return None;
    }
    assert_eq!(
        read.status, 200,
        "case {case:?}: the workload is either served or not found, got {read:?}"
    );
    let containers = read.body["spec"]["template"]["spec"]["containers"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected containers, got {read:?}"))
        .clone();
    assert_eq!(
        containers.len(),
        1,
        "case {case:?}: the add-on's workload runs its one container, got {containers:?}"
    );
    assert_eq!(
        containers[0]["name"].as_str(),
        Some(name),
        "case {case:?}: the container is named for the add-on's workload, got {containers:?}"
    );
    Some(
        containers[0]["image"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a container image, got {read:?}"))
            .to_string(),
    )
}

/// The `status` one workload of the add-on namespace reports.
async fn workload_status(config: &Kubeconfig, case: &str, resource: &str, name: &str) -> Value {
    let read = dial(config, case, "GET", &workload_path(resource, name), None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the workload must be served, got {read:?}"
    );
    read.body["status"].clone()
}

/// The add-ons the control plane holds for `cluster`.
async fn listed_addons(router: &MultiServiceRouter, cluster: &str) -> Vec<String> {
    let listed = call(
        router,
        REGION,
        "GET",
        &format!("/clusters/{}/addons", crate::wire::encode_label(cluster)),
        "",
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "cluster {cluster:?}: expected 200 from ListAddons, got {listed:?}"
    );
    listed.body["addons"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

/// RULE: a cluster Amazon EKS provisioned runs the workload of every default
/// networking add-on in the add-on namespace, at the build the catalog publishes as
/// the default for the cluster's Kubernetes version — while its control plane holds
/// no add-on record at all.
#[tokio::test]
async fn a_created_cluster_runs_the_default_networking_addons() {
    let cluster = "bootstrapped-addons";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "workers").await;
    register_nodes(
        &engine,
        cluster,
        "workers",
        &[
            instance("i-0aaa1111aaa1111aa", "us-west-2a", "t3.medium", "10.0.1.11"),
            instance("i-0bbb2222bbb2222bb", "us-west-2b", "t3.medium", "10.0.2.12"),
        ],
    );
    let nodes = 2;
    let kubernetes_version = crate::addon_lifecycle::default_cluster_version(&router).await;

    assert!(
        listed_addons(&router, cluster).await.is_empty(),
        "the bootstrapped add-ons are self-managed, so the control plane holds no \
         record of them: ListAddons must report none"
    );

    for (addon, resource, workload) in BOOTSTRAPPED {
        let case = format!("{addon}/{resource}/{workload}");
        let published = catalog_default_version(&router, addon, &kubernetes_version)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the catalog publishes a default build"));
        let image = workload_image(&config, &case, resource, workload)
            .await
            .unwrap_or_else(|| {
                panic!("case {case:?}: an active cluster runs the bootstrapped add-on's workload")
            });
        assert!(
            image.ends_with(&format!(":{published}")),
            "case {case:?}: expected the image tagged with the catalog's default build \
             ({published}), got {image:?}"
        );
        assert!(
            image.contains("/eks/"),
            "case {case:?}: expected an image out of the Amazon EKS add-on registry, got \
             {image:?}"
        );

        // The workload is BACKED by the pods of the namespace, and the counts it
        // reports are counted off those: a DaemonSet one per node the cluster holds,
        // all of them ready, because an add-on the control plane reports as installed
        // is one whose workload RUNS.
        let counted = poll_until(&config, &case, resource, workload, |status| {
            let ready = if resource == "daemonsets" {
                status["numberReady"].as_u64()
            } else {
                status["readyReplicas"].as_u64()
            };
            ready.is_some_and(|ready| ready >= 1)
        })
        .await;
        if resource == "daemonsets" {
            for member in ["desiredNumberScheduled", "updatedNumberScheduled", "numberReady"] {
                assert_eq!(
                    counted[member].as_u64(),
                    Some(nodes),
                    "case {case:?}: a DaemonSet converges on every node the cluster holds \
                     ({member}), got {counted:?}"
                );
            }
        } else {
            let replicas = counted["replicas"].as_u64();
            assert!(
                replicas.is_some_and(|count| count >= 1),
                "case {case:?}: a Deployment runs the replicas its build ships, got {counted:?}"
            );
            assert_eq!(
                counted["readyReplicas"].as_u64(),
                replicas,
                "case {case:?}: every replica of an installed add-on's Deployment is ready, \
                 got {counted:?}"
            );
        }
    }
}

/// `status` of one workload, re-read until `holds` or the deadline passes.
async fn poll_until(
    config: &Kubeconfig,
    case: &str,
    resource: &str,
    workload: &str,
    holds: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let status = workload_status(config, case, resource, workload).await;
        if holds(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster owes this workload its convergence, got {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a create that asks for no default networking add-ons gets none of their
/// workloads.
#[tokio::test]
async fn a_cluster_created_without_them_runs_none_of_them() {
    let cluster = "no-bootstrapped-addons";
    let (router, _engine) = emulator_with_engine();
    let created = call(
        &router,
        REGION,
        "POST",
        "/clusters",
        &serde_json::json!({
            "name": cluster,
            "roleArn": "arn:aws:iam::000000000000:role/eksClusterRole",
            "resourcesVpcConfig": { "subnetIds": ["subnet-11111111", "subnet-22222222"] },
            "bootstrapSelfManagedAddons": false,
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "cluster {cluster:?}: expected 200 from CreateCluster, got {created:?}"
    );
    let described = poll_until_active(&router, REGION, cluster).await;
    let config = kubeconfig_of(cluster, &described);

    for (addon, resource, workload) in BOOTSTRAPPED {
        let case = format!("{addon}/{resource}/{workload} not bootstrapped");
        let image = workload_image(&config, &case, resource, workload).await;
        assert!(
            image.is_none(),
            "case {case:?}: a cluster created with bootstrapSelfManagedAddons false \
             installs none of them, got {image:?}"
        );
    }
}

/// RULE: installing one of the bootstrapped add-ons TAKES OVER the workload that is
/// already running — the container's image tag becomes the version the install
/// pinned — and the rollout converges over the cluster's nodes.
#[tokio::test]
async fn installing_a_bootstrapped_addon_pins_the_image_it_runs() {
    let cluster = "bootstrapped-takeover";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "workers").await;
    register_nodes(
        &engine,
        cluster,
        "workers",
        &[instance(
            "i-0ccc3333ccc3333cc",
            "us-west-2a",
            "t3.medium",
            "10.0.1.21",
        )],
    );
    let kubernetes_version = crate::addon_lifecycle::default_cluster_version(&router).await;

    for (addon, resource, workload) in BOOTSTRAPPED {
        let case = format!("{addon} pinned");
        let default = catalog_default_version(&router, addon, &kubernetes_version)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the catalog publishes a default build"));
        // A build of this add-on the catalog offers this cluster that is NOT its
        // default, so the pin is observable; an add-on that publishes only its
        // default build for this version pins that one.
        let builds = catalog_builds(&router, addon, &kubernetes_version).await;
        let pinned = builds
            .iter()
            .filter_map(|build| build["addonVersion"].as_str())
            .find(|version| *version != default.as_str())
            .unwrap_or(default.as_str())
            .to_string();

        let installed = create_addon(
            &router,
            cluster,
            &serde_json::json!({
                "addonName": addon,
                "addonVersion": pinned,
                "resolveConflicts": "OVERWRITE",
            }),
        )
        .await;
        assert_eq!(
            installed.status, 200,
            "case {case:?}: expected 200 from CreateAddon, got {installed:?}"
        );

        // The image the workload runs becomes the pinned one. The install is owed a
        // span before its resources are applied, so the condition is polled.
        let deadline = Instant::now() + DEADLINE;
        loop {
            let image = workload_image(&config, &case, resource, workload)
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the add-on's workload stays in the cluster")
                });
            if image.ends_with(&format!(":{pinned}")) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the image tagged with the pinned build ({pinned}), \
                 got {image:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // And the rollout converges again on the revision the install pinned: every
        // pod the workload runs is a pod of that revision, and they are ready.
        let converged = poll_until(&config, &case, resource, workload, |status| {
            if resource == "daemonsets" {
                let desired = status["desiredNumberScheduled"].as_u64().unwrap_or_default();
                desired >= 1
                    && status["numberReady"].as_u64() == Some(desired)
                    && status["updatedNumberScheduled"].as_u64() == Some(desired)
            } else {
                let replicas = status["replicas"].as_u64().unwrap_or_default();
                replicas >= 1
                    && status["readyReplicas"].as_u64() == Some(replicas)
                    && status["updatedReplicas"].as_u64() == Some(replicas)
            }
        })
        .await;
        assert!(
            converged.is_object(),
            "case {case:?}: the converged status is the workload's own, got {converged:?}"
        );
    }
}

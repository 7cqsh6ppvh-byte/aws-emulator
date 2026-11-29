// SPDX-License-Identifier: CC0-1.0

//! The `apps/v1` ReplicaSets a cluster's own API server serves, and the rolling
//! update a Deployment takes through them.
//!
//! RULE: `replicasets` is a served, namespaced resource of the `apps` group, and a
//! Deployment runs its pods THROUGH one ReplicaSet per revision of its pod template:
//! a client lists the Deployment's current ReplicaSet, and after a template change
//! the previous one beside it, each naming the Deployment in its
//! `metadata.ownerReferences`. The rolling update is bounded at both ends — at most
//! `maxSurge` replicas beyond the count the Deployment asks for, and at most
//! `maxUnavailable` of that count missing — so the new revision scales up while the
//! old scales down and the replicas standing in front of a Service never fall away
//! together.
//!
//! The rows span what the rule generalises over: the replica count, the bounds the
//! strategy states (the defaults, absolute numbers and percentages), and the other
//! strategy Kubernetes defines, which replaces the pods instead of rolling them.
//! A ReplicaSet a client creates ITSELF is a case too, because the resource is served
//! rather than only derived.
//!
//! Nothing here asserts on elapsed time: every wait is for the CONDITION, re-read
//! until it holds or a generous deadline passes, and the bound each row checks is the
//! replica count observed at every one of those reads.
//!
//! The harness is the crate's own: the cluster provision and raw kubeconfig-built
//! client of `kubernetes_api.rs`, and the node registration of
//! `kubernetes_cluster_resources.rs`.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::kubernetes_api::{dial, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own pod-start span, one per rollout step.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often the condition is looked at again while waiting for it.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace Kubernetes creates with a cluster, which every case runs in.
const NAMESPACE: &str = "default";

/// The images the two revisions of a rollout run.
const FIRST_IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.26";
/// See [`FIRST_IMAGE`].
const SECOND_IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.27";

/// The collection path of one resource of the group.
fn apps_path(resource: &str) -> String {
    format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}")
}

/// A Deployment manifest: the replicas it asks for, the image its template runs and
/// the strategy it is rolled out under.
fn deployment(
    name: &str,
    replicas: u64,
    image: &str,
    strategy: Option<&serde_json::Value>,
) -> serde_json::Value {
    let labels = json!({ "app": name });
    let mut spec = json!({
        "replicas": replicas,
        "selector": { "matchLabels": labels },
        "template": {
            "metadata": { "labels": labels },
            "spec": { "containers": [{ "name": "web", "image": image }] },
        },
    });
    if let Some(strategy) = strategy {
        spec["strategy"] = strategy.clone();
    }
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name },
        "spec": spec,
    })
}

/// The ReplicaSets of the namespace, as `kubectl get replicasets -o json` reads them.
async fn replica_sets(config: &Kubeconfig, case: &str) -> Vec<serde_json::Value> {
    let listed = dial(config, case, "GET", &apps_path("replicasets"), None).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: the apps/v1 replicasets collection must be served, got {listed:?}"
    );
    assert_eq!(
        listed.body["kind"],
        json!("ReplicaSetList"),
        "case {case:?}: a listing is a ReplicaSetList, got {listed:?}"
    );
    listed.body["items"].as_array().cloned().unwrap_or_default()
}

/// The ReplicaSets one Deployment owns, read off the `ownerReferences` a client reads
/// them by.
async fn owned_replica_sets(
    config: &Kubeconfig,
    case: &str,
    deployment: &str,
) -> Vec<serde_json::Value> {
    replica_sets(config, case)
        .await
        .into_iter()
        .filter(|held| {
            held["metadata"]["ownerReferences"]
                .as_array()
                .is_some_and(|owners| {
                    owners
                        .iter()
                        .any(|owner| owner["name"] == json!(deployment))
                })
        })
        .collect()
}

/// The replicas one ReplicaSet's spec asks for.
fn asked_for(replica_set: &serde_json::Value) -> u64 {
    replica_set["spec"]["replicas"].as_u64().unwrap_or_default()
}

/// The pods of the namespace, as a client lists them.
async fn pods(config: &Kubeconfig, case: &str) -> Vec<serde_json::Value> {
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
        "case {case:?}: the pods of the namespace must be served, got {listed:?}"
    );
    listed.body["items"].as_array().cloned().unwrap_or_default()
}

/// One Deployment as it stands.
async fn read_deployment(config: &Kubeconfig, case: &str, name: &str) -> serde_json::Value {
    let read = dial(
        config,
        case,
        "GET",
        &format!("{}/{name}", apps_path("deployments")),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the Deployment must read back, got {read:?}"
    );
    read.body
}

/// A cluster with two nodes to run pods on, which is what makes a replica reach a
/// node at all.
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

/// RULE: a Deployment's replicas are the pods of ONE ReplicaSet of its own template,
/// and that ReplicaSet is a served object naming the Deployment it belongs to.
#[tokio::test]
async fn a_deployment_runs_its_replicas_through_a_replica_set() {
    let cluster = "apps-replicasets";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;
    let case = "a Deployment of two replicas";
    let name = "web";

    let created = dial(
        &config,
        case,
        "POST",
        &apps_path("deployments"),
        Some(&deployment(name, 2, FIRST_IMAGE, None)),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created, got {created:?}"
    );
    let deployment_uid = created.body["metadata"]["uid"].clone();

    let owned = owned_replica_sets(&config, case, name).await;
    assert_eq!(
        owned.len(),
        1,
        "case {case:?}: a Deployment of one revision has one ReplicaSet, got {owned:?}"
    );
    let replica_set = owned[0].clone();
    let rs_name = replica_set["metadata"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        rs_name.starts_with(&format!("{name}-")),
        "case {case:?}: a Deployment's ReplicaSet is named for it and its revision, got \
         {rs_name:?}"
    );
    assert_eq!(
        replica_set["kind"],
        json!("ReplicaSet"),
        "case {case:?}: the object carries its kind, got {replica_set:?}"
    );
    assert_eq!(
        replica_set["apiVersion"],
        json!("apps/v1"),
        "case {case:?}: the object carries its group version, got {replica_set:?}"
    );
    assert_eq!(
        replica_set["metadata"]["ownerReferences"][0]["uid"], deployment_uid,
        "case {case:?}: the ReplicaSet names the Deployment it belongs to, got {replica_set:?}"
    );
    assert_eq!(
        asked_for(&replica_set),
        2,
        "case {case:?}: the ReplicaSet runs the replicas the Deployment asked for, got \
         {replica_set:?}"
    );
    assert_eq!(
        replica_set["status"]["replicas"],
        json!(2),
        "case {case:?}: the status counts the pods it runs, got {replica_set:?}"
    );
    let revision = replica_set["metadata"]["labels"]["pod-template-hash"].clone();
    assert!(
        revision.is_string(),
        "case {case:?}: a ReplicaSet carries the revision it is of, got {replica_set:?}"
    );
    assert_eq!(
        replica_set["spec"]["selector"]["matchLabels"]["pod-template-hash"], revision,
        "case {case:?}: its selector narrows the Deployment's to that revision, got \
         {replica_set:?}"
    );

    // ROUND TRIP: the object reads back on its own path exactly as the collection
    // reported it.
    let read = dial(
        &config,
        case,
        "GET",
        &format!("{}/{rs_name}", apps_path("replicasets")),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the ReplicaSet must read back by name, got {read:?}"
    );
    assert_eq!(
        read.body, replica_set,
        "case {case:?}: a read reports the object the collection carried, got {read:?}"
    );

    // Its replicas are REAL pods of the namespace, named for the ReplicaSet and
    // carrying its revision.
    let own: Vec<serde_json::Value> = pods(&config, case)
        .await
        .into_iter()
        .filter(|pod| {
            pod["metadata"]["name"]
                .as_str()
                .is_some_and(|pod| pod.starts_with(&format!("{rs_name}-")))
        })
        .collect();
    assert_eq!(
        own.len(),
        2,
        "case {case:?}: expected one pod per replica of the ReplicaSet, got {own:?}"
    );
    for pod in &own {
        assert_eq!(
            pod["metadata"]["labels"]["pod-template-hash"], revision,
            "case {case:?}: a replica carries the revision it is of, got {pod:?}"
        );
        assert_eq!(
            pod["spec"]["containers"][0]["image"],
            json!(FIRST_IMAGE),
            "case {case:?}: a replica runs the template's container, got {pod:?}"
        );
    }

    // And the Deployment counts those pods as its own.
    let stands = read_deployment(&config, case, name).await;
    assert_eq!(
        stands["status"]["replicas"],
        json!(2),
        "case {case:?}: the Deployment runs the pods of its ReplicaSets, got {stands:?}"
    );
    assert_eq!(
        stands["status"]["updatedReplicas"],
        json!(2),
        "case {case:?}: every pod is of its current revision, got {stands:?}"
    );
}

/// One rollout row: the count the Deployment asks for, the strategy it states, and
/// the bounds the rollout must hold to.
struct Rollout {
    case: &'static str,
    deployment: &'static str,
    replicas: u64,
    strategy: Option<serde_json::Value>,
    /// The fewest replicas the Deployment may run at any observation: the count it
    /// asks for less the replicas it may be without.
    at_least: u64,
    /// The most it may run at any observation: the count it asks for plus the surge.
    at_most: u64,
}

/// The rollout rows, in the order they are driven.
fn rollouts() -> Vec<Rollout> {
    vec![
        Rollout {
            case: "the bounds Kubernetes defaults to",
            deployment: "rolled-default",
            replicas: 2,
            strategy: None,
            // 25% of two replicas, rounded down, is none unavailable; rounded up, one
            // of surge.
            at_least: 2,
            at_most: 3,
        },
        Rollout {
            case: "absolute bounds the strategy states",
            deployment: "rolled-absolute",
            replicas: 3,
            strategy: Some(json!({
                "type": "RollingUpdate",
                "rollingUpdate": { "maxSurge": 1, "maxUnavailable": 1 },
            })),
            at_least: 2,
            at_most: 4,
        },
        Rollout {
            case: "percentages the strategy states",
            deployment: "rolled-percent",
            replicas: 4,
            strategy: Some(json!({
                "type": "RollingUpdate",
                "rollingUpdate": { "maxSurge": "50%", "maxUnavailable": "25%" },
            })),
            at_least: 3,
            at_most: 6,
        },
    ]
}

/// RULE (the rolling update): a changed pod template is a new revision, carried by a
/// new ReplicaSet that scales up while the one it replaces scales down — inside the
/// bounds the strategy states, so the replicas never fall away together.
#[tokio::test]
async fn a_rolling_update_moves_the_replicas_to_a_new_replica_set() {
    let cluster = "apps-rolling-update";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;

    for row in rollouts() {
        let Rollout {
            case,
            deployment: name,
            replicas,
            strategy,
            at_least,
            at_most,
        } = row;
        let created = dial(
            &config,
            case,
            "POST",
            &apps_path("deployments"),
            Some(&deployment(name, replicas, FIRST_IMAGE, strategy.as_ref())),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected 201 Created, got {created:?}"
        );
        let first = owned_replica_sets(&config, case, name).await;
        assert_eq!(
            first.len(),
            1,
            "case {case:?}: the first revision has one ReplicaSet, got {first:?}"
        );
        let first_name = first[0]["metadata"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // The rollout: the same Deployment with another image in its template.
        let rolled = dial(
            &config,
            case,
            "PUT",
            &format!("{}/{name}", apps_path("deployments")),
            Some(&deployment(name, replicas, SECOND_IMAGE, strategy.as_ref())),
        )
        .await;
        assert_eq!(
            rolled.status, 200,
            "case {case:?}: expected 200 from the replace, got {rolled:?}"
        );

        // While it converges, the Deployment is held to the bounds at EVERY read: the
        // replicas standing never fall below what it must keep, and never rise above
        // what the surge allows.
        let deadline = Instant::now() + DEADLINE;
        loop {
            let owned = owned_replica_sets(&config, case, name).await;
            let standing: u64 = owned.iter().map(asked_for).sum();
            assert!(
                standing >= at_least && standing <= at_most,
                "case {case:?}: the rollout must keep between {at_least} and {at_most} \
                 replicas standing, got {standing} across {owned:?}"
            );
            let stands = read_deployment(&config, case, name).await;
            let running = stands["status"]["replicas"].as_u64().unwrap_or_default();
            assert!(
                running >= at_least && running <= at_most,
                "case {case:?}: the pods it runs must stay between {at_least} and \
                 {at_most}, got {running} in {stands:?}"
            );
            // The new revision's ReplicaSet is the one that is not the first, and the
            // rollout is done once it runs the whole count and the first runs none.
            let replacement: Vec<&serde_json::Value> = owned
                .iter()
                .filter(|held| held["metadata"]["name"] != json!(first_name))
                .collect();
            assert_eq!(
                replacement.len(),
                1,
                "case {case:?}: the rollout carries exactly one new revision, got {owned:?}"
            );
            let previous = owned
                .iter()
                .find(|held| held["metadata"]["name"] == json!(first_name))
                .cloned()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the revision being replaced is KEPT while it still \
                         runs replicas, got {owned:?}"
                    )
                });
            if asked_for(replacement[0]) == replicas && asked_for(&previous) == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the rollout must converge on the new revision; it stood at \
                 {owned:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // What it converged to: every pod runs the new image, and the revision it came
        // from is still listed, so a client can read it back.
        let stands = read_deployment(&config, case, name).await;
        assert_eq!(
            stands["status"]["replicas"],
            json!(replicas),
            "case {case:?}: the Deployment runs the count it asked for again, got {stands:?}"
        );
        assert_eq!(
            stands["status"]["updatedReplicas"],
            json!(replicas),
            "case {case:?}: every pod is of the new revision, got {stands:?}"
        );
        let owned = owned_replica_sets(&config, case, name).await;
        assert_eq!(
            owned.len(),
            2,
            "case {case:?}: the revision it came from is kept beside the current one, got \
             {owned:?}"
        );
        let running: Vec<serde_json::Value> = pods(&config, case)
            .await
            .into_iter()
            .filter(|pod| {
                pod["metadata"]["name"]
                    .as_str()
                    .is_some_and(|pod| pod.starts_with(&format!("{name}-")))
            })
            .collect();
        for pod in &running {
            assert_eq!(
                pod["spec"]["containers"][0]["image"],
                json!(SECOND_IMAGE),
                "case {case:?}: every pod left runs the new revision's image, got {pod:?}"
            );
        }
    }
}

/// RULE (the other strategy): `Recreate` gives the old revision's replicas up BEFORE
/// the new revision gets any, so the new ReplicaSet takes the count only once the old
/// one runs none.
#[tokio::test]
async fn a_recreate_strategy_gives_the_old_replicas_up_first() {
    let cluster = "apps-recreate";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;
    let case = "the Recreate strategy";
    let name = "recreated";
    let strategy = json!({ "type": "Recreate" });

    let created = dial(
        &config,
        case,
        "POST",
        &apps_path("deployments"),
        Some(&deployment(name, 2, FIRST_IMAGE, Some(&strategy))),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created, got {created:?}"
    );
    let first = owned_replica_sets(&config, case, name).await;
    let first_name = first[0]["metadata"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let rolled = dial(
        &config,
        case,
        "PUT",
        &format!("{}/{name}", apps_path("deployments")),
        Some(&deployment(name, 2, SECOND_IMAGE, Some(&strategy))),
    )
    .await;
    assert_eq!(
        rolled.status, 200,
        "case {case:?}: expected 200 from the replace, got {rolled:?}"
    );

    let deadline = Instant::now() + DEADLINE;
    loop {
        let owned = owned_replica_sets(&config, case, name).await;
        let previous = owned
            .iter()
            .find(|held| held["metadata"]["name"] == json!(first_name))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the previous revision is kept, got {owned:?}"));
        let replacement = owned
            .iter()
            .find(|held| held["metadata"]["name"] != json!(first_name))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the new revision is carried, got {owned:?}"));
        // The two never run replicas at the same time, which is what `Recreate` says:
        // the existing pods are killed before new ones are created.
        assert!(
            asked_for(&previous) == 0 || asked_for(&replacement) == 0,
            "case {case:?}: Recreate must not run the two revisions together, got {owned:?}"
        );
        if asked_for(&replacement) == 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the new revision must take the count once the old runs none; it \
             stood at {owned:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE (the resource is SERVED, not only derived): a ReplicaSet a client creates
/// itself runs its own replicas, reads back, is scaled through its own path and takes
/// its pods with it when it is deleted.
#[tokio::test]
async fn a_client_created_replica_set_runs_its_own_replicas() {
    let cluster = "apps-own-replicaset";
    let (_router, _engine, config) = cluster_with_nodes(cluster).await;
    let case = "a ReplicaSet a client applied";
    let name = "standalone";
    let labels = json!({ "app": name });
    let manifest = |replicas: u64| {
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": { "name": name },
            "spec": {
                "replicas": replicas,
                "selector": { "matchLabels": labels },
                "template": {
                    "metadata": { "labels": labels },
                    "spec": { "containers": [{ "name": "web", "image": FIRST_IMAGE }] },
                },
            },
        })
    };

    let created = dial(
        &config,
        case,
        "POST",
        &apps_path("replicasets"),
        Some(&manifest(2)),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created, got {created:?}"
    );
    assert_eq!(
        created.body["status"]["replicas"],
        json!(2),
        "case {case:?}: it runs the replicas it asked for, got {created:?}"
    );
    assert!(
        created.body["metadata"]["ownerReferences"].is_null(),
        "case {case:?}: a ReplicaSet a client created belongs to no Deployment, got {created:?}"
    );

    // Scaled through its own path, like any other workload.
    let scaled = dial(
        &config,
        case,
        "PUT",
        &format!("{}/{name}", apps_path("replicasets")),
        Some(&manifest(3)),
    )
    .await;
    assert_eq!(
        scaled.status, 200,
        "case {case:?}: expected 200 from the replace, got {scaled:?}"
    );
    assert_eq!(
        scaled.body["status"]["replicas"],
        json!(3),
        "case {case:?}: the pods it runs converge to the count, got {scaled:?}"
    );
    let own = pods(&config, case)
        .await
        .into_iter()
        .filter(|pod| {
            pod["metadata"]["name"]
                .as_str()
                .is_some_and(|pod| pod.starts_with(&format!("{name}-")))
        })
        .count();
    assert_eq!(
        own, 3,
        "case {case:?}: the namespace holds one pod per replica, got {own}"
    );

    let deleted = dial(
        &config,
        case,
        "DELETE",
        &format!("{}/{name}", apps_path("replicasets")),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected 200 from the delete, got {deleted:?}"
    );
    let left = pods(&config, case)
        .await
        .into_iter()
        .filter(|pod| {
            pod["metadata"]["name"]
                .as_str()
                .is_some_and(|pod| pod.starts_with(&format!("{name}-")))
        })
        .count();
    assert_eq!(
        left, 0,
        "case {case:?}: a deleted ReplicaSet runs no pod, got {left}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! WHY the cluster's scheduler could place a pod on none of its nodes, as the pod
//! and the scheduler's own event report it.
//!
//! The RULE under test: **a pod the scheduler could place on no node reports WHY
//! each node it was choosing between rejected it — how many nodes were available out
//! of how many the cluster holds, then one entry per distinct reason carrying the
//! number of nodes it accounts for, and then the same for what preempting a pod
//! already running would have achieved.** The only reason a node of this emulator
//! rejects a pod is a taint it carries that the pod does not tolerate, and such a
//! node names that taint by its key and value; a cluster with NO node at all has
//! nowhere to run any pod, which is the one sentence that names no node's reason.
//! The pod's `PodScheduled` condition and the scheduler's `FailedScheduling` event
//! carry that one sentence, so the object and the event cannot disagree.
//!
//! The rows differ along what the rule generalises over: how many nodes the cluster
//! holds (none, one, two), how many distinct untolerated taints they carry (one
//! across both nodes, and one each), the taint's effect, and a taint whose value is
//! absent. The last row is the pod that TOLERATES the taint, which is placed and so
//! reports no reason at all.
//!
//! The nodes a node group registered are the instances the Amazon EC2 services
//! launched for it, and no Amazon EC2 service is mounted in this crate's harness —
//! so the rows write them into the same `NodegroupCapacity::nodes` the node-group
//! create fills from those services, through the crate's public `state` module. Every
//! call under test is a real request to the published Kubernetes API address.

use serde_json::{json, Value};

use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_fargate::{
    FARGATE_COMPUTE_TYPE, FARGATE_COMPUTE_TYPE_LABEL,
};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_nodes::{
    NO_PREEMPTION_HELP_REASON, TOO_MANY_PODS_REASON, UNTOLERATED_TAINT_REASON,
};
use service_com_amazonaws_eks_awswesleyfrontend::state::NodeInstance;
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, Kubeconfig};
use crate::kubernetes_cluster_resources::{instance, published_cluster, register_nodes};
use crate::nodegroup_lifecycle::create_nodegroup_in;

/// The sentence Kubernetes reports for a cluster that has nowhere to run any pod,
/// which is what a cluster with no node reports.
const NO_NODES_MESSAGE: &str = "no nodes available to schedule pods";

/// The reason the scheduler records for a pod it placed on no node.
const FAILED_SCHEDULING: &str = "FailedScheduling";

/// One node group of a row: the taint it applies to its nodes — its key, its value
/// where it states one, and its `TaintEffect` — and how many nodes it registered.
struct Group {
    key: &'static str,
    /// `None` for a taint that states no value at all, which a node carries as the
    /// empty one.
    value: Option<&'static str>,
    effect: &'static str,
    nodes: usize,
}

/// One row: the node groups the cluster holds and the sentence a pod that tolerates
/// none of their taints must report.
struct Row {
    case: &'static str,
    cluster: &'static str,
    groups: &'static [Group],
    sentence: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "no node at all",
        cluster: "unschedulable-no-nodes",
        groups: &[],
        sentence: NO_NODES_MESSAGE,
    },
    Row {
        case: "one node, one untolerated taint",
        cluster: "unschedulable-one-node",
        groups: &[Group {
            key: "dedicated",
            value: Some("batch"),
            effect: "NO_SCHEDULE",
            nodes: 1,
        }],
        sentence: "0/1 nodes are available: 1 node(s) had untolerated taint \
                   {dedicated: batch}. preemption: 0/1 nodes are available: 1 Preemption is \
                   not helpful for scheduling.",
    },
    Row {
        case: "two nodes carrying the same taint, which one entry accounts for",
        cluster: "unschedulable-two-nodes",
        groups: &[Group {
            key: "workload",
            value: Some("gpu"),
            effect: "NO_EXECUTE",
            nodes: 2,
        }],
        sentence: "0/2 nodes are available: 2 node(s) had untolerated taint \
                   {workload: gpu}. preemption: 0/2 nodes are available: 2 Preemption is not \
                   helpful for scheduling.",
    },
    Row {
        case: "two nodes carrying a taint each, which are two entries",
        cluster: "unschedulable-two-taints",
        groups: &[
            Group {
                key: "alpha",
                value: Some("one"),
                effect: "NO_SCHEDULE",
                nodes: 1,
            },
            Group {
                key: "beta",
                value: Some("two"),
                effect: "NO_EXECUTE",
                nodes: 1,
            },
        ],
        sentence: "0/2 nodes are available: 1 node(s) had untolerated taint {alpha: one}, \
                   1 node(s) had untolerated taint {beta: two}. preemption: 0/2 nodes are \
                   available: 2 Preemption is not helpful for scheduling.",
    },
    Row {
        case: "a taint that states no value",
        cluster: "unschedulable-valueless",
        groups: &[Group {
            key: "sole",
            value: None,
            effect: "NO_SCHEDULE",
            nodes: 1,
        }],
        sentence: "0/1 nodes are available: 1 node(s) had untolerated taint {sole: }. \
                   preemption: 0/1 nodes are available: 1 Preemption is not helpful for \
                   scheduling.",
    },
];

/// The node group a row's group at `index` is created as.
fn nodegroup_of(index: usize) -> String {
    format!("tainted-{index}")
}

/// A cluster holding the node groups `groups` describes, each with its taint applied
/// to the nodes it registered.
async fn cluster_of(row: &Row) -> (MultiServiceRouter, Kubeconfig) {
    let (router, engine, config) = published_cluster(row.cluster).await;
    for (index, group) in row.groups.iter().enumerate() {
        let name = nodegroup_of(index);
        let mut taint = json!({ "key": group.key, "effect": group.effect });
        if let Some(value) = group.value {
            taint["value"] = json!(value);
        }
        let created = create_nodegroup_in(
            &router,
            REGION,
            row.cluster,
            &json!({
                "nodegroupName": name,
                "subnets": ["subnet-aaaa1111", "subnet-bbbb2222"],
                "nodeRole": "arn:aws:iam::000000000000:role/eksNodeRole",
                "taints": [taint],
            }),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {:?}: expected 200 from CreateNodegroup, got {created:?}",
            row.case
        );
        // The node group registers its nodes once it is ACTIVE, which the clock
        // owes it; the wait is for that CONDITION. Generous: nothing here measures
        // elapsed time.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let described = crate::wire::call(
                &router,
                REGION,
                "GET",
                &format!(
                    "/clusters/{}/node-groups/{}",
                    crate::wire::encode_label(row.cluster),
                    crate::wire::encode_label(&name)
                ),
                "",
            )
            .await;
            if described.body["nodegroup"]["status"] == json!("ACTIVE") {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {:?}: the node group never reported ACTIVE; the last answer was \
                 {described:?}",
                row.case
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let nodes: Vec<NodeInstance> = (0..group.nodes)
            .map(|node| {
                instance(
                    &format!("i-{:016x}", index * 100 + node),
                    "us-west-2a",
                    "t3.medium",
                    &format!("10.0.{}.{}", index + 1, node + 1),
                )
            })
            .collect();
        register_nodes(&engine, row.cluster, &name, &nodes);
    }
    (router, config)
}

/// Create the pod `name` in the `default` namespace, carrying `tolerations`, and
/// answer what the create reported about it.
async fn create_pod(config: &Kubeconfig, case: &str, name: &str, tolerations: &Value) -> Value {
    let mut spec = json!({ "containers": [{ "name": "app", "image": "nginx:1.27" }] });
    if !tolerations.is_null() {
        spec["tolerations"] = tolerations.clone();
    }
    let created = dial(
        config,
        case,
        "POST",
        "/api/v1/namespaces/default/pods",
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": name },
            "spec": spec,
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected HTTP 201 from the pod create, got {created:?}"
    );
    created.body
}

/// The pod's `PodScheduled` condition, as a client reads it.
fn pod_scheduled(pod: &Value) -> Value {
    pod["status"]["conditions"]
        .as_array()
        .and_then(|conditions| {
            conditions
                .iter()
                .find(|condition| condition["type"] == json!("PodScheduled"))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// The `FailedScheduling` event the scheduler recorded about the pod `uid`, and
/// `None` for a pod it recorded none about.
async fn failed_scheduling(config: &Kubeconfig, case: &str, uid: &str) -> Option<Value> {
    let listed = dial(
        config,
        case,
        "GET",
        "/api/v1/namespaces/default/events",
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: the events of the namespace must be served, got {listed:?}"
    );
    listed.body["items"].as_array().and_then(|events| {
        events
            .iter()
            .find(|event| {
                event["involvedObject"]["uid"] == json!(uid)
                    && event["reason"] == json!(FAILED_SCHEDULING)
            })
            .cloned()
    })
}

/// RULE: the sentence a pod nothing could place reports names, per reason, how many
/// of the cluster's nodes that reason accounts for — and the scheduler's event
/// carries the same sentence.
#[tokio::test]
async fn a_pod_no_node_took_reports_why_each_node_rejected_it() {
    for row in ROWS {
        let (_router, config) = cluster_of(row).await;
        let created = create_pod(&config, row.case, "untolerating", &Value::Null).await;
        assert_eq!(
            created["spec"]["nodeName"], Value::Null,
            "case {:?}: the pod tolerates none of these taints, so no node took it, got \
             {created}",
            row.case
        );
        let condition = pod_scheduled(&created);
        assert_eq!(
            condition["status"], json!("False"),
            "case {:?}: expected PodScheduled False, got {condition}",
            row.case
        );
        assert_eq!(
            condition["message"], json!(row.sentence),
            "case {:?}: expected the condition to report {:?}, got {condition}",
            row.case, row.sentence
        );
        let uid = created["metadata"]["uid"].as_str().unwrap_or_default();
        let recorded = failed_scheduling(&config, row.case, uid)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected a {FAILED_SCHEDULING} event for the pod",
                    row.case
                )
            });
        assert_eq!(
            recorded["message"], json!(row.sentence),
            "case {:?}: the event carries the sentence the condition does, got {recorded}",
            row.case
        );
        // The sentence is built from the two reasons the scheduler words, so a
        // client that matches on either finds it where the cluster holds a node.
        if !row.groups.is_empty() {
            let sentence = row.sentence;
            assert!(
                sentence.contains(UNTOLERATED_TAINT_REASON)
                    && sentence.contains(NO_PREEMPTION_HELP_REASON),
                "case {:?}: expected both reasons in {sentence:?}",
                row.case
            );
        }
    }
}

/// RULE: a node that runs exactly ONE pod and already has it takes no further pod,
/// and the scheduler reports that node by its pod COUNT rather than by a taint — the
/// other reason a node of this cluster rejects a pod.
#[tokio::test]
async fn a_node_that_already_runs_its_one_pod_reports_its_pod_count() {
    let cluster = "unschedulable-dedicated";
    let (router, _engine, config) = published_cluster(cluster).await;
    // The cluster's only capacity is a Fargate profile, so the only node it ever
    // holds is the one provisioned for the pod that profile selects.
    crate::kubernetes_fargate_scheduling::active_profile(
        &router,
        cluster,
        "dedicated-profile",
        &json!([{ "namespace": "fargate-ns" }]),
    )
    .await;
    let created = dial(
        &config,
        "the selected namespace",
        "POST",
        "/api/v1/namespaces",
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Namespace",
            "metadata": { "name": "fargate-ns" },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: the selected namespace must be created, got {created:?}"
    );
    let selected = dial(
        &config,
        "the pod the profile selects",
        "POST",
        "/api/v1/namespaces/fargate-ns/pods",
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "on-fargate" },
            "spec": { "containers": [{ "name": "app", "image": "nginx:1.27" }] },
        })),
    )
    .await;
    assert_eq!(
        selected.status, 201,
        "setup: the selected pod must be created, got {selected:?}"
    );
    assert_ne!(
        selected.body["spec"]["nodeName"], Value::Null,
        "setup: the profile provisions a node for the pod it selects, got {}",
        selected.body
    );

    // A pod of another namespace, which that profile does not select: it tolerates
    // the taint every Fargate node carries, so what keeps it off that node is the
    // one pod the node was provisioned for.
    let case = "a pod that tolerates the taint of a node already running its one pod";
    let created = create_pod(
        &config,
        case,
        "tolerates-fargate",
        &json!([{
            "key": FARGATE_COMPUTE_TYPE_LABEL,
            "operator": "Equal",
            "value": FARGATE_COMPUTE_TYPE,
            "effect": "NoSchedule",
        }]),
    )
    .await;
    assert_eq!(
        created["spec"]["nodeName"], Value::Null,
        "case {case:?}: the node runs its one pod already, so it took this one nowhere, got \
         {created}"
    );
    let expected = format!(
        "0/1 nodes are available: 1 {TOO_MANY_PODS_REASON}. preemption: 0/1 nodes are \
         available: 1 {NO_PREEMPTION_HELP_REASON}."
    );
    let condition = pod_scheduled(&created);
    assert_eq!(
        condition["message"], json!(expected),
        "case {case:?}: expected the condition to report {expected:?}, got {condition}"
    );
    let uid = created["metadata"]["uid"].as_str().unwrap_or_default();
    let recorded = failed_scheduling(&config, case, uid)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected a {FAILED_SCHEDULING} event"));
    assert_eq!(
        recorded["message"], json!(expected),
        "case {case:?}: the event carries the sentence the condition does, got {recorded}"
    );
}

#[tokio::test]
async fn a_pod_that_tolerates_the_taint_reports_no_reason() {
    // The one-node row's node groups, under a cluster of this case's own.
    let row = Row {
        case: "a pod that tolerates the node's taint",
        cluster: "unschedulable-tolerating",
        groups: ROWS[1].groups,
        sentence: ROWS[1].sentence,
    };
    let (_router, config) = cluster_of(&row).await;
    let case = row.case;
    let created = create_pod(
        &config,
        case,
        "tolerating",
        &json!([{ "key": "dedicated", "operator": "Equal", "value": "batch", "effect": "NoSchedule" }]),
    )
    .await;
    assert_ne!(
        created["spec"]["nodeName"], Value::Null,
        "case {case:?}: the pod tolerates the taint, so a node took it, got {created}"
    );
    let condition = pod_scheduled(&created);
    assert_eq!(
        condition["status"], json!("True"),
        "case {case:?}: expected PodScheduled True, got {condition}"
    );
    assert_eq!(
        condition["message"], Value::Null,
        "case {case:?}: a pod that was placed reports no reason, got {condition}"
    );
    let uid = created["metadata"]["uid"].as_str().unwrap_or_default();
    assert!(
        failed_scheduling(&config, case, uid).await.is_none(),
        "case {case:?}: the scheduler placed the pod, so it recorded no {FAILED_SCHEDULING}"
    );
}

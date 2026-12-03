// SPDX-License-Identifier: CC0-1.0

//! What `DescribeClusters` reports while a clock-owed move is STILL OWED.
//!
//! The rule under test: `DescribeClusters` reports each cluster as it stands at the instant
//! of the call — it materialises only the moves the clock has ALREADY made due and waits for
//! none that is still owed — so the non-terminal status the call that started a move answered
//! with (`Cluster$Status` `creating`/`modifying`/`deleting`, `Node$NodeStatus`
//! `creating`/`rebooting`) is what a client reads back inside that move's span, and the move
//! itself is observed by looking again until it has been made. Source: `RebootNode` ("The
//! reboot action takes place as soon as possible. During the reboot, the node status is set to
//! REBOOTING"), `Node$NodeStatus` ("The current status of the node. For example: available")
//! and `DescribeClusters` ("If the cluster is in the DELETING state, only cluster level
//! information will be displayed") — a read that reports a transient state rather than hiding
//! it.
//!
//! The table spans the class the rule covers: which call starts the move, which status it
//! leaves the cluster in, and which status it leaves the nodes in. Every case drives `POST /`
//! with `X-Amz-Target: AmazonDAXV3.<Operation>` through the same `MultiServiceRouter` the
//! production router builds.

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::dax_account_network::{call, cluster_in_status, emulator, error_code};

/// A role ARN to pass as the required `IamRoleArn`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/DAXRole";

/// A node type to pass as the required `NodeType`.
const NODE_TYPE: &str = "dax.t3.small";

/// A `CreateCluster` body with the required members filled in.
pub fn create_cluster_body(name: &str, replication_factor: i64) -> Value {
    json!({
        "ClusterName": name,
        "NodeType": NODE_TYPE,
        "ReplicationFactor": replication_factor,
        "IamRoleArn": ROLE_ARN,
    })
}

/// ONE `DescribeClusters` for `name`, and the cluster it reports: no loop, so what it
/// answers is what the store holds at that instant.
pub async fn read_now(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, body) = call(
        router,
        "DescribeClusters",
        json!({ "ClusterNames": [name] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeClusters {name:?} got {status} {body:?}"
    );
    body["Clusters"][0].clone()
}

/// The `NodeStatus` values a cluster view reports, in the order the nodes are reported.
pub fn node_statuses(cluster: &Value) -> Vec<String> {
    cluster["Nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|node| {
                    node["NodeStatus"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the table below: the case, the cluster name, the call that starts the move
/// (`None` for the create the setup makes), the cluster status that call leaves behind, and
/// the node status at least one node then carries — `None` where the read withholds
/// node-level detail altogether.
type TransientRow = (
    &'static str,
    &'static str,
    Option<(&'static str, Value)>,
    &'static str,
    Option<&'static str>,
);

#[tokio::test]
async fn a_read_inside_an_owed_move_reports_the_transient_status_the_call_answered_with() {
    let router = emulator();

    // Each row: the case, the cluster name, the call that starts the move (`None` for the
    // create itself, which the setup makes), the cluster status that call leaves behind, and
    // the node status at least one node then carries — `None` where the read withholds
    // node-level detail altogether ("If the cluster is in the CREATING state, only cluster
    // level information will be displayed until all of the nodes are successfully
    // provisioned").
    let rows: [TransientRow; 3] = [
        (
            "the create's own span",
            "transient-create",
            None,
            state::CLUSTER_CREATING,
            None,
        ),
        (
            "a scaling call's span",
            "transient-grow",
            Some((
                "IncreaseReplicationFactor",
                json!({ "ClusterName": "transient-grow", "NewReplicationFactor": 3 }),
            )),
            state::CLUSTER_MODIFYING,
            Some(state::NODE_CREATING),
        ),
        (
            "a reboot's span",
            "transient-reboot",
            Some((
                "RebootNode",
                json!({ "ClusterName": "transient-reboot", "NodeId": "transient-reboot-a" }),
            )),
            state::CLUSTER_MODIFYING,
            Some(state::NODE_REBOOTING),
        ),
    ];

    for (case, name, starter, cluster_status, node_status) in rows {
        let (status, body) = call(&router, "CreateCluster", create_cluster_body(name, 1)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateCluster got {status} {body:?}"
        );

        if let Some((operation, request)) = starter {
            // The create's own move is looked for first, so the span under test is the one
            // the call below starts.
            cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {operation} got {status} {body:?}"
            );
            assert_eq!(
                body["Cluster"]["Status"],
                json!(cluster_status),
                "case {case:?}: {operation} answers the transient status, got {body:?}"
            );
        }

        // The read takes no part in the move: it reports the cluster as the call left it.
        let cluster = read_now(&router, case, name).await;
        assert_eq!(
            cluster["Status"],
            json!(cluster_status),
            "case {case:?}: expected the read inside the span to report {cluster_status:?}, \
             got {cluster:?}"
        );
        let statuses = node_statuses(&cluster);
        match node_status {
            Some(wanted) => assert!(
                statuses.iter().any(|status| status == wanted),
                "case {case:?}: expected a node reported as {wanted:?}, got {statuses:?}"
            ),
            None => assert!(
                statuses.is_empty(),
                "case {case:?}: expected no node-level detail reported, got {statuses:?}"
            ),
        }

        // And the move IS made: looking again until it has been reports every node serving
        // requests, so nothing above is a cluster stuck in a transient status.
        let settled = cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
        let statuses = node_statuses(&settled);
        assert!(
            !statuses.is_empty() && statuses.iter().all(|status| status == state::NODE_AVAILABLE),
            "case {case:?}: expected every node settled, got {statuses:?}"
        );
    }
}

#[tokio::test]
async fn a_delete_inside_the_creates_span_is_refused_and_the_cluster_keeps_coming_up() {
    let router = emulator();
    let case = "delete-while-creating";
    let name = "transient-delete";

    let (status, body) = call(&router, "CreateCluster", create_cluster_body(name, 1)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster got {status} {body:?}"
    );

    // The cluster is readable in the status the create answered with, which is what makes
    // the state-gated refusal below reachable at all.
    let cluster = read_now(&router, case, name).await;
    assert_eq!(
        cluster["Status"],
        json!(state::CLUSTER_CREATING),
        "case {case:?}: expected the cluster still coming up, got {cluster:?}"
    );

    let (status, body) = call(&router, "DeleteCluster", json!({ "ClusterName": name })).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "InvalidClusterStateFault"),
        "case {case:?}: a delete inside the create's span is refused, got {status} {body:?}"
    );

    // The refused delete changed nothing: the cluster still completes the move it was owed,
    // and the same delete is then accepted.
    cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
    let (status, body) = call(&router, "DeleteCluster", json!({ "ClusterName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete of the settled cluster got {status} {body:?}"
    );
    assert_eq!(
        body["Cluster"]["Status"],
        json!(state::CLUSTER_DELETING),
        "case {case:?}: the accepted delete answers the transient status, got {body:?}"
    );
}

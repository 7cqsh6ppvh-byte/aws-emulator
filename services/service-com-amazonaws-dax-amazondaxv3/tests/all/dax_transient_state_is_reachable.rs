// SPDX-License-Identifier: CC0-1.0

//! What a client can REACH while a cluster is in a status the clock still owes it a move
//! out of.
//!
//! The rule under test: `DescribeClusters` is an ordinary control-plane read — it reports
//! every cluster it is asked about as that cluster stands at the instant of the call,
//! materialising only the moves the clock has ALREADY made due and waiting for none that is
//! still owed, whichever cluster owes which move — so the non-terminal status the call that
//! started a move answered with (`Cluster$Status` `creating`/`modifying`/`deleting`,
//! `Node$NodeStatus` `creating`/`rebooting`) is readable for the whole span of that move,
//! and every modification the model gates on `available`
//! (`InvalidClusterStateFault`, "The requested DAX cluster is not in the available state",
//! on `DeleteCluster`, `RebootNode`, `UpdateCluster`, `IncreaseReplicationFactor` and
//! `DecreaseReplicationFactor`) is therefore refused inside that span and accepted once the
//! move has been made. A move with no work left to do is owed no span: the nodes a
//! `DecreaseReplicationFactor` gives up stop serving when it is answered, so a read reports
//! that cluster already holding the smaller node list. Sources: the `DescribeClusters` doc
//! ("If the cluster is in the DELETING state, only cluster level information will be
//! displayed" — a read that reports a transient state rather than hiding it), the
//! `RebootNode` doc ("The reboot action takes place as soon as possible. During the reboot,
//! the node status is set to REBOOTING") and the `InvalidClusterStateFault` the five
//! operations above declare
//! (`smithy_query(query="operation",operation="DescribeClusters,RebootNode,DeleteCluster")`).
//!
//! The tables below span the class the rule covers: which call starts the owed move, which
//! cluster and node status it leaves behind, which gated operation is then attempted, how
//! many nodes the cluster holds and which of them is named. Every case drives `POST /` with
//! `X-Amz-Target: AmazonDAXV3.<Operation>` through the same `MultiServiceRouter` the
//! production router builds.

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::dax_account_network::{
    call, cluster_in_status, emulator, error_code, error_message, LOOK_AGAIN_AFTER,
    SETTLE_DEADLINE,
};
use crate::dax_transient_status_is_readable::{create_cluster_body, node_statuses, read_now};

/// Create `name` with `nodes` nodes and look again until the clock has made its move into
/// service, returning the settled describe view.
pub async fn available_cluster(router: &MultiServiceRouter, name: &str, nodes: i64) -> Value {
    let (status, body) = call(router, "CreateCluster", create_cluster_body(name, nodes)).await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateCluster got {status} {body:?}"
    );
    cluster_in_status(router, name, state::CLUSTER_AVAILABLE).await
}

/// The `(NodeId, NodeStatus)` pairs a describe view reports, keyed by node id.
fn node_status_by_id(cluster: &Value) -> BTreeMap<String, String> {
    cluster["Nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|node| {
                    (
                        node["NodeId"].as_str().unwrap_or_default().to_string(),
                        node["NodeStatus"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `NodeCreateTime` a describe view reports for each of its nodes, keyed by node id:
/// the instant a node was created never moves, whatever status the node passes through.
fn node_create_times(cluster: &Value) -> BTreeMap<String, Value> {
    cluster["Nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|node| {
                    (
                        node["NodeId"].as_str().unwrap_or_default().to_string(),
                        node["NodeCreateTime"].clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until `name` is gone — the move a `deleting` cluster is owed — or
/// [`SETTLE_DEADLINE`] passes.
async fn cluster_gone(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(
            router,
            "DescribeClusters",
            json!({ "ClusterNames": [name] }),
        )
        .await;
        // A client fault of this awsJson1_1 service is served with HTTP 400: the 404 the
        // model's `@httpError` carries on `ClusterNotFoundFault` is inert under this
        // protocol.
        if status == 400 && error_code(&body) == "ClusterNotFoundFault" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deletion of {name:?} was never made; the last \
             DescribeClusters answered {status} {body:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Look again until no cluster the store holds is in a transient status any more.
async fn settle_every_cluster(router: &MultiServiceRouter) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(router, "DescribeClusters", json!({})).await;
        let transient = body["Clusters"].as_array().is_some_and(|clusters| {
            clusters
                .iter()
                .any(|cluster| cluster["Status"] != json!(state::CLUSTER_AVAILABLE))
        });
        if status == 200 && !transient {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the clock never settled every cluster; the last DescribeClusters answered \
             {status} {body:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// What the message of a refused modification must say.
enum Wording {
    /// The whole message, for the refusal AWS words about the NODE that blocks a delete:
    /// fixed text around the blocking node's id.
    Exactly(String),
    /// A message that states the cluster is not in the `available` state, the refusal the
    /// model documents for the other gated operations.
    StatesNotAvailable,
}

/// One row of the gated-modification table: the case, the cluster's name, how many nodes
/// it is created with, the gated operation, the request body (valid for the settled
/// cluster, so only the cluster's status can refuse it) and the wording expected inside the
/// owed move.
type GatedRow = (&'static str, &'static str, i64, &'static str, Value, Wording);

#[tokio::test]
async fn every_state_gated_modification_is_refused_inside_the_owed_move_and_taken_after_it() {
    let router = emulator();

    // Rows differ along the operation the model gates on `available`, and along the request
    // that operation needs to be valid for the settled cluster: a delete, a reboot of a
    // node, an update of a cluster-level setting, a grow and a shrink.
    let rows: [GatedRow; 5] = [
        (
            "delete",
            "gated-delete",
            1,
            "DeleteCluster",
            json!({ "ClusterName": "gated-delete" }),
            // The delete of a cluster whose nodes are not settled is worded about the node
            // that blocks it, as the recorded AWS answer words it.
            Wording::Exactly("Node gated-delete-a is not in a valid state to be deleted.".to_string()),
        ),
        (
            "reboot",
            "gated-reboot",
            1,
            "RebootNode",
            json!({ "ClusterName": "gated-reboot", "NodeId": "gated-reboot-a" }),
            Wording::StatesNotAvailable,
        ),
        (
            "update",
            "gated-update",
            1,
            "UpdateCluster",
            json!({ "ClusterName": "gated-update", "Description": "a described cluster" }),
            Wording::StatesNotAvailable,
        ),
        (
            "grow",
            "gated-grow",
            1,
            "IncreaseReplicationFactor",
            json!({ "ClusterName": "gated-grow", "NewReplicationFactor": 2 }),
            Wording::StatesNotAvailable,
        ),
        (
            "shrink",
            "gated-shrink",
            3,
            "DecreaseReplicationFactor",
            json!({ "ClusterName": "gated-shrink", "NewReplicationFactor": 2 }),
            Wording::StatesNotAvailable,
        ),
    ];

    for (case, name, nodes, operation, request, wording) in rows {
        let (status, body) = call(&router, "CreateCluster", create_cluster_body(name, nodes)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateCluster got {status} {body:?}"
        );

        // The cluster is READABLE in the status the create answered with: that is what makes
        // the state-gated refusal below reachable at all.
        let coming_up = read_now(&router, case, name).await;
        assert_eq!(
            coming_up["Status"],
            json!(state::CLUSTER_CREATING),
            "case {case:?}: expected the read inside the create's span to report \
             {:?}, got {coming_up:?}",
            state::CLUSTER_CREATING
        );

        let (status, body) = call(&router, operation, request.clone()).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "InvalidClusterStateFault"),
            "case {case:?}: {operation} inside the create's span is refused, \
             got {status} {body:?}"
        );
        let message = error_message(&body);
        match &wording {
            Wording::Exactly(expected) => assert_eq!(
                &message, expected,
                "case {case:?}: {operation} must be refused with the documented wording, \
                 got {message:?}"
            ),
            Wording::StatesNotAvailable => {
                let states = format!("not in the {} state", state::CLUSTER_AVAILABLE);
                assert!(
                    message.contains(&states),
                    "case {case:?}: {operation} must be refused with a message stating \
                     {states:?}, got {message:?}"
                );
            }
        }

        // The refused call changed nothing: the cluster is still coming up, with the node
        // count it was created with, and it still completes the move it was owed.
        let after = read_now(&router, case, name).await;
        assert_eq!(
            (after["Status"].clone(), after["TotalNodes"].clone()),
            (json!(state::CLUSTER_CREATING), json!(nodes)),
            "case {case:?}: a refused {operation} leaves the owed move alone, got {after:?}"
        );

        // And once the clock HAS made that move, the very same request is taken.
        cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} on the settled cluster got {status} {body:?}"
        );
    }
}

/// One row of the mixed-stage table: the case, the cluster's name, how many nodes it is
/// created with, the call that starts the move it is read inside (`None` for the create
/// itself), the cluster status THAT CALL ANSWERS with, the cluster status a READ then
/// reports — the same one while the move has work left to do, the end of the move where it
/// has none — the node status at least one of its nodes then carries (`None` where the read
/// withholds node-level detail), and the node count the cluster holds once the move has
/// been made.
type MixedRow = (
    &'static str,
    &'static str,
    i64,
    Option<(&'static str, Value)>,
    &'static str,
    &'static str,
    Option<&'static str>,
    usize,
);

#[tokio::test]
async fn one_read_reports_every_cluster_as_it_stands_whatever_move_each_is_owed() {
    let router = emulator();

    // Rows differ along the call that starts the owed move, the statuses it leaves behind,
    // and whether that move has work left to do at all. They are read together, by ONE
    // DescribeClusters that names no cluster, so no cluster's reported status depends on
    // what another cluster is owed.
    let rows: [MixedRow; 6] = [
        (
            "still coming up",
            "mixed-create",
            1,
            None,
            state::CLUSTER_CREATING,
            state::CLUSTER_CREATING,
            None,
            1,
        ),
        (
            "an update's span",
            "mixed-update",
            1,
            Some((
                // An update of what the cluster's NODES run behind is applied by the nodes,
                // so it is this kind of update that leaves the cluster `modifying`.
                "UpdateCluster",
                json!({
                    "ClusterName": "mixed-update",
                    "SecurityGroupIds": ["sg-0000000000dax0001"],
                }),
            )),
            state::CLUSTER_MODIFYING,
            state::CLUSTER_MODIFYING,
            Some(state::NODE_AVAILABLE),
            1,
        ),
        (
            "a grow's span",
            "mixed-grow",
            1,
            Some((
                "IncreaseReplicationFactor",
                json!({ "ClusterName": "mixed-grow", "NewReplicationFactor": 2 }),
            )),
            state::CLUSTER_MODIFYING,
            state::CLUSTER_MODIFYING,
            Some(state::NODE_CREATING),
            2,
        ),
        (
            "a shrink's span",
            "mixed-shrink",
            3,
            Some((
                "DecreaseReplicationFactor",
                json!({ "ClusterName": "mixed-shrink", "NewReplicationFactor": 2 }),
            )),
            // Giving nodes up leaves the cluster nothing to bring into service, so the
            // move the answer above reports is owed AT ONCE: the read reports the cluster
            // already holding the smaller node list, all of it serving.
            state::CLUSTER_MODIFYING,
            state::CLUSTER_AVAILABLE,
            Some(state::NODE_AVAILABLE),
            2,
        ),
        (
            "a reboot's span",
            "mixed-reboot",
            2,
            Some((
                "RebootNode",
                json!({ "ClusterName": "mixed-reboot", "NodeId": "mixed-reboot-b" }),
            )),
            state::CLUSTER_MODIFYING,
            state::CLUSTER_MODIFYING,
            Some(state::NODE_REBOOTING),
            2,
        ),
        (
            "a delete's span",
            "mixed-delete",
            1,
            Some((
                "DeleteCluster",
                json!({ "ClusterName": "mixed-delete" }),
            )),
            state::CLUSTER_DELETING,
            state::CLUSTER_DELETING,
            None,
            0,
        ),
    ];

    // Every cluster whose move is started by a LATER call is brought into service first.
    for (case, name, nodes, starter, ..) in &rows {
        if starter.is_some() {
            let (status, body) =
                call(&router, "CreateCluster", create_cluster_body(name, *nodes)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateCluster got {status} {body:?}"
            );
        }
    }
    settle_every_cluster(&router).await;

    // Now each cluster is put into the status it is to be read in: the starter call for the
    // rows that have one, and the create itself for the row that does not.
    for (case, name, nodes, starter, answered_status, ..) in &rows {
        let (operation, request) = match starter {
            Some((operation, request)) => (*operation, request.clone()),
            None => ("CreateCluster", create_cluster_body(name, *nodes)),
        };
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} got {status} {body:?}"
        );
        assert_eq!(
            body["Cluster"]["Status"],
            json!(*answered_status),
            "case {case:?}: {operation} answers the transient status, got {body:?}"
        );
    }

    // ONE read, naming no cluster: every cluster is reported as its own starter left it —
    // in the status that call answered with while the move it started has work left to do,
    // and at the end of that move where it has none.
    let (status, body) = call(&router, "DescribeClusters", json!({})).await;
    assert_eq!(status, 200, "DescribeClusters got {status} {body:?}");
    let reported: BTreeMap<String, Value> = body["Clusters"]
        .as_array()
        .map(|clusters| {
            clusters
                .iter()
                .map(|cluster| {
                    (
                        cluster["ClusterName"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        cluster.clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    for (case, name, _, _, _, read_status, node_status, _) in &rows {
        let cluster = reported
            .get(*name)
            .unwrap_or_else(|| panic!("case {case:?}: {name:?} must be reported, got {body:?}"));
        assert_eq!(
            cluster["Status"],
            json!(*read_status),
            "case {case:?}: expected one read of every cluster to report {read_status:?}, \
             got {cluster:?}"
        );
        let statuses = node_statuses(cluster);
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

        // A read that names only this cluster agrees: what the read reports is this
        // cluster's own state, not an artefact of reading the others with it.
        let alone = read_now(&router, case, name).await;
        assert_eq!(
            alone["Status"],
            json!(*read_status),
            "case {case:?}: a read of {name:?} alone must agree with the read of all, \
             got {alone:?}"
        );
    }

    // And every owed move IS made: what was coming up or changing settles with the node
    // count the starter asked for, and what was deleting is gone.
    for (case, name, _, _, _, _, _, settled_nodes) in &rows {
        if *settled_nodes == 0 {
            cluster_gone(&router, case, name).await;
            continue;
        }
        let settled = cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
        let statuses = node_statuses(&settled);
        assert_eq!(
            (statuses.len(), settled["ActiveNodes"].clone()),
            (
                *settled_nodes,
                json!(i64::try_from(*settled_nodes).expect("a small node count"))
            ),
            "case {case:?}: expected {settled_nodes} nodes, all serving, got {settled:?}"
        );
        assert!(
            statuses
                .iter()
                .all(|status| status == state::NODE_AVAILABLE),
            "case {case:?}: expected every node settled, got {statuses:?}"
        );
    }
}

#[tokio::test]
async fn a_reboot_is_observable_on_the_node_it_names_and_moves_no_node_create_time() {
    let router = emulator();
    let name = "reboot-observable";
    let settled = available_cluster(&router, name, 3).await;
    let created_at = node_create_times(&settled);
    let ids: Vec<String> = created_at.keys().cloned().collect();
    assert_eq!(
        ids.len(),
        3,
        "the cluster must report the three nodes it was created with, got {settled:?}"
    );

    // Rows: each node of the cluster in turn, so what is asserted holds for whichever node
    // a reboot names rather than for the first one only.
    for rebooted in &ids {
        let (status, body) = call(
            &router,
            "RebootNode",
            json!({ "ClusterName": name, "NodeId": rebooted }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {rebooted:?}: RebootNode got {status} {body:?}"
        );

        // An INDEPENDENT read, inside the span the reboot is owed its end over, sees the
        // node out of `available` and the cluster changing.
        let during = read_now(&router, rebooted, name).await;
        assert_eq!(
            during["Status"],
            json!(state::CLUSTER_MODIFYING),
            "case {rebooted:?}: expected the cluster reported as {:?}, got {during:?}",
            state::CLUSTER_MODIFYING
        );
        let expected: BTreeMap<String, String> = ids
            .iter()
            .map(|id| {
                let status = if id == rebooted {
                    state::NODE_REBOOTING
                } else {
                    state::NODE_AVAILABLE
                };
                (id.clone(), status.to_string())
            })
            .collect();
        assert_eq!(
            node_status_by_id(&during),
            expected,
            "case {rebooted:?}: only the node the reboot names leaves {:?}, got {during:?}",
            state::NODE_AVAILABLE
        );
        // "capable of serving requests" (`Cluster$ActiveNodes`): the rebooting node is not.
        assert_eq!(
            (during["TotalNodes"].clone(), during["ActiveNodes"].clone()),
            (json!(3), json!(2)),
            "case {rebooted:?}: the rebooting node must not count as active, got {during:?}"
        );
        // A reboot restarts a node; it does not re-create it, so no node's creation
        // instant moves.
        assert_eq!(
            node_create_times(&during),
            created_at,
            "case {rebooted:?}: no NodeCreateTime may move across a reboot, got {during:?}"
        );

        // Looking again until the move has been made reports every node serving again.
        let after = cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
        let statuses = node_status_by_id(&after);
        assert!(
            statuses.len() == 3
                && statuses
                    .values()
                    .all(|status| status == state::NODE_AVAILABLE),
            "case {rebooted:?}: expected every node back in service, got {after:?}"
        );
        assert_eq!(
            node_create_times(&after),
            created_at,
            "case {rebooted:?}: no NodeCreateTime may move while settling, got {after:?}"
        );
    }
}

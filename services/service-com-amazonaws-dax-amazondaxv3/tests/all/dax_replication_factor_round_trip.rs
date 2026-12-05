// SPDX-License-Identifier: CC0-1.0

//! Scaling a DAX cluster up and down, as a client that READS THE CLUSTER BACK after each
//! call sees it.
//!
//! The rule under test: a call that leaves a cluster coming up or bringing nodes up owes
//! it a move back into service, and the emulator owes that move within its own span
//! (`state::STATUS_SETTLE_DELAY`) — so a client that LOOKS AGAIN until the cluster reports
//! `available` sees the node count the call asked for serving requests, every leg of a
//! scaling round trip. Each leg waits for that CONDITION rather than for a fixed time, so
//! what is asserted does not depend on how fast or how loaded the host is.
//!
//! Nothing a cluster still has work for settles EARLY for that, and no read waits the move
//! out: the call that starts such a move answers with the transient status, a read taken
//! straight afterwards reports that same status, and a second modification inside the span
//! still meets the state error that status causes. All three are asserted below. A call that
//! leaves the cluster no work — a shrink, which only gives nodes up — is owed its move at
//! once instead; `dax_scaling_round_trip_cost.rs` is where that half of the rule is pinned.
//!
//! Every case drives `POST /` with `X-Amz-Target: AmazonDAXV3.<Operation>` through the same
//! `MultiServiceRouter` the production router builds, so what is asserted is the HTTP
//! behaviour a DAX SDK client sees. The tables span the CLASS the rule covers — how many
//! nodes a leg adds or gives up, which direction it goes, how many legs there are, whether
//! the shrink names the nodes it gives up, and whether the read names the cluster — and the
//! grow-then-shrink round trip the issue reported is one row.

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::dax_account_network::{call, cluster_in_status, emulator, error_code};

/// A role ARN to pass as the required `IamRoleArn`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/DAXRole";

/// A node type to pass as the required `NodeType`.
const NODE_TYPE: &str = "dax.t3.small";

/// A `CreateCluster` body with the required members filled in.
fn create_cluster_body(name: &str, replication_factor: i64) -> Value {
    json!({
        "ClusterName": name,
        "NodeType": NODE_TYPE,
        "ReplicationFactor": replication_factor,
        "IamRoleArn": ROLE_ARN,
    })
}

/// The cluster `name` as `DescribeClusters` reports it once the move it is owed has been
/// made: looked for in a loop ([`cluster_in_status`]) rather than waited out.
async fn read_settled(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let cluster = cluster_in_status(router, name, state::CLUSTER_AVAILABLE).await;
    assert_eq!(
        cluster["Status"],
        json!(state::CLUSTER_AVAILABLE),
        "case {case:?}: expected {name:?} settled, got {cluster:?}"
    );
    cluster
}

/// The `NodeId`s a cluster view reports.
pub fn node_ids(cluster: &Value) -> Vec<String> {
    cluster["Nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|node| node["NodeId"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Assert `cluster` is a settled view of a cluster holding exactly `nodes` nodes, every one
/// of them serving requests.
pub fn assert_in_service(case: &str, leg: &str, cluster: &Value, nodes: i64) {
    assert_eq!(
        cluster["Status"],
        json!(state::CLUSTER_AVAILABLE),
        "case {case:?} leg {leg:?}: expected the settled cluster, got {cluster:?}"
    );
    assert_eq!(
        cluster["TotalNodes"],
        json!(nodes),
        "case {case:?} leg {leg:?}: expected TotalNodes {nodes}, got {cluster:?}"
    );
    assert_eq!(
        cluster["ActiveNodes"],
        json!(nodes),
        "case {case:?} leg {leg:?}: expected every one of {nodes} nodes to serve requests, \
         got {cluster:?}"
    );
    assert_eq!(
        i64::try_from(node_ids(cluster).len()).unwrap_or(-1),
        nodes,
        "case {case:?} leg {leg:?}: expected {nodes} nodes reported, got {cluster:?}"
    );
    assert_eq!(
        cluster["NodeIdsToRemove"],
        Value::Null,
        "case {case:?} leg {leg:?}: no removal is pending once the move was made, \
         got {cluster:?}"
    );
}

/// Scale `name` to `nodes` with the operation that direction asks for, assert the call
/// answers the transient status the span owes, and return the leg's label.
pub async fn scale(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    from: i64,
    to: i64,
) -> String {
    let leg = format!("{from} -> {to}");
    let operation = if to > from {
        "IncreaseReplicationFactor"
    } else {
        "DecreaseReplicationFactor"
    };
    let (status, body) = call(
        router,
        operation,
        json!({ "ClusterName": name, "NewReplicationFactor": to }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?} leg {leg:?}: {operation} got {status} {body:?}"
    );
    assert_eq!(
        body["Cluster"]["Status"],
        json!(state::CLUSTER_MODIFYING),
        "case {case:?} leg {leg:?}: the call that starts the move answers the transient \
         status, got {body:?}"
    );
    leg
}

// ---------------------------------------------------------------------------
// Rule: the move a create or a scaling call owes a cluster — `creating`/`modifying` back
// to `available`, with the nodes it asked for serving requests — falls due within the
// span the emulator owes it over, so a client that looks again until the cluster reports
// `available` observes the end state of every leg.
// Source: `IncreaseReplicationFactor` ("Adds one or more nodes to a DAX cluster"),
// `DecreaseReplicationFactor` ("Removes one or more nodes from a DAX cluster") and
// `Cluster$ActiveNodes` ("The number of nodes in the cluster that are active", i.e.
// "capable of serving requests").
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_scaling_round_trip_completes_on_every_leg() {
    let router = emulator();

    // Rows differ along what the rule generalises over: the node count each leg lands on,
    // how big a step it is, which direction it goes first, and how many legs there are.
    // The first number is the `ReplicationFactor` the cluster is created with.
    let cases: [(&str, &str, &[i64]); 5] = [
        ("grow then shrink", "grow-then-shrink", &[1, 3, 1]),
        ("one node at a time", "one-at-a-time", &[2, 3, 2]),
        ("two grows then one shrink", "two-grows", &[1, 2, 5, 1]),
        ("shrink first, then grow past the start", "shrink-first", &[3, 1, 4]),
        ("the smallest round trip", "smallest", &[1, 2, 1]),
    ];

    for (case, name, factors) in cases {
        let created = factors[0];

        let (status, body) = call(&router, "CreateCluster", create_cluster_body(name, created)).await;
        assert_eq!(status, 200, "case {case:?}: CreateCluster got {status} {body:?}");
        assert_eq!(
            body["Cluster"]["Status"],
            json!(state::CLUSTER_CREATING),
            "case {case:?}: the create answers the transient status, got {body:?}"
        );
        let cluster = read_settled(&router, case, name).await;
        assert_in_service(case, "create", &cluster, created);

        let mut held = created;
        for &wanted in &factors[1..] {
            let leg = scale(&router, case, name, held, wanted).await;
            let cluster = read_settled(&router, case, name).await;
            assert_in_service(case, &leg, &cluster, wanted);
            held = wanted;
        }
    }
}

// ---------------------------------------------------------------------------
// Rule, over the other forms the same leg takes: a shrink that NAMES the nodes it gives up
// keeps the same invariant, and so does a read that names no cluster at all (the read a
// client uses to list what it has).
// Source: `DecreaseReplicationFactor$NodeIdsToRemove` ("The unique identifiers of the
// nodes to be removed from the cluster") and `DescribeClusters$ClusterNames`.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_named_shrink_and_an_unnamed_read_complete_too() {
    let router = emulator();
    let case = "named-shrink";
    let name = "named-shrink";

    let (status, body) = call(&router, "CreateCluster", create_cluster_body(name, 1)).await;
    assert_eq!(status, 200, "case {case:?}: CreateCluster got {status} {body:?}");

    // The create's own leg, read back WITHOUT naming the cluster: a read that reports every
    // cluster it holds is owed the same move.
    read_settled(&router, case, name).await;
    let (status, body) = call(&router, "DescribeClusters", json!({})).await;
    assert_eq!(status, 200, "case {case:?}: DescribeClusters got {status} {body:?}");
    let clusters = body["Clusters"].as_array().expect("Clusters is a list");
    assert_eq!(
        clusters.len(),
        1,
        "case {case:?}: the one stored cluster must be reported, got {body:?}"
    );
    assert_in_service(case, "create, unnamed read", &clusters[0], 1);

    let leg = scale(&router, case, name, 1, 3).await;
    let grown = read_settled(&router, case, name).await;
    assert_in_service(case, &leg, &grown, 3);
    let grown_ids = node_ids(&grown);

    // Give up a node the cluster carries, by name.
    let giving_up = grown_ids[1].clone();
    let (status, body) = call(
        &router,
        "DecreaseReplicationFactor",
        json!({
            "ClusterName": name,
            "NewReplicationFactor": 2,
            "NodeIdsToRemove": [giving_up.clone()],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DecreaseReplicationFactor got {status} {body:?}"
    );
    assert_eq!(
        body["Cluster"]["NodeIdsToRemove"],
        json!([giving_up.clone()]),
        "case {case:?}: the node being given up is named until it is gone, got {body:?}"
    );

    let shrunk = read_settled(&router, case, name).await;
    assert_in_service(case, "3 -> 2, named", &shrunk, 2);
    assert!(
        !node_ids(&shrunk).contains(&giving_up),
        "case {case:?}: the node named for removal is gone, got {shrunk:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule: nothing settles EARLY to achieve the above, and no read waits a move out. The
// span a move is owed over is non-zero, so the call that starts it answers the transient
// status, a read taken straight afterwards reports that same status, and a modification
// made inside that span is refused with `InvalidClusterStateFault`, leaving the store
// alone.
// Source: `InvalidClusterStateFault` ("The requested DAX cluster is not in the available
// state") and `IncreaseReplicationFactor`/`UpdateCluster`, which act on an available
// cluster.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_modification_inside_the_owed_span_is_still_refused() {
    let router = emulator();

    // Rows: the two transient statuses a cluster carries while a move into service is
    // owed — the one a create leaves behind, and the one a scaling call leaves behind —
    // each with a modification attempted straight after, with no read in between.
    let cases: [(&str, &str); 2] = [
        ("inside the create's span", state::CLUSTER_CREATING),
        ("inside the scaling call's span", state::CLUSTER_MODIFYING),
    ];

    for (case, expected) in cases {
        let name = format!("owed-{expected}");
        let (status, body) = call(&router, "CreateCluster", create_cluster_body(&name, 2)).await;
        assert_eq!(status, 200, "case {case:?}: CreateCluster got {status} {body:?}");
        if expected == state::CLUSTER_MODIFYING {
            // Settle the create, then start the scaling call whose own span the
            // modifications below land inside.
            let cluster = read_settled(&router, case, &name).await;
            assert_in_service(case, "create", &cluster, 2);
            scale(&router, case, &name, 2, 3).await;
        }

        // The read a client takes straight after the call reports the cluster AS IT STANDS:
        // the transient status the call answered with, never the end of the move.
        let (status, body) = call(
            &router,
            "DescribeClusters",
            json!({ "ClusterNames": [name.clone()] }),
        )
        .await;
        assert_eq!(
            (status, &body["Clusters"][0]["Status"]),
            (200, &json!(expected)),
            "case {case:?}: a read inside the owed span reports the transient status, \
             got {status} {body:?}"
        );

        for operation in ["IncreaseReplicationFactor", "UpdateCluster"] {
            let mut request = json!({ "ClusterName": name.clone() });
            if operation == "IncreaseReplicationFactor" {
                request["NewReplicationFactor"] = json!(6);
            } else {
                request["Description"] = json!("while the move is owed");
            }
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: {operation} must be refused while the move is owed, \
                 got {status} {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidClusterStateFault",
                "case {case:?}: {operation} expected InvalidClusterStateFault, got {body:?}"
            );
        }

        // The refused modifications changed nothing: the cluster settles into the node
        // count the accepted calls asked for.
        let settled = read_settled(&router, case, &name).await;
        let nodes = if expected == state::CLUSTER_MODIFYING { 3 } else { 2 };
        assert_in_service(case, "after the refusals", &settled, nodes);
    }
}

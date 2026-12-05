// SPDX-License-Identifier: CC0-1.0

//! What a client has to LOOK FOR to drive a round trip of several scaling legs.
//!
//! The rule under test: the move the emulator owes a cluster is the work that cluster still
//! has to do for the call that started it. A call that has to bring something into service
//! — a cluster coming up, a node coming up or restarting, a change its nodes apply — is
//! owed a span (`state::STATUS_SETTLE_DELAY`), and the cluster reports the non-terminal
//! status that call answered with until the move has been made, which is how a client
//! discovers the transition and what makes the state-gated refusals reachable. A call that
//! brings NOTHING into service is owed no span: the nodes a `DecreaseReplicationFactor`
//! gives up stop serving the moment it is answered — which is what its answer reports, the
//! cluster `modifying`, the given-up nodes still reported in `deleting` and named in
//! `Cluster$NodeIdsToRemove` — so the very next read reports that cluster holding the
//! smaller node list, every node of it serving. A client is therefore charged a look for
//! the legs that bring capacity up and none for the legs that give it up, however many legs
//! its round trip has.
//!
//! Sources: `IncreaseReplicationFactor` ("Adds one or more nodes to a DAX cluster"),
//! `DecreaseReplicationFactor` ("Removes one or more nodes from a DAX cluster"),
//! `Cluster$ActiveNodes` (the nodes "capable of serving requests") and
//! `Cluster$NodeIdsToRemove` ("A list of nodes to be removed from the cluster").
//!
//! The tables span the class the rule covers: how many nodes a leg gives up or brings up,
//! whether the shrink names the nodes it gives up, which direction a round trip starts in,
//! and how many legs it has. Every case drives `POST /` with
//! `X-Amz-Target: AmazonDAXV3.<Operation>` through the same `MultiServiceRouter` the
//! production router builds.

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;

use crate::dax_account_network::{call, cluster_in_status, emulator};
use crate::dax_replication_factor_round_trip::{assert_in_service, node_ids, scale};
use crate::dax_transient_state_is_reachable::available_cluster;
use crate::dax_transient_status_is_readable::{node_statuses, read_now};

/// The `NodeIdsToRemove` a cluster view names.
fn giving_up(cluster: &Value) -> Vec<String> {
    cluster["NodeIdsToRemove"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the shrink table: the case, the cluster's name, how many nodes it is created
/// with, the factor the shrink asks for, and the node suffixes the request NAMES (empty
/// where it leaves the choice to the service).
type ShrinkRow = (&'static str, &'static str, i64, i64, &'static [&'static str]);

// ---------------------------------------------------------------------------
// Rule: a leg that only gives nodes up has nothing to bring into service, so the move it
// starts is owed at once and the next read of the cluster is the end of it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_shrink_is_in_its_end_state_from_the_very_next_read() {
    let router = emulator();

    // Rows differ along what the rule generalises over: how many nodes the cluster holds,
    // how many of them it gives up, and whether the request names which ones.
    let rows: [ShrinkRow; 5] = [
        ("one node, unnamed", "cost-one", 3, 2, &[]),
        ("two nodes, unnamed", "cost-two", 3, 1, &[]),
        ("one node, named", "cost-named", 2, 1, &["a"]),
        ("one named of two given up", "cost-partly-named", 4, 2, &["b"]),
        ("four nodes at once", "cost-four", 5, 1, &[]),
    ];

    for (case, name, created, requested, named) in rows {
        available_cluster(&router, name, created).await;

        let mut request = json!({ "ClusterName": name, "NewReplicationFactor": requested });
        if !named.is_empty() {
            request["NodeIdsToRemove"] = json!(named
                .iter()
                .map(|suffix| format!("{name}-{suffix}"))
                .collect::<Vec<String>>());
        }
        let (status, body) = call(&router, "DecreaseReplicationFactor", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DecreaseReplicationFactor got {status} {body:?}"
        );

        // The call that gives the nodes up reports the removal as the model has it: the
        // cluster `modifying`, the nodes going still reported, in `deleting`, and named.
        let answered = body["Cluster"].clone();
        assert_eq!(
            (answered["Status"].clone(), answered["TotalNodes"].clone()),
            (json!(state::CLUSTER_MODIFYING), json!(created)),
            "case {case:?}: expected the cluster still reporting its {created} nodes while \
             giving some up, got {answered:?}"
        );
        let given_up = giving_up(&answered);
        assert_eq!(
            i64::try_from(given_up.len()).unwrap_or(-1),
            created - requested,
            "case {case:?}: expected {} nodes named for removal, got {answered:?}",
            created - requested
        );
        for suffix in named {
            let wanted = format!("{name}-{suffix}");
            assert!(
                given_up.contains(&wanted),
                "case {case:?}: expected {wanted:?} among the nodes given up, got {given_up:?}"
            );
        }
        let answered_statuses = node_statuses(&answered);
        assert_eq!(
            answered_statuses
                .iter()
                .filter(|status| *status == state::NODE_DELETING)
                .count(),
            given_up.len(),
            "case {case:?}: expected every node given up reported as {:?}, got \
             {answered_statuses:?}",
            state::NODE_DELETING
        );

        // ONE read, with no looking again: the removal was owed at the instant the call
        // above was answered, so this read is the end of the move.
        let read = read_now(&router, case, name).await;
        assert_in_service(case, "shrink", &read, requested);
        let held = node_ids(&read);
        for gone in &given_up {
            assert!(
                !held.contains(gone),
                "case {case:?}: expected {gone:?} gone from the cluster, got {held:?}"
            );
        }
        let read_statuses = node_statuses(&read);
        assert!(
            !read_statuses.is_empty()
                && read_statuses
                    .iter()
                    .all(|status| status == state::NODE_AVAILABLE),
            "case {case:?}: expected every node that stayed serving, got {read_statuses:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule, over a whole round trip: each leg is owed its own move and no leg's move outlives
// the leg that started it, so a client reaches the end state of every leg — the legs that
// bring capacity up by looking again until the move has been made, the legs that give it up
// at the first look — whatever direction the trip starts in and however many legs it has.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_round_trip_reaches_every_legs_end_state_whatever_its_legs_are() {
    let router = emulator();

    // Rows differ along the number of legs, the direction the trip starts in and the step
    // each leg takes. The grow-then-shrink trip is one row; the others drive more legs, so
    // what is asserted does not depend on there being three. The first number is the
    // `ReplicationFactor` the cluster is created with.
    let cases: [(&str, &str, &[i64]); 3] = [
        ("grow then shrink", "trip-grow-shrink", &[1, 3, 1]),
        ("shrink first, then grow past the start", "trip-shrink-first", &[3, 1, 4]),
        ("alternating legs", "trip-alternating", &[2, 3, 2, 3, 1]),
    ];

    for (case, name, factors) in cases {
        let created = available_cluster(&router, name, factors[0]).await;
        assert_in_service(case, "create", &created, factors[0]);

        let mut held = factors[0];
        for &wanted in &factors[1..] {
            let leg = scale(&router, case, name, held, wanted).await;
            let read = read_now(&router, case, name).await;
            if wanted < held {
                // Nothing has to come into service for this leg: the first read is the end
                // of it, with the node count the call asked for serving requests.
                assert_in_service(case, &leg, &read, wanted);
            } else {
                // This leg brings nodes up, so the status the call answered with is what
                // the read reports until the move has been made — and looking again until
                // it has reports the node count the call asked for.
                assert_eq!(
                    read["Status"],
                    json!(state::CLUSTER_MODIFYING),
                    "case {case:?} leg {leg:?}: expected the read inside the owed move to \
                     report {:?}, got {read:?}",
                    state::CLUSTER_MODIFYING
                );
                let reached = cluster_in_status(&router, name, state::CLUSTER_AVAILABLE).await;
                assert_in_service(case, &leg, &reached, wanted);
            }
            held = wanted;
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The WHOLE managed node group and cluster teardown SEQUENCE a client drives, reached by
//! POLLING alone.
//!
//! RULE: every modelled transition of these two resources is owed by the clock and becomes
//! observable to a caller that only re-reads the API — `CREATING` -> `ACTIVE` for a node
//! group, `UPDATING` -> `ACTIVE` carrying the change an accepted `UpdateNodegroupConfig`
//! held, `DELETING` -> gone (`ResourceNotFoundException`, HTTP 404) for the node group, and
//! the cluster's own `DELETING` -> gone — and the refusals that guard the sequence are
//! reachable at the points the state machine puts them: `DeleteCluster` while the cluster
//! still has a node group is `ResourceInUseException` (HTTP 409), and `DeleteCluster` of a
//! cluster whose deletion protection is on is refused `InvalidRequestException` (HTTP 400)
//! — before its dependents are even looked at — until an `UpdateClusterConfig` turns that
//! protection off. Nothing in the sequence needs a second call to the same read to make
//! progress: each step settles on its own after the span the service owes it, so a client
//! pays one span per step rather than one per read.
//!
//! The suites beside this one cover each step's own rule and each refusal's own wording
//! ([`crate::nodegroup_lifecycle`], [`crate::nodegroup_config_update`],
//! [`crate::asynchronous_child_removal`], [`crate::cluster_admission_rules`],
//! [`crate::cluster_deletion_window`]). This one covers the SEQUENCE: it advances no clock
//! and sleeps for no span, it only looks again until each documented condition holds or a
//! generous deadline passes — so what it proves is that a client which knows nothing but
//! the API gets from a created cluster to a torn-down one, and that the refusals behind
//! each barrier are observed on the way.
//!
//! The table spans what the sequence generalises over: whether the cluster carries deletion
//! protection (which adds the refuse-then-disable-then-succeed leg) and how many node groups
//! stand in the way of the cluster's own delete (one, and two deleted in turn), because the
//! dependency refusal is about the SET of node groups the cluster still has rather than
//! about one of them.
//!
//! The wire harness is the crate's one copy in `tests/all/wire.rs`, and the cluster and node
//! group calls are the ones the suites above own.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{
    create as create_cluster_with, describe_until_absent, describe_when_active,
    minimal_request as cluster_request, REGION,
};
use crate::nodegroup_lifecycle::{create_nodegroup_in, minimal_request as nodegroup_request};
use crate::wire::{call, emulator, encode_label, error_code, Answer};

/// How long a polled condition is given before the case fails. Generous on purpose: every
/// span this sequence waits out is one the service chose in milliseconds or a few seconds,
/// so a deadline in minutes leaves a loaded host all the room it needs and is never the
/// thing a case measures.
const DEADLINE: Duration = Duration::from_secs(120);

/// How often a polled read is repeated. Short, because the wait is for the CONDITION: the
/// loop ends on the first read that holds.
const INTERVAL: Duration = Duration::from_millis(50);

/// The sentence Amazon EKS refuses a `DeleteCluster` of a cluster that still has node groups
/// with, under `ResourceInUseException`.
const NODEGROUPS_ATTACHED_MESSAGE: &str = "Cluster has nodegroups attached";

/// The not-found sentence an operation addressing a resource INSIDE a cluster reports, in
/// its entirety.
const RESOURCE_NOT_FOUND_MESSAGE: &str = "The requested resource does not exist.";

/// The sentence Amazon EKS refuses a `DeleteCluster` of a cluster whose deletion protection
/// is on with, under `InvalidRequestException` — naming the cluster the request addressed.
fn deletion_protected_message(cluster: &str) -> String {
    format!("Cluster {cluster} cannot be deleted while DeletionProtection is enabled.")
}

/// The status that refusal carries (`InvalidRequestException`'s modelled HTTP code).
const INVALID_REQUEST_STATUS: u16 = 400;

/// The status a dependency refusal carries (`ResourceInUseException`'s modelled HTTP code).
const IN_USE_STATUS: u16 = 409;

/// One row of the table: the case, whether the cluster is created with deletion protection
/// on, and how many node groups the sequence puts in the way of the cluster's own delete.
struct Row {
    case: &'static str,
    deletion_protection: bool,
    nodegroups: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one node group, no deletion protection",
            deletion_protection: false,
            nodegroups: 1,
        },
        Row {
            case: "two node groups, deleted in turn",
            deletion_protection: false,
            nodegroups: 2,
        },
        Row {
            case: "one node group, deletion protection on",
            deletion_protection: true,
            nodegroups: 1,
        },
    ]
}

async fn describe_nodegroup(router: &MultiServiceRouter, cluster: &str, name: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/node-groups/{}",
            encode_label(cluster),
            encode_label(name)
        ),
        "",
    )
    .await
}

async fn delete_nodegroup(router: &MultiServiceRouter, cluster: &str, name: &str) -> Answer {
    call(
        router,
        REGION,
        "DELETE",
        &format!(
            "/clusters/{}/node-groups/{}",
            encode_label(cluster),
            encode_label(name)
        ),
        "",
    )
    .await
}

async fn update_nodegroup_config(
    router: &MultiServiceRouter,
    cluster: &str,
    name: &str,
    body: &serde_json::Value,
) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!(
            "/clusters/{}/node-groups/{}/update-config",
            encode_label(cluster),
            encode_label(name)
        ),
        &body.to_string(),
    )
    .await
}

async fn delete_cluster(router: &MultiServiceRouter, cluster: &str) -> Answer {
    call(
        router,
        REGION,
        "DELETE",
        &format!("/clusters/{}", encode_label(cluster)),
        "",
    )
    .await
}

/// Re-read the node group until `holds` accepts the answer, and report that answer. Fails
/// the case with what it last saw when the deadline passes first — the wait is for the
/// condition, never for a span.
async fn nodegroup_until<Holds>(
    case: &str,
    what: &str,
    router: &MultiServiceRouter,
    cluster: &str,
    name: &str,
    holds: Holds,
) -> Answer
where
    Holds: Fn(&Answer) -> bool,
{
    let deadline = Instant::now() + DEADLINE;
    let mut last = describe_nodegroup(router, cluster, name).await;
    loop {
        if holds(&last) {
            return last;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} was never reached; the last answer was {last:?}"
        );
        tokio::time::sleep(INTERVAL).await;
        last = describe_nodegroup(router, cluster, name).await;
    }
}

/// The `status` a node group answer reports, as a plain string.
fn nodegroup_status(answered: &Answer) -> String {
    answered.body["nodegroup"]["status"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_client_polling_alone_drives_the_whole_nodegroup_and_cluster_teardown() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            deletion_protection,
            nodegroups,
        } = row;
        let cluster = format!("teardown-sequence-{index}");
        let mut body = cluster_request(&cluster);
        if deletion_protection {
            body["deletionProtection"] = serde_json::json!(true);
        }
        let created = create_cluster_with(&router, &body).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the cluster must be created, got {created:?}"
        );
        // The cluster is owed ACTIVE by the clock, and a caller reaches it by looking again.
        let active = describe_when_active(&router, &cluster).await;
        assert_eq!(
            active.cluster()["status"],
            serde_json::json!("ACTIVE"),
            "case {case:?}: the cluster must reach ACTIVE, got {active:?}"
        );

        // Every node group of the row, created together: each is owed ACTIVE from its own
        // create, so the set settles in one span rather than one span per node group.
        let names: Vec<String> = (0..nodegroups)
            .map(|which| format!("nodes-{index}-{which}"))
            .collect();
        for name in &names {
            let created =
                create_nodegroup_in(&router, REGION, &cluster, &nodegroup_request(name)).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: the node group {name:?} must be created, got {created:?}"
            );
            assert_eq!(
                nodegroup_status(&created),
                "CREATING",
                "case {case:?}: a created node group is reported CREATING, got {created:?}"
            );
        }
        for name in &names {
            let settled = nodegroup_until(
                case,
                "the node group reaching ACTIVE",
                &router,
                &cluster,
                name,
                |answered| nodegroup_status(answered) == "ACTIVE",
            )
            .await;
            assert_eq!(
                nodegroup_status(&settled),
                "ACTIVE",
                "case {case:?}: the node group {name:?} must reach ACTIVE, got {settled:?}"
            );
        }

        // An accepted `UpdateNodegroupConfig` moves the node group out of ACTIVE and back
        // into it, carrying the capacities the request asked for.
        let first = names
            .first()
            .expect("each row creates at least one node group");
        let scaled = update_nodegroup_config(
            &router,
            &cluster,
            first,
            &serde_json::json!({
                "scalingConfig": { "minSize": 1, "maxSize": 3, "desiredSize": 2 },
            }),
        )
        .await;
        assert_eq!(
            scaled.status, 200,
            "case {case:?}: UpdateNodegroupConfig must be accepted, got {scaled:?}"
        );
        let updated = nodegroup_until(
            case,
            "the node group returning to ACTIVE with the requested capacities",
            &router,
            &cluster,
            first,
            |answered| {
                nodegroup_status(answered) == "ACTIVE"
                    && answered.body["nodegroup"]["scalingConfig"]["desiredSize"]
                        == serde_json::json!(2)
            },
        )
        .await;
        assert_eq!(
            updated.body["nodegroup"]["scalingConfig"],
            serde_json::json!({ "minSize": 1, "maxSize": 3, "desiredSize": 2 }),
            "case {case:?}: the settled node group must carry the requested capacities, got \
             {updated:?}"
        );

        // The barrier the cluster's delete meets at this point. Deletion protection is
        // decided BEFORE the cluster's dependents, so a protected cluster reports that
        // refusal here and the dependency one is what an unprotected cluster reports.
        let refused = delete_cluster(&router, &cluster).await;
        if deletion_protection {
            assert_eq!(
                refused.status, INVALID_REQUEST_STATUS,
                "case {case:?}: a protected cluster's delete must be refused \
                 {INVALID_REQUEST_STATUS}, got {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                "InvalidRequestException",
                "case {case:?}: expected InvalidRequestException, got {refused:?}"
            );
            let expected = deletion_protected_message(&cluster);
            assert_eq!(
                refused.message(),
                expected,
                "case {case:?}: expected the message {expected:?}, got {refused:?}"
            );
        } else {
            assert_eq!(
                refused.status, IN_USE_STATUS,
                "case {case:?}: DeleteCluster with node groups attached must be refused \
                 {IN_USE_STATUS}, got {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceInUseException",
                "case {case:?}: expected ResourceInUseException, got {refused:?}"
            );
            assert_eq!(
                refused.message(),
                NODEGROUPS_ATTACHED_MESSAGE,
                "case {case:?}: expected the message {NODEGROUPS_ATTACHED_MESSAGE:?}, got \
                 {refused:?}"
            );
        }

        // Each node group's own removal: accepted with the node group reported DELETING, and
        // finished — the name not found — after the span the service owes it.
        for name in &names {
            let deleting = delete_nodegroup(&router, &cluster, name).await;
            assert_eq!(
                deleting.status, 200,
                "case {case:?}: DeleteNodegroup {name:?} must be accepted, got {deleting:?}"
            );
            assert_eq!(
                nodegroup_status(&deleting),
                "DELETING",
                "case {case:?}: a deleted node group is reported DELETING, got {deleting:?}"
            );
            let gone = nodegroup_until(
                case,
                "the node group leaving the cluster",
                &router,
                &cluster,
                name,
                |answered| answered.status == 404,
            )
            .await;
            assert_eq!(
                error_code(&gone),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException for {name:?}, got {gone:?}"
            );
            assert_eq!(
                gone.message(),
                RESOURCE_NOT_FOUND_MESSAGE,
                "case {case:?}: expected the message {RESOURCE_NOT_FOUND_MESSAGE:?}, got \
                 {gone:?}"
            );
        }

        if deletion_protection {
            // Protection outlives the dependents: with nothing left in the way, the delete
            // is still refused until an update turns the protection off.
            let protected = delete_cluster(&router, &cluster).await;
            assert_eq!(
                protected.status, INVALID_REQUEST_STATUS,
                "case {case:?}: a protected cluster's delete must still be refused \
                 {INVALID_REQUEST_STATUS} once nothing depends on it, got {protected:?}"
            );
            assert_eq!(
                error_code(&protected),
                "InvalidRequestException",
                "case {case:?}: expected InvalidRequestException, got {protected:?}"
            );
            let disabled = call(
                &router,
                REGION,
                "POST",
                &format!("/clusters/{}/update-config", encode_label(&cluster)),
                &serde_json::json!({ "deletionProtection": false }).to_string(),
            )
            .await;
            assert_eq!(
                disabled.status, 200,
                "case {case:?}: UpdateClusterConfig disabling protection must be accepted, \
                 got {disabled:?}"
            );
            // The cluster's own update settles on its own too, which is what makes the
            // delete that follows it reachable by polling alone.
            let settled = describe_when_active(&router, &cluster).await;
            assert_eq!(
                settled.cluster()["deletionProtection"],
                serde_json::json!(false),
                "case {case:?}: the settled cluster must report protection off, got {settled:?}"
            );
        }

        // And the cluster itself: accepted with DELETING, then gone, with the sentence that
        // names the name the request asked for.
        let deleting = delete_cluster(&router, &cluster).await;
        assert_eq!(
            deleting.status, 200,
            "case {case:?}: DeleteCluster must be accepted once nothing depends on the \
             cluster, got {deleting:?}"
        );
        assert_eq!(
            deleting.cluster()["status"],
            serde_json::json!("DELETING"),
            "case {case:?}: a deleted cluster is reported DELETING, got {deleting:?}"
        );
        let gone = describe_until_absent(&router, &cluster).await;
        assert_eq!(
            error_code(&gone),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException for the deleted cluster, got \
             {gone:?}"
        );
        assert_eq!(
            gone.message(),
            format!("No cluster found for name: {cluster}."),
            "case {case:?}: expected the cluster not-found sentence, got {gone:?}"
        );
        // Nothing of the cluster is left to read: the node group names it held are not found
        // either, through the cluster that no longer exists.
        for name in &names {
            let read = describe_nodegroup(&router, &cluster, name).await;
            assert_eq!(
                read.status, 404,
                "case {case:?}: the node group {name:?} of a deleted cluster must not be \
                 found, got {read:?}"
            );
        }
    }
}

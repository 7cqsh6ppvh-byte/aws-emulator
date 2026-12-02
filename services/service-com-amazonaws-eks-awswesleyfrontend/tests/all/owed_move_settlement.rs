// SPDX-License-Identifier: CC0-1.0

//! What a client that DRIVES this service by polling observes of the asynchronous
//! moves its clock owes, driven over the wire through the same `MultiServiceRouter`
//! the production binary mounts.
//!
//! RULE: a move this service's clock owes a record is reported, in the status the
//! model requires, by the CALL THAT ACCEPTED it, and is settled by the first
//! REPORTING call that follows — a reporting call waits out the remainder of the span
//! the move is owed over
//! ([`service_com_amazonaws_eks_awswesleyfrontend::state::OWED_MOVE_SETTLEMENT_WINDOW`])
//! instead of answering "not yet" to a client that would then sleep a whole poll
//! interval for it. A MUTATING call does not wait, so the window a move runs in is
//! never zero: every state gate this service judges a mutation by still sees the
//! transient record the accepting call left behind.
//!
//! The rows span what the rule generalises over: the KIND of resource and the kind of
//! MOVE — a cluster, a managed node group, an add-on, a certificate authority's trust
//! distribution and the asynchronous `Update` that tracks one, each on the way IN
//! (`CREATING`/`IN_PROGRESS` -> settled) and, where the API has one, on the way OUT
//! (the accepted deletion -> absent) — rather than one recorded request.
//!
//! The wire harness (`Answer`, `emulator`, `call`, `encode_label`) is the shared one
//! in `tests/all/wire.rs`, and every request builder is the one the suite that owns
//! that resource already exposes: no suite grows a second client.

use service_com_amazonaws_eks_awswesleyfrontend::state::ACTIVE_CERTIFICATE_AUTHORITY_UNDELETABLE;
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_deletion::delete_addon;
use crate::addon_lifecycle::{create_addon, describe_addon};
use crate::certificate_authority::{append_authority, describe_authority, str_member};
use crate::certificate_authority_deletion::delete_authority;
use crate::certificate_authority_listing::list_authorities;
use crate::cluster_lifecycle::{
    create as create_cluster, delete as delete_cluster, describe as describe_cluster,
    minimal_request as cluster_request, REGION,
};
use crate::nodegroup_lifecycle::{create_nodegroup_in, minimal_request as nodegroup_request};
use crate::wire::{call, emulator, encode_label, error_code, Answer};

/// `DescribeNodegroup`: `GET /clusters/{clusterName}/node-groups/{nodegroupName}`.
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

/// `DeleteNodegroup`: `DELETE /clusters/{clusterName}/node-groups/{nodegroupName}`.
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

/// `DescribeUpdate`: `GET /clusters/{name}/updates/{updateId}`.
async fn describe_update(router: &MultiServiceRouter, cluster: &str, update_id: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/updates/{}",
            encode_label(cluster),
            encode_label(update_id)
        ),
        "",
    )
    .await
}

/// A cluster whose control plane is RUNNING: the create is accepted and the read that
/// follows it settles the move the clock owes a new cluster, which is the rule under
/// test on its first row.
async fn running_cluster(case: &str, router: &MultiServiceRouter, name: &str) {
    let created = create_cluster(router, &cluster_request(name)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreateCluster, got {created:?}"
    );
    let described = describe_cluster(router, name).await;
    assert_eq!(
        described.cluster()["status"],
        serde_json::json!("ACTIVE"),
        "case {case:?}: setup: the read after the create must settle the cluster, got {:?}",
        described.cluster()["status"]
    );
}

// ---------------------------------------------------------------------------
// RULE: the call that ACCEPTS an asynchronous move reports the transient status the
// model requires of it, and the first REPORTING call that follows answers the
// SETTLED record — for every kind of resource this service owes a move to.
// ---------------------------------------------------------------------------

/// One row: the resource kind, the status its accepting call must report, and the
/// status the reporting call that follows must answer with.
struct Settling {
    case: &'static str,
    /// The status the ACCEPTING call reports, which is the move's starting point.
    accepted_as: &'static str,
    /// The statuses the reporting call that FOLLOWS may answer with: more than one
    /// where the settled state depends on what the cluster can run (an add-on's
    /// install settles ACTIVE or DEGRADED, which `addon_install_outcome` owns).
    settles_in: &'static [&'static str],
}

#[tokio::test]
async fn an_accepted_move_is_reported_transient_and_settled_by_the_read_that_follows() {
    let router = emulator();
    running_cluster("setup", &router, "settlement").await;

    // Rows: one per kind of resource this service owes a move to on the way IN.
    let rows = [
        Settling {
            case: "a managed node group",
            accepted_as: "CREATING",
            settles_in: &["ACTIVE"],
        },
        Settling {
            case: "an add-on install",
            accepted_as: "CREATING",
            settles_in: &["ACTIVE", "DEGRADED"],
        },
        Settling {
            case: "a certificate authority's trust distribution",
            accepted_as: "IN_PROGRESS",
            settles_in: &["COMPLETE"],
        },
    ];

    for row in &rows {
        let Settling {
            case,
            accepted_as,
            settles_in,
        } = row;

        // THE ACCEPTING CALL reports the transient status, and the READ that follows
        // answers the settled record. Each row drives its own resource.
        let (accepted, settled) = match *case {
            "a managed node group" => {
                let created = create_nodegroup_in(
                    &router,
                    REGION,
                    "settlement",
                    &nodegroup_request("settling-ng"),
                )
                .await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the create must be accepted, got {created:?}"
                );
                let read = describe_nodegroup(&router, "settlement", "settling-ng").await;
                (
                    created.body["nodegroup"]["status"].clone(),
                    read.body["nodegroup"]["status"].clone(),
                )
            }
            "an add-on install" => {
                let created = create_addon(
                    &router,
                    "settlement",
                    &serde_json::json!({ "addonName": "vpc-cni" }),
                )
                .await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?}: the install must be accepted, got {created:?}"
                );
                let read = describe_addon(&router, "settlement", "vpc-cni").await;
                (
                    created.addon()["status"].clone(),
                    read.addon()["status"].clone(),
                )
            }
            "a certificate authority's trust distribution" => {
                let appended = append_authority(&router, REGION, "settlement", None).await;
                assert_eq!(
                    appended.status, 200,
                    "case {case:?}: the append must be accepted, got {appended:?}"
                );
                let id = str_member(
                    case,
                    "certificateAuthority.id",
                    &appended.body["certificateAuthority"]["id"],
                );
                let read = describe_authority(&router, REGION, "settlement", &id).await;
                (
                    appended.body["certificateAuthority"]["distributionStatus"].clone(),
                    read.body["certificateAuthority"]["distributionStatus"].clone(),
                )
            }
            other => panic!("unexpected row {other:?}"),
        };

        assert_eq!(
            accepted,
            serde_json::json!(accepted_as),
            "case {case:?}: the accepting call reports {accepted_as}, got {accepted:?}"
        );
        let settled_text = settled.as_str().unwrap_or_default();
        assert!(
            settles_in.contains(&settled_text),
            "case {case:?}: the reporting call that follows answers one of {settles_in:?}, \
             got {settled:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE (the other half): a MUTATION sent straight after the accepting call still
// meets the transient record — the window the move runs in is never zero, so the
// state gates that status carries are reachable.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_mutation_straight_after_the_accepting_call_still_meets_the_transient_record() {
    let router = emulator();

    // Rows: the mutation sent straight after an accepting call, and the status the
    // refusal it earns reports. They differ along WHICH move is still running (a
    // cluster being created, a cluster being deleted) and along the mutation that
    // meets it.
    let created = create_cluster(&router, &cluster_request("transient-create")).await;
    assert_eq!(
        created.status, 200,
        "case \"a cluster being created\": setup CreateCluster, got {created:?}"
    );
    let refused = append_authority(&router, REGION, "transient-create", None).await;
    assert_eq!(
        (refused.status, error_code(&refused).as_str()),
        (409, "ResourceInUseException"),
        "case \"a cluster being created\": a cluster that is still being provisioned \
         takes no certificate authority, got {refused:?}"
    );
    assert!(
        refused.message().contains("CREATING"),
        "case \"a cluster being created\": the refusal names the status it found, got {:?}",
        refused.message()
    );

    // A cluster whose DELETION is running: the delete reports `DELETING` and a
    // create under that name is the conflict a taken name earns.
    running_cluster("a cluster being deleted", &router, "transient-delete").await;
    let deleted = delete_cluster(&router, "transient-delete").await;
    assert_eq!(
        (deleted.status, &deleted.cluster()["status"]),
        (200, &serde_json::json!("DELETING")),
        "case \"a cluster being deleted\": the accepted delete reports DELETING, got {deleted:?}"
    );
    let retaken = create_cluster(&router, &cluster_request("transient-delete")).await;
    assert_eq!(
        (retaken.status, error_code(&retaken).as_str()),
        (409, "ResourceInUseException"),
        "case \"a cluster being deleted\": the name is taken while the deletion runs, \
         got {retaken:?}"
    );

    // And the reporting call that follows answers the finished deletion.
    let gone = describe_cluster(&router, "transient-delete").await;
    assert_eq!(
        (gone.status, error_code(&gone).as_str()),
        (404, "ResourceNotFoundException"),
        "case \"a cluster being deleted\": the read after the delete sees it absent, got {gone:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE (on the way OUT): an accepted deletion is reported in the transient status
// the model requires, and the first reporting call that follows answers the finished
// removal — the resource is absent and no listing names it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_accepted_deletion_is_finished_for_the_reporting_call_that_follows() {
    let router = emulator();
    running_cluster("setup", &router, "teardown").await;

    // A node group, an add-on and a certificate authority of one cluster, each
    // created and then torn down: the rows differ along the resource kind, which is
    // what the rule generalises over.
    let created_nodegroup =
        create_nodegroup_in(&router, REGION, "teardown", &nodegroup_request("ng-out")).await;
    assert_eq!(
        created_nodegroup.status, 200,
        "setup CreateNodegroup, got {created_nodegroup:?}"
    );
    let created_addon = create_addon(
        &router,
        "teardown",
        &serde_json::json!({ "addonName": "coredns" }),
    )
    .await;
    assert_eq!(
        created_addon.status, 200,
        "setup CreateAddon, got {created_addon:?}"
    );

    // The node group: the accepted delete reports DELETING and the read that follows
    // answers the finished removal.
    let deleted = delete_nodegroup(&router, "teardown", "ng-out").await;
    assert_eq!(
        (deleted.status, &deleted.body["nodegroup"]["status"]),
        (200, &serde_json::json!("DELETING")),
        "a node group: the accepted delete reports DELETING, got {deleted:?}"
    );
    let gone = describe_nodegroup(&router, "teardown", "ng-out").await;
    assert_eq!(
        (gone.status, error_code(&gone).as_str()),
        (404, "ResourceNotFoundException"),
        "a node group: the read after the delete sees it absent, got {gone:?}"
    );

    // The add-on: the same shape, with its own status token.
    let deleted = delete_addon(&router, "teardown", "coredns", None).await;
    assert_eq!(
        (deleted.status, &deleted.addon()["status"]),
        (200, &serde_json::json!("DELETING")),
        "an add-on: the accepted delete reports DELETING, got {deleted:?}"
    );
    let gone = describe_addon(&router, "teardown", "coredns").await;
    assert_eq!(
        (gone.status, error_code(&gone).as_str()),
        (404, "ResourceNotFoundException"),
        "an add-on: the read after the delete sees it absent, got {gone:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a cluster carries exactly one signing certificate authority, so the CA that
// signs is refused deletion in one fixed sentence while a successor that has never
// signed is deleted — and the reporting call that follows the accepted deletion sees
// the successor gone from the listing and from the read, while the signer stays
// IN_USE.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_signing_authority_is_undeletable_and_a_successor_leaves_on_the_next_read() {
    let router = emulator();

    // Rows differ along the shape of the cluster name the rule holds under, so the
    // rule is not keyed to one cluster.
    for cluster in ["ca-teardown", "Ca9_teardown-2"] {
        running_cluster(cluster, &router, cluster).await;

        // The cluster's own certificate authority is the one that signs, and it is
        // refused deletion in the one fixed sentence Amazon EKS answers it with.
        let listed = list_authorities(&router, cluster, "").await;
        let signer = listed.body["certificateAuthorities"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["signingStatus"] == serde_json::json!("IN_USE"))
                    .cloned()
            })
            .unwrap_or_else(|| panic!("case {cluster:?}: a fresh cluster has a signer, got {listed:?}"));
        let signer_id = str_member(cluster, "certificateAuthority.id", &signer["id"]);
        let refused = delete_authority(&router, REGION, cluster, &signer_id, None).await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (409, "ResourceInUseException"),
            "case {cluster:?}: the signing certificate authority cannot be deleted, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            ACTIVE_CERTIFICATE_AUTHORITY_UNDELETABLE,
            "case {cluster:?}: expected the fixed refusal sentence, got {:?}",
            refused.message()
        );

        // A successor that has never signed is deleted: the accepted deletion reports
        // the CA on its way out, and the reporting calls that follow see it gone while
        // the signer is still there, still signing.
        let appended = append_authority(&router, REGION, cluster, None).await;
        assert_eq!(
            appended.status, 200,
            "case {cluster:?}: the successor must be appended, got {appended:?}"
        );
        let successor_id = str_member(
            cluster,
            "certificateAuthority.id",
            &appended.body["certificateAuthority"]["id"],
        );
        assert_eq!(
            appended.body["certificateAuthority"]["signingStatus"],
            serde_json::json!("NOT_USED"),
            "case {cluster:?}: an appended successor does not sign, got {appended:?}"
        );
        // The read that follows the append settles the distribution the append
        // started, which is what the delete below needs the cluster to be idle for.
        let distributed = describe_authority(&router, REGION, cluster, &successor_id).await;
        assert_eq!(
            distributed.body["certificateAuthority"]["distributionStatus"],
            serde_json::json!("COMPLETE"),
            "case {cluster:?}: the read after the append sees the distribution COMPLETE, \
             got {distributed:?}"
        );

        let removed = delete_authority(&router, REGION, cluster, &successor_id, None).await;
        assert_eq!(
            removed.status, 200,
            "case {cluster:?}: a successor that never signed is deletable, got {removed:?}"
        );
        assert_eq!(
            removed.body["certificateAuthority"]["distributionStatus"],
            serde_json::json!("DELETING"),
            "case {cluster:?}: the accepted deletion reports the CA on its way out, got {removed:?}"
        );
        let update_id = str_member(cluster, "update.id", &removed.body["update"]["id"]);

        // The reporting call that FOLLOWS answers the finished removal: the update is
        // `Successful`, the CA is gone from the read and from the listing, and the
        // signer is untouched.
        let tracked = describe_update(&router, cluster, &update_id).await;
        assert_eq!(
            tracked.body["update"]["status"],
            serde_json::json!("Successful"),
            "case {cluster:?}: the read after the delete sees the removal update complete, \
             got {tracked:?}"
        );
        let gone = describe_authority(&router, REGION, cluster, &successor_id).await;
        assert_eq!(
            (gone.status, error_code(&gone).as_str()),
            (404, "ResourceNotFoundException"),
            "case {cluster:?}: a removed certificate authority is not found, got {gone:?}"
        );
        let listed = list_authorities(&router, cluster, "").await;
        let ids: Vec<String> = listed.body["certificateAuthorities"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            ids,
            vec![signer_id.clone()],
            "case {cluster:?}: the listing holds only the signer once the successor is \
             removed, got {listed:?}"
        );
        let signer_after = describe_authority(&router, REGION, cluster, &signer_id).await;
        assert_eq!(
            signer_after.body["certificateAuthority"]["signingStatus"],
            serde_json::json!("IN_USE"),
            "case {cluster:?}: the refused deletion left the signer signing, got {signer_after:?}"
        );
    }
}

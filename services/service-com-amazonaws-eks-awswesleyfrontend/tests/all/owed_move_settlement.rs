// SPDX-License-Identifier: CC0-1.0

//! What a client observes of the asynchronous moves this service's clock owes its
//! records, driven over the wire through the same `MultiServiceRouter` the production
//! binary mounts.
//!
//! RULE: a call is answered from the store as it stands at the instant the request
//! ARRIVES. It materialises the moves the clock ALREADY owes by then — a move that was
//! due at that instant whether or not anybody called — and nothing else: no call, a
//! reporting one included, starts, skips, brings forward or WAITS OUT a move that is not
//! yet due. So the transient status a record carries from the call that accepted a move
//! until the instant the clock owes the next one (`CREATING`, `DELETING`, a certificate
//! authority's `IN_PROGRESS` trust distribution and its `ACTIVATING` signing status, an
//! `Update`'s `InProgress`) is what EVERY caller reading inside that span is told, and
//! every state refusal that goes with it stands for the whole span. Amazon EKS publishes
//! those statuses as the ones a client polls on — "During an update, the cluster status
//! moves to UPDATING... When the update is complete... the cluster status moves to
//! Active" (`UpdateClusterConfig`), "you can track this through the CA's
//! distributionStatus" (`CreateCertificateAuthority`) — which a caller can only read if
//! the call it makes inside the span answers with them.
//!
//! The rows span what the rule generalises over: the KIND of resource and the kind of
//! MOVE — a cluster, a managed node group, an add-on, a certificate authority's trust
//! distribution, the promotion an activation runs and the asynchronous `Update` that
//! tracks one — each on the way IN (`CREATING`/`IN_PROGRESS` -> settled) and, where the
//! API has one, on the way OUT (the accepted deletion -> absent).
//!
//! Nothing here waits out a span: a row that has to observe a record MID-MOVE holds the
//! instant its move falls due PAST every span this service owes
//! ([`service_com_amazonaws_eks_awswesleyfrontend::state::OWED_MOVE_SETTLEMENT_WINDOW`])
//! and then moves it into the past, so it drives the clock; a row that has to see a move
//! FINISHED looks again until it has ([`crate::wire::read_until`]).
//!
//! The wire harness (`Answer`, `emulator`, `call`, `encode_label`, `read_until`) is the
//! shared one in `tests/all/wire.rs`, and every request builder is the one the suite that
//! owns that resource already exposes: no suite grows a second client.

use std::sync::Arc;
use std::time::SystemTime;

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    ComAmazonawsEksAwswesleyfrontendState, ACTIVE_CERTIFICATE_AUTHORITY_UNDELETABLE,
    OWED_MOVE_SETTLEMENT_WINDOW,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_deletion::delete_addon;
use crate::addon_lifecycle::{create_addon, describe_addon};
use crate::certificate_authority::{append_authority, describe_authority, str_member};
use crate::certificate_authority_activation::activate_authority;
use crate::certificate_authority_deletion::delete_authority;
use crate::certificate_authority_listing::list_authorities;
use crate::cluster_lifecycle::{
    create as create_cluster, delete as delete_cluster, describe as describe_cluster,
    describe_when_active, minimal_request as cluster_request, REGION,
};
use crate::nodegroup_lifecycle::{create_nodegroup_in, minimal_request as nodegroup_request};
use crate::wire::{
    call, emulator, emulator_with_engine, encode_label, error_code, hold_cluster_update,
    read_until, Answer,
};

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

/// An instant no move of this service is owed at yet: past every span it owes a record,
/// so a record whose due instant is held here is one the clock has not reached.
fn not_yet_due() -> SystemTime {
    SystemTime::now() + 2 * OWED_MOVE_SETTLEMENT_WINDOW
}

/// An instant every move of this service is already owed at: the clock reached it before
/// the call that reads next, so that call materialises the move and answers the settled
/// record.
fn already_owed() -> SystemTime {
    SystemTime::now() - OWED_MOVE_SETTLEMENT_WINDOW
}

/// Move the instant a cluster's provisioning is owed `ACTIVE` at — what a row that has to
/// observe a cluster WHILE it is being created holds in the future.
fn hold_cluster_activation(
    engine: &Arc<engine::InMemoryEngine>,
    cluster: &str,
    active_at: SystemTime,
) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(&(REGION.to_string(), cluster.to_string()))
        .unwrap_or_else(|| panic!("the cluster {cluster:?} must be in the store"));
    record.active_at = Some(active_at);
}

/// Move the instant a certificate authority's trust distribution is owed `COMPLETE` at,
/// together with the update that tracks it: the append's update IS that distribution, so
/// the two are owed at the same instant and are held at the same one.
fn hold_authority_distribution(
    engine: &Arc<engine::InMemoryEngine>,
    cluster: &str,
    authority_id: &str,
    complete_at: SystemTime,
) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(&(REGION.to_string(), cluster.to_string()))
        .unwrap_or_else(|| panic!("the cluster {cluster:?} must be in the store"));
    let authority = record
        .certificate_authorities
        .get_mut(authority_id)
        .unwrap_or_else(|| panic!("the authority {authority_id:?} must be on {cluster:?}"));
    authority.distribution_complete_at = Some(complete_at);
    let update_id = authority.update_id.clone();
    if let Some(update) = update_id.and_then(|id| record.updates.get_mut(&id)) {
        update.succeeds_at = Some(complete_at);
    }
}

/// A cluster whose control plane is RUNNING: the create is accepted and the clock owes it
/// `ACTIVE`, which this waits for by LOOKING AGAIN rather than by waiting a span out.
async fn running_cluster(case: &str, router: &MultiServiceRouter, name: &str) {
    let created = create_cluster(router, &cluster_request(name)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreateCluster, got {created:?}"
    );
    let described = describe_when_active(router, name).await;
    assert_eq!(
        described.cluster()["status"],
        serde_json::json!("ACTIVE"),
        "case {case:?}: setup: the cluster must reach ACTIVE, got {:?}",
        described.cluster()["status"]
    );
}

/// A cluster holding a successor certificate authority whose trust distribution has
/// FINISHED, which is the state a promotion starts from. Answers the signer's id and the
/// successor's.
async fn cluster_with_a_distributed_successor(
    case: &str,
    router: &MultiServiceRouter,
    cluster: &str,
) -> (String, String) {
    running_cluster(case, router, cluster).await;
    let listed = list_authorities(router, cluster, "").await;
    let signer_id = listed.body["certificateAuthorities"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["signingStatus"] == serde_json::json!("IN_USE"))
                .and_then(|item| item["id"].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| panic!("case {case:?}: a fresh cluster has a signer, got {listed:?}"));
    let appended = append_authority(router, REGION, cluster, None).await;
    assert_eq!(
        appended.status, 200,
        "case {case:?}: setup CreateCertificateAuthority, got {appended:?}"
    );
    let successor_id = str_member(
        case,
        "certificateAuthority.id",
        &appended.body["certificateAuthority"]["id"],
    );
    let distributed = read_until(
        case,
        "the successor's trust distribution to reach COMPLETE",
        || describe_authority(router, REGION, cluster, &successor_id),
        |answer| {
            answer.body["certificateAuthority"]["distributionStatus"]
                == serde_json::json!("COMPLETE")
        },
    )
    .await;
    assert_eq!(
        distributed.status, 200,
        "case {case:?}: setup DescribeCertificateAuthority, got {distributed:?}"
    );
    (signer_id, successor_id)
}

// ---------------------------------------------------------------------------
// RULE: a read taken INSIDE the span a move runs in answers the transient record —
// it neither waits for the move nor brings it forward — and the clock alone ends
// the span: the first call after the due instant answers the settled record.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_read_inside_the_span_answers_the_transient_record_and_the_clock_alone_ends_it() {
    let (router, engine) = emulator_with_engine();

    // ROW 1: a cluster's own provisioning, held mid-move.
    let case = "a cluster being provisioned";
    let created = create_cluster(&router, &cluster_request("held-create")).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreateCluster, got {created:?}"
    );
    assert_eq!(
        created.cluster()["status"],
        serde_json::json!("CREATING"),
        "case {case:?}: the accepting call reports CREATING, got {:?}",
        created.cluster()["status"]
    );
    hold_cluster_activation(&engine, "held-create", not_yet_due());
    for read in ["the first read", "the read after it"] {
        let described = describe_cluster(&router, "held-create").await;
        assert_eq!(
            described.cluster()["status"],
            serde_json::json!("CREATING"),
            "case {case:?}: {read} inside the span answers CREATING, got {:?}",
            described.cluster()["status"]
        );
    }
    // The refusal the transient status carries stands for the whole span, after those
    // reads as much as before them.
    let refused = append_authority(&router, REGION, "held-create", None).await;
    assert_eq!(
        (refused.status, error_code(&refused).as_str()),
        (409, "ResourceInUseException"),
        "case {case:?}: a cluster still being provisioned takes no certificate authority, \
         got {refused:?}"
    );
    assert!(
        refused.message().contains("CREATING"),
        "case {case:?}: the refusal names the status it found, got {:?}",
        refused.message()
    );
    hold_cluster_activation(&engine, "held-create", already_owed());
    let settled = describe_cluster(&router, "held-create").await;
    assert_eq!(
        settled.cluster()["status"],
        serde_json::json!("ACTIVE"),
        "case {case:?}: the first read past the due instant answers ACTIVE, got {:?}",
        settled.cluster()["status"]
    );

    // ROW 2: a certificate authority's trust distribution, held mid-move.
    let case = "a trust distribution in progress";
    running_cluster(case, &router, "held-dist").await;
    let appended = append_authority(&router, REGION, "held-dist", None).await;
    assert_eq!(
        appended.status, 200,
        "case {case:?}: setup CreateCertificateAuthority, got {appended:?}"
    );
    let successor_id = str_member(
        case,
        "certificateAuthority.id",
        &appended.body["certificateAuthority"]["id"],
    );
    assert_eq!(
        appended.body["certificateAuthority"]["distributionStatus"],
        serde_json::json!("IN_PROGRESS"),
        "case {case:?}: the accepting call reports IN_PROGRESS, got {appended:?}"
    );
    hold_authority_distribution(&engine, "held-dist", &successor_id, not_yet_due());
    for read in ["the first read", "the read after it"] {
        let described = describe_authority(&router, REGION, "held-dist", &successor_id).await;
        assert_eq!(
            described.body["certificateAuthority"]["distributionStatus"],
            serde_json::json!("IN_PROGRESS"),
            "case {case:?}: {read} inside the span answers IN_PROGRESS, got {described:?}"
        );
    }
    // And the activation a caller tries while that distribution runs is refused for the
    // whole span: the cluster is taking the append's own update.
    let early = activate_authority(&router, REGION, "held-dist", &successor_id, None).await;
    assert_eq!(
        (early.status, error_code(&early).as_str()),
        (409, "ResourceInUseException"),
        "case {case:?}: a successor whose distribution has not finished is not \
         activatable, got {early:?}"
    );
    hold_authority_distribution(&engine, "held-dist", &successor_id, already_owed());
    let settled = describe_authority(&router, REGION, "held-dist", &successor_id).await;
    assert_eq!(
        settled.body["certificateAuthority"]["distributionStatus"],
        serde_json::json!("COMPLETE"),
        "case {case:?}: the first read past the due instant answers COMPLETE, got {settled:?}"
    );

    // ROW 3: the promotion an activation runs, and the `Update` that tracks it.
    let case = "a promotion in flight";
    let (_, successor_id) = cluster_with_a_distributed_successor(case, &router, "held-promo").await;
    let activated = activate_authority(&router, REGION, "held-promo", &successor_id, None).await;
    assert_eq!(
        activated.status, 200,
        "case {case:?}: setup ActivateCertificateAuthority, got {activated:?}"
    );
    assert_eq!(
        activated.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("ACTIVATING"),
        "case {case:?}: the accepting call reports ACTIVATING, got {activated:?}"
    );
    let update_id = str_member(case, "update.id", &activated.body["update"]["id"]);
    hold_cluster_update(
        &engine,
        REGION,
        "held-promo",
        &update_id,
        not_yet_due(),
    );
    for read in ["the first read", "the read after it"] {
        let described = describe_authority(&router, REGION, "held-promo", &successor_id).await;
        assert_eq!(
            described.body["certificateAuthority"]["signingStatus"],
            serde_json::json!("ACTIVATING"),
            "case {case:?}: {read} inside the span answers ACTIVATING, got {described:?}"
        );
        let tracked = describe_update(&router, "held-promo", &update_id).await;
        assert_eq!(
            tracked.body["update"]["status"],
            serde_json::json!("InProgress"),
            "case {case:?}: {read} of the update answers InProgress, got {tracked:?}"
        );
    }
    let again = activate_authority(&router, REGION, "held-promo", &successor_id, None).await;
    assert_eq!(
        (again.status, error_code(&again).as_str()),
        (409, "ResourceInUseException"),
        "case {case:?}: a promotion already in flight takes no second one, got {again:?}"
    );
    hold_cluster_update(
        &engine,
        REGION,
        "held-promo",
        &update_id,
        already_owed(),
    );
    let promoted = describe_authority(&router, REGION, "held-promo", &successor_id).await;
    assert_eq!(
        promoted.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("IN_USE"),
        "case {case:?}: the first read past the due instant answers IN_USE, got {promoted:?}"
    );
    let tracked = describe_update(&router, "held-promo", &update_id).await;
    assert_eq!(
        tracked.body["update"]["status"],
        serde_json::json!("Successful"),
        "case {case:?}: the update that carried it is Successful, got {tracked:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: the call that ACCEPTS an asynchronous move reports the transient status the
// model requires of it, and the record settles once the clock owes it — for every
// kind of resource this service owes a move to.
// ---------------------------------------------------------------------------

/// One row: the resource kind, the status its accepting call must report, and the
/// statuses it may have settled in.
struct Settling {
    case: &'static str,
    /// The status the ACCEPTING call reports, which is the move's starting point.
    accepted_as: &'static str,
    /// The statuses the record may settle in: more than one where the settled state
    /// depends on what the cluster can run (an add-on's install settles ACTIVE or
    /// DEGRADED, which `addon_install_outcome` owns).
    settles_in: &'static [&'static str],
}

#[tokio::test]
async fn an_accepted_move_is_reported_transient_and_settles_once_the_clock_owes_it() {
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

        // THE ACCEPTING CALL reports the transient status, and the record settles once
        // the clock owes it — looked for by LOOKING AGAIN. Each row drives its own
        // resource.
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
                let read = read_until(
                    case,
                    "the node group to settle",
                    || describe_nodegroup(&router, "settlement", "settling-ng"),
                    |answer| answer.body["nodegroup"]["status"] != serde_json::json!(accepted_as),
                )
                .await;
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
                let read = read_until(
                    case,
                    "the add-on install to settle",
                    || describe_addon(&router, "settlement", "vpc-cni"),
                    |answer| answer.addon()["status"] != serde_json::json!(accepted_as),
                )
                .await;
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
                let read = read_until(
                    case,
                    "the trust distribution to settle",
                    || describe_authority(&router, REGION, "settlement", &id),
                    |answer| {
                        answer.body["certificateAuthority"]["distributionStatus"]
                            != serde_json::json!(accepted_as)
                    },
                )
                .await;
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
            "case {case:?}: the record settles in one of {settles_in:?}, got {settled:?}"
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

    // And once the clock has finished the deletion the name answers absent.
    let gone = read_until(
        "a cluster being deleted",
        "the accepted deletion to finish",
        || describe_cluster(&router, "transient-delete"),
        |answer| answer.status == 404,
    )
    .await;
    assert_eq!(
        error_code(&gone).as_str(),
        "ResourceNotFoundException",
        "case \"a cluster being deleted\": a finished deletion leaves the name absent, \
         got {gone:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE (on the way OUT): an accepted deletion is reported in the transient status
// the model requires, and once the clock has finished the removal the resource is
// absent and no listing names it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_accepted_deletion_is_finished_once_the_clock_owes_it() {
    let router = emulator();
    running_cluster("setup", &router, "teardown").await;

    // A node group and an add-on of one cluster, each created and then torn down: the
    // rows differ along the resource kind, which is what the rule generalises over.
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

    // The node group: the accepted delete reports DELETING and the removal finishes on
    // the clock, which is looked for rather than waited out.
    let deleted = delete_nodegroup(&router, "teardown", "ng-out").await;
    assert_eq!(
        (deleted.status, &deleted.body["nodegroup"]["status"]),
        (200, &serde_json::json!("DELETING")),
        "a node group: the accepted delete reports DELETING, got {deleted:?}"
    );
    let gone = read_until(
        "a node group",
        "the accepted removal to finish",
        || describe_nodegroup(&router, "teardown", "ng-out"),
        |answer| answer.status == 404,
    )
    .await;
    assert_eq!(
        error_code(&gone).as_str(),
        "ResourceNotFoundException",
        "a node group: a finished removal leaves it absent, got {gone:?}"
    );

    // The add-on: the same shape, with its own status token.
    let deleted = delete_addon(&router, "teardown", "coredns", None).await;
    assert_eq!(
        (deleted.status, &deleted.addon()["status"]),
        (200, &serde_json::json!("DELETING")),
        "an add-on: the accepted delete reports DELETING, got {deleted:?}"
    );
    let gone = read_until(
        "an add-on",
        "the accepted removal to finish",
        || describe_addon(&router, "teardown", "coredns"),
        |answer| answer.status == 404,
    )
    .await;
    assert_eq!(
        error_code(&gone).as_str(),
        "ResourceNotFoundException",
        "an add-on: a finished removal leaves it absent, got {gone:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a cluster carries exactly one signing certificate authority, so the CA that
// signs is refused deletion in one fixed sentence while a successor that has never
// signed is deleted — and once the clock has finished that removal the successor is
// gone from the listing and from the read, while the signer stays IN_USE.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_signing_authority_is_undeletable_and_a_successor_leaves_once_the_clock_owes_it() {
    let router = emulator();

    // Rows differ along the shape of the cluster name the rule holds under, so the
    // rule is not keyed to one cluster.
    for cluster in ["ca-teardown", "Ca9_teardown-2"] {
        let (signer_id, successor_id) =
            cluster_with_a_distributed_successor(cluster, &router, cluster).await;

        // The cluster's own certificate authority is the one that signs, and it is
        // refused deletion in the one fixed sentence Amazon EKS answers it with.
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
        // the CA on its way out, and once the clock has finished it is gone while the
        // signer is still there, still signing.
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

        let gone = read_until(
            cluster,
            "the accepted removal to finish",
            || describe_authority(&router, REGION, cluster, &successor_id),
            |answer| answer.status == 404,
        )
        .await;
        assert_eq!(
            error_code(&gone).as_str(),
            "ResourceNotFoundException",
            "case {cluster:?}: a removed certificate authority is not found, got {gone:?}"
        );
        let tracked = describe_update(&router, cluster, &update_id).await;
        assert_eq!(
            tracked.body["update"]["status"],
            serde_json::json!("Successful"),
            "case {cluster:?}: the update that carried the removal is complete, got {tracked:?}"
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

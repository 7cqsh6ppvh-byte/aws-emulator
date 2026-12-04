// SPDX-License-Identifier: CC0-1.0

//! The ASYNCHRONOUS spans of this service's control plane, and the gates the
//! transient statuses they run in carry.
//!
//! RULE: a control-plane change this service accepts asynchronously is answered in
//! the transient status the resource is moving THROUGH — never in the status the
//! move ends at — the record keeps reporting that status to every later reader
//! until the clock owes the move, and while it runs the calls that status gates are
//! REFUSED rather than served: a cluster delete while compute it schedules is still
//! attached, a change to compute that has not settled, an activation of trust that
//! is not distributed yet, a second change to a cluster that is already taking one,
//! and a second refresh of insights that are already being refreshed. A reporting
//! call materialises only what the clock already owed, so no read brings one of
//! these moves forward and none waits one out. The same rule's other half: a
//! request the API has no success path for — an add-on configuration document the
//! published schema rejects — is refused whatever state the resource is in, so no
//! window makes it acceptable.
//!
//! The rows differ along what the rule generalises over: WHICH span is running
//! (a cluster's deletion, a node group's creation and its deletion, a certificate
//! authority's distribution and its promotion, an insights refresh), what is
//! attached to the resource whose delete is gated (one node group, two, one on its
//! way out, a Fargate profile), which operation is sent inside the window
//! (`UpdateNodegroupConfig`/`UpdateNodegroupVersion`, `DeleteCluster`,
//! `CreateCluster`, `ActivateCertificateAuthority`, `CreateCertificateAuthority`,
//! `StartInsightsRefresh`), and — for the schema half — the add-on, the JSON type
//! of the key at fault and the way the document misses the schema.
//!
//! A row that has to observe a transient status HOLDS the instant the clock owes
//! the move at, past the window every owed move of this service falls due inside,
//! and moves it into the past to let the next call make the move: it drives the
//! clock instead of racing it, exactly as `tests/all/wire.rs` describes. Nothing
//! here sleeps for a span, and every settled state is reached by LOOKING AGAIN.
//!
//! The wire harness (`Answer`, `emulator_with_engine`, `call`, `encode_label`,
//! `read_until`, `hold_cluster_update`, `hold_insights_refresh`) is the shared one
//! in `tests/all/wire.rs`, and the cluster, node group and certificate-authority
//! drivers are the ones the suites for those slices already own: no suite grows a
//! second client.

use std::sync::Arc;
use std::time::SystemTime;

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    ComAmazonawsEksAwswesleyfrontendState, OWED_MOVE_SETTLEMENT_WINDOW,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_authority::{
    append_authority, create_cluster, describe_authority, describe_cluster, str_member, REGION,
};
use crate::certificate_authority_activation::activate_authority;
use crate::certificate_authority_listing::list_authorities;
use crate::certificate_authority_rotation::active_cluster;
use crate::nodegroup_lifecycle::{create_nodegroup_in, minimal_request as nodegroup_request};
use crate::wire::{
    call, emulator_with_engine, encode_label, error_code, hold_cluster_update,
    hold_insights_refresh, read_until, Answer,
};

/// The sentence a `DeleteCluster` of a cluster that still has a managed node group
/// is refused with. Written out here rather than read from the service's own
/// constant, so a change to the wording cannot keep this suite green.
const NODEGROUPS_ATTACHED: &str = "Cluster has nodegroups attached";

/// The same refusal for the other compute a cluster schedules.
const FARGATE_PROFILES_ATTACHED: &str = "Cluster has Fargate Profiles in ACTIVE/CREATING state";

/// The sentence a second `CreateCluster` under a name whose cluster is still being
/// deleted earns: fixed text plus the name the request asked for.
fn cluster_already_exists(name: &str) -> String {
    format!("Cluster already exists with name: {name}")
}

/// The sentence every read of a cluster this Region does not hold is refused with.
fn cluster_not_found(name: &str) -> String {
    format!("No cluster found for name: {name}.")
}

/// The sentence a read of a resource inside a cluster that the cluster does not
/// hold is refused with — what a node group answers once its deletion has
/// finished.
const RESOURCE_NOT_FOUND: &str = "The requested resource does not exist.";

/// The sentence the insights plane refuses a second refresh with, up to the tail
/// that names the relayed call (whose request id is drawn afresh per call, so only
/// the head is fixed text).
const REFRESH_IN_PROGRESS: &str = "Another refresh operation is already in progress for the cluster.";

/// The sentence a change to a cluster that is already taking one is refused with:
/// fixed text, the cluster the request named and the id of the update already
/// running.
fn update_in_progress(cluster: &str, update_id: &str) -> String {
    format!("Cannot CertificateAuthorityUpdate because cluster {cluster} currently has update {update_id} in progress")
}

/// The sentence a change to a node group that has not settled is refused with.
fn nodegroup_not_updatable(nodegroup: &str, status: &str) -> String {
    format!("Nodegroup {nodegroup} is in {status} status; it must be ACTIVE to be updated.")
}

/// An instant past the window every move this service's clock owes falls due
/// inside, so a row that has to observe a transient status holds the due instant
/// there instead of racing it.
fn past_the_window() -> SystemTime {
    SystemTime::now() + 2 * OWED_MOVE_SETTLEMENT_WINDOW
}

/// The engine handle a row drives the clock through.
type Engine = Arc<engine::InMemoryEngine>;

// ---------------------------------------------------------------------------
// The routes this suite drives, beside the ones the slice suites already own.
// ---------------------------------------------------------------------------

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

async fn describe_nodegroup(router: &MultiServiceRouter, cluster: &str, nodegroup: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/node-groups/{}",
            encode_label(cluster),
            encode_label(nodegroup)
        ),
        "",
    )
    .await
}

async fn delete_nodegroup(router: &MultiServiceRouter, cluster: &str, nodegroup: &str) -> Answer {
    call(
        router,
        REGION,
        "DELETE",
        &format!(
            "/clusters/{}/node-groups/{}",
            encode_label(cluster),
            encode_label(nodegroup)
        ),
        "",
    )
    .await
}

async fn list_nodegroups(router: &MultiServiceRouter, cluster: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!("/clusters/{}/node-groups", encode_label(cluster)),
        "",
    )
    .await
}

/// `UpdateNodegroupConfig` (`/update-config`) and `UpdateNodegroupVersion`
/// (`/update-version`), which differ only in the route and the body.
async fn update_nodegroup(
    router: &MultiServiceRouter,
    cluster: &str,
    nodegroup: &str,
    route: &str,
    body: &serde_json::Value,
) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!(
            "/clusters/{}/node-groups/{}/{route}",
            encode_label(cluster),
            encode_label(nodegroup)
        ),
        &body.to_string(),
    )
    .await
}

async fn create_fargate_profile(
    router: &MultiServiceRouter,
    cluster: &str,
    profile: &str,
) -> Answer {
    let body = serde_json::json!({
        "fargateProfileName": profile,
        "podExecutionRoleArn": format!(
            "arn:aws:iam::{}:role/eksFargatePodExecutionRole",
            engine::emulator_account_id()
        ),
        "selectors": [{ "namespace": "default" }],
    });
    call(
        router,
        REGION,
        "POST",
        &format!("/clusters/{}/fargate-profiles", encode_label(cluster)),
        &body.to_string(),
    )
    .await
}

async fn list_fargate_profiles(router: &MultiServiceRouter, cluster: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!("/clusters/{}/fargate-profiles", encode_label(cluster)),
        "",
    )
    .await
}

async fn start_refresh(router: &MultiServiceRouter, cluster: &str) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!("/clusters/{}/insights-refresh", encode_label(cluster)),
        "",
    )
    .await
}

async fn describe_refresh(router: &MultiServiceRouter, cluster: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!("/clusters/{}/insights-refresh", encode_label(cluster)),
        "",
    )
    .await
}

async fn create_addon(
    router: &MultiServiceRouter,
    cluster: &str,
    body: &serde_json::Value,
) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!("/clusters/{}/addons", encode_label(cluster)),
        &body.to_string(),
    )
    .await
}

async fn describe_addon(router: &MultiServiceRouter, cluster: &str, addon: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/addons/{}",
            encode_label(cluster),
            encode_label(addon)
        ),
        "",
    )
    .await
}

async fn update_addon(
    router: &MultiServiceRouter,
    cluster: &str,
    addon: &str,
    body: &serde_json::Value,
) -> Answer {
    call(
        router,
        REGION,
        "POST",
        &format!(
            "/clusters/{}/addons/{}/update",
            encode_label(cluster),
            encode_label(addon)
        ),
        &body.to_string(),
    )
    .await
}

/// `ListUpdates` narrowed to one add-on's updates, which is how a row checks that a
/// refused `UpdateAddon` recorded none.
async fn list_addon_updates(router: &MultiServiceRouter, cluster: &str, addon: &str) -> Answer {
    call(
        router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/updates?addonName={}",
            encode_label(cluster),
            encode_label(addon)
        ),
        "",
    )
    .await
}

// ---------------------------------------------------------------------------
// Driving the clock: the instants this service stores for the moves it owes. A
// row holds one past the settlement window to observe the transient status, and
// moves it into the past to let the next call make the move. `hold_cluster_update`
// and `hold_insights_refresh` in `tests/all/wire.rs` do the same for the two
// instants they own.
// ---------------------------------------------------------------------------

/// Hold the instant one of a cluster's node groups is owed its `ACTIVE` status at.
fn hold_nodegroup_activation(
    engine: &Engine,
    cluster: &str,
    nodegroup: &str,
    due: SystemTime,
) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let key = (
        REGION.to_string(),
        cluster.to_string(),
        nodegroup.to_string(),
    );
    let record = guard
        .nodegroups
        .get_mut(&key)
        .unwrap_or_else(|| panic!("the node group {nodegroup:?} must be in the store"));
    record.active_at = Some(due);
}

/// Hold the instant the clock has finished taking one of a cluster's node groups
/// off it — the end of the window the node group reports `DELETING` in.
fn hold_nodegroup_removal(engine: &Engine, cluster: &str, nodegroup: &str, due: SystemTime) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let key = (
        REGION.to_string(),
        cluster.to_string(),
        nodegroup.to_string(),
    );
    let record = guard
        .nodegroups
        .get_mut(&key)
        .unwrap_or_else(|| panic!("the node group {nodegroup:?} must be in the store"));
    record.removed_at = Some(due);
}

/// Hold the instant the clock has finished an ACCEPTED cluster deletion at — the
/// end of the window the cluster reports `DELETING` in and its name stays taken.
fn hold_cluster_deletion(engine: &Engine, cluster: &str, due: SystemTime) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let key = (REGION.to_string(), cluster.to_string());
    assert!(
        guard.cluster_deletions.contains_key(&key),
        "the deletion of the cluster {cluster:?} must be in flight"
    );
    guard.cluster_deletions.insert(key, due);
}

/// Hold the instant one of a cluster's certificate authorities is owed `COMPLETE`
/// trust distribution at.
fn hold_certificate_authority_distribution(
    engine: &Engine,
    cluster: &str,
    authority_id: &str,
    due: SystemTime,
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
        .unwrap_or_else(|| panic!("the certificate authority {authority_id:?} must be stored"));
    authority.distribution_complete_at = Some(due);
}

// ---------------------------------------------------------------------------
// Setups the rows share.
// ---------------------------------------------------------------------------

/// One node group on an ACTIVE cluster, left in the `CREATING` window the create
/// reported.
async fn creating_nodegroup(router: &MultiServiceRouter, case: &str, cluster: &str, name: &str) {
    let created = create_nodegroup_in(router, REGION, cluster, &nodegroup_request(name)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreateNodegroup {name:?} must be accepted, got {created:?}"
    );
    assert_eq!(
        created.body["nodegroup"]["status"],
        serde_json::json!("CREATING"),
        "case {case:?}: an accepted create reports CREATING, got {created:?}"
    );
}

/// The same node group, read into `ACTIVE` by looking again.
async fn active_nodegroup(router: &MultiServiceRouter, case: &str, cluster: &str, name: &str) {
    creating_nodegroup(router, case, cluster, name).await;
    read_until(
        case,
        "the node group to reach ACTIVE",
        || describe_nodegroup(router, cluster, name),
        |answer| answer.body["nodegroup"]["status"] == serde_json::json!("ACTIVE"),
    )
    .await;
}

/// One installed add-on, read until its install has SETTLED — the state an
/// `UpdateAddon` starts from.
async fn settled_addon(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    addon: &str,
    configuration: &str,
) {
    let request = serde_json::json!({
        "addonName": addon,
        "configurationValues": configuration,
    });
    let created = create_addon(router, cluster, &request).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: setup CreateAddon {addon:?} must be accepted, got {created:?}"
    );
    // An install settles RUNNING or running degraded depending on the compute the
    // cluster has; both have settled, which is all an update needs.
    read_until(
        case,
        "the add-on install to settle",
        || describe_addon(router, cluster, addon),
        |answer| {
            matches!(
                answer.body["addon"]["status"].as_str(),
                Some("ACTIVE") | Some("DEGRADED")
            )
        },
    )
    .await;
}

/// What a row of the gated-delete table attaches to its cluster before it sends
/// the `DeleteCluster`.
#[derive(Clone, Copy, Debug)]
enum Attached {
    /// One node group, still inside the window its creation runs in.
    NodegroupCreating,
    /// One node group that reached `ACTIVE`.
    NodegroupActive,
    /// Two node groups, one of each.
    TwoNodegroups,
    /// One node group whose OWN deletion has been accepted and is still running:
    /// the cluster still has a node group, so it still holds the cluster.
    NodegroupDeleting,
    /// One Fargate profile, the other compute a cluster schedules.
    FargateProfile,
}

impl Attached {
    /// The sentence the delete of a cluster carrying this compute is refused with.
    fn refusal(self) -> &'static str {
        match self {
            Self::FargateProfile => FARGATE_PROFILES_ATTACHED,
            _ => NODEGROUPS_ATTACHED,
        }
    }
}

/// Attach this row's compute to `cluster` and leave it in the state the row names,
/// HOLDING the instant the clock owes the next move at wherever the row's state is
/// a transient one: the row varies which state the compute is in, so that state has
/// to still be the one it names when the delete below is sent.
async fn attach(
    router: &MultiServiceRouter,
    engine: &Engine,
    case: &str,
    cluster: &str,
    attached: Attached,
) {
    match attached {
        Attached::NodegroupCreating => {
            creating_nodegroup(router, case, cluster, "ng-one").await;
            hold_nodegroup_activation(engine, cluster, "ng-one", past_the_window());
            let creating = describe_nodegroup(router, cluster, "ng-one").await;
            assert_eq!(
                (creating.status, &creating.body["nodegroup"]["status"]),
                (200, &serde_json::json!("CREATING")),
                "case {case:?}: this row's node group must still be CREATING, got {creating:?}"
            );
        }
        Attached::NodegroupActive => active_nodegroup(router, case, cluster, "ng-one").await,
        Attached::TwoNodegroups => {
            active_nodegroup(router, case, cluster, "ng-one").await;
            creating_nodegroup(router, case, cluster, "ng-two").await;
            hold_nodegroup_activation(engine, cluster, "ng-two", past_the_window());
        }
        Attached::NodegroupDeleting => {
            active_nodegroup(router, case, cluster, "ng-one").await;
            let deleted = delete_nodegroup(router, cluster, "ng-one").await;
            assert_eq!(
                deleted.status, 200,
                "case {case:?}: setup DeleteNodegroup must be accepted, got {deleted:?}"
            );
            assert_eq!(
                deleted.body["nodegroup"]["status"],
                serde_json::json!("DELETING"),
                "case {case:?}: an accepted node-group delete reports DELETING, got {deleted:?}"
            );
            hold_nodegroup_removal(engine, cluster, "ng-one", past_the_window());
            let deleting = describe_nodegroup(router, cluster, "ng-one").await;
            assert_eq!(
                (deleting.status, &deleting.body["nodegroup"]["status"]),
                (200, &serde_json::json!("DELETING")),
                "case {case:?}: this row's node group must still be DELETING, got {deleting:?}"
            );
        }
        Attached::FargateProfile => {
            let created = create_fargate_profile(router, cluster, "fp-one").await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: setup CreateFargateProfile must be accepted, got {created:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE: `DeleteCluster` is REFUSED, and the cluster left exactly as it was, for as
// long as compute Amazon EKS schedules on it is attached — whatever state that
// compute is in and however much of it there is.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_cluster_is_not_deleted_while_the_compute_it_schedules_is_attached() {
    let rows = [
        ("one node group still CREATING", Attached::NodegroupCreating),
        ("one node group that reached ACTIVE", Attached::NodegroupActive),
        ("two node groups", Attached::TwoNodegroups),
        (
            "a node group whose own deletion is still running",
            Attached::NodegroupDeleting,
        ),
        ("a Fargate profile", Attached::FargateProfile),
    ];

    for (case, attached) in rows {
        // ONE emulator per row, so the listings below name exactly this cluster's
        // compute.
        let (router, engine) = emulator_with_engine();
        let cluster = "gated-delete";
        active_cluster(&router, case, cluster).await;
        attach(&router, &engine, case, cluster, attached).await;

        let refused = delete_cluster(&router, cluster).await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (409, "ResourceInUseException"),
            "case {case:?}: expected 409 ResourceInUseException from DeleteCluster, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            attached.refusal(),
            "case {case:?}: expected the attached-compute sentence, got {:?}",
            refused.message()
        );

        // NOTHING was deleted: the cluster still answers a read, in the status it
        // was in, and the compute that held it is still there.
        let described = describe_cluster(&router, REGION, cluster).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: a refused delete leaves the cluster readable, got {described:?}"
        );
        assert_eq!(
            described.body["cluster"]["status"],
            serde_json::json!("ACTIVE"),
            "case {case:?}: a refused delete leaves the cluster ACTIVE, got {described:?}"
        );
        match attached {
            Attached::FargateProfile => {
                let listed = list_fargate_profiles(&router, cluster).await;
                assert_eq!(
                    listed.body["fargateProfileNames"],
                    serde_json::json!(["fp-one"]),
                    "case {case:?}: the profile that held the cluster is still there, got {listed:?}"
                );
            }
            _ => {
                let listed = list_nodegroups(&router, cluster).await;
                let names = listed.body["nodegroups"]
                    .as_array()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a listing, got {listed:?}"));
                assert!(
                    !names.is_empty(),
                    "case {case:?}: the node group that held the cluster is still there, got \
                     {listed:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// RULE: once nothing holds it, the delete is ACCEPTED and reports the `DELETING`
// status the cluster is moving into; the name stays that cluster's for every call
// made inside the window, and only the clock ends it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_cluster_whose_compute_is_gone_is_deleted_inside_an_observable_window() {
    let case = "the node group removed first, then the cluster";
    let (router, engine) = emulator_with_engine();
    let cluster = "deleting-window";
    active_cluster(&router, case, cluster).await;
    active_nodegroup(&router, case, cluster, "ng-one").await;

    let dropped = delete_nodegroup(&router, cluster, "ng-one").await;
    assert_eq!(
        dropped.status, 200,
        "case {case:?}: DeleteNodegroup must be accepted, got {dropped:?}"
    );
    // The node group's own removal is a clock-owed move, so the instant it is owed
    // at is moved into the past and the removal looked for by LOOKING AGAIN: this
    // row is about the CLUSTER's window, not the node group's.
    hold_nodegroup_removal(&engine, cluster, "ng-one", SystemTime::now());
    read_until(
        case,
        "the node group's removal to finish",
        || describe_nodegroup(&router, cluster, "ng-one"),
        |answer| answer.status == 404,
    )
    .await;

    let deleted = delete_cluster(&router, cluster).await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: with nothing attached the delete is accepted, got {deleted:?}"
    );
    assert_eq!(
        deleted.body["cluster"]["status"],
        serde_json::json!("DELETING"),
        "case {case:?}: an accepted delete reports DELETING, got {deleted:?}"
    );
    // The instant the accepted deletion is owed its completion at is held past the
    // settlement window, so every call below lands inside the window whatever the
    // host's speed.
    hold_cluster_deletion(&engine, cluster, past_the_window());

    // INSIDE THE WINDOW the name is still that cluster's: the read answers the
    // deletion that is running, a delete sent again is answered with it, and a
    // create under the name is the conflict a taken name earns.
    let read = describe_cluster(&router, REGION, cluster).await;
    assert_eq!(
        (read.status, &read.body["cluster"]["status"]),
        (200, &serde_json::json!("DELETING")),
        "case {case:?}: a read inside the window answers DELETING, got {read:?}"
    );
    let again = delete_cluster(&router, cluster).await;
    assert_eq!(
        (again.status, &again.body["cluster"]["arn"]),
        (200, &deleted.body["cluster"]["arn"]),
        "case {case:?}: a delete sent again answers the running deletion, got {again:?}"
    );
    assert_eq!(
        again.body["cluster"]["status"],
        serde_json::json!("DELETING"),
        "case {case:?}: the repeat delete reports the same DELETING cluster, got {again:?}"
    );
    let retaken = create_cluster(&router, REGION, cluster).await;
    assert_eq!(
        (retaken.status, error_code(&retaken).as_str()),
        (409, "ResourceInUseException"),
        "case {case:?}: the name is taken while the deletion runs, got {retaken:?}"
    );
    assert_eq!(
        retaken.message(),
        cluster_already_exists(cluster),
        "case {case:?}: expected the taken-name sentence, got {:?}",
        retaken.message()
    );

    // ONLY THE CLOCK ends the window, and then the name holds nothing: the instant
    // the deletion was owed at is moved into the past and the removal looked for by
    // LOOKING AGAIN — no call made it happen earlier.
    hold_cluster_deletion(&engine, cluster, SystemTime::now());
    let gone = read_until(
        case,
        "the accepted deletion to finish",
        || describe_cluster(&router, REGION, cluster),
        |answer| answer.status == 404,
    )
    .await;
    assert_eq!(
        error_code(&gone),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException once the deletion finished, got {gone:?}"
    );
    assert_eq!(
        gone.message(),
        cluster_not_found(cluster),
        "case {case:?}: expected the missing-cluster sentence, got {:?}",
        gone.message()
    );
    let recreated = create_cluster(&router, REGION, cluster).await;
    assert_eq!(
        recreated.status, 200,
        "case {case:?}: the name is free once the deletion finished, got {recreated:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a node group's creation and its deletion each run in a window its
// transient status is readable throughout, and a change to a node group that has
// not settled is refused for the status it is actually in — whichever of the two
// update operations asks for it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_node_group_runs_through_creating_and_deleting_and_takes_no_change_in_either() {
    // The rows differ along which update operation is sent inside the window and
    // what it asks for: the configuration change and the version change are the two
    // ways a client changes a node group.
    let rows = [
        (
            "UpdateNodegroupConfig inside the window",
            "update-config",
            serde_json::json!({ "scalingConfig": { "minSize": 1, "maxSize": 3, "desiredSize": 2 } }),
        ),
        (
            "UpdateNodegroupVersion inside the window",
            "update-version",
            serde_json::json!({}),
        ),
    ];

    for (case, route, body) in rows {
        let (router, engine) = emulator_with_engine();
        let cluster = "nodegroup-windows";
        let nodegroup = "ng-window";
        active_cluster(&router, case, cluster).await;

        // THE CREATION WINDOW. The accepting call reports `CREATING`, and the
        // instant the clock owes `ACTIVE` at is held past the settlement window so
        // the reads below land inside it whatever the host's speed.
        creating_nodegroup(&router, case, cluster, nodegroup).await;
        hold_nodegroup_activation(&engine, cluster, nodegroup, past_the_window());
        let creating = describe_nodegroup(&router, cluster, nodegroup).await;
        assert_eq!(
            (creating.status, &creating.body["nodegroup"]["status"]),
            (200, &serde_json::json!("CREATING")),
            "case {case:?}: a read inside the creation window answers CREATING, got {creating:?}"
        );
        let refused = update_nodegroup(&router, cluster, nodegroup, route, &body).await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (400, "InvalidRequestException"),
            "case {case:?}: compute that has not settled takes no change, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            nodegroup_not_updatable(nodegroup, "CREATING"),
            "case {case:?}: the refusal names the status it found, got {:?}",
            refused.message()
        );

        // The clock closes the window: the move is made by the next call that finds
        // it due, and nothing before that brings it forward.
        hold_nodegroup_activation(&engine, cluster, nodegroup, SystemTime::now());
        read_until(
            case,
            "the node group to reach ACTIVE",
            || describe_nodegroup(&router, cluster, nodegroup),
            |answer| answer.body["nodegroup"]["status"] == serde_json::json!("ACTIVE"),
        )
        .await;

        // The same request a settled node group takes: so the refusal above was
        // about the window, not about the request.
        let accepted = update_nodegroup(&router, cluster, nodegroup, route, &body).await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: a settled node group takes the change, got {accepted:?}"
        );
        assert_eq!(
            accepted.body["update"]["status"],
            serde_json::json!("InProgress"),
            "case {case:?}: the change is an asynchronous update, got {accepted:?}"
        );
        read_until(
            case,
            "the node group's own update to complete",
            || describe_nodegroup(&router, cluster, nodegroup),
            |answer| answer.body["nodegroup"]["status"] == serde_json::json!("ACTIVE"),
        )
        .await;

        // THE DELETION WINDOW. The accepting call reports `DELETING`, a read inside
        // the window answers it, a change is refused for that status, and only the
        // clock ends it — after which the node group is the not-found this API
        // states for a resource inside a cluster. The instant the removal is owed at
        // is held past the settlement window, so the reads below land inside it.
        let deleted = delete_nodegroup(&router, cluster, nodegroup).await;
        assert_eq!(
            (deleted.status, &deleted.body["nodegroup"]["status"]),
            (200, &serde_json::json!("DELETING")),
            "case {case:?}: an accepted delete reports DELETING, got {deleted:?}"
        );
        hold_nodegroup_removal(&engine, cluster, nodegroup, past_the_window());
        let deleting = describe_nodegroup(&router, cluster, nodegroup).await;
        assert_eq!(
            (deleting.status, &deleting.body["nodegroup"]["status"]),
            (200, &serde_json::json!("DELETING")),
            "case {case:?}: a read inside the deletion window answers DELETING, got {deleting:?}"
        );
        let refused = update_nodegroup(&router, cluster, nodegroup, route, &body).await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (400, "InvalidRequestException"),
            "case {case:?}: a node group on its way out takes no change, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            nodegroup_not_updatable(nodegroup, "DELETING"),
            "case {case:?}: the refusal names the status it found, got {:?}",
            refused.message()
        );

        // The clock ends the removal, and the node group leaves the store.
        hold_nodegroup_removal(&engine, cluster, nodegroup, SystemTime::now());
        let gone = read_until(
            case,
            "the node group's removal to finish",
            || describe_nodegroup(&router, cluster, nodegroup),
            |answer| answer.status == 404,
        )
        .await;
        assert_eq!(
            error_code(&gone),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException once it is gone, got {gone:?}"
        );
        assert_eq!(
            gone.message(),
            RESOURCE_NOT_FOUND,
            "case {case:?}: expected the missing-resource sentence, got {:?}",
            gone.message()
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: a successor certificate authority is distributed before it can sign — its
// `distributionStatus` is `IN_PROGRESS` while that distribution runs, every change
// to the cluster is refused for the update already running (naming that update's
// id), and an accepted promotion reports the CA `ACTIVATING` until the clock
// completes it, the outgoing CA signing throughout.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_successor_certificate_authority_distributes_before_it_signs() {
    let case = "append, distribute, promote";
    let (router, engine) = emulator_with_engine();
    let cluster = "ca-windows";
    active_cluster(&router, case, cluster).await;

    let outgoing = str_member(
        case,
        "cluster.certificateAuthority.active.id",
        &describe_cluster(&router, REGION, cluster).await.body["cluster"]["certificateAuthority"]
            ["active"]["id"],
    );

    // THE APPEND is asynchronous: it answers with a successor that does not sign
    // and whose trust is still being distributed, plus the update that distributes
    // it.
    let appended = append_authority(&router, REGION, cluster, None).await;
    assert_eq!(
        appended.status, 200,
        "case {case:?}: expected 200 from CreateCertificateAuthority, got {appended:?}"
    );
    let successor = str_member(
        case,
        "certificateAuthority.id",
        &appended.body["certificateAuthority"]["id"],
    );
    let append_update = str_member(case, "update.id", &appended.body["update"]["id"]);
    assert_eq!(
        appended.body["certificateAuthority"]["distributionStatus"],
        serde_json::json!("IN_PROGRESS"),
        "case {case:?}: an appended successor is still being distributed, got {appended:?}"
    );
    assert_eq!(
        appended.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("NOT_USED"),
        "case {case:?}: an appended successor does not sign, got {appended:?}"
    );

    // Both instants the clock owes this append are held past the settlement window,
    // so every call below lands inside the distribution window.
    hold_certificate_authority_distribution(&engine, cluster, &successor, past_the_window());
    hold_cluster_update(&engine, REGION, cluster, &append_update, past_the_window());

    let distributing = describe_authority(&router, REGION, cluster, &successor).await;
    assert_eq!(
        distributing.body["certificateAuthority"]["distributionStatus"],
        serde_json::json!("IN_PROGRESS"),
        "case {case:?}: a read inside the distribution window answers IN_PROGRESS, got \
         {distributing:?}"
    );
    assert_eq!(
        distributing.body["certificateAuthority"]["activatedAt"],
        serde_json::Value::Null,
        "case {case:?}: a CA that was never activated reports no activatedAt, got {distributing:?}"
    );

    // EVERY change to the cluster is refused while that update runs — the
    // activation of the successor it distributes, and a second append — with the
    // retryable conflict class and the id of the update already running.
    let expected = update_in_progress(cluster, &append_update);
    for (what, refused) in [
        (
            "ActivateCertificateAuthority",
            activate_authority(&router, REGION, cluster, &successor, None).await,
        ),
        (
            "CreateCertificateAuthority",
            append_authority(&router, REGION, cluster, None).await,
        ),
    ] {
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (409, "ResourceInUseException"),
            "case {case:?}: expected 409 ResourceInUseException from {what}, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            expected,
            "case {case:?}: expected {what} to name the update already running, got {:?}",
            refused.message()
        );
    }
    // The refused calls moved nothing: the successor still does not sign, and the
    // cluster still holds exactly the two certificate authorities it had.
    let untouched = describe_authority(&router, REGION, cluster, &successor).await;
    assert_eq!(
        untouched.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("NOT_USED"),
        "case {case:?}: a refused activation leaves the successor NOT_USED, got {untouched:?}"
    );
    let listed = list_authorities(&router, cluster, "").await;
    assert_eq!(
        listed.body["certificateAuthorities"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "case {case:?}: a refused append leaves the CA set unchanged, got {listed:?}"
    );

    // THE CLOCK finishes the distribution, and only then is the successor
    // activatable.
    hold_certificate_authority_distribution(&engine, cluster, &successor, SystemTime::now());
    hold_cluster_update(&engine, REGION, cluster, &append_update, SystemTime::now());
    read_until(
        case,
        "the successor's distribution to reach COMPLETE",
        || describe_authority(&router, REGION, cluster, &successor),
        |answer| {
            answer.body["certificateAuthority"]["distributionStatus"]
                == serde_json::json!("COMPLETE")
        },
    )
    .await;

    // THE PROMOTION is asynchronous too: the accepting call reports the successor
    // `ACTIVATING`, and the outgoing CA keeps signing until the clock completes it.
    let activated = activate_authority(&router, REGION, cluster, &successor, None).await;
    assert_eq!(
        activated.status, 200,
        "case {case:?}: a distributed successor is activatable, got {activated:?}"
    );
    assert_eq!(
        activated.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("ACTIVATING"),
        "case {case:?}: an accepted activation reports ACTIVATING, got {activated:?}"
    );
    let activation_update = str_member(case, "update.id", &activated.body["update"]["id"]);
    hold_cluster_update(
        &engine,
        REGION,
        cluster,
        &activation_update,
        past_the_window(),
    );

    let promoting = describe_authority(&router, REGION, cluster, &successor).await;
    assert_eq!(
        promoting.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("ACTIVATING"),
        "case {case:?}: a read inside the promotion window answers ACTIVATING, got {promoting:?}"
    );
    let during = describe_cluster(&router, REGION, cluster).await;
    assert_eq!(
        during.body["cluster"]["certificateAuthority"]["active"]["id"],
        serde_json::json!(outgoing),
        "case {case:?}: the outgoing CA signs until the promotion completes, got {during:?}"
    );

    // THE CLOCK completes the promotion: the successor signs, the outgoing CA is
    // retired, and the cluster reports the new signer.
    hold_cluster_update(
        &engine,
        REGION,
        cluster,
        &activation_update,
        SystemTime::now(),
    );
    read_until(
        case,
        "the promotion to make the successor the signer",
        || describe_authority(&router, REGION, cluster, &successor),
        |answer| answer.body["certificateAuthority"]["signingStatus"] == serde_json::json!("IN_USE"),
    )
    .await;
    let retired = describe_authority(&router, REGION, cluster, &outgoing).await;
    assert_eq!(
        retired.body["certificateAuthority"]["signingStatus"],
        serde_json::json!("NOT_USED"),
        "case {case:?}: the promotion retires the outgoing CA, got {retired:?}"
    );
    let after = describe_cluster(&router, REGION, cluster).await;
    assert_eq!(
        after.body["cluster"]["certificateAuthority"]["active"]["id"],
        serde_json::json!(successor),
        "case {case:?}: the cluster reports the promoted CA as its signer, got {after:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a started insights refresh runs in a window it reports `IN_PROGRESS`
// throughout; a second start inside that window is refused and leaves the running
// refresh exactly as it was, and only the clock ends it — after which a new
// refresh starts.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_insights_refresh_runs_in_a_window_a_second_start_is_refused_in() {
    let case = "a refresh already running";
    let (router, engine) = emulator_with_engine();
    let cluster = "refresh-window";
    active_cluster(&router, case, cluster).await;

    let started = start_refresh(&router, cluster).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: expected 200 from StartInsightsRefresh, got {started:?}"
    );
    assert_eq!(
        started.body["status"],
        serde_json::json!("IN_PROGRESS"),
        "case {case:?}: a started refresh is IN_PROGRESS, got {started:?}"
    );
    // The instant the refresh is owed its completion at is held past the settlement
    // window, so the calls below land inside it.
    hold_insights_refresh(&engine, REGION, cluster, past_the_window());

    let running = describe_refresh(&router, cluster).await;
    assert_eq!(
        (running.status, &running.body["status"]),
        (200, &serde_json::json!("IN_PROGRESS")),
        "case {case:?}: a read inside the window answers IN_PROGRESS, got {running:?}"
    );
    let started_at = running.body["startedAt"].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: a running refresh reports when it started, got {running:?}")
    });
    assert_eq!(
        running.body["endedAt"],
        serde_json::Value::Null,
        "case {case:?}: a refresh that has not ended reports no endedAt, got {running:?}"
    );

    let refused = start_refresh(&router, cluster).await;
    assert_eq!(
        (refused.status, error_code(&refused).as_str()),
        (400, "InvalidRequestException"),
        "case {case:?}: a second start inside the window is refused, got {refused:?}"
    );
    assert!(
        refused.message().starts_with(REFRESH_IN_PROGRESS),
        "case {case:?}: expected the already-refreshing sentence, got {:?}",
        refused.message()
    );
    let untouched = describe_refresh(&router, cluster).await;
    assert_eq!(
        (untouched.status, &untouched.body["status"]),
        (200, &serde_json::json!("IN_PROGRESS")),
        "case {case:?}: the refused start left the refresh running, got {untouched:?}"
    );
    assert_eq!(
        untouched.body["startedAt"].as_f64(),
        Some(started_at),
        "case {case:?}: the refused start did not restart the refresh, got {untouched:?}"
    );

    // THE CLOCK ends the window, and then a new refresh starts.
    hold_insights_refresh(&engine, REGION, cluster, SystemTime::now());
    let completed = read_until(
        case,
        "the refresh to complete",
        || describe_refresh(&router, cluster),
        |answer| answer.body["status"] == serde_json::json!("COMPLETED"),
    )
    .await;
    assert!(
        completed.body["endedAt"].as_f64().is_some_and(|ended| ended >= started_at),
        "case {case:?}: a completed refresh ended no earlier than it started, got {completed:?}"
    );
    let restarted = start_refresh(&router, cluster).await;
    assert_eq!(
        (restarted.status, &restarted.body["status"]),
        (200, &serde_json::json!("IN_PROGRESS")),
        "case {case:?}: a completed refresh is replaced by a new one, got {restarted:?}"
    );
    let fresh = describe_refresh(&router, cluster).await;
    assert!(
        fresh.body["startedAt"].as_f64().is_some_and(|fresh_start| fresh_start >= started_at),
        "case {case:?}: the new refresh carries its own startedAt, got {fresh:?}"
    );
    assert_eq!(
        fresh.body["endedAt"],
        serde_json::Value::Null,
        "case {case:?}: the new refresh has not ended, got {fresh:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: `UpdateAddon` holds `configurationValues` to the configuration schema
// published for the build the add-on will run — the same schema the install is held
// to — so a document that violates it is refused 400 `InvalidParameterException`
// naming the path at fault, records no update, and leaves the add-on's stored
// configuration as it was. No conflict-resolution option makes such a document
// acceptable, because the API has no success path for it.
// ---------------------------------------------------------------------------

/// What a row expects of its `configurationValues`: the update starts, or the
/// schema violation the refusal must name (the bracketed text of the message).
#[derive(Debug)]
enum Expected {
    Started,
    Violation(&'static str),
}

#[tokio::test]
async fn update_addon_holds_configuration_values_to_the_published_schema() {
    // The rows differ along the add-on whose schema judges the document, the JSON
    // type of the key at fault, the way the document misses the schema (a declared
    // key of the wrong type, a key the closed schema does not declare, a document
    // that is not an object), and whether the request also asks for a
    // conflict-resolution option or a version. Source of the keys: the
    // configuration schemas this catalog publishes, read through
    // `GET /addons/configuration-schemas` (`aws-efs-csi-driver` declares `useFIPS`
    // as a boolean; `aws-ebs-csi-driver` declares `replicaCount` as an integer and
    // `storageClasses` as an array).
    let rows: Vec<(&str, &str, &str, serde_json::Value, Expected)> = vec![
        (
            "a declared boolean key given a string",
            "aws-efs-csi-driver",
            "{\"useFIPS\": true}",
            serde_json::json!({ "configurationValues": "{\"useFIPS\": \"true\"}" }),
            Expected::Violation("$.useFIPS: string found, boolean expected"),
        ),
        (
            "a key the closed schema does not declare",
            "aws-efs-csi-driver",
            "{\"useFIPS\": true}",
            serde_json::json!({ "configurationValues": "{\"useFips\": true}" }),
            Expected::Violation(
                "$.useFips: is not defined in the schema and the schema does not allow \
                 additional properties",
            ),
        ),
        (
            "a declared integer key given a string, with a conflict option asked for",
            "aws-ebs-csi-driver",
            "{\"replicaCount\": 2}",
            serde_json::json!({
                "configurationValues": "{\"replicaCount\": \"2\"}",
                "resolveConflicts": "OVERWRITE",
            }),
            Expected::Violation("$.replicaCount: string found, integer expected"),
        ),
        (
            "a declared array key given an object, with the other conflict option",
            "aws-ebs-csi-driver",
            "{\"replicaCount\": 2}",
            serde_json::json!({
                "configurationValues": "{\"storageClasses\": {}}",
                "resolveConflicts": "PRESERVE",
            }),
            Expected::Violation("$.storageClasses: object found, array expected"),
        ),
        (
            "a document that is not an object at all",
            "aws-efs-csi-driver",
            "{\"useFIPS\": true}",
            serde_json::json!({ "configurationValues": "[{\"useFIPS\": true}]" }),
            Expected::Violation("$: array found, object expected"),
        ),
        (
            "a document the schema accepts",
            "aws-efs-csi-driver",
            "{\"useFIPS\": true}",
            serde_json::json!({ "configurationValues": "{\"useFIPS\": false}" }),
            Expected::Started,
        ),
        (
            "a document the schema accepts, with a conflict option asked for",
            "aws-ebs-csi-driver",
            "{\"replicaCount\": 2}",
            serde_json::json!({
                "configurationValues": "{\"replicaCount\": 1}",
                "resolveConflicts": "OVERWRITE",
            }),
            Expected::Started,
        ),
    ];

    for (case, addon, installed, request, expected) in &rows {
        let (router, _engine) = emulator_with_engine();
        let cluster = "addon-schema";
        active_cluster(&router, case, cluster).await;
        settled_addon(&router, case, cluster, addon, installed).await;

        let answer = update_addon(&router, cluster, addon, request).await;
        match expected {
            Expected::Violation(violation) => {
                assert_eq!(
                    (answer.status, error_code(&answer).as_str()),
                    (400, "InvalidParameterException"),
                    "case {case:?}: expected 400 InvalidParameterException, got {answer:?}"
                );
                assert_eq!(
                    answer.message(),
                    format!(
                        "ConfigurationValue provided in request is not supported: Json schema \
                         validation failed with error: [{violation}]"
                    ),
                    "case {case:?}: expected the schema violation to be named, got {:?}",
                    answer.message()
                );
                // A refused update wrote NOTHING: no update was recorded and the
                // add-on still runs the configuration it was installed with.
                let updates = list_addon_updates(&router, cluster, addon).await;
                assert_eq!(
                    updates.body["updateIds"],
                    serde_json::json!([]),
                    "case {case:?}: a refused update records none, got {updates:?}"
                );
                let described = describe_addon(&router, cluster, addon).await;
                assert_eq!(
                    described.body["addon"]["configurationValues"],
                    serde_json::json!(installed),
                    "case {case:?}: a refused update leaves the stored document, got {described:?}"
                );
            }
            Expected::Started => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: a document the schema accepts starts an update, got {answer:?}"
                );
                assert_eq!(
                    answer.body["update"]["status"],
                    serde_json::json!("InProgress"),
                    "case {case:?}: the update is asynchronous, got {answer:?}"
                );
                // And the document the schema accepted is what the add-on runs once
                // the clock completes that update — reached by looking again.
                let wanted = request["configurationValues"].clone();
                let settled = read_until(
                    case,
                    "the accepted update to be applied to the add-on",
                    || describe_addon(&router, cluster, addon),
                    |read| read.body["addon"]["configurationValues"] == wanted,
                )
                .await;
                assert_eq!(
                    settled.body["addon"]["configurationValues"],
                    wanted,
                    "case {case:?}: the accepted document must be stored, got {settled:?}"
                );
            }
        }
    }
}

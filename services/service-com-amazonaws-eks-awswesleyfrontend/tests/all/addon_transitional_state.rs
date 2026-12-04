// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the add-on LIFECYCLE STATE this service publishes and gates
//! mutations on, driven over the wire through the same `MultiServiceRouter` the
//! production binary mounts.
//!
//! An add-on move is ASYNCHRONOUS, so an add-on sits in a transitional
//! `AddonStatus` — `CREATING` while its install runs, `UPDATING` while a change
//! runs, `DELETING` while its removal runs — between the call that accepted the
//! move and the instant the clock owes the next one. The rules each suite here
//! asserts, each over a TABLE whose rows differ along what the rule generalises
//! over (which transitional status the add-on is parked in, which call parked it
//! there, the add-on installed, and whether a delete asks for the add-on to be
//! preserved):
//!
//! 1. an add-on in a transitional status is READABLE and reports that status on
//!    `Addon$status`, with every other member of the record exactly as it was — a
//!    change an update carries is written when the clock completes that update, not
//!    when it is accepted — and a healthy add-on's `health.issues` stays EMPTY, so a
//!    readiness check that keys on that list cannot read a normal install as broken;
//! 2. a MUTATION of an add-on in a transitional status is refused 409
//!    `ResourceInUseException` — the retryable class — and the refusal writes
//!    nothing;
//! 3. a delete is idempotent while the removal runs: it answers the same record in
//!    `DELETING`, and only once the clock has finished the removal is the add-on
//!    absent (404 `ResourceNotFoundException`) and its name free for an install
//!    again.
//!
//! The transitional spans are DRIVEN rather than waited out: a suite holds the
//! instant the clock owes the add-on its next status PAST the window every move of
//! this service falls due in, so the state under test holds for every call the suite
//! then makes, and no assertion depends on how fast the host runs. Where a suite
//! waits for a settled state instead, it waits for the CONDITION by looking again
//! (`crate::wire::read_until`).
//!
//! The request harness (`Answer`, `call`, `encode_label`, `read_until`) is the one
//! every suite in this crate shares, from `tests/all/wire.rs`; the cluster, node
//! group, add-on and delete requests are the helpers `tests/all/cluster_lifecycle.rs`,
//! `tests/all/nodegroup_lifecycle.rs`, `tests/all/addon_lifecycle.rs` and
//! `tests/all/addon_deletion.rs` already expose.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    addon_not_updatable_message, ComAmazonawsEksAwswesleyfrontendState, ADDON_STATUS_ACTIVE,
    ADDON_STATUS_CREATING, ADDON_STATUS_DELETING, ADDON_STATUS_UPDATING,
    OWED_MOVE_SETTLEMENT_WINDOW, UPDATE_TYPE_ADDON,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_deletion::delete_addon;
use crate::addon_lifecycle::{
    create_addon, default_cluster_version, describe_addon, installable_addon_names,
};
use crate::cluster_lifecycle::{
    create as create_cluster, describe_when_active, minimal_request as cluster_request, REGION,
};
use crate::nodegroup_lifecycle::{create_nodegroup_in, minimal_request as nodegroup_request};
use crate::wire::{
    call, emulator_with_engine, encode_label, error_code, hold_cluster_update, read_until, Answer,
};

/// The `configurationValues` document an add-on of these suites is installed with.
///
/// `priorityClassName` is a key EVERY published add-on's configuration schema
/// declares, as `DescribeAddonConfiguration` reports it for any build the catalog
/// publishes — so one document is admissible for every add-on a row names.
const INSTALLED_CONFIGURATION: &str = "{\"priorityClassName\":\"system-cluster-critical\"}";

/// The document an update asks for, which is a CHANGE of the installed one: a value
/// of the same schema key, so what distinguishes the two is only the change itself.
const REQUESTED_CONFIGURATION: &str = "{\"priorityClassName\":\"system-node-critical\"}";

/// The sentence `CreateAddon` refuses an add-on name the cluster already holds with,
/// in its entirety — the add-on and the cluster are both in the request the caller
/// already has, so the refusal carries no variable part.
const ADDON_ALREADY_EXISTS_MESSAGE: &str = "Addon already exists.";

/// Which call parks the add-on in the transitional status a row is about.
#[derive(Debug, Clone, Copy)]
enum Parked {
    /// `CreateAddon`: the install is still running.
    Install,
    /// `UpdateAddon`: a change is still running.
    Update,
    /// `DeleteAddon`: the removal is still running.
    Delete,
}

/// One row of the transitional-status table.
#[derive(Debug)]
struct Row {
    case: &'static str,
    /// The add-on installed, so no row is keyed to one add-on.
    addon: &'static str,
    /// The `AddonStatus` the add-on reports for the whole span.
    status: &'static str,
    parked_by: Parked,
}

/// The table: one row per transitional `AddonStatus` of
/// `com.amazonaws.eks#AddonStatus` a call of this service parks an add-on in, each
/// entered through the call that starts that move, on a different add-on.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an install still running",
            addon: "vpc-cni",
            status: ADDON_STATUS_CREATING,
            parked_by: Parked::Install,
        },
        Row {
            case: "a change still running",
            addon: "coredns",
            status: ADDON_STATUS_UPDATING,
            parked_by: Parked::Update,
        },
        Row {
            case: "a removal still running",
            addon: "metrics-server",
            status: ADDON_STATUS_DELETING,
            parked_by: Parked::Delete,
        },
    ]
}

/// What a row's setup leaves behind: the add-on as it stood BEFORE the move under
/// test was accepted, and the id of the update that move started, when it was one.
struct Standing {
    before: Answer,
    update_id: Option<String>,
}

/// An instant no move of this service is owed at: past the window every one of them
/// falls due in, so a held record keeps its transitional status for every call.
fn held() -> SystemTime {
    SystemTime::now() + 10 * OWED_MOVE_SETTLEMENT_WINDOW
}

/// One cluster with compute, polled into `ACTIVE`.
///
/// The node group is what an add-on whose workload has a replica to place gets
/// scheduled on, so an install on this cluster settles in the running status rather
/// than short of replicas — which is what lets these suites assert an EMPTY health
/// issue list for a healthy add-on.
async fn cluster_with_compute(router: &MultiServiceRouter, name: &str) {
    let created = create_cluster(router, &cluster_request(name)).await;
    assert_eq!(
        created.status, 200,
        "setup CreateCluster {name:?}: got {created:?}"
    );
    let nodes = create_nodegroup_in(router, REGION, name, &nodegroup_request("nodes")).await;
    assert_eq!(
        nodes.status, 200,
        "setup CreateNodegroup on {name:?}: got {nodes:?}"
    );
    let described = describe_when_active(router, name).await;
    assert_eq!(
        described.cluster()["status"],
        serde_json::json!("ACTIVE"),
        "setup: the cluster {name:?} must reach ACTIVE, got {described:?}"
    );
}

/// `UpdateAddon` over its modelled route.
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

/// The add-on names one cluster holds, as `ListAddons` reports them.
async fn list_addons(router: &MultiServiceRouter, cluster: &str) -> Vec<String> {
    let answer = call(
        router,
        REGION,
        "GET",
        &format!("/clusters/{}/addons", encode_label(cluster)),
        "",
    )
    .await;
    assert_eq!(answer.status, 200, "ListAddons {cluster:?}: got {answer:?}");
    answer.body["addons"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Hold the instant the clock owes ONE add-on its next status at, so a suite drives
/// the transitional span rather than racing it: whichever move the record is owed —
/// the end of its install or update (`active_at`), or the end of its removal
/// (`removed_at`) — falls due at `due` instead.
fn hold_addon_move(
    engine: &Arc<engine::InMemoryEngine>,
    cluster: &str,
    addon: &str,
    due: SystemTime,
) {
    let store = engine.state::<ComAmazonawsEksAwswesleyfrontendState>();
    let mut guard = store.lock();
    let record = guard
        .addons
        .get_mut(&(REGION.to_string(), cluster.to_string(), addon.to_string()))
        .unwrap_or_else(|| panic!("the add-on {addon:?} of {cluster:?} must be in the store"));
    if record.active_at.is_some() {
        record.active_at = Some(due);
    }
    if record.removed_at.is_some() {
        record.removed_at = Some(due);
    }
}

/// Install one add-on and look again until its install has settled in the running
/// status, which is what a caller that waits does.
async fn settled_addon(router: &MultiServiceRouter, cluster: &str, addon: &str) -> Answer {
    let installed = create_addon(
        router,
        cluster,
        &serde_json::json!({
            "addonName": addon,
            "configurationValues": INSTALLED_CONFIGURATION,
        }),
    )
    .await;
    assert_eq!(
        installed.status, 200,
        "setup CreateAddon {addon:?} on {cluster:?}: got {installed:?}"
    );
    let settled = read_until(
        addon,
        "the install to settle in the running status",
        || describe_addon(router, cluster, addon),
        |answer| answer.addon()["status"] == serde_json::json!(ADDON_STATUS_ACTIVE),
    )
    .await;
    assert_eq!(
        settled.addon()["health"],
        serde_json::json!({ "issues": [] }),
        "setup {addon:?}: a healthy add-on reports no issues, got {:?}",
        settled.addon()["health"]
    );
    settled
}

/// Park one row's add-on in the transitional status it is about, and hold it there.
async fn park(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    cluster: &str,
    row: &Row,
) -> Standing {
    let case = row.case;
    match row.parked_by {
        Parked::Install => {
            let installed = create_addon(
                router,
                cluster,
                &serde_json::json!({
                    "addonName": row.addon,
                    "configurationValues": INSTALLED_CONFIGURATION,
                }),
            )
            .await;
            assert_eq!(
                installed.status, 200,
                "case {case:?}: the install is taken, got {installed:?}"
            );
            hold_addon_move(engine, cluster, row.addon, held());
            Standing {
                before: installed,
                update_id: None,
            }
        }
        Parked::Update => {
            let before = settled_addon(router, cluster, row.addon).await;
            let accepted = update_addon(
                router,
                cluster,
                row.addon,
                &serde_json::json!({ "configurationValues": REQUESTED_CONFIGURATION }),
            )
            .await;
            assert_eq!(
                accepted.status, 200,
                "case {case:?}: the update is taken, got {accepted:?}"
            );
            let update_id = accepted.body["update"]["id"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the update must carry an id, got {accepted:?}")
                })
                .to_owned();
            // The update record and the add-on waiting on it are owed at the SAME
            // instant, so both are held.
            hold_cluster_update(engine, REGION, cluster, &update_id, held());
            hold_addon_move(engine, cluster, row.addon, held());
            Standing {
                before,
                update_id: Some(update_id),
            }
        }
        Parked::Delete => {
            let before = settled_addon(router, cluster, row.addon).await;
            let accepted = delete_addon(router, cluster, row.addon, None).await;
            assert_eq!(
                accepted.status, 200,
                "case {case:?}: the delete is taken, got {accepted:?}"
            );
            assert_eq!(
                accepted.addon()["status"],
                serde_json::json!(ADDON_STATUS_DELETING),
                "case {case:?}: the accepted delete answers the add-on on its way out, got {:?}",
                accepted.addon()["status"]
            );
            hold_addon_move(engine, cluster, row.addon, held());
            Standing {
                before,
                update_id: None,
            }
        }
    }
}

/// The add-on with the members a transition legitimately moves dropped — the status
/// it reports, the health that status carries, and the instant of the last change —
/// so everything a transitional read must answer UNCHANGED can be compared whole.
fn unmoved_members(addon: &serde_json::Value) -> serde_json::Value {
    let mut copy = addon.clone();
    if let Some(object) = copy.as_object_mut() {
        object.remove("status");
        object.remove("health");
        object.remove("modifiedAt");
    }
    copy
}

/// The add-on names each row installs must be add-ons the catalog publishes for the
/// cluster's Kubernetes version — the set `CreateAddon` installs from — so the rows
/// are drawn from what the emulator itself serves rather than from constants.
async fn published_rows(router: &MultiServiceRouter) {
    let version = default_cluster_version(router).await;
    let installable = installable_addon_names(router, &version).await;
    for row in rows() {
        assert!(
            installable.iter().any(|name| name == row.addon),
            "case {:?}: the catalog must publish {:?} for Kubernetes {version}, got \
             {installable:?}",
            row.case,
            row.addon
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 1: an add-on whose move is still running is readable and reports the
// transitional `AddonStatus` it is in, with every other member of the record
// unchanged — a change an update carries is written when the clock completes that
// update — and a healthy add-on's `health.issues` is EMPTY.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_transitional_addon_publishes_its_status_and_the_record_it_had() {
    let (router, engine) = emulator_with_engine();
    let cluster = "transitional-reads";
    cluster_with_compute(&router, cluster).await;
    published_rows(&router).await;

    for row in rows() {
        let case = row.case;
        let standing = park(&router, &engine, cluster, &row).await;

        let described = describe_addon(&router, cluster, row.addon).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: an add-on whose move is still running reads back, got {described:?}"
        );
        assert_eq!(
            described.addon()["status"],
            serde_json::json!(row.status),
            "case {case:?}: expected status {:?}, got {:?}",
            row.status,
            described.addon()["status"]
        );
        assert_eq!(
            described.addon()["health"],
            serde_json::json!({ "issues": [] }),
            "case {case:?}: nothing is wrong with an add-on mid-move, got {:?}",
            described.addon()["health"]
        );
        assert_eq!(
            described.addon()["addonName"],
            serde_json::json!(row.addon),
            "case {case:?}: expected addonName {:?}, got {:?}",
            row.addon,
            described.addon()["addonName"]
        );
        assert_eq!(
            described.addon()["clusterName"],
            serde_json::json!(cluster),
            "case {case:?}: expected clusterName {cluster:?}, got {:?}",
            described.addon()["clusterName"]
        );
        assert_eq!(
            unmoved_members(described.addon()),
            unmoved_members(standing.before.addon()),
            "case {case:?}: every other member must read back as it stood, got {:?}",
            described.addon()
        );
        // The configuration document is the one it was INSTALLED with, including for
        // the row whose update asks for another: that change is owed, not made.
        assert_eq!(
            described.addon()["configurationValues"],
            serde_json::json!(INSTALLED_CONFIGURATION),
            "case {case:?}: the record still carries the installed document, got {:?}",
            described.addon()["configurationValues"]
        );
        assert!(
            !described.addon()["modifiedAt"].is_null(),
            "case {case:?}: the record reports when it last changed, got {:?}",
            described.addon()["modifiedAt"]
        );

        // It is still an add-on OF the cluster for the whole span, so the listing
        // carries it.
        let listed = list_addons(&router, cluster).await;
        assert!(
            listed.iter().any(|name| name == row.addon),
            "case {case:?}: ListAddons lists {:?} while its move runs, got {listed:?}",
            row.addon
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2: a MUTATION of an add-on whose move is still running is refused 409
// `ResourceInUseException` — the class a caller that waits retries — naming what is
// in use, and the refusal writes nothing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_mutation_of_a_transitional_addon_is_a_retryable_conflict() {
    let (router, engine) = emulator_with_engine();
    let cluster = "transitional-mutations";
    cluster_with_compute(&router, cluster).await;

    for row in rows() {
        let case = row.case;
        let standing = park(&router, &engine, cluster, &row).await;

        // INSTALLING IT AGAIN: the cluster holds an add-on under that name in ANY
        // status, including one on its way out, so the name is taken.
        let again = create_addon(
            &router,
            cluster,
            &serde_json::json!({ "addonName": row.addon }),
        )
        .await;
        assert_eq!(
            again.status, 409,
            "case {case:?}: installing it again is a conflict, got {again:?}"
        );
        assert_eq!(
            error_code(&again),
            "ResourceInUseException",
            "case {case:?}: expected ResourceInUseException from the install, got {again:?}"
        );
        assert_eq!(
            again.message(),
            ADDON_ALREADY_EXISTS_MESSAGE,
            "case {case:?}: expected the duplicate-install sentence, got {:?}",
            again.message()
        );

        // UPDATING IT: an add-on that has not settled cannot take a change. The
        // sentence names the add-on and the status it is in; for the add-on that is
        // already taking one, what is in use is that UPDATE, which the cluster's
        // in-flight gate names instead.
        let expected_message = match &standing.update_id {
            Some(update_id) => format!(
                "Cannot {UPDATE_TYPE_ADDON} because cluster {cluster} currently has update \
                 {update_id} in progress"
            ),
            None => addon_not_updatable_message(row.addon, row.status),
        };
        let updating = update_addon(
            &router,
            cluster,
            row.addon,
            &serde_json::json!({ "configurationValues": REQUESTED_CONFIGURATION }),
        )
        .await;
        assert_eq!(
            updating.status, 409,
            "case {case:?}: an add-on mid-move cannot take a change, got {updating:?}"
        );
        assert_eq!(
            error_code(&updating),
            "ResourceInUseException",
            "case {case:?}: expected ResourceInUseException from the update, got {updating:?}"
        );
        assert_eq!(
            updating.message(),
            expected_message,
            "case {case:?}: expected {expected_message:?}, got {:?}",
            updating.message()
        );
        assert_eq!(
            updating.body["clusterName"],
            serde_json::json!(cluster),
            "case {case:?}: the refusal reports the cluster, got {:?}",
            updating.body["clusterName"]
        );
        if standing.update_id.is_none() {
            assert_eq!(
                updating.body["addonName"],
                serde_json::json!(row.addon),
                "case {case:?}: the refusal reports the add-on, got {:?}",
                updating.body["addonName"]
            );
        }

        // NEITHER REFUSAL WROTE ANYTHING: the add-on is the record it was, still in
        // the same status.
        let described = describe_addon(&router, cluster, row.addon).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: the add-on is still there after the refusals, got {described:?}"
        );
        assert_eq!(
            described.addon()["status"],
            serde_json::json!(row.status),
            "case {case:?}: a refused mutation leaves the status alone, got {:?}",
            described.addon()["status"]
        );
        assert_eq!(
            unmoved_members(described.addon()),
            unmoved_members(standing.before.addon()),
            "case {case:?}: a refused mutation leaves the record alone, got {:?}",
            described.addon()
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 3: a delete sent while the removal it started is still running is ACCEPTED
// and answers the same add-on in `DELETING` — it is the removal already in flight,
// not a missing resource — and only once the clock has finished that removal is the
// add-on absent (404) and its name free to install again.
// ---------------------------------------------------------------------------

/// The rows span what the rule generalises over: whether the delete leaves
/// `preserve` out, sends it false or sends it true (the member decides what happens
/// to what Amazon EKS manages FOR the add-on, not whether the add-on leaves), on a
/// different add-on each time.
#[tokio::test]
async fn a_delete_repeated_while_the_removal_runs_answers_the_same_record() {
    let (router, engine) = emulator_with_engine();
    let cluster = "removal-window";
    cluster_with_compute(&router, cluster).await;

    for (case, addon, preserve) in [
        ("preserve left out", "vpc-cni", None),
        ("preserve false", "coredns", Some(false)),
        ("preserve true", "metrics-server", Some(true)),
    ] {
        let before = settled_addon(&router, cluster, addon).await;

        let accepted = delete_addon(&router, cluster, addon, preserve).await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: the delete is taken, got {accepted:?}"
        );
        assert_eq!(
            accepted.addon()["status"],
            serde_json::json!(ADDON_STATUS_DELETING),
            "case {case:?}: the accepted delete reports DELETING, got {:?}",
            accepted.addon()["status"]
        );
        hold_addon_move(&engine, cluster, addon, held());

        // THE SAME DELETE AGAIN, twice: a caller whose answer was lost re-issues it
        // and is told the removal is running, with the record it owns — never that
        // the add-on it legitimately owns is missing.
        for attempt in 1..=2 {
            let again = delete_addon(&router, cluster, addon, preserve).await;
            assert_eq!(
                again.status, 200,
                "case {case:?}: repeat delete {attempt} is accepted, got {again:?}"
            );
            assert_eq!(
                again.addon()["status"],
                serde_json::json!(ADDON_STATUS_DELETING),
                "case {case:?}: repeat delete {attempt} reports DELETING, got {:?}",
                again.addon()["status"]
            );
            assert_eq!(
                unmoved_members(again.addon()),
                unmoved_members(before.addon()),
                "case {case:?}: repeat delete {attempt} answers the same record, got {:?}",
                again.addon()
            );
            // Each accepted delete owes the end of the removal again, so the span is
            // held open for the next call.
            hold_addon_move(&engine, cluster, addon, held());
        }

        // AND A READ, inside the same span: the add-on a delete-then-poll loop is
        // waiting on is readable and reports what it is waiting for.
        let described = describe_addon(&router, cluster, addon).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: the add-on is readable while the removal runs, got {described:?}"
        );
        assert_eq!(
            described.addon()["status"],
            serde_json::json!(ADDON_STATUS_DELETING),
            "case {case:?}: the read reports DELETING, got {:?}",
            described.addon()["status"]
        );
        assert_eq!(
            unmoved_members(described.addon()),
            unmoved_members(before.addon()),
            "case {case:?}: the read answers the record that is leaving, got {:?}",
            described.addon()
        );

        // ONCE THE CLOCK HAS FINISHED THE REMOVAL: the add-on is gone, which is the
        // other end of the poll loop, and only then is a delete a miss.
        hold_addon_move(
            &engine,
            cluster,
            addon,
            SystemTime::now() - Duration::from_secs(1),
        );
        let gone = read_until(
            case,
            "the removal to finish",
            || describe_addon(&router, cluster, addon),
            |answer| answer.status == 404,
        )
        .await;
        assert_eq!(
            error_code(&gone),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException once it is gone, got {gone:?}"
        );
        let listed = list_addons(&router, cluster).await;
        assert!(
            !listed.iter().any(|name| name == addon),
            "case {case:?}: ListAddons drops {addon:?} once the removal finished, got {listed:?}"
        );
        let missing = delete_addon(&router, cluster, addon, preserve).await;
        assert_eq!(
            missing.status, 404,
            "case {case:?}: a delete of an add-on that is gone is a miss, got {missing:?}"
        );
        assert_eq!(
            error_code(&missing),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException from that delete, got {missing:?}"
        );
        let reinstalled = create_addon(
            &router,
            cluster,
            &serde_json::json!({ "addonName": addon }),
        )
        .await;
        assert_eq!(
            reinstalled.status, 200,
            "case {case:?}: the name is free once the removal finished, got {reinstalled:?}"
        );
    }
}

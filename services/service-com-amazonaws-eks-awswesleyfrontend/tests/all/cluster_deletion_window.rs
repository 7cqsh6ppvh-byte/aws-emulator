// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what an ACCEPTED `DeleteCluster` leaves behind, driven over
//! the wire through the same `MultiServiceRouter` the production binary mounts.
//!
//! RULE: a delete this service ACCEPTS starts a deletion and does not complete it.
//! The call that accepted it reports the `DELETING` status the cluster is moving
//! into, and the name is still that cluster's for every MUTATION sent straight
//! after it — a delete sent again is answered with the deletion that is already
//! running, and a create under the same name is the conflict a taken name earns —
//! so the window the deletion runs in is never zero. Once the CLOCK has finished the
//! deletion every reporting call answers it: the read is the 404 this API states for
//! a cluster it does not hold and the listing has dropped the name. No call brings
//! that removal forward or waits it out, so the suite looks again for it.
//!
//! The rows differ along what the rule generalises over: whether the cluster had
//! reached `ACTIVE` or was still `CREATING` when the delete was accepted, the Region
//! the request is signed for, whether the cluster carries tags, and which caller
//! observes the window (the delete sent again, a create under the same name, the
//! describe, the listing).
//!
//! The wire harness (`Answer`, `emulator`, `call`, `encode_label`) is the shared one
//! in `tests/all/wire.rs` and the `CreateCluster` body is `cluster_lifecycle`'s: no
//! suite grows its own client.

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    cluster_not_found_message, STATUS_DELETING,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{minimal_request, REGION};
use crate::wire::{call, emulator, encode_label, error_code, read_until, Answer};

/// Another Region a request may be signed for, so a row can show the rule holding
/// wherever the cluster lives: the Region is read from the request's own credential
/// scope.
const OTHER_REGION: &str = "eu-west-1";

async fn create_cluster(
    router: &MultiServiceRouter,
    region: &str,
    body: &serde_json::Value,
) -> Answer {
    call(router, region, "POST", "/clusters", &body.to_string()).await
}

async fn describe_cluster(router: &MultiServiceRouter, region: &str, name: &str) -> Answer {
    call(
        router,
        region,
        "GET",
        &format!("/clusters/{}", encode_label(name)),
        "",
    )
    .await
}

async fn delete_cluster(router: &MultiServiceRouter, region: &str, name: &str) -> Answer {
    call(
        router,
        region,
        "DELETE",
        &format!("/clusters/{}", encode_label(name)),
        "",
    )
    .await
}

async fn list_clusters(router: &MultiServiceRouter, region: &str) -> Answer {
    call(router, region, "GET", "/clusters", "").await
}

/// The names `ListClusters` answered with.
fn listed_names(answer: &Answer) -> Vec<String> {
    answer.body["clusters"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// One row: what the cluster is, and in which Region.
struct Row {
    case: &'static str,
    region: &'static str,
    name: &'static str,
    /// Whether the cluster is read into `ACTIVE` before the delete.
    settle: bool,
    /// Whether the create carries tags, so a row shows the window holding for a
    /// cluster that carries more than the required members.
    tagged: bool,
}

// ---------------------------------------------------------------------------
// RULE: an accepted `DeleteCluster` reports `DELETING` and keeps the name for the
// deletion it started — every mutation sent straight after it is answered against
// that running deletion — and the reporting call that follows answers the finished
// deletion: absent, and no longer listed.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_accepted_delete_reports_deleting_and_holds_the_name_until_the_deletion_finishes() {
    let rows = [
        Row {
            case: "a cluster that reached ACTIVE",
            region: REGION,
            name: "window-active",
            settle: true,
            tagged: false,
        },
        Row {
            case: "a cluster still CREATING",
            region: REGION,
            name: "window-creating",
            settle: false,
            tagged: false,
        },
        Row {
            case: "a tagged cluster in another Region",
            region: OTHER_REGION,
            name: "window_tagged-2",
            settle: true,
            tagged: true,
        },
    ];

    for row in rows {
        let Row {
            case,
            region,
            name,
            settle,
            tagged,
        } = row;
        // ONE router per row, so the listing assertions name exactly this cluster.
        let router = emulator();
        let body = {
            let mut request = minimal_request(name);
            if tagged {
                request["tags"] = serde_json::json!({ "owner": "platform" });
            }
            request
        };
        let created = create_cluster(&router, region, &body).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: setup: the cluster must be created, got {created:?}"
        );
        let before = if settle {
            // The read that follows the create answers the cluster the clock has
            // settled; it is looked at again rather than waited for
            // ([`crate::wire::read_until`]).
            read_until(
                case,
                "the cluster reported ACTIVE",
                || describe_cluster(&router, region, name),
                |read| read.cluster()["status"] == serde_json::json!("ACTIVE"),
            )
            .await
        } else {
            // A row that deletes the cluster while the clock still owes it `ACTIVE`
            // makes no read at all: the record it is deleted from is the one the
            // create answered with.
            created
        };

        // THE DELETE IS ACCEPTED and reports the status the cluster is moving into.
        let deleted = delete_cluster(&router, region, name).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: expected 200 from DeleteCluster, got {deleted:?}"
        );
        assert_eq!(
            deleted.cluster()["status"],
            serde_json::json!(STATUS_DELETING),
            "case {case:?}: the accepted delete reports {STATUS_DELETING}, got {:?}",
            deleted.cluster()["status"]
        );
        for member in ["arn", "name", "createdAt"] {
            assert_eq!(
                deleted.cluster()[member],
                before.cluster()[member],
                "case {case:?}: the deleting cluster keeps its {member}, got {:?}",
                deleted.cluster()[member]
            );
        }

        // THE NAME IS STILL TAKEN, and the deletion is running: a delete sent again
        // — a MUTATION, which never waits out what the clock owes — is answered with
        // that deletion (the same cluster, the same ARN, the status the deletion put
        // it in) and a create under that name is the conflict a taken name earns.
        // Neither is an absent cluster, which is what makes the window non-zero.
        let again = delete_cluster(&router, region, name).await;
        assert_eq!(
            again.status, 200,
            "case {case:?}: a delete sent again inside the window is answered with the running \
             deletion, got {again:?}"
        );
        assert_eq!(
            (&again.cluster()["status"], &again.cluster()["arn"]),
            (&deleted.cluster()["status"], &deleted.cluster()["arn"]),
            "case {case:?}: the delete sent again answers what the accepted one did, got \
             {again:?}"
        );
        let retaken = create_cluster(&router, region, &body).await;
        assert_eq!(
            (retaken.status, error_code(&retaken).as_str()),
            (409, "ResourceInUseException"),
            "case {case:?}: the name is taken while the deletion runs, got {retaken:?}"
        );

        // ONCE THE CLOCK HAS FINISHED THE DELETION the read is the 404 this API states
        // for a cluster it does not hold, the listing has dropped it, a delete is a
        // not-found and the name is free again. The finish is looked for rather than
        // waited out ([`crate::wire::read_until`]).
        let gone = read_until(
            case,
            "the accepted deletion to finish",
            || describe_cluster(&router, region, name),
            |read| read.status == 404,
        )
        .await;
        assert_eq!(
            gone.status, 404,
            "case {case:?}: the accepted deletion must finish, got {gone:?}"
        );
        assert_eq!(
            error_code(&gone),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException once the deletion finished, \
             got {gone:?}"
        );
        assert_eq!(
            gone.message(),
            cluster_not_found_message(name),
            "case {case:?}: expected the missing-cluster sentence, got {:?}",
            gone.message()
        );
        assert!(
            listed_names(&list_clusters(&router, region).await).is_empty(),
            "case {case:?}: a cluster whose deletion finished is no longer listed"
        );
        let after = delete_cluster(&router, region, name).await;
        assert_eq!(
            (after.status, error_code(&after).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a delete once the deletion finished is a not-found, got {after:?}"
        );
        let recreated = create_cluster(&router, region, &body).await;
        assert_eq!(
            recreated.status, 200,
            "case {case:?}: the name is free once the deletion finished, got {recreated:?}"
        );
        assert_eq!(
            recreated.cluster()["status"],
            serde_json::json!("CREATING"),
            "case {case:?}: the name created again is a new cluster, got {recreated:?}"
        );
    }
}

/// The LISTING follows the deletion on its own: a client that only ever lists stops
/// seeing the cluster once the deletion the delete accepted has finished, with no
/// read of that cluster having been made in between.
///
/// Worth its own row because the removal is a move the CLOCK owes: an operation that
/// reports the store materialises what is already due before it answers, or a listing
/// names a cluster a read of the same name answers 404 for.
#[tokio::test]
async fn the_listing_follows_the_deletion_with_no_read_in_between() {
    let router = emulator();
    let name = "window-listed";
    let created = create_cluster(&router, REGION, &minimal_request(name)).await;
    assert_eq!(created.status, 200, "setup: {created:?}");

    let deleted = delete_cluster(&router, REGION, name).await;
    assert_eq!(
        deleted.status, 200,
        "the delete must be accepted, got {deleted:?}"
    );

    // The LISTING is the only call made: it is looked at again until it has dropped
    // the cluster ([`crate::wire::read_until`]), never waited out.
    read_until(
        "the listing follows the deletion",
        "the listing dropped the deleted cluster",
        || list_clusters(&router, REGION),
        |read| listed_names(read).is_empty(),
    )
    .await;

    // And the name answers the not-found a client's waiter is looking for.
    let gone = describe_cluster(&router, REGION, name).await;
    assert_eq!(
        (gone.status, error_code(&gone).as_str()),
        (404, "ResourceNotFoundException"),
        "once the listing has dropped it the name holds nothing, got {gone:?}"
    );
}

/// The window is never ZERO: a caller ACTING straight after the accepted delete
/// still finds the deletion running, for a cluster whose own creation window has not
/// even closed yet.
///
/// The two windows are independent, which is what the second half reads: the cluster
/// the clock still owed `ACTIVE` is never handed back to that status by the deletion
/// it is in, and once the deletion has finished the name holds nothing — never the
/// `ACTIVE` cluster the create was owed.
#[tokio::test]
async fn a_caller_acting_straight_after_the_delete_still_finds_the_deletion_running() {
    let router = emulator();
    let name = "window-immediate";
    let created = create_cluster(&router, REGION, &minimal_request(name)).await;
    assert_eq!(created.status, 200, "setup: {created:?}");
    assert_eq!(
        created.cluster()["status"],
        serde_json::json!("CREATING"),
        "setup: the clock still owes the new cluster ACTIVE, got {created:?}"
    );

    let deleted = delete_cluster(&router, REGION, name).await;
    assert_eq!(
        deleted.status, 200,
        "the delete must be accepted, got {deleted:?}"
    );
    assert_eq!(
        deleted.cluster()["status"],
        serde_json::json!(STATUS_DELETING),
        "the accepted delete reports {STATUS_DELETING}, got {deleted:?}"
    );

    // Every mutation sent straight after it is answered against the deletion that is
    // running, never against an absent cluster and never against the `ACTIVE`
    // cluster the create was owed.
    for attempt in 1..=3 {
        let again = delete_cluster(&router, REGION, name).await;
        assert_eq!(
            (again.status, &again.cluster()["status"]),
            (200, &serde_json::json!(STATUS_DELETING)),
            "attempt {attempt}: a delete inside the window is answered with the running \
             deletion, got {again:?}"
        );
        let retaken = create_cluster(&router, REGION, &minimal_request(name)).await;
        assert_eq!(
            (retaken.status, error_code(&retaken).as_str()),
            (409, "ResourceInUseException"),
            "attempt {attempt}: the name is taken while the deletion runs, got {retaken:?}"
        );
    }

    // And once the deletion has finished the name holds nothing: looked at again
    // rather than waited for ([`crate::wire::read_until`]).
    let gone = read_until(
        "the deletion finishes",
        "the deleted cluster became absent",
        || describe_cluster(&router, REGION, name),
        |read| read.status == 404,
    )
    .await;
    assert_eq!(
        error_code(&gone),
        "ResourceNotFoundException",
        "a cluster whose deletion finished is not found, got {gone:?}"
    );
}

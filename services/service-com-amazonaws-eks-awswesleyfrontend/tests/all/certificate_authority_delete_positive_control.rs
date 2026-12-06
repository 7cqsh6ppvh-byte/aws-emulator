// SPDX-License-Identifier: CC0-1.0

//! The POSITIVE CONTROL of the certificate-authority lifecycle: the successor a caller
//! appends is deleted, and every step of that deletion is observable through the calls a
//! client polls it with.
//!
//! The RULE under test: **the certificate authority that SIGNS for a cluster cannot be
//! deleted — `DeleteCertificateAuthority` refuses it `ResourceInUseException` and the CA
//! stays in the cluster's trust bundle, still signing — while a SUCCESSOR, which starts
//! `NOT_USED`, can: the deletion is accepted with an `Update` the caller polls, that
//! update reaches the terminal status `Successful`, the id then leaves
//! `ListCertificateAuthorities`, and `DescribeCertificateAuthority` on it answers 404
//! `ResourceNotFoundException`. Both halves hold on the same cluster, one after the
//! other, so a client that is refused on the signer can still complete the lifecycle on
//! the successor.**
//!
//! It is the contrasting half of the refusal `pod_identity_and_rotation_refusals.rs` and
//! `certificate_authority_rotation.rs` pin: a refusal on the active CA proves nothing on
//! its own without the successful delete beside it. The steps are walked in the order a
//! client walks them, each polled transition reached by LOOKING AGAIN until it holds —
//! nothing here waits a span out or measures elapsed time.
//!
//! The rows differ along what the rule generalises over: whether the appended successor
//! carries an idempotency token, and whether the DELETE does.
//!
//! The wire harness is this test target's one copy in `tests/all/wire.rs`; the cluster,
//! certificate-authority, listing and deletion helpers are the ones the suites beside
//! this file own, so no suite grows a second client.

use crate::certificate_authority::{
    append_authority, describe_authority, describe_update, is_uuid, str_member, REGION,
};
use crate::certificate_authority_deletion::delete_authority;
use crate::certificate_authority_listing::{active_cluster, listed_ids, list_authorities, signer_id};
use crate::wire::{emulator, error_code, read_until};

/// The sentence `DeleteCertificateAuthority` refuses the cluster's signer with, which is
/// entirely fixed text: the request named the cluster and the certificate authority in
/// its own two labels, so the refusal carries neither.
const IN_USE_MESSAGE: &str =
    "Cannot delete the active certificate authority. Activate a different CA first.";

/// One row: the cluster it runs on, and the tokens the two mutating calls carry.
struct Row {
    case: &'static str,
    cluster: &'static str,
    /// The `clientRequestToken` of the append, and `None` for a call that carries none.
    append_token: Option<&'static str>,
    /// The `clientRequestToken` of the delete.
    delete_token: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "neither call carries a token",
        cluster: "ca-control-plain",
        append_token: None,
        delete_token: None,
    },
    Row {
        case: "both calls carry an idempotency token",
        cluster: "ca-control-tokens",
        append_token: Some("tok-append-control"),
        delete_token: Some("tok-delete-control"),
    },
];

#[tokio::test]
async fn the_signer_is_undeletable_while_an_appended_successor_is_deleted_to_completion() {
    let router = emulator();

    for row in ROWS {
        let (case, cluster) = (row.case, row.cluster);
        active_cluster(&router, case, cluster).await;

        // The cluster's one certificate authority is the one Amazon EKS provisioned with
        // it, and it SIGNS.
        let signer = signer_id(&router, case, cluster).await;
        let listed = list_authorities(&router, cluster, "").await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: ListCertificateAuthorities expected 200, got {listed:?}"
        );
        assert_eq!(
            listed_ids(&listed),
            vec![signer.clone()],
            "case {case:?}: a new cluster holds the one CA Amazon EKS provisioned, got \
             {listed:?}"
        );
        let signing = listed.body["certificateAuthorities"][0]["signingStatus"].clone();
        assert_eq!(
            signing,
            serde_json::json!("IN_USE"),
            "case {case:?}: that CA is the cluster's signer, got {listed:?}"
        );

        // HALF ONE: the signer cannot be deleted, and nothing about it changes.
        let refused = delete_authority(&router, REGION, cluster, &signer, None).await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (409, "ResourceInUseException"),
            "case {case:?}: the signer cannot be deleted, got {refused:?}"
        );
        assert_eq!(
            refused.body["message"].as_str(),
            Some(IN_USE_MESSAGE),
            "case {case:?}: expected the sentence the refusal carries, got {refused:?}"
        );
        let after_refusal = list_authorities(&router, cluster, "").await;
        assert_eq!(
            listed_ids(&after_refusal),
            vec![signer.clone()],
            "case {case:?}: a refused delete leaves the CA listed, got {after_refusal:?}"
        );
        assert_eq!(
            after_refusal.body["certificateAuthorities"][0]["signingStatus"],
            serde_json::json!("IN_USE"),
            "case {case:?}: and leaves it signing, got {after_refusal:?}"
        );

        // HALF TWO: the successor the caller appends starts NOT_USED, and the update that
        // appended it settles.
        let appended = append_authority(&router, REGION, cluster, row.append_token).await;
        assert_eq!(
            appended.status, 200,
            "case {case:?}: CreateCertificateAuthority expected 200, got {appended:?}"
        );
        let successor = str_member(
            case,
            "certificateAuthority.id",
            &appended.body["certificateAuthority"]["id"],
        );
        assert_eq!(
            appended.body["certificateAuthority"]["signingStatus"],
            serde_json::json!("NOT_USED"),
            "case {case:?}: an appended successor does not begin signing, got {appended:?}"
        );
        let append_update = str_member(case, "update.id", &appended.body["update"]["id"]);
        assert!(
            is_uuid(&append_update),
            "case {case:?}: the update carries a UUID id, got {append_update:?}"
        );
        assert_eq!(
            (
                appended.body["update"]["type"].clone(),
                appended.body["update"]["status"].clone(),
            ),
            (
                serde_json::json!("CertificateAuthorityUpdate"),
                serde_json::json!("InProgress"),
            ),
            "case {case:?}: the append is asynchronous, got {appended:?}"
        );
        let settled = read_until(
            case,
            "the append's update to reach a terminal status",
            || describe_update(&router, REGION, cluster, &append_update),
            |answer| answer.body["update"]["status"] == serde_json::json!("Successful"),
        )
        .await;
        assert_eq!(
            settled.body["update"]["status"],
            serde_json::json!("Successful"),
            "case {case:?}: the append's update settles Successful, got {settled:?}"
        );

        // And the successor is DELETED to completion: the delete's own update settles,
        // the id leaves the listing, and a read of it answers the not-found class.
        let deleted = delete_authority(&router, REGION, cluster, &successor, row.delete_token).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: the NOT_USED successor takes the delete, got {deleted:?}"
        );
        let delete_update = str_member(case, "update.id", &deleted.body["update"]["id"]);
        assert_ne!(
            delete_update, append_update,
            "case {case:?}: the delete starts an update of its own, got {deleted:?}"
        );
        let completed = read_until(
            case,
            "the delete's update to reach a terminal status",
            || describe_update(&router, REGION, cluster, &delete_update),
            |answer| answer.body["update"]["status"] == serde_json::json!("Successful"),
        )
        .await;
        assert_eq!(
            completed.body["update"]["status"],
            serde_json::json!("Successful"),
            "case {case:?}: the delete's update settles Successful, got {completed:?}"
        );
        let unlisted = read_until(
            case,
            "the deleted certificate authority to leave the listing",
            || list_authorities(&router, cluster, ""),
            |answer| !listed_ids(answer).contains(&successor),
        )
        .await;
        assert_eq!(
            listed_ids(&unlisted),
            vec![signer.clone()],
            "case {case:?}: the cluster is left with its signer alone, got {unlisted:?}"
        );
        let gone = describe_authority(&router, REGION, cluster, &successor).await;
        assert_eq!(
            (gone.status, error_code(&gone).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a read of the deleted CA answers the not-found class, got {gone:?}"
        );
        // The signer is untouched by all of it: it still signs, and a read of it still
        // answers.
        let signer_after = describe_authority(&router, REGION, cluster, &signer).await;
        assert_eq!(
            (
                signer_after.status,
                signer_after.body["certificateAuthority"]["signingStatus"].clone(),
            ),
            (200, serde_json::json!("IN_USE")),
            "case {case:?}: the signer is untouched throughout, got {signer_after:?}"
        );
    }
}

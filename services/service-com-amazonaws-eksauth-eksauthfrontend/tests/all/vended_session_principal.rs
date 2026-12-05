// SPDX-License-Identifier: CC0-1.0

//! WHICH PRINCIPAL the session a pod identity exchange vends was minted from, as the token
//! service's registry records it — the one fact every service that resolves that credential
//! judges it by.
//!
//! RULE: the mint records the id the account's IAM holds the association's role under
//! (`Role$RoleId`, "the stable and unique string identifying the role"), and a credential's
//! principal is withdrawn only when the account's record of that id has changed — no role at
//! the ARN any more, or one under another id. A session whose mint read no id, because the
//! account's IAM holds no record of the role the exchange vended a session of, names no
//! principal of the account that could be taken away, so it keeps resolving until it expires.
//!
//! The rows span what the recorded id is read from: a role IAM holds, a role IAM holds under a
//! path (IAM addresses a role by its name, so the path is no part of the principal), a role IAM
//! holds no record of, one of those under a path, and one of another partition. Beside the
//! table, the boundaries: the role a session WAS minted from being deleted, and created again
//! under the same name, both withdraw that session, while a role appearing at the ARN of a
//! session that recorded no id withdraws nothing.
//!
//! The question is asked through the tree's one answer to it
//! (`sts_store::credential_principal_is_withdrawn`), which is what KMS, Secrets Manager and
//! Amazon S3 each call before they read any policy — so what this suite pins is what those
//! services answer. The end-to-end reading of the same rule over a signed request lives in
//! `core/router/tests/all/pod_identity_credential_speaks_for_its_role.rs`.

use service_com_amazonaws_eksauth_eksauthfrontend::state::{
    service_state, ServiceAccountTokenRequest, DEFAULT_REGION,
};
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;

use crate::assume_role_for_pod_identity::Harness;
use crate::assumed_role_user_id::{harness_with_iam, iam_call, xml_text};

/// The cluster these rows run in — its own, so the shared harness's seeded clusters are left
/// exactly as they were.
const CLUSTER: &str = "vended-session-principal-cluster";

/// The Kubernetes namespace every row's service account lives in.
const NAMESPACE: &str = "default";

/// A trust policy naming the pod identity service principal, which is what AWS documents a
/// role EKS Pod Identity vends sessions of as trusting.
const PODS_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"pods.eks.amazonaws.com"},"Action":["sts:AssumeRole","sts:TagSession"]}]}"#;

/// One association an exchange is driven through.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    service_account: &'static str,
    /// The partition the role's ARN names.
    partition: &'static str,
    /// The path the role sits under, `""` for a role at the root of the account.
    path: &'static str,
    role_name: &'static str,
    /// Whether the account's IAM is given a record of the role before the exchange.
    held_by_iam: bool,
}

impl Row {
    /// The ARN the association names the role by.
    fn role_arn(&self) -> String {
        format!(
            "arn:{}:iam::{}:role/{}{}",
            self.partition,
            engine::emulator_account_id(),
            self.path,
            self.role_name
        )
    }

    /// The pod this row's token is projected into.
    fn pod(&self) -> String {
        format!("{}-pod", self.service_account)
    }
}

/// The rows span every source the recorded principal can come from.
const ROWS: &[Row] = &[
    Row {
        case: "a role the account's IAM holds",
        service_account: "principal-held-sa",
        partition: "aws",
        path: "",
        role_name: "principal-held-role",
        held_by_iam: true,
    },
    Row {
        case: "a role the account's IAM holds under a path",
        service_account: "principal-held-path-sa",
        partition: "aws",
        path: "team/",
        role_name: "principal-held-path-role",
        held_by_iam: true,
    },
    Row {
        case: "a role the account's IAM holds no record of",
        service_account: "principal-unheld-sa",
        partition: "aws",
        path: "",
        role_name: "principal-unheld-role",
        held_by_iam: false,
    },
    Row {
        case: "a role under a path the account's IAM holds no record of",
        service_account: "principal-unheld-path-sa",
        partition: "aws",
        path: "team/",
        role_name: "principal-unheld-path-role",
        held_by_iam: false,
    },
    Row {
        case: "a role of another partition",
        service_account: "principal-gov-sa",
        partition: "aws-us-gov",
        path: "",
        role_name: "principal-gov-role",
        held_by_iam: false,
    },
];

/// Create `name` under `path` through IAM's own `CreateRole`, and answer the role id IAM minted
/// for it.
async fn create_role(harness: &Harness, path: &str, name: &str) -> String {
    let with_path = format!("/{path}");
    let mut parameters = vec![
        ("RoleName", name),
        ("AssumeRolePolicyDocument", PODS_TRUST_POLICY),
    ];
    if !path.is_empty() {
        parameters.push(("Path", with_path.as_str()));
    }
    let body = iam_call(harness, "CreateRole", &parameters).await;
    xml_text(&body, "RoleId")
        .unwrap_or_else(|| panic!("setup: CreateRole {name:?} reports a role id, got {body}"))
}

/// Take `name` out of the account through IAM's own `DeleteRole`.
async fn delete_role(harness: &Harness, name: &str) {
    iam_call(harness, "DeleteRole", &[("RoleName", name)]).await;
}

/// Register [`CLUSTER`] and every row's association through the state seam, as the EKS control
/// plane would: an association names a role and nothing else, whether or not IAM holds it.
fn given_the_cluster(harness: &Harness) {
    let state = service_state(&*harness.engine).expect("the in-memory engine carries this state");
    let mut guard = state.lock();
    guard
        .register_cluster(CLUSTER, DEFAULT_REGION)
        .expect("the cluster name is one EKS accepts");
    for row in ROWS {
        guard
            .associate_pod_identity(CLUSTER, NAMESPACE, row.service_account, &row.role_arn())
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the association is registrable, got {refusal:?}",
                    row.case
                )
            });
    }
}

/// Exchange a token [`CLUSTER`] issues for `row`'s pod, and answer the access key id of the
/// credential it vended.
async fn exchanged(harness: &Harness, row: &Row) -> String {
    let token = harness.token_request(
        CLUSTER,
        ServiceAccountTokenRequest::for_pod(NAMESPACE, row.service_account, &row.pod()),
    );
    let (status, body) = harness.assume(CLUSTER, &token).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the exchange to be served, got {status} {body}",
        row.case
    );
    body["credentials"]["accessKeyId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: a served exchange carries an access key id, got {body}",
                row.case
            )
        })
        .to_string()
}

/// What the token service's registry records the session under `access_key_id` as minted from:
/// the role's ARN and the id the mint read for it.
fn minted_from(harness: &Harness, access_key_id: &str) -> Option<(String, Option<String>)> {
    let sessions =
        sts_store::service_state(&*harness.engine).expect("the engine carries the session registry");
    let guard = sessions.lock();
    sts_store::session_minted_from_role(&guard, access_key_id)
}

/// Whether the credential `access_key_id` presents resolves to no principal at all — the tree's
/// one answer, which every service that resolves a credential asks before it reads any policy.
fn principal_is_withdrawn(harness: &Harness, access_key_id: &str) -> bool {
    sts_store::credential_principal_is_withdrawn(&*harness.engine, access_key_id)
}

/// THE RULE: the session a vend recorded names the association's role, and carries the id the
/// account's IAM holds that role under — nothing for a role it holds no record of — and every
/// credential vended resolves to a principal rather than to nobody.
#[tokio::test]
async fn a_vended_session_records_the_role_id_the_account_holds() {
    let harness = harness_with_iam();
    let mut held_ids = Vec::new();
    for row in ROWS {
        if row.held_by_iam {
            held_ids.push(Some(create_role(&harness, row.path, row.role_name).await));
        } else {
            held_ids.push(None);
        }
    }
    given_the_cluster(&harness);

    for (row, expected_id) in ROWS.iter().zip(&held_ids) {
        let access_key_id = exchanged(&harness, row).await;
        let recorded = minted_from(&harness, &access_key_id);
        assert_eq!(
            recorded,
            Some((row.role_arn(), expected_id.clone())),
            "case {:?}: expected the session to name the association's role and the id IAM \
             holds it under, got {recorded:?}",
            row.case
        );
        let withdrawn = principal_is_withdrawn(&harness, &access_key_id);
        assert!(
            !withdrawn,
            "case {:?}: the credential the exchange vended must resolve to a principal, got \
             withdrawn={withdrawn}",
            row.case
        );
    }
}

/// THE BOUNDARY the recorded id is carried for: deleting the role a session was minted from
/// withdraws it, and creating a role again under the same name — a new id behind the same ARN —
/// leaves it withdrawn, while a session minted from that role AFTER the recreation resolves.
#[tokio::test]
async fn deleting_or_replacing_the_recorded_role_withdraws_the_session() {
    let harness = harness_with_iam();
    for row in ROWS.iter().filter(|row| row.held_by_iam) {
        let first_id = create_role(&harness, row.path, row.role_name).await;
        given_the_cluster(&harness);
        let access_key_id = exchanged(&harness, row).await;
        assert!(
            !principal_is_withdrawn(&harness, &access_key_id),
            "case {:?}: the credential must resolve while the account holds the role",
            row.case
        );

        delete_role(&harness, row.role_name).await;
        assert!(
            principal_is_withdrawn(&harness, &access_key_id),
            "case {:?}: deleting the role the session was minted from must withdraw it",
            row.case
        );

        let second_id = create_role(&harness, row.path, row.role_name).await;
        assert_ne!(
            second_id, first_id,
            "case {:?}: a role created again under the same name carries a new id, got \
             {second_id:?}",
            row.case
        );
        assert!(
            principal_is_withdrawn(&harness, &access_key_id),
            "case {:?}: another principal behind the same ARN must not revive the session",
            row.case
        );

        let fresh = exchanged(&harness, row).await;
        assert!(
            !principal_is_withdrawn(&harness, &fresh),
            "case {:?}: a session minted from the role the account holds now must resolve",
            row.case
        );
        // Leave the account as the next row finds it: this row's role is held again.
        delete_role(&harness, row.role_name).await;
    }
}

/// THE OTHER SIDE of the rule: a session whose mint read no id records no principal of the
/// account, so a role appearing at that ARN afterwards is not evidence that the pod's principal
/// changed and the credential keeps resolving.
#[tokio::test]
async fn a_role_appearing_later_does_not_withdraw_a_session_that_recorded_no_id() {
    let harness = harness_with_iam();
    given_the_cluster(&harness);
    for row in ROWS
        .iter()
        .filter(|row| !row.held_by_iam && row.partition == "aws")
    {
        let access_key_id = exchanged(&harness, row).await;
        let recorded = minted_from(&harness, &access_key_id);
        assert_eq!(
            recorded,
            Some((row.role_arn(), None)),
            "case {:?}: a role IAM holds no record of leaves the session with no recorded id, \
             got {recorded:?}",
            row.case
        );
        assert!(
            !principal_is_withdrawn(&harness, &access_key_id),
            "case {:?}: the credential must resolve before any role is created",
            row.case
        );

        create_role(&harness, row.path, row.role_name).await;
        assert!(
            !principal_is_withdrawn(&harness, &access_key_id),
            "case {:?}: a role created at that ARN afterwards replaces no recorded principal",
            row.case
        );
    }
}

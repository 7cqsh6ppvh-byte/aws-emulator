// SPDX-License-Identifier: CC0-1.0

//! THE PERMANENT HALF of what an exchange reports: `assumedRoleUser` is "an object with the
//! permanent IAM role identity and the temporary session name"
//! (`AssumeRoleForPodIdentityResponse$assumedRoleUser`), and its `arn` is "the ARN of the
//! IAM role that the temporary credentials authenticate to" (`AssumedRoleUser$arn`).
//!
//! So that member carries the IAM role ARN of the role the vended session SPEAKS FOR — the
//! role at the end of the chain, spelled exactly as the record naming it spells it — and
//! never the `sts` assumed-role identity of the session, which is not the ARN of an IAM role
//! at all and carries the per-call session name. The temporary half of the pair is
//! `assumeRoleId`, and the rows below read both from one answer: the id names the same role
//! (its first half is that role's own id) and the session (its second half), while the ARN
//! names only the role.
//!
//! The rows span what the rule generalises over: where the role's ARN comes from (a role
//! IAM holds a record of, and one it holds none of), the FORM of that ARN (a role at the
//! root of the account, a role under a path, a role of another partition) and which role is
//! at the end of the chain (the association's own, and the target role an association that
//! chains into one hands the pod).

use service_com_amazonaws_eksauth_eksauthfrontend::state::{
    service_state, ProgrammedAssociation, ServiceAccountTokenRequest, DEFAULT_REGION,
};

use crate::assume_role_for_pod_identity::Harness;
use crate::assumed_role_user_id::{create_role, harness_with_iam, open_trust_policy, role_arn};

/// The cluster these rows run in — its own, so the shared harness's seeded clusters are
/// left exactly as they were.
const CLUSTER: &str = "permanent-role-identity-cluster";

/// The Kubernetes namespace every row's service account lives in.
const NAMESPACE: &str = "default";

/// The role the chaining row's association binds: the role the chain assumes FROM, which
/// the pod is never handed and so never sees reported.
const CHAIN_SOURCE_ROLE: &str = "permanent-chain-source-role";

/// The role that chain ends at — the one the credentials really authenticate to.
const CHAIN_TARGET_ROLE: &str = "permanent-chain-target-role";

/// One row: the association the control plane published, and the permanent role identity
/// the answer must report for the session it vends.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    service_account: &'static str,
    /// The `roleArn` of the association, as the control plane published it.
    association_role_arn: String,
    /// The `targetRoleArn` of the association, where it chains into one.
    target_role_arn: Option<String>,
    /// What `assumedRoleUser.arn` must be: the ARN of the role at the end of the chain.
    expected_arn: String,
    /// The id IAM minted for that role, where IAM holds a record of it — the first half of
    /// `assumeRoleId`, which is how a row proves the ARN and the id name the SAME role.
    expected_role_id: Option<String>,
}

/// The pod every row's token is projected into.
fn pod_name(service_account: &str) -> String {
    format!("{service_account}-pod")
}

/// Program `associations` onto [`CLUSTER`], registering it, and insist every one was
/// recorded.
fn program(harness: &Harness, associations: &[ProgrammedAssociation]) {
    let state = service_state(&*harness.engine).expect("the in-memory engine carries this state");
    let count = state
        .lock()
        .program_pod_identity_associations(CLUSTER, DEFAULT_REGION, associations);
    assert_eq!(
        count,
        associations.len(),
        "setup: every association must be programmed, got {count}"
    );
}

/// One association as the EKS control plane published it.
fn published(index: usize, row: &Row) -> ProgrammedAssociation {
    let account = engine::emulator_account_id();
    let association_id = format!("a-permanent{index:04}");
    ProgrammedAssociation {
        association_arn: format!(
            "arn:aws:eks:{DEFAULT_REGION}:{account}:podidentityassociation/{CLUSTER}\
             /{association_id}"
        ),
        association_id,
        namespace: NAMESPACE.to_string(),
        service_account: row.service_account.to_string(),
        role_arn: row.association_role_arn.clone(),
        policy: None,
        target_role_arn: row.target_role_arn.clone(),
        external_id: None,
        disable_session_tags: None,
        workload_identity_provider_arn: None,
    }
}

/// THE RULE: `assumedRoleUser.arn` is the ARN of the permanent IAM role the vended
/// credentials authenticate to — the role at the end of the chain, as the record naming it
/// spells it — and the session's own identity is reported only as the temporary half,
/// `assumeRoleId`.
#[tokio::test]
async fn the_reported_role_identity_is_the_permanent_iam_role_arn() {
    let harness = harness_with_iam();
    let account = engine::emulator_account_id();
    let root = format!("arn:aws:iam::{account}:root");

    // The role a chain assumes FROM has to exist before a trust policy may name it, and
    // the role it ends AT admits exactly that role.
    let _chain_source_id =
        create_role(&harness, CHAIN_SOURCE_ROLE, &open_trust_policy(&root)).await;
    let chain_target_id = create_role(
        &harness,
        CHAIN_TARGET_ROLE,
        &open_trust_policy(&role_arn(CHAIN_SOURCE_ROLE)),
    )
    .await;
    // A role IAM holds a record of, bound directly: the id of the role the answer names is
    // IAM's own then, and the ARN reported is still the role's, not the session's.
    let held_role_id = create_role(
        &harness,
        "permanent-held-role",
        &open_trust_policy(&root),
    )
    .await;

    let rows = vec![
        Row {
            case: "a role at the root of the account, IAM holds no record of",
            service_account: "permanent-root-sa",
            association_role_arn: format!("arn:aws:iam::{account}:role/permanent-root-role"),
            target_role_arn: None,
            expected_arn: format!("arn:aws:iam::{account}:role/permanent-root-role"),
            expected_role_id: None,
        },
        Row {
            case: "a role under a path: the path is part of the role's ARN",
            service_account: "permanent-path-sa",
            association_role_arn: format!(
                "arn:aws:iam::{account}:role/team/platform/permanent-path-role"
            ),
            target_role_arn: None,
            expected_arn: format!(
                "arn:aws:iam::{account}:role/team/platform/permanent-path-role"
            ),
            expected_role_id: None,
        },
        Row {
            case: "a role of another partition",
            service_account: "permanent-gov-sa",
            association_role_arn: format!("arn:aws-us-gov:iam::{account}:role/permanent-gov-role"),
            target_role_arn: None,
            expected_arn: format!("arn:aws-us-gov:iam::{account}:role/permanent-gov-role"),
            expected_role_id: None,
        },
        Row {
            case: "a role IAM holds a record of",
            service_account: "permanent-held-sa",
            association_role_arn: role_arn("permanent-held-role"),
            target_role_arn: None,
            expected_arn: role_arn("permanent-held-role"),
            expected_role_id: Some(held_role_id),
        },
        Row {
            case: "an association that chains into a target role: the END of the chain",
            service_account: "permanent-chain-sa",
            association_role_arn: role_arn(CHAIN_SOURCE_ROLE),
            target_role_arn: Some(role_arn(CHAIN_TARGET_ROLE)),
            expected_arn: role_arn(CHAIN_TARGET_ROLE),
            expected_role_id: Some(chain_target_id),
        },
    ];

    let associations: Vec<ProgrammedAssociation> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| published(index, row))
        .collect();
    program(&harness, &associations);

    for row in &rows {
        let token = harness.token_request(
            CLUSTER,
            ServiceAccountTokenRequest::for_pod(
                NAMESPACE,
                row.service_account,
                &pod_name(row.service_account),
            ),
        );
        let (status, body) = harness.assume(CLUSTER, &token).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the exchange to be served, got {status} {body}",
            row.case
        );

        let reported = body["assumedRoleUser"]["arn"].as_str().unwrap_or_default();
        assert_eq!(
            reported, row.expected_arn,
            "case {:?}: expected the permanent IAM role ARN {:?}, got {reported:?}",
            row.case, row.expected_arn
        );

        // The temporary half, and the two things it is made of: the role's own id and the
        // session name.
        let assume_role_id = body["assumedRoleUser"]["assumeRoleId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (role_id, session_name) = assume_role_id.split_once(':').unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a role id, a colon and the session name, got \
                 {assume_role_id:?}",
                row.case
            )
        });
        if let Some(expected_role_id) = &row.expected_role_id {
            assert_eq!(
                role_id, expected_role_id,
                "case {:?}: the id must name the same role the ARN does, got {role_id:?}",
                row.case
            );
        }

        // What the reported ARN is NOT: the `sts` assumed-role identity of this session,
        // which names no IAM role and carries the per-call session name.
        assert!(
            !reported.contains(":assumed-role/") && !reported.contains(session_name),
            "case {:?}: the role identity must carry no session, got {reported:?}",
            row.case
        );
        assert!(
            reported.contains(":iam::") && reported.contains(":role/"),
            "case {:?}: expected an IAM role ARN, got {reported:?}",
            row.case
        );

        // An association that chains hands the pod the END of the chain, so the role it
        // assumes FROM is not what the answer reports.
        if row.target_role_arn.is_some() {
            assert_ne!(
                reported, row.association_role_arn,
                "case {:?}: a chain must not report the role it assumes from",
                row.case
            );
        }
    }
}

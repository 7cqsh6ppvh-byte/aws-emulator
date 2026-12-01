// SPDX-License-Identifier: CC0-1.0

//! The AWS Deadline Cloud grants AWS publishes in its own managed-policy namespace,
//! driven over the awsQuery wire.
//!
//! RULE under test: an `arn:aws:iam::aws:policy/...` ARN names a policy because AWS
//! PUBLISHES that policy, not because this account created one — so every grant AWS
//! publishes resolves for every operation that takes a `PolicyArn`: it attaches to an
//! identity of the account, the attachment reads back under the ARN it was made with, and
//! a read of the policy reports the identity AWS publishes it under. An ARN in that
//! namespace whose friendly name AWS publishes NOTHING at still names no policy, so the
//! namespace is resolved against what AWS publishes rather than admitted wholesale.
//!
//! SOURCE of the rows: the Deadline Cloud entries of
//! `state::AWS_MANAGED_POLICIES` — the fleet-worker grant, the worker-host grant and the
//! four user-access grants — whose paths and friendly names come from the AWS Managed
//! Policy Reference. The rows differ along what the rule generalises over: WHICH grant of
//! the family is named (all six, so no one of them is privileged), and the two directions
//! the resolution can go (a name AWS publishes against a name it does not).
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the
//! HTTP behaviour a client on the socket sees.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"deadline.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The friendly-name prefix AWS publishes the Deadline Cloud family under.
const FAMILY_PREFIX: &str = "AWSDeadlineCloud-";

/// The entries of the catalog whose friendly name AWS publishes under
/// [`FAMILY_PREFIX`], in catalog order.
fn family() -> Vec<&'static state::AwsManagedPolicy> {
    state::AWS_MANAGED_POLICIES
        .iter()
        .filter(|entry| entry.policy_name.starts_with(FAMILY_PREFIX))
        .collect()
}

/// Create `role` with a trust policy, answering nothing: the role exists, so every
/// refusal below is about the policy and never about the identity.
async fn create_role(router: &MultiServiceRouter, role: &str) {
    let (status, body) = call(
        router,
        "CreateRole",
        &[
            ("RoleName", role),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture CreateRole must succeed, got {status}: {body}"
    );
}

/// The policy ARNs `ListAttachedRolePolicies` reports for `role`.
async fn attached_role_policies(router: &MultiServiceRouter, role: &str) -> Vec<String> {
    let (status, body) = call(router, "ListAttachedRolePolicies", &[("RoleName", role)]).await;
    assert_eq!(
        status, 200,
        "ListAttachedRolePolicies must answer 200, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// RULE: every grant of the family AWS publishes resolves — the attach is served, the
/// attachment reads back under the ARN it was made with, and `GetPolicy` reports the path,
/// the friendly name, the published default version and that the policy is attachable.
#[tokio::test]
async fn every_published_deadline_cloud_grant_attaches_and_reads_back() {
    let rows = family();
    assert_eq!(
        rows.len(),
        6,
        "the catalog must carry the six grants AWS publishes for this service, got {:?}",
        rows.iter()
            .map(|entry| entry.policy_name)
            .collect::<Vec<&str>>()
    );

    let router = router();
    let role = "DeadlineFleetRole";
    create_role(&router, role).await;

    let mut expected: Vec<String> = Vec::new();
    for entry in &rows {
        let arn = entry.arn();
        let case = entry.policy_name;

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role), ("PolicyArn", &arn)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: AWS publishes this policy, so the attach must be served, got \
             {status}: {body}"
        );

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", &arn)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a published policy must be readable, got {status}: {body}"
        );
        for (member, want) in [
            ("Arn", arn.clone()),
            ("PolicyName", entry.policy_name.to_string()),
            ("Path", entry.path.to_string()),
            ("PolicyId", entry.policy_id.to_string()),
            ("DefaultVersionId", entry.default_version_id.to_string()),
            ("IsAttachable", entry.is_attachable.to_string()),
        ] {
            assert_eq!(
                element(&body, member),
                want,
                "case {case:?}: expected {member} {want:?}, got {:?}",
                element(&body, member)
            );
        }

        expected.push(arn);
        let mut attached = attached_role_policies(&router, role).await;
        attached.sort();
        let mut want = expected.clone();
        want.sort();
        assert_eq!(
            attached, want,
            "case {case:?}: the role must carry every ARN attached so far, once each"
        );
    }
}

/// RULE (the other direction): the namespace is resolved against what AWS PUBLISHES, so a
/// name under the family's own prefix that AWS publishes no policy at names nothing — the
/// attach is the missing entity and the role is left as it was.
#[tokio::test]
async fn a_deadline_cloud_name_aws_publishes_nothing_at_is_still_absent() {
    let router = router();
    let role = "DeadlineAbsentRole";
    create_role(&router, role).await;

    // Each is a value `policyNameType` admits (1..128 characters of `^[\w+=,.@-]+$`,
    // `smithy_query(query="shape", shape="policyNameType")`) under the family's prefix, so
    // what the refusal is about is the absence of the policy and not the form of the member.
    let absent = [
        format!("{FAMILY_PREFIX}UserAccessStorageProfiles"),
        format!("{FAMILY_PREFIX}FleetWorker2"),
        format!("{FAMILY_PREFIX}worker-host"),
    ];
    for name in &absent {
        let arn = format!("arn:aws:iam::aws:policy/{name}");
        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role), ("PolicyArn", &arn)],
        )
        .await;
        assert_eq!(
            status, 404,
            "case {name:?}: AWS publishes no policy at this name, so the attach must answer \
             404, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {name:?}: the refusal must be NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            format!("Policy {arn} does not exist or is not attachable."),
            "case {name:?}: expected IAM's attachment-family wording, got {:?}",
            element(&body, "Message")
        );
    }

    let attached = attached_role_policies(&router, role).await;
    assert!(
        attached.is_empty(),
        "every attach above was refused, so the role must carry nothing, got {attached:?}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The AWS Deadline Cloud grants AWS publishes in its own managed-policy namespace,
//! driven over the awsQuery wire.
//!
//! RULE under test: an `arn:aws:iam::aws:policy/...` ARN names a policy because AWS
//! PUBLISHES that policy, not because this account created one — so every grant AWS
//! publishes resolves for every operation that takes a `PolicyArn`: it attaches to an
//! identity of the account, the attachment reads back under the ARN it was made with, and
//! a read of the policy reports the identity AWS publishes it under. A name of that
//! namespace this emulator's catalog carries no entry for still names a policy OF AWS —
//! the catalog is a sample of a namespace AWS adds to, not the namespace — so the attach
//! is served there too, and what the catalog decides is only what a READ of the policy can
//! report.
//!
//! SOURCE of the rows: the Deadline Cloud entries of
//! `state::AWS_MANAGED_POLICIES` — the fleet-worker grant, the worker-host grant and the
//! four user-access grants — whose paths and friendly names come from the AWS Managed
//! Policy Reference. The rows differ along what the rule generalises over: WHICH grant of
//! the family is named (all six, so no one of them is privileged), and whether the
//! catalog carries the name (a carried grant against names it does not carry, where the
//! attach is served all the same and only the read of the policy parts).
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

/// RULE (the other half): the catalog is a SAMPLE of AWS's namespace rather than the
/// namespace, so a name under the family's own prefix that the catalog carries no entry
/// for is still a policy of AWS: the attach is served and reads back off the role, and it
/// is only a READ of the policy itself that has nothing to report for it.
#[tokio::test]
async fn a_deadline_cloud_name_the_catalog_does_not_carry_still_attaches() {
    let router = router();
    let role = "DeadlineAbsentRole";
    create_role(&router, role).await;

    // Each is a value `policyNameType` admits (1..128 characters of `^[\w+=,.@-]+$`,
    // `smithy_query(query="shape", shape="policyNameType")`) under the family's prefix, so
    // what the answer is about is the catalog's reach and not the form of the member.
    let uncarried = [
        format!("{FAMILY_PREFIX}UserAccessStorageProfiles"),
        format!("{FAMILY_PREFIX}FleetWorker2"),
        format!("{FAMILY_PREFIX}worker-host"),
    ];
    let mut expected: Vec<String> = Vec::new();
    for name in &uncarried {
        let arn = format!("arn:aws:iam::aws:policy/{name}");
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {name:?}: the row must name no catalog entry, got {arn:?}"
        );

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role), ("PolicyArn", &arn)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: an ARN of AWS's namespace names a policy AWS owns, so the attach \
             must be served, got {status}: {body}"
        );
        expected.push(arn.clone());
        let mut attached = attached_role_policies(&router, role).await;
        attached.sort();
        let mut want = expected.clone();
        want.sort();
        assert_eq!(
            attached, want,
            "case {name:?}: the role must carry every ARN attached so far, once each"
        );

        // The catalog carries no content for it, so the read of the policy itself has
        // nothing to report — which is the half of the rule the catalog does decide.
        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", &arn)]).await;
        assert_eq!(
            status, 404,
            "case {name:?}: the catalog holds no content for this policy, so the read must \
             answer 404, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {name:?}: the read's refusal must be NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            format!("Policy {arn} was not found."),
            "case {name:?}: expected IAM's missing-policy wording, got {:?}",
            element(&body, "Message")
        );
    }

    // And each attachment is the caller's to undo, which is what proves the attach really
    // wrote one rather than being swallowed.
    for arn in &expected {
        let (status, body) = call(
            &router,
            "DetachRolePolicy",
            &[("RoleName", role), ("PolicyArn", arn)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {arn:?}: DetachRolePolicy must undo the attachment, got {status}: {body}"
        );
    }
    let attached = attached_role_policies(&router, role).await;
    assert!(
        attached.is_empty(),
        "every attachment was detached, so the role must carry nothing, got {attached:?}"
    );
}

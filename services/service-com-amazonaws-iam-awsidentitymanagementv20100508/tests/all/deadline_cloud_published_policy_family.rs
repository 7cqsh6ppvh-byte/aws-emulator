// SPDX-License-Identifier: CC0-1.0

//! The AWS Deadline Cloud family of AWS-managed policies, over the one resolution every
//! `PolicyArn` in AWS's own namespace is read through.
//!
//! THE RULE UNDER TEST: an ARN in AWS's own managed-policy namespace
//! (`arn:aws:iam::aws:policy/...`) resolves to a policy exactly when the published catalog
//! this emulator carries holds it, and it resolves the SAME way for every operation that
//! takes a `PolicyArn` — so a policy a READ of this account resolves is one an attachment may
//! put on an identity, and one the account's own readers then report. A family AWS publishes
//! and this catalog does not carry is a gap closed by carrying its entries, never by
//! answering an attachment of a policy no read could resolve.
//!
//! The rows are the family's own entries, read off the catalog rather than written out here,
//! so every member AWS publishes under this family is driven: each one's own publication data
//! (its id, the version it is published at and its two instants) comes back from the read, it
//! is attached to a role and to a user, it is reported by both listings of what an identity
//! carries, and detaching it leaves the identity as it was. The contrast row is a name of the
//! same family's SHAPE that AWS does not publish, which every one of those calls refuses as
//! the missing entity — so the suite pins which ARNs resolve as well as that they resolve.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour (status, awsQuery error code, message, XML members) a client on the socket sees.
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns.

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — the fixture role needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"deadline.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The prefix the friendly name of every policy of this family carries.
///
/// SOURCE: the `policy_name` of the entries of `state::AWS_MANAGED_POLICIES` AWS publishes for
/// AWS Deadline Cloud, which is how the rows below are selected out of the catalog rather than
/// written out a second time.
const FAMILY_PREFIX: &str = "AWSDeadlineCloud-";

/// IAM's `NoSuchEntityException` message for a READ of a policy it holds nothing under.
fn not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// The catalog entries of this family, in catalog order.
fn family() -> Vec<&'static state::AwsManagedPolicy> {
    state::AWS_MANAGED_POLICIES
        .iter()
        .filter(|entry| entry.policy_name.starts_with(FAMILY_PREFIX))
        .collect()
}

/// RULE: every policy of this family resolves through the catalog, so each one's read reports
/// its own publication data and each one can be put on an identity, listed there and taken off
/// again — while a name of the same shape that AWS does not publish is the missing entity on
/// every one of those calls.
#[tokio::test]
async fn every_published_deadline_cloud_policy_resolves_for_reads_and_attachments() {
    let router = router();
    let (user, role) = ("DeadlineUser", "DeadlineFleetRole");
    for (action, params) in [
        ("CreateUser", vec![("UserName", user)]),
        (
            "CreateRole",
            vec![
                ("RoleName", role),
                ("AssumeRolePolicyDocument", TRUST_POLICY),
            ],
        ),
    ] {
        let (status, body) = call(&router, action, &params).await;
        assert_eq!(
            status, 200,
            "the fixture {action} must succeed, got {status}: {body}"
        );
    }

    let entries = family();
    assert!(
        entries.len() >= 2,
        "case the family: the catalog must carry more than one of its policies for this \
         table to span anything, got {}",
        entries.len()
    );

    let mut ids: Vec<&str> = Vec::new();
    for entry in &entries {
        let arn = entry.arn();
        let case = arn.clone();

        // The read: the ARN resolves, and what it reports is this entry's OWN data rather
        // than a value shared by the family.
        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicy must resolve a published policy, got {status}: {body}"
        );
        assert_eq!(
            (
                element(&body, "Arn"),
                element(&body, "PolicyName"),
                element(&body, "Path"),
                element(&body, "PolicyId"),
                element(&body, "DefaultVersionId"),
            ),
            (
                arn.clone(),
                entry.policy_name.to_string(),
                entry.path.to_string(),
                entry.policy_id.to_string(),
                entry.default_version_id.to_string(),
            ),
            "case {case:?}: the read must report the catalog's own identity and publication \
             data, got {body}"
        );
        assert!(
            !ids.contains(&entry.policy_id),
            "case {case:?}: a PolicyId must identify ONE policy, but {:?} repeats",
            entry.policy_id
        );
        ids.push(entry.policy_id);

        // The version its `DefaultVersionId` names is served, which is what makes the read
        // and the version read agree about one policy.
        let (status, body) = call(
            &router,
            "GetPolicyVersion",
            &[
                ("PolicyArn", arn.as_str()),
                ("VersionId", entry.default_version_id),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicyVersion must serve the default version, got {status}: \
             {body}"
        );

        // The attachment: what a read resolves, an identity may carry — and both listings
        // report it.
        for (action, params) in [
            (
                "AttachRolePolicy",
                vec![("RoleName", role), ("PolicyArn", arn.as_str())],
            ),
            (
                "AttachUserPolicy",
                vec![("UserName", user), ("PolicyArn", arn.as_str())],
            ),
        ] {
            let (status, body) = call(&router, action, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} must take a published policy, got {status}: {body}"
            );
        }
        for (action, params) in [
            ("ListAttachedRolePolicies", vec![("RoleName", role)]),
            ("ListAttachedUserPolicies", vec![("UserName", user)]),
        ] {
            let (status, body) = call(&router, action, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} must answer 200, got {status}: {body}"
            );
            assert!(
                elements(&body, "PolicyArn").contains(&arn),
                "case {case:?}: {action} must report the attachment, got {body}"
            );
        }
    }

    // Taking each one off again leaves the identities holding none of the family, so every
    // attachment above was a stored one rather than an answer.
    for entry in &entries {
        let arn = entry.arn();
        for (action, params) in [
            (
                "DetachRolePolicy",
                vec![("RoleName", role), ("PolicyArn", arn.as_str())],
            ),
            (
                "DetachUserPolicy",
                vec![("UserName", user), ("PolicyArn", arn.as_str())],
            ),
        ] {
            let (status, body) = call(&router, action, &params).await;
            assert_eq!(
                status, 200,
                "case {arn:?}: {action} must succeed, got {status}: {body}"
            );
        }
    }
    for (action, params) in [
        ("ListAttachedRolePolicies", vec![("RoleName", role)]),
        ("ListAttachedUserPolicies", vec![("UserName", user)]),
    ] {
        let (status, body) = call(&router, action, &params).await;
        let attached = elements(&body, "PolicyArn");
        assert!(
            (status, attached.iter().any(|arn| arn.contains(FAMILY_PREFIX))) == (200, false),
            "case the released identities: {action} must report none of the family, got \
             {status}: {body}"
        );
    }
}

/// RULE's other half: a name of this family's SHAPE the catalog carries no entry for resolves to
/// nothing — the catalog is what this emulator knows AWS publishes — so both the READ of the
/// policy and the attachment of it are refused as the missing entity, each in the wording its
/// own family uses, and the role carries nothing.
#[tokio::test]
async fn a_deadline_cloud_name_the_catalog_does_not_carry_is_refused() {
    let router = router();
    let role = "DeadlineAbsentRole";
    let (status, body) = call(
        &router,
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

    // Each row is a value `policyNameType` admits (1..128 characters of `^[\w+=,.@-]+$`,
    // `smithy_query(query="shape", shape="policyNameType")`) that no entry of the catalog is
    // published under, so what the answers are about is the catalog's reach.
    let rows = [
        ("a role the family publishes none for", "AWSDeadlineCloud-Monitor"),
        ("a carried name with a suffix", "AWSDeadlineCloud-FleetWorker2"),
        ("the family prefix alone", "AWSDeadlineCloud-"),
    ];
    for (form, name) in rows {
        let arn = format!("arn:aws:iam::aws:policy/{name}");
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {form}: the row must name no catalog entry, got {arn:?}"
        );

        // The read of the policy: the catalog holds no policy under it, so there is nothing to
        // report and the read answers the absence its own family words.
        let case = format!("{form} through GetPolicy");
        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a name the catalog does not carry has no content to report, got \
             {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            not_found(&arn),
            "case {case:?}: expected {:?}, got {:?}",
            not_found(&arn),
            element(&body, "Message")
        );

        // The attachment: the ARN names no policy, so there is nothing to attach.
        let case = format!("{form} through AttachRolePolicy");
        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: an ARN AWS publishes no policy under names nothing to attach, got \
             {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "NoSuchEntity",
            "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            format!("Policy {arn} does not exist or is not attachable."),
            "case {case:?}: expected the attachment's own sentence, got {:?}",
            element(&body, "Message")
        );
    }

    let (status, body) = call(&router, "ListAttachedRolePolicies", &[("RoleName", role)]).await;
    assert_eq!(
        status, 200,
        "the refused rows: ListAttachedRolePolicies must answer 200, got {status}: {body}"
    );
    assert!(
        elements(&body, "PolicyArn").is_empty(),
        "the refused rows: the role must carry nothing, got {:?}",
        elements(&body, "PolicyArn")
    );
}

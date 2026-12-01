// SPDX-License-Identifier: CC0-1.0

//! How an ARN in AWS's own managed-policy namespace (`arn:aws:iam::aws:policy/...`) is
//! RESOLVED by the operations that take one, over the awsQuery wire.
//!
//! The rule being asserted: a managed policy's identity is its PATH and its friendly
//! name together — the two its ARN spells — and a friendly name identifies one policy in
//! the namespace that owns it, so an ARN spelling a policy the catalog carries under any
//! OTHER path names no policy at all and can neither be attached, bound, listed nor read.
//! It is ONE resolution: the catalog answers which ARNs AWS's namespace holds, for an
//! attachment and a permissions boundary exactly as for a read, so a name it carries no
//! entry for names no policy for any of them.
//!
//! The second rule here is the FORM of such a member: a value that is not an ARN at all
//! is refused with the code IAM answers a wrong form with (`ValidationError`), while an
//! ARN that is one but names another service or resource type is the operation's own
//! modelled `InvalidInput`; both carry IAM's one sentence for an unusable ARN.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the
//! HTTP behaviour (status, awsQuery error code, message, XML members) a client on the
//! socket sees. The tables span what the rules generalise over: the catalog entry (every
//! one of them, not the entries a fixture cited), the path the ARN misspells, the kind of
//! identity the call addresses (role, user, group), the operation family (attach, detach,
//! permissions boundary, read) and the way a value can fail to be a usable ARN.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The paths AWS publishes managed policies under, as the catalog carries them: the
/// account root, the path reserved for service roles, the one reserved for
/// service-linked roles, and the job-function family. Written out here so a row's
/// misspelled path comes from the published set rather than from the entry under test.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// A friendly name no entry of the catalog carries, under each published path: the rows
/// of the name that names no policy.
const UNCARRIED_NAME: &str = "AmazonSimparityNeverPublishedPolicy";

/// Create a role at the account root.
async fn create_role(router: &MultiServiceRouter, role_name: &str) {
    let (status, body) = call(
        router,
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: CreateRole must succeed, got {status}: {body}"
    );
}

/// Create a user at the account root.
async fn create_user(router: &MultiServiceRouter, user_name: &str) {
    let (status, body) = call(router, "CreateUser", &[("UserName", user_name)]).await;
    assert_eq!(
        status, 200,
        "case {user_name:?}: CreateUser must succeed, got {status}: {body}"
    );
}

/// Create a group at the account root.
async fn create_group(router: &MultiServiceRouter, group_name: &str) {
    let (status, body) = call(router, "CreateGroup", &[("GroupName", group_name)]).await;
    assert_eq!(
        status, 200,
        "case {group_name:?}: CreateGroup must succeed, got {status}: {body}"
    );
}

/// One `AttachRolePolicy`.
async fn attach_role_policy(
    router: &MultiServiceRouter,
    role_name: &str,
    policy_arn: &str,
) -> (u16, String) {
    call(
        router,
        "AttachRolePolicy",
        &[("RoleName", role_name), ("PolicyArn", policy_arn)],
    )
    .await
}

/// The `PolicyArn`s `ListAttachedRolePolicies` reports for `role_name`, in the order it
/// reports them.
async fn attached_role_policies(router: &MultiServiceRouter, role_name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListAttachedRolePolicies",
        &[("RoleName", role_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: ListAttachedRolePolicies must succeed, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// The path AWS reserves for the policies only a service-linked role may carry: the one
/// path no identity may be given a policy from. SOURCE: the `path` of the entries of
/// `state::AWS_MANAGED_POLICIES` published there, and `state::is_service_linked_role_path`.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// IAM's one sentence for a value a member that must BE an ARN cannot use.
fn arn_not_valid(value: &str) -> String {
    format!("ARN {value} is not valid.")
}

/// Every ARN that spells a carried policy's friendly name under a path AWS does NOT
/// publish it at, paired with the entry it misspells: the table the path rule is
/// asserted over, one row per entry per other published path.
fn misspelled_paths() -> Vec<(&'static state::AwsManagedPolicy, String)> {
    let mut rows = Vec::new();
    for entry in state::AWS_MANAGED_POLICIES {
        for path in PUBLISHED_PATHS {
            if *path == entry.path {
                continue;
            }
            rows.push((
                entry,
                format!("arn:aws:iam::aws:policy{path}{}", entry.policy_name),
            ));
        }
    }
    rows
}

/// RULE: an ARN of AWS's namespace spelling a carried policy's name under ANOTHER path is
/// still an ARN of AWS's namespace, which AWS publishes and this emulator's catalog only
/// samples — so `AttachRolePolicy` serves it and the role reports it under the ARN it was
/// attached with, rather than this emulator judging a path AWS might publish the policy at.
#[tokio::test]
async fn attaching_a_carried_policy_under_another_path_is_served() {
    let router = router();
    // ONE role, attached and detached per row, so each row reads back its own attachment.
    let role = "PathResolutionRole";
    create_role(&router, role).await;

    let rows = misspelled_paths();
    assert!(
        rows.len() >= state::AWS_MANAGED_POLICIES.len(),
        "the table must carry at least one misspelled path per catalog entry, got {} rows \
         for {} entries",
        rows.len(),
        state::AWS_MANAGED_POLICIES.len()
    );

    for (entry, misspelled) in &rows {
        let case = misspelled.clone();
        let (status, body) = attach_role_policy(&router, role, misspelled).await;
        if misspelled.contains(SERVICE_LINKED_ROLE_PATH) {
            // A policy of the path AWS reserves for service-linked roles may not be put on
            // an identity at all, whatever name it spells.
            assert_eq!(
                status, 400,
                "case {case:?}: the reserved path is refused as the reservation it is, got \
                 {status}: {body}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: an ARN of AWS's namespace spelling {:?} names a policy AWS owns, \
             so the attach is served, got {status}: {body}",
            entry.policy_name
        );
        let attached = attached_role_policies(&router, role).await;
        assert_eq!(
            attached,
            vec![misspelled.clone()],
            "case {case:?}: the role must carry exactly the ARN it was attached with, got \
             {attached:?}"
        );
        let (status, body) = call(
            &router,
            "DetachRolePolicy",
            &[("RoleName", role), ("PolicyArn", misspelled.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DetachRolePolicy must undo the attachment, got {status}: {body}"
        );
    }
}

/// RULE (the other half): the ARN AWS publishes the policy at DOES resolve, so the same
/// name at its own path attaches and is reported back — once, under the ARN it was
/// attached with. Asserted over every catalog entry AWS does not reserve for a
/// service-linked role, so the refusal above is the path's doing and not a blanket refusal
/// of the namespace.
#[tokio::test]
async fn attaching_a_carried_policy_at_its_published_path_is_served() {
    let router = router();

    for (index, entry) in state::AWS_MANAGED_POLICIES.iter().enumerate() {
        if entry.is_reserved_for_service_linked_role() {
            continue;
        }
        // A role of its own per row, so one row's attachment is never read as another's.
        let role = format!("published-{index}");
        create_role(&router, &role).await;
        let arn = entry.arn();
        let case = arn.clone();

        let (status, body) = attach_role_policy(&router, &role, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the ARN AWS publishes the policy at must attach, got {status}: \
             {body}"
        );

        let attached = attached_role_policies(&router, &role).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the role must carry exactly the ARN it was attached with, got \
             {attached:?}"
        );
    }
}

/// RULE: a friendly name this emulator's catalog carries no entry for is still a policy of
/// AWS's namespace, so every call that would put it on an identity is served — under every
/// published path but the one AWS RESERVES for service-linked roles, where the reservation
/// is what refuses it (HTTP 400 `PolicyNotAttachable`) and nothing is attached.
#[tokio::test]
async fn attaching_a_name_the_catalog_does_not_carry_is_served() {
    let router = router();
    assert!(
        state::aws_managed_policy_named(UNCARRIED_NAME).is_none(),
        "the row's name must be one the catalog carries no entry for, so what this asserts \
         is the resolution of an unpublished name"
    );

    for (index, path) in PUBLISHED_PATHS.iter().enumerate() {
        let arn = format!("arn:aws:iam::aws:policy{path}{UNCARRIED_NAME}");
        let case = arn.clone();
        let role = format!("uncarried-{index}");
        create_role(&router, &role).await;

        let (status, body) = attach_role_policy(&router, &role, &arn).await;
        if state::is_service_linked_role_path(path) {
            assert_eq!(
                status, 400,
                "case {case:?}: a policy of the reserved path may not be put on an identity, \
                 got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "PolicyNotAttachable",
                "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
                error_code(&body)
            );
            let attached = attached_role_policies(&router, &role).await;
            assert!(
                attached.is_empty(),
                "case {case:?}: a refused attach must persist nothing, got {attached:?}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: a name the catalog carries no entry for is still a policy of \
             AWS's namespace, so the attach is served, got {status}: {body}"
        );
        let attached = attached_role_policies(&router, &role).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the role must carry exactly the ARN it was attached with, got \
             {attached:?}"
        );
    }
}

/// RULE: it is ONE resolution, so every member taking a managed policy's ARN answers the
/// same way — the three attach calls, the two permissions-boundary puts and the listing of
/// what the account attached all SERVE an ARN of AWS's namespace, whatever path it spells,
/// while a read of the POLICY itself reports only what the catalog carries.
#[tokio::test]
async fn every_member_taking_a_policy_arn_resolves_the_path_alike() {
    let router = router();
    create_role(&router, "SharedRule").await;
    create_user(&router, "SharedRuleUser").await;
    create_group(&router, "SharedRuleGroup").await;

    // One entry per published path the catalog uses, so the misspelled row for each is a
    // different path — and the entry under test is not one the recorded suite cited.
    let carried = ["AmazonS3ReadOnlyAccess", "AWSLambdaBasicExecutionRole"];
    for name in carried {
        let entry = state::aws_managed_policy_named(name)
            .unwrap_or_else(|| panic!("the catalog must carry {name:?} for this table"));
        for path in PUBLISHED_PATHS {
            if *path == entry.path || state::is_service_linked_role_path(path) {
                continue;
            }
            let arn = format!("arn:aws:iam::aws:policy{path}{name}");
            let case = arn.clone();

            for (action, params) in [
                (
                    "AttachRolePolicy",
                    vec![("RoleName", "SharedRule"), ("PolicyArn", arn.as_str())],
                ),
                (
                    "AttachUserPolicy",
                    vec![("UserName", "SharedRuleUser"), ("PolicyArn", arn.as_str())],
                ),
                (
                    "AttachGroupPolicy",
                    vec![
                        ("GroupName", "SharedRuleGroup"),
                        ("PolicyArn", arn.as_str()),
                    ],
                ),
                (
                    "PutRolePermissionsBoundary",
                    vec![
                        ("RoleName", "SharedRule"),
                        ("PermissionsBoundary", arn.as_str()),
                    ],
                ),
                (
                    "PutUserPermissionsBoundary",
                    vec![
                        ("UserName", "SharedRuleUser"),
                        ("PermissionsBoundary", arn.as_str()),
                    ],
                ),
                ("ListEntitiesForPolicy", vec![("PolicyArn", arn.as_str())]),
            ] {
                let (status, body) = call(&router, action, &params).await;
                assert_eq!(
                    status, 200,
                    "case {action} {case:?}: an ARN of AWS's namespace names a policy AWS \
                     owns, so the call is served, got {status}: {body}"
                );
            }

            // The listing reports what the account attached: the three identities above now
            // carry this ARN, so each is named by it.
            let (status, body) = call(
                &router,
                "ListEntitiesForPolicy",
                &[("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case ListEntitiesForPolicy {case:?}: expected 200, got {status}: {body}"
            );
            for (member, expected) in [
                ("RoleName", "SharedRule"),
                ("UserName", "SharedRuleUser"),
                ("GroupName", "SharedRuleGroup"),
            ] {
                assert!(
                    elements(&body, member).contains(&expected.to_string()),
                    "case ListEntitiesForPolicy {case:?}: the identity carrying the policy \
                     must be reported under {member}, got {:?}",
                    elements(&body, member)
                );
            }

            // A READ of the POLICY itself reports only what the catalog carries, so an ARN
            // spelling a carried name under another path has no metadata to report.
            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 404,
                "case GetPolicy {case:?}: a misspelled path names no policy to report, got \
                 {status}: {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                format!("Policy {arn} was not found."),
                "case GetPolicy {case:?}: expected IAM's missing-policy wording, got {:?}",
                element(&body, "Message")
            );
        }
    }
}

/// RULE: a member that must BE an ARN is taken in two layers, and both answer HTTP 400
/// with IAM's one sentence for an unusable ARN: a value that is not an ARN at all carries
/// the code IAM answers a wrong form with (`ValidationError`), while an ARN that names
/// another service or another resource type carries the operation's own modelled
/// `InvalidInput`. Nothing is attached either way.
#[tokio::test]
async fn a_value_that_cannot_be_a_policy_arn_is_refused_by_its_layer() {
    let router = router();
    let role = "ArnFormRole";
    create_role(&router, role).await;

    // Rows span both layers and, inside each, the way the value fails: a bare friendly
    // name (the form a caller reaches for when it forgets the ARN), a name with the
    // namespace but no `arn:` frame, another service's ARN, another IAM resource type,
    // a regional IAM ARN (IAM is global) and an empty path segment. Every row is at
    // least 20 characters, `arnType`'s floor, so the handler is what refuses it.
    let rows = [
        ("AmazonEKSClusterPolicy", "ValidationError"),
        ("iam::aws:policy/AmazonS3ReadOnlyAccess", "ValidationError"),
        ("arn:aws:s3:::a-bucket-named-here", "InvalidInput"),
        ("arn:aws:iam::aws:role/NotAPolicyAtAll", "InvalidInput"),
        (
            "arn:aws:iam:us-east-1:aws:policy/AdministratorAccess",
            "InvalidInput",
        ),
        ("arn:aws:iam::aws:policy//EmptySegment", "InvalidInput"),
    ];
    for (value, expected_code) in rows {
        assert!(
            value.len() >= 20,
            "case {value:?}: a row must satisfy arnType's 20-character minimum"
        );
        let (status, body) = attach_role_policy(&router, role, value).await;
        assert_eq!(
            status, 400,
            "case {value:?}: a value that cannot be a managed-policy ARN must answer 400, \
             got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {value:?}: expected the code {expected_code}, got {:?}: {body}",
            error_code(&body)
        );
        assert_eq!(
            element(&body, "Message"),
            arn_not_valid(value),
            "case {value:?}: expected IAM's unusable-ARN sentence, got {:?}",
            element(&body, "Message")
        );
    }

    let attached = attached_role_policies(&router, role).await;
    assert!(
        attached.is_empty(),
        "a refused attach writes nothing, so the role must carry nothing, got {attached:?}"
    );
}

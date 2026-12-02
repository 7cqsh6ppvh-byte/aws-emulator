// SPDX-License-Identifier: CC0-1.0

//! What every operation addressed by a `PolicyArn` in AWS's OWN managed-policy namespace
//! (`arn:aws:iam::aws:policy/...`) answers when this emulator's catalog of that namespace
//! does not carry the policy.
//!
//! THE RULE UNDER TEST: an operation addressed by a `PolicyArn` RESOLVES it before it does
//! anything with that policy, and in AWS's own namespace what resolves it is the catalog of
//! policies AWS publishes (`state::AWS_MANAGED_POLICIES`, whose entries carry the path AND the
//! friendly name AWS publishes each policy at). An ARN that resolves to no policy is refused as
//! the missing entity `NoSuchEntityException` names — HTTP 404, awsQuery code `NoSuchEntity` —
//! and nothing is put on the identity, so a following read of its attachments or of its
//! boundary does not report it. The sibling refusal of a policy that EXISTS but may not be put
//! on an identity is the separately modelled `PolicyNotAttachableException` (HTTP 400), so the
//! two are never collapsed: a published policy at the path AWS reserves for service-linked
//! roles is refused 400, which is what shows existence is answered first.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the
//! HTTP behaviour (status, awsQuery error code, message, XML members) a client on the
//! socket sees. The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns.
//!
//! The tables span what the rule generalises over: the FORM of the name the catalog does not
//! carry (a lower-case hyphenated one, one spelled like a published policy, a carried name
//! with a suffix, one of every character `policyNameType` admits, and one at that type's
//! published 128-character ceiling), the PATH the ARN spells it under (every path AWS
//! publishes policies at, the one it reserves for service-linked roles included), and the
//! operation family (attach to a user, a role or a group, bound a user or a role, read the
//! policy, list what it is attached to).

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The paths AWS publishes managed policies under, as the catalog carries them: the
/// account root, the path reserved for service roles, the one reserved for service-linked
/// roles, and the job-function family. SOURCE: the `path` of the entries of
/// `state::AWS_MANAGED_POLICIES`.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// Friendly names this emulator's catalog of AWS's namespace does not carry, spanning the
/// forms such a name takes.
///
/// Each is a value `policyNameType` admits (1..128 characters of `^[\w+=,.@-]+$`,
/// `smithy_query(query="shape", shape="policyNameType")`), so what the refusal is about is
/// the absence of the policy and not the form of the member.
fn unpublished_names() -> Vec<(&'static str, String)> {
    vec![
        (
            "a lower-case hyphenated name",
            "sim2real-does-not-exist-policy".to_string(),
        ),
        (
            "a name spelled the way AWS spells its own",
            "AmazonNeverPublishedByAwsFullAccess".to_string(),
        ),
        (
            "a carried name with a suffix",
            format!("{}2", state::ADMINISTRATOR_ACCESS_POLICY_NAME),
        ),
        (
            "every character policyNameType admits",
            "Policy.Name+With=Every,Allowed@Char-9_".to_string(),
        ),
        (
            "a name at policyNameType's 128-character ceiling",
            "N".repeat(128),
        ),
    ]
}

/// IAM's `NoSuchEntityException` message for a READ of a policy it holds nothing under.
fn not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// IAM's `NoSuchEntityException` message for an ATTACHMENT of an ARN it resolves no policy
/// under: fixed text `Policy ` and ` does not exist or is not attachable.` around the ARN the
/// request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// The same refusal for a permissions-boundary put, which names a SCOPE rather than an
/// attachment: fixed text `Scope ARN: ` and ` does not exist or is not attachable.`.
fn scope_not_attachable(policy_arn: &str) -> String {
    format!("Scope ARN: {policy_arn} does not exist or is not attachable.")
}

/// Create the user, role and group every row is put on, answering nothing: the identities
/// exist, so a refusal is about the policy and never about them.
async fn create_identities(router: &MultiServiceRouter, user: &str, role: &str, group: &str) {
    for (action, params) in [
        ("CreateUser", vec![("UserName", user)]),
        (
            "CreateRole",
            vec![
                ("RoleName", role),
                ("AssumeRolePolicyDocument", TRUST_POLICY),
            ],
        ),
        ("CreateGroup", vec![("GroupName", group)]),
    ] {
        let (status, body) = call(router, action, &params).await;
        assert_eq!(
            status, 200,
            "the fixture {action} must succeed, got {status}: {body}"
        );
    }
}

/// RULE: an ARN of AWS's namespace the catalog resolves no policy under is refused by every
/// operation that would put a policy on an identity — the three attach calls and the two
/// permissions-boundary puts — with HTTP 404 `NoSuchEntity` and the sentence that family words
/// the absence with, and nothing is put on the identity.
#[tokio::test]
async fn putting_a_policy_awss_namespace_does_not_publish_is_refused() {
    let router = router();
    let (user, role, group) = ("PutUser", "PutRole", "PutGroup");
    create_identities(&router, user, role, group).await;

    for (form, name) in unpublished_names() {
        for path in PUBLISHED_PATHS {
            let arn = format!("arn:aws:iam::aws:policy{path}{name}");
            assert!(
                state::aws_managed_policy(&arn).is_none(),
                "case {form} at {path}: the row must name no catalog entry, got {arn:?}"
            );

            for (action, params, message) in [
                (
                    "AttachUserPolicy",
                    vec![("UserName", user), ("PolicyArn", arn.as_str())],
                    not_attachable(&arn),
                ),
                (
                    "AttachRolePolicy",
                    vec![("RoleName", role), ("PolicyArn", arn.as_str())],
                    not_attachable(&arn),
                ),
                (
                    "AttachGroupPolicy",
                    vec![("GroupName", group), ("PolicyArn", arn.as_str())],
                    not_attachable(&arn),
                ),
                (
                    "PutUserPermissionsBoundary",
                    vec![("UserName", user), ("PermissionsBoundary", arn.as_str())],
                    scope_not_attachable(&arn),
                ),
                (
                    "PutRolePermissionsBoundary",
                    vec![("RoleName", role), ("PermissionsBoundary", arn.as_str())],
                    scope_not_attachable(&arn),
                ),
            ] {
                let case = format!("{form} at {path} through {action}");
                let (status, body) = call(&router, action, &params).await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: an ARN naming no published policy is the missing entity, \
                     got {status}: {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "NoSuchEntity",
                    "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
                    error_code(&body)
                );
                assert_eq!(
                    element(&body, "Message"),
                    message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    element(&body, "Message")
                );
            }

            // And nothing was put: the attachment list and the boundary are read through the
            // operations a client reads them with, and neither reports the ARN.
            let (status, listed) =
                call(&router, "ListAttachedUserPolicies", &[("UserName", user)]).await;
            assert_eq!(
                status, 200,
                "case {form} at {path}: ListAttachedUserPolicies must answer 200, got \
                 {status}: {listed}"
            );
            assert!(
                !elements(&listed, "PolicyArn").contains(&arn),
                "case {form} at {path}: the refused attachment must leave {arn:?} off the \
                 user, got {:?}",
                elements(&listed, "PolicyArn")
            );
            let (status, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
            assert_eq!(
                status, 200,
                "case {form} at {path}: GetRole must answer 200, got {status}: {read}"
            );
            assert!(
                !read.contains(arn.as_str()),
                "case {form} at {path}: the refused put must leave the role without the \
                 boundary {arn:?}, got {read}"
            );
        }
    }
}

/// RULE (the same resolution, on the reading side): a policy of AWS's namespace this
/// emulator's catalog does not carry resolves to nothing, so `GetPolicy` — which reports the
/// policy's own metadata — answers the absence its family words (`NoSuchEntity`, 404), and
/// `ListEntitiesForPolicy`, which relates entities to a policy, answers the absence the
/// attachment family words.
#[tokio::test]
async fn reading_a_policy_the_catalog_does_not_carry_is_refused() {
    let router = router();

    for (form, name) in unpublished_names() {
        for path in PUBLISHED_PATHS {
            let arn = format!("arn:aws:iam::aws:policy{path}{name}");

            for (action, message) in [
                ("GetPolicy", not_found(&arn)),
                ("ListEntitiesForPolicy", not_attachable(&arn)),
            ] {
                let case = format!("{form} at {path} through {action}");
                let (status, body) = call(&router, action, &[("PolicyArn", arn.as_str())]).await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: a policy the catalog resolves nothing under is the missing \
                     entity, got {status}: {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "NoSuchEntity",
                    "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
                    error_code(&body)
                );
                assert_eq!(
                    element(&body, "Message"),
                    message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    element(&body, "Message")
                );
            }
        }
    }
}

/// One contrast row: a policy the catalog DOES publish, at the path it publishes it at.
struct Published {
    case: &'static str,
    /// The friendly name AWS publishes, which the catalog must carry.
    policy_name: &'static str,
    /// What `AttachUserPolicy` answers for it: 200 for a policy AWS does not reserve, and
    /// 400 `PolicyNotAttachable` for one it reserves for a service-linked role.
    attachable: bool,
}

/// RULE (the other half): the refusal is the resolution's doing, not a blanket refusal of
/// AWS's namespace — a published policy at its own path is served by the very same call,
/// and a published policy AWS RESERVES is refused as the reserved policy it is rather than
/// as a missing one, which is what shows existence is answered first.
#[tokio::test]
async fn a_published_policy_is_served_by_the_same_calls() {
    let router = router();
    let (user, role, group) = ("ServedUser", "ServedRole", "ServedGroup");
    create_identities(&router, user, role, group).await;

    // One row per published path, so the served case spans the same paths the refused one
    // does; the reserved path's row is the one AWS does not allow on an identity.
    let rows = [
        Published {
            case: "at the account root",
            policy_name: "AmazonS3ReadOnlyAccess",
            attachable: true,
        },
        Published {
            case: "the published policy that lets a user change its own password",
            policy_name: "IAMUserChangePassword",
            attachable: true,
        },
        Published {
            case: "under the service-role path",
            policy_name: "AWSLambdaBasicExecutionRole",
            attachable: true,
        },
        Published {
            case: "under the job-function path",
            policy_name: "ViewOnlyAccess",
            attachable: true,
        },
        Published {
            case: "under the path reserved for service-linked roles",
            policy_name: "AmazonEKSServiceRolePolicy",
            attachable: false,
        },
    ];

    for row in rows {
        let entry = state::aws_managed_policy_named(row.policy_name).unwrap_or_else(|| {
            panic!(
                "case {:?}: the catalog must carry {:?} for this table",
                row.case, row.policy_name
            )
        });
        let arn = entry.arn();
        let case = format!("{} ({arn})", row.case);

        let (status, body) = call(
            &router,
            "AttachUserPolicy",
            &[("UserName", user), ("PolicyArn", arn.as_str())],
        )
        .await;
        if row.attachable {
            assert_eq!(
                status, 200,
                "case {case:?}: the ARN AWS publishes the policy at must attach, got \
                 {status}: {body}"
            );
            let (status, listed) = call(
                &router,
                "ListAttachedUserPolicies",
                &[("UserName", user)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: ListAttachedUserPolicies must answer 200, got {status}: {listed}"
            );
            assert!(
                elements(&listed, "PolicyArn").contains(&arn),
                "case {case:?}: the attachment must read back, got {:?}",
                elements(&listed, "PolicyArn")
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: a policy AWS reserves exists and may not be attached, so the \
                 refusal is 400 rather than the missing entity's 404, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "PolicyNotAttachable",
                "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
                error_code(&body)
            );
        }

        // Published either way, so a read of it is served whether it may be attached or not.
        let (status, read) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a published policy must be readable, got {status}: {read}"
        );
        assert_eq!(
            element(&read, "PolicyName"),
            row.policy_name,
            "case {case:?}: the read must report the policy asked for, got {:?}",
            element(&read, "PolicyName")
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! What every operation addressed by a `PolicyArn` in AWS's OWN managed-policy namespace
//! (`arn:aws:iam::aws:policy/...`) answers when this emulator's catalog of that namespace
//! does not carry the policy.
//!
//! THE RULE UNDER TEST: that namespace is AWS's to publish rather than this account's
//! state, and the catalog is a SAMPLE of it, so an ARN of it names a policy that EXISTS: the
//! three attach calls and the two permissions-boundary puts SERVE it and the put reads back,
//! and `ListEntitiesForPolicy` reports what this account attached. What the catalog decides
//! is what can be READ of the policy itself — `GetPolicy` has no metadata to report for an
//! entry it does not carry and answers `NoSuchEntity`. The one refusal of a put is the path
//! AWS RESERVES for service-linked roles, which no identity may carry a policy from.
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

/// The path AWS reserves for the policies only a service-linked role may carry, which is
/// the one path an identity may not be given a policy from. SOURCE: the `path` of the
/// entries of `state::AWS_MANAGED_POLICIES` published there, and
/// `state::is_service_linked_role_path`.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// RULE: AWS's own managed-policy namespace (`arn:aws:iam::aws:policy/...`) is AWS's to
/// publish and not this account's state, so an ARN of that namespace names a policy that
/// EXISTS whatever this emulator's catalog of it carries: every operation that would put a
/// policy on an identity serves it — the three attach calls and the two
/// permissions-boundary puts — and the put reads back. The one refusal left is the path AWS
/// RESERVES for service-linked roles, whose policies may not be put on an identity at all
/// (HTTP 400 `PolicyNotAttachable`), which is a property of the path rather than of what the
/// catalog holds.
#[tokio::test]
async fn putting_a_policy_of_awss_namespace_on_an_identity_is_served() {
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
            let reserved = *path == SERVICE_LINKED_ROLE_PATH;

            for (action, params) in [
                (
                    "AttachUserPolicy",
                    vec![("UserName", user), ("PolicyArn", arn.as_str())],
                ),
                (
                    "AttachRolePolicy",
                    vec![("RoleName", role), ("PolicyArn", arn.as_str())],
                ),
                (
                    "AttachGroupPolicy",
                    vec![("GroupName", group), ("PolicyArn", arn.as_str())],
                ),
                (
                    "PutUserPermissionsBoundary",
                    vec![("UserName", user), ("PermissionsBoundary", arn.as_str())],
                ),
                (
                    "PutRolePermissionsBoundary",
                    vec![("RoleName", role), ("PermissionsBoundary", arn.as_str())],
                ),
            ] {
                let case = format!("{form} at {path} through {action}");
                let (status, body) = call(&router, action, &params).await;
                if reserved {
                    assert_eq!(
                        status, 400,
                        "case {case:?}: a policy of the path AWS reserves may not be put on \
                         an identity, got {status}: {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "PolicyNotAttachable",
                        "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
                        error_code(&body)
                    );
                } else {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: an ARN of AWS's namespace names a policy AWS owns, so \
                         the call is served, got {status}: {body}"
                    );
                }
            }

            // What was served reads back off the identity, and what was refused left
            // nothing on it: the attachment list and the boundary are read through the
            // operations a client reads them with.
            let (status, listed) =
                call(&router, "ListAttachedUserPolicies", &[("UserName", user)]).await;
            assert_eq!(
                status, 200,
                "case {form} at {path}: ListAttachedUserPolicies must answer 200, got \
                 {status}: {listed}"
            );
            assert_eq!(
                elements(&listed, "PolicyArn").contains(&arn),
                !reserved,
                "case {form} at {path}: the attachment of {arn:?} reads back as {:?}",
                elements(&listed, "PolicyArn")
            );
            let (status, read) = call(&router, "GetRole", &[("RoleName", role)]).await;
            assert_eq!(
                status, 200,
                "case {form} at {path}: GetRole must answer 200, got {status}: {read}"
            );
            assert_eq!(
                read.contains(arn.as_str()),
                !reserved,
                "case {form} at {path}: the boundary of {arn:?} reads back as {read}"
            );

            // Put the identities back as they were, so each row stands on its own.
            if !reserved {
                for (action, params) in [
                    (
                        "DetachUserPolicy",
                        vec![("UserName", user), ("PolicyArn", arn.as_str())],
                    ),
                    (
                        "DetachRolePolicy",
                        vec![("RoleName", role), ("PolicyArn", arn.as_str())],
                    ),
                    (
                        "DetachGroupPolicy",
                        vec![("GroupName", group), ("PolicyArn", arn.as_str())],
                    ),
                    (
                        "DeleteUserPermissionsBoundary",
                        vec![("UserName", user)],
                    ),
                    (
                        "DeleteRolePermissionsBoundary",
                        vec![("RoleName", role)],
                    ),
                ] {
                    let (status, body) = call(&router, action, &params).await;
                    assert_eq!(
                        status, 200,
                        "case {form} at {path}: {action} must undo what was put, got \
                         {status}: {body}"
                    );
                }
            }
        }
    }
}

/// RULE (the other side of the same resolution): a policy of AWS's namespace this
/// emulator's catalog does not carry EXISTS but has no content here, so what the catalog
/// decides is what can be READ of it. `GetPolicy`, which reports the policy's own
/// metadata, has nothing to report and answers the absence its family words
/// (`NoSuchEntity`), while `ListEntitiesForPolicy` — which reports what the ACCOUNT
/// attached, a fact this account does hold — is served and lists the identities carrying
/// it, none for a policy nothing here attached.
#[tokio::test]
async fn reading_a_policy_the_catalog_does_not_carry_reports_what_this_account_holds() {
    let router = router();

    for (form, name) in unpublished_names() {
        for path in PUBLISHED_PATHS {
            let arn = format!("arn:aws:iam::aws:policy{path}{name}");

            let case = format!("{form} at {path} through GetPolicy");
            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a policy whose content this emulator does not hold has \
                 nothing to report, got {status}: {body}"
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

            let case = format!("{form} at {path} through ListEntitiesForPolicy");
            let (status, body) = call(
                &router,
                "ListEntitiesForPolicy",
                &[("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: what the account attached is this account's to report, got \
                 {status}: {body}"
            );
            for member in ["UserName", "RoleName", "GroupName"] {
                assert!(
                    elements(&body, member).is_empty(),
                    "case {case:?}: nothing here attached the policy, so no {member} must be \
                     reported, got {:?}",
                    elements(&body, member)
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

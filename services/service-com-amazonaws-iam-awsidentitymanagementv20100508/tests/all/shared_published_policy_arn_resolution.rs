// SPDX-License-Identifier: CC0-1.0

//! A `PolicyArn` in AWS's OWN managed-policy namespace that the published catalog DOES carry,
//! put through every member addressed by one.
//!
//! THE RULE UNDER TEST: in `arn:aws:iam::aws:policy/...` the catalog of policies AWS publishes
//! is what resolves an ARN, and an entry's identity is the PATH it is filed under together with
//! the friendly name it is published as. The resolution is ONE
//! (`state::ComAmazonawsIamAwsidentitymanagementv20100508State::managed_policy_exists`), shared
//! by the attach calls, the permissions-boundary puts and the readers, so an ARN the catalog
//! publishes a policy at is served by EVERY one of them, and what each of them wrote is held:
//! the identity reports the attachment, and the bounded identity reports the boundary.
//!
//! The rule is covered per member elsewhere in this crate, which is why the suites are named
//! here rather than claimed to be absent: the REFUSED half member for member, over five forms of
//! an unpublished name crossed with every published path, by
//! `tests/all/unpublished_aws_managed_policy_arn.rs`, and over more ARN forms on the
//! attach-to-a-user member by `tests/all/managed_policy_arn_membership.rs`; the SERVED half by
//! `tests/all/published_policy_arns_a_toolkit_attaches.rs` (the readers, both user and role
//! attaches, the role boundary) and by `tests/all/provisioned_identity_policy_resolution.rs` (the
//! three attaches, both boundary puts, the entity reader), each over the ARNs its own concern
//! names. What this suite asserts is the part no single one of them does: that the resolution is
//! ONE — all seven members in ONE table, over the SAME four published ARNs, so a member cannot be
//! looser or stricter than its neighbours, which is exactly the shape the defect took (an attach
//! serving an ARN the readers resolved to nothing). The EXACT set of ARNs an identity accumulates,
//! and the `PermissionsBoundaryType` reported beside the boundary ARN, are asserted with it.
//!
//! The rows span what the rule generalises over: the MEMBER (the three attach calls, both
//! permissions-boundary puts, the attachment reader and the policy read) crossed with the policy
//! AWS publishes (four grants, filed at three of the paths AWS uses, published for unrelated
//! roles).
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, so what is under test is the HTTP behaviour (status, XML members) a client
//! on the socket sees. The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns and the
//! other suites in this crate share.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::role_permissions_boundary::{create_role, PERMISSIONS_BOUNDARY_TYPE};
use crate::user_lifecycle::{call, element, elements, router};

/// The path the identities of this suite are created at: the account root.
const IDENTITY_PATH: &str = "/";

/// The identities the members address. Each member addresses its own, so what a row observes is
/// its own call's effect and no other's.
const ROLE: &str = "served-resolution-role";
const USER: &str = "served-resolution-user";
const GROUP: &str = "served-resolution-group";
const BOUNDARY_ROLE: &str = "served-resolution-boundary-role";
const BOUNDARY_USER: &str = "served-resolution-boundary-user";

/// The ARNs AWS publishes policies at that this suite resolves through every member.
///
/// SOURCE: the AWS Managed Policy Reference, as the catalog (`state::AWS_MANAGED_POLICIES`)
/// carries each — asserted entry by entry below, so a row naming a policy the catalog does not
/// carry fails as a table defect rather than as a member's answer. The rows are filed at three
/// different published paths and are published for unrelated roles, so what is asserted is the
/// resolution rather than a fact about one entry. None is a policy AWS RESERVES for a
/// service-linked role (those are refused 400 `PolicyNotAttachable`, which
/// `tests/all/unpublished_aws_managed_policy_arn.rs` spans), so the served half here is about the
/// policy EXISTING.
const PUBLISHED_ARNS: &[&str] = &[
    "arn:aws:iam::aws:policy/AWSLambdaNetworkConnectorOperatorPolicy",
    "arn:aws:iam::aws:policy/AmazonS3ReadOnlyAccess",
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole",
    "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess",
];

/// One member addressed by a managed-policy ARN: the awsQuery action, the parameter the ARN
/// travels in, and the parameter naming the identity it acts on (`None` for a member whose
/// subject is the policy alone).
struct Member {
    action: &'static str,
    arn_parameter: &'static str,
    identity: Option<(&'static str, &'static str)>,
}

/// Every member of this service that resolves a managed-policy ARN before acting on it.
///
/// SOURCE: the handlers that go through the one resolution
/// (`state::ComAmazonawsIamAwsidentitymanagementv20100508State::managed_policy_exists`) and the
/// reader that resolves a policy record, each addressed as the model binds it
/// (`smithy_query(query="operation", operation="AttachRolePolicy,AttachUserPolicy,\
/// AttachGroupPolicy,PutRolePermissionsBoundary,PutUserPermissionsBoundary,\
/// ListEntitiesForPolicy,GetPolicy")`).
const MEMBERS: &[Member] = &[
    Member {
        action: "AttachRolePolicy",
        arn_parameter: "PolicyArn",
        identity: Some(("RoleName", ROLE)),
    },
    Member {
        action: "AttachUserPolicy",
        arn_parameter: "PolicyArn",
        identity: Some(("UserName", USER)),
    },
    Member {
        action: "AttachGroupPolicy",
        arn_parameter: "PolicyArn",
        identity: Some(("GroupName", GROUP)),
    },
    Member {
        action: "PutRolePermissionsBoundary",
        arn_parameter: "PermissionsBoundary",
        identity: Some(("RoleName", BOUNDARY_ROLE)),
    },
    Member {
        action: "PutUserPermissionsBoundary",
        arn_parameter: "PermissionsBoundary",
        identity: Some(("UserName", BOUNDARY_USER)),
    },
    Member {
        action: "ListEntitiesForPolicy",
        arn_parameter: "PolicyArn",
        identity: None,
    },
    Member {
        action: "GetPolicy",
        arn_parameter: "PolicyArn",
        identity: None,
    },
];

impl Member {
    /// Call this member with `policy_arn` in the parameter the member takes it in.
    async fn call(&self, router: &MultiServiceRouter, policy_arn: &str) -> (u16, String) {
        match self.identity {
            Some((parameter, name)) => {
                call(
                    router,
                    self.action,
                    &[(parameter, name), (self.arn_parameter, policy_arn)],
                )
                .await
            }
            None => call(router, self.action, &[(self.arn_parameter, policy_arn)]).await,
        }
    }
}

/// Create every identity the members address, so every answer below is about the policy ARN and
/// never about the identity.
async fn given_identities(router: &MultiServiceRouter) {
    create_role(router, ROLE, IDENTITY_PATH).await;
    create_role(router, BOUNDARY_ROLE, IDENTITY_PATH).await;
    for (action, parameter, name) in [
        ("CreateUser", "UserName", USER),
        ("CreateUser", "UserName", BOUNDARY_USER),
        ("CreateGroup", "GroupName", GROUP),
    ] {
        let (status, body) = call(router, action, &[(parameter, name)]).await;
        assert_eq!(
            status, 200,
            "setup {action} {name:?}: must succeed, got {status}: {body}"
        );
    }
}

/// The policy ARNs the attachment reader `action` reports for the identity it addresses.
async fn attached_arns(
    router: &MultiServiceRouter,
    action: &str,
    parameter: &str,
    name: &str,
) -> Vec<String> {
    let (status, body) = call(router, action, &[(parameter, name)]).await;
    assert_eq!(
        status, 200,
        "case {name:?}: {action} must succeed, got {status}: {body}"
    );
    let mut reported = elements(&body, "PolicyArn");
    reported.sort();
    reported
}

/// RULE: an ARN the catalog publishes a policy at resolves to that policy for EVERY member
/// addressed by one, so each serves the call — and what each wrote is held, which is what says
/// the resolution ended in state rather than in a reading of the request.
#[tokio::test]
async fn every_member_serves_an_arn_aws_publishes_a_policy_at() {
    let router = router();
    given_identities(&router).await;

    for arn in PUBLISHED_ARNS {
        // MEMBERSHIP first: the catalog is the one resolution of this namespace, so a row it
        // does not carry is a table defect rather than a member's answer.
        let entry = state::aws_managed_policy(arn)
            .unwrap_or_else(|| panic!("the catalog must carry the policy AWS publishes at {arn:?}"));
        assert_eq!(
            entry.arn(),
            *arn,
            "case {arn:?}: the entry the row resolves to must be published at this very ARN, \
             got {:?}",
            entry.arn()
        );

        for member in MEMBERS {
            let case = format!("{} with {arn}", member.action);
            let (status, body) = member.call(&router, arn).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a published ARN names a policy this member must serve, got \
                 {status}: {body}"
            );
            if member.action == "GetPolicy" {
                assert_eq!(
                    element(&body, "Arn"),
                    *arn,
                    "case {case:?}: the read must report the policy asked for, got {:?}",
                    element(&body, "Arn")
                );
            }
            // The three attaches above ran first, so what this reader resolved the ARN to is a
            // policy the role, the user and the group all carry: it reports each of them.
            if member.action == "ListEntitiesForPolicy" {
                for (tag, expected) in [
                    ("RoleName", ROLE),
                    ("UserName", USER),
                    ("GroupName", GROUP),
                ] {
                    let reported = elements(&body, tag);
                    assert!(
                        reported.iter().any(|name| name == expected),
                        "case {case:?}: the reader must relate {expected:?} to the policy it \
                         resolved, got <{tag}> {reported:?}"
                    );
                }
            }
        }

        // The boundary each put set is the one it was handed, read back through the operation a
        // client reads it with: the last published ARN put is the boundary the identity carries.
        for (action, parameter, name) in [
            ("GetRole", "RoleName", BOUNDARY_ROLE),
            ("GetUser", "UserName", BOUNDARY_USER),
        ] {
            let (status, body) = call(&router, action, &[(parameter, name)]).await;
            assert_eq!(
                status, 200,
                "case {arn:?}: {action} must succeed, got {status}: {body}"
            );
            assert_eq!(
                elements(&body, "PermissionsBoundaryArn"),
                vec![arn.to_string()],
                "case {arn:?}: {action} must report the boundary the put set, got {:?}",
                elements(&body, "PermissionsBoundaryArn")
            );
            assert_eq!(
                elements(&body, "PermissionsBoundaryType"),
                vec![PERMISSIONS_BOUNDARY_TYPE.to_string()],
                "case {arn:?}: {action} must report the one attachment type the model \
                 declares, got {:?}",
                elements(&body, "PermissionsBoundaryType")
            );
        }
    }

    // The attaches are held state too: every published ARN comes back off the identity it was
    // put on, once each, however many rows were attached to it.
    let mut expected: Vec<String> = PUBLISHED_ARNS.iter().map(|arn| arn.to_string()).collect();
    expected.sort();
    for (action, parameter, name) in [
        ("ListAttachedRolePolicies", "RoleName", ROLE),
        ("ListAttachedUserPolicies", "UserName", USER),
        ("ListAttachedGroupPolicies", "GroupName", GROUP),
    ] {
        let reported = attached_arns(&router, action, parameter, name).await;
        assert_eq!(
            reported, expected,
            "case {action:?}: the identity must report every published ARN attached to it, got \
             {reported:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The AWS-managed policies a client PROVISIONS an identity with, resolved over the
//! awsQuery wire: the grants a toolkit, a service console or another control plane of this
//! emulator names when it builds the role, user or group its work runs as.
//!
//! THE RULE UNDER TEST: an AWS-managed policy is "created and managed by AWS" and exists in
//! every account, so an ARN in AWS's own namespace that names a policy AWS PUBLISHES
//! resolves to that policy for every operation addressed by a `PolicyArn` — the readers
//! (`GetPolicy`, `GetPolicyVersion`, `ListPolicies` of AWS's own scope,
//! `ListEntitiesForPolicy`), the three attach calls and the two permissions-boundary puts —
//! whatever the account itself holds. The catalog of published policies this service carries
//! (`state::AWS_MANAGED_POLICIES`) IS that namespace's membership here, so a policy AWS
//! publishes and a client attaches has to be an entry of it: an ARN it is missing is refused
//! as the missing entity, which would leave a provisioning client unable to build an
//! identity AWS lets it build. Only an ARN AWS publishes NOTHING under is that missing
//! entity (HTTP 404 `NoSuchEntity`), and the sentence is the one each family words a
//! policy's absence in.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour (status, awsQuery error code, message, XML members) a client on the socket sees.
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns, and the catalog pager
//! is the one `tests/all/published_policy_families.rs` owns.
//!
//! The tables span what the rule generalises over: the PROVISIONING SITE the policy is
//! attached at (a deployment toolkit's roles, a query workgroup's role, an image-build
//! instance profile, a blue/green deployment role, an add-on's pod identity, a database
//! client's read-only role), the PATH the ARN spells it under, WHICH half of a per-service
//! access family it is (full access or read-only), the IDENTITY it is put on (role, user,
//! group) and the OPERATION FAMILY it is put on by (attach, permissions boundary, read) —
//! and, for the refusals, the way an ARN of the same shape fails to name a published policy.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::published_policy_families::walk_policies;
use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"cloudformation.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// One policy a client provisions an identity with.
struct Provisioned {
    /// What attaches it, which is the dimension the table spans.
    case: &'static str,
    /// The path AWS publishes it at, as its ARN spells it.
    path: &'static str,
    /// The friendly name AWS publishes it under.
    policy_name: &'static str,
}

/// The policies this suite resolves and attaches.
///
/// SOURCE: the AWS Managed Policy Reference (the per-service pages of the IAM User Guide),
/// which publishes each of these at the path and under the friendly name named here. The
/// rows are the provisioning sites a client reaches this emulator from — the roles a CDK
/// toolkit bootstrap creates, the role an Amazon Athena workgroup's work runs as, the
/// instance profile an EC2 Image Builder pipeline builds under, the role CodeDeploy shifts
/// an Amazon ECS service's traffic as, the service accounts this emulator's own Amazon EKS
/// add-on catalog recommends policies for, and the read-only half a database client's role
/// carries — so the rule is asserted across entries whose publication data differ and whose
/// names no single fixture cites.
const PROVISIONED: &[Provisioned] = &[
    Provisioned {
        case: "the read-only CloudFormation grant a deployment toolkit's action role carries",
        path: "/",
        policy_name: "AWSCloudFormationReadOnlyAccess",
    },
    Provisioned {
        case: "the full-access grant an Amazon Athena workgroup's role carries",
        path: "/",
        policy_name: "AmazonAthenaFullAccess",
    },
    Provisioned {
        case: "the instance-profile grant an EC2 Image Builder build runs under",
        path: "/",
        policy_name: "EC2InstanceProfileForImageBuilder",
    },
    Provisioned {
        case: "the deployment grant a CodeDeploy blue/green ECS deployment runs as",
        path: "/",
        policy_name: "AWSCodeDeployRoleForECS",
    },
    Provisioned {
        case: "a policy this emulator's own EKS add-on catalog recommends for a pod identity",
        path: "/",
        policy_name: "AmazonRoute53FullAccess",
    },
    Provisioned {
        case: "the read-only half of a per-service access family",
        path: "/",
        policy_name: "AmazonRDSReadOnlyAccess",
    },
    Provisioned {
        case: "a grant published under the path AWS files service roles at",
        path: "/service-role/",
        policy_name: "AWSLambdaBasicExecutionRole",
    },
];

/// Friendly names AWS publishes nothing under, spanning the forms such a name takes: one
/// spelled like a service's full-access policy, one spelled like a toolkit grant, and one
/// that is a carried name with a suffix.
const UNPUBLISHED: &[(&str, &str)] = &[
    ("a service family that does not exist", "AmazonNeverPublishedByAwsFullAccess"),
    ("a toolkit grant that does not exist", "AWSCloudFormationNoSuchAccess"),
    ("a carried name with a suffix", "AmazonAthenaFullAccess2"),
];

/// The ARN AWS publishes a managed policy under: `arn:aws:iam::aws:policy<path><name>`.
fn published_arn(path: &str, policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{path}{policy_name}")
}

/// Hold the role, user and group the rows are put on, answering nothing: the identities
/// exist, so an answer is about the policy and never about them.
async fn given_identities(router: &MultiServiceRouter, role: &str, user: &str, group: &str) {
    for (action, params) in [
        (
            "CreateRole",
            vec![
                ("RoleName", role),
                ("AssumeRolePolicyDocument", TRUST_POLICY),
            ],
        ),
        ("CreateUser", vec![("UserName", user)]),
        ("CreateGroup", vec![("GroupName", group)]),
    ] {
        let (status, body) = call(router, action, &params).await;
        assert_eq!(
            status, 200,
            "the fixture {action} must succeed, got {status}: {body}"
        );
    }
}

/// The managed policy ARNs one listing reports.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> Vec<String> {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer 200, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// RULE: a policy AWS publishes resolves through every reader of the catalog — it is
/// reported at the path and under the name its ARN spells, as attachable, and the version
/// that read names is served and discoverable in AWS's own scope.
#[tokio::test]
async fn a_published_provisioning_policy_resolves_through_every_reader() {
    let router = router();

    for row in PROVISIONED {
        let arn = published_arn(row.path, row.policy_name);
        let case = format!("{}: {arn}", row.case);

        // The catalog's membership is what the readers answer from, so the row names an
        // entry of it rather than a name this suite hopes for.
        assert_eq!(
            state::aws_managed_policy(&arn).map(|entry| entry.policy_name),
            Some(row.policy_name),
            "case {case:?}: the catalog must carry the policy AWS publishes at this ARN"
        );

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicy must serve a policy AWS publishes, got {status}: {body}"
        );
        assert_eq!(
            (
                element(&body, "Arn"),
                element(&body, "Path"),
                element(&body, "PolicyName"),
                element(&body, "IsAttachable"),
            ),
            (
                arn.clone(),
                row.path.to_string(),
                row.policy_name.to_string(),
                "true".to_string(),
            ),
            "case {case:?}: expected the identity the ARN spells, published as attachable, \
             got {body}"
        );

        let default_version = element(&body, "DefaultVersionId");
        let (status, version) = call(
            &router,
            "GetPolicyVersion",
            &[
                ("PolicyArn", arn.as_str()),
                ("VersionId", default_version.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicyVersion must serve the version {default_version:?} \
             GetPolicy named, got {status}: {version}"
        );
        assert_eq!(
            element(&version, "IsDefaultVersion"),
            "true",
            "case {case:?}: the version GetPolicy named is the default one, got {version}"
        );

        // Discoverable and not merely addressable: the enumeration of AWS's own scope
        // reports it too, walked through the one pager this crate walks the catalog with.
        let enumerated = walk_policies(&router, &case, &[("Scope", "AWS")], "Arn").await;
        assert!(
            enumerated.contains(&arn),
            "case {case:?}: ListPolicies(Scope=AWS) must report a policy AWS publishes"
        );

        // A read changes nothing a later caller sees: the second read is the first.
        let (repeat_status, repeat) =
            call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            (repeat_status, element(&repeat, "PolicyId")),
            (200, element(&body, "PolicyId")),
            "case {case:?}: a read must report the policy the read before it did"
        );
    }
}

/// RULE, on the writes: a policy AWS publishes can be put on an identity by every operation
/// that puts one — the three attach calls and the two permissions-boundary puts — and each
/// identity's own reader reports it, so a client that resolved the ARN can go on to
/// provision with it.
#[tokio::test]
async fn a_published_provisioning_policy_goes_on_to_every_identity() {
    let router = router();
    let (role, user, group) = ("ProvisionedRole", "ProvisionedUser", "ProvisionedGroup");
    given_identities(&router, role, user, group).await;

    for row in PROVISIONED {
        let arn = published_arn(row.path, row.policy_name);
        let case = format!("{}: {arn}", row.case);

        for (action, params, reader, reader_params) in [
            (
                "AttachRolePolicy",
                vec![("RoleName", role), ("PolicyArn", arn.as_str())],
                "ListAttachedRolePolicies",
                vec![("RoleName", role)],
            ),
            (
                "AttachUserPolicy",
                vec![("UserName", user), ("PolicyArn", arn.as_str())],
                "ListAttachedUserPolicies",
                vec![("UserName", user)],
            ),
            (
                "AttachGroupPolicy",
                vec![("GroupName", group), ("PolicyArn", arn.as_str())],
                "ListAttachedGroupPolicies",
                vec![("GroupName", group)],
            ),
        ] {
            let (status, body) = call(&router, action, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} must serve a policy AWS publishes, got {status}: \
                 {body}"
            );
            let held = listed(&router, &case, reader, &reader_params).await;
            assert!(
                held.contains(&arn),
                "case {case:?}: {reader} must report the policy {action} put on the identity, \
                 got {held:?}"
            );
        }

        // The policy itself reports what it is attached to now, which is the other side of
        // the same attachment.
        let (status, entities) = call(
            &router,
            "ListEntitiesForPolicy",
            &[("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListEntitiesForPolicy must serve a published policy, got {status}: \
             {entities}"
        );
        assert!(
            elements(&entities, "RoleName").contains(&role.to_string()),
            "case {case:?}: the policy must report the role holding it, got {entities}"
        );

        // The two permissions-boundary puts take the same ARN, and the identity's own read
        // reports the boundary it now carries.
        for (action, params, reader, reader_params, member) in [
            (
                "PutRolePermissionsBoundary",
                vec![("RoleName", role), ("PermissionsBoundary", arn.as_str())],
                "GetRole",
                vec![("RoleName", role)],
                "PermissionsBoundaryArn",
            ),
            (
                "PutUserPermissionsBoundary",
                vec![("UserName", user), ("PermissionsBoundary", arn.as_str())],
                "GetUser",
                vec![("UserName", user)],
                "PermissionsBoundaryArn",
            ),
        ] {
            let (status, body) = call(&router, action, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} must serve a policy AWS publishes, got {status}: \
                 {body}"
            );
            let (status, read) = call(&router, reader, &reader_params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {reader} must answer 200, got {status}: {read}"
            );
            assert_eq!(
                element(&read, member),
                arn,
                "case {case:?}: {reader} must report the boundary {action} put on the \
                 identity, got {read}"
            );
        }
    }
}

/// RULE (the other half): the catalog is what this emulator knows AWS's namespace holds, so an
/// ARN of the same shape whose name it carries no entry for resolves to nothing and every one
/// of those operations refuses it as the missing entity — nothing is attached and no boundary
/// is set — which is the same answer a read of the POLICY itself gives.
#[tokio::test]
async fn an_arn_the_catalog_does_not_carry_is_refused_by_the_same_operations() {
    let router = router();
    let (role, user, group) = ("UnpublishedRole", "UnpublishedUser", "UnpublishedGroup");
    given_identities(&router, role, user, group).await;

    for (form, policy_name) in UNPUBLISHED {
        for path in ["/", "/service-role/"] {
            let arn = published_arn(path, policy_name);
            let case = format!("{form} at {path}: {arn}");
            assert!(
                state::aws_managed_policy(&arn).is_none(),
                "case {case:?}: the row must name no catalog entry"
            );

            for (action, params, message) in [
                (
                    "AttachRolePolicy",
                    vec![("RoleName", role), ("PolicyArn", arn.as_str())],
                    format!("Policy {arn} does not exist or is not attachable."),
                ),
                (
                    "AttachUserPolicy",
                    vec![("UserName", user), ("PolicyArn", arn.as_str())],
                    format!("Policy {arn} does not exist or is not attachable."),
                ),
                (
                    "AttachGroupPolicy",
                    vec![("GroupName", group), ("PolicyArn", arn.as_str())],
                    format!("Policy {arn} does not exist or is not attachable."),
                ),
                (
                    "PutRolePermissionsBoundary",
                    vec![("RoleName", role), ("PermissionsBoundary", arn.as_str())],
                    format!("Scope ARN: {arn} does not exist or is not attachable."),
                ),
                (
                    "PutUserPermissionsBoundary",
                    vec![("UserName", user), ("PermissionsBoundary", arn.as_str())],
                    format!("Scope ARN: {arn} does not exist or is not attachable."),
                ),
            ] {
                let (status, body) = call(&router, action, &params).await;
                assert_eq!(
                    status, 404,
                    "case {case:?} through {action}: an ARN AWS publishes no policy under \
                     names nothing, so the call is refused, got {status}: {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "NoSuchEntity",
                    "case {case:?} through {action}: expected NoSuchEntity, got {body}"
                );
                assert_eq!(
                    element(&body, "Message"),
                    message,
                    "case {case:?} through {action}: expected {message:?}, got {:?}",
                    element(&body, "Message")
                );
            }

            // A read of the POLICY itself answers the same absence.
            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 404,
                "case {case:?} through GetPolicy: the catalog carries no policy under this \
                 ARN, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "NoSuchEntity",
                "case {case:?} through GetPolicy: expected NoSuchEntity, got {body}"
            );
        }
    }

    // Every call above was refused, so nothing was put on any identity — read back through
    // the operations a client reads them with.
    let last = published_arn("/service-role/", UNPUBLISHED[UNPUBLISHED.len() - 1].1);
    for (action, params) in [
        ("ListAttachedRolePolicies", vec![("RoleName", role)]),
        ("ListAttachedUserPolicies", vec![("UserName", user)]),
        ("ListAttachedGroupPolicies", vec![("GroupName", group)]),
        ("GetRole", vec![("RoleName", role)]),
        ("GetUser", vec![("UserName", user)]),
    ] {
        let (status, body) = call(&router, action, &params).await;
        assert_eq!(
            status, 200,
            "the reader {action} must answer 200, got {status}: {body}"
        );
        assert!(
            !body.contains(last.as_str()),
            "a refused call writes nothing, so {action} must not report {last:?}, got {body}"
        );
    }
}

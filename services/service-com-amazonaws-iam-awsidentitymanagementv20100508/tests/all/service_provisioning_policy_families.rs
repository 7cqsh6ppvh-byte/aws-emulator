// SPDX-License-Identifier: CC0-1.0

//! The managed-policy FAMILY a client provisions an AWS service's own identities from, read
//! and attached out of AWS's namespace (`arn:aws:iam::aws:policy/...`).
//!
//! THE RULE UNDER TEST: a policy AWS publishes in that namespace exists in every account, so
//! the whole family a service publishes — the grants a client puts on the instance profile
//! and on the service role before it can use that service at all — resolves by the ARN AWS
//! publishes it at: `GetPolicy` and `GetPolicyVersion` report it, and `AttachRolePolicy`
//! puts it on a role unless AWS files it under the path it RESERVES for a service-linked
//! role. A member the catalog is missing is not merely unreadable: a client cannot build the
//! identity the service needs, because the attachment is refused as an entity that does not
//! exist.
//!
//! The same resolution decides the two negatives: a friendly name the catalog carries names
//! ONE policy, so that name under any other published path names nothing, and a name the
//! catalog carries no entry for names nothing at any path — both refused HTTP 404
//! `NoSuchEntity` in the sentence the family words that absence in.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the
//! HTTP behaviour (status, awsQuery error code, message, XML members) a client on the socket
//! sees. The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns and the other
//! suites in this crate share.
//!
//! The table spans what the rule generalises over: the SERVICE whose family is being
//! provisioned (Elastic Beanstalk, and three other services' provisioning policies, so the
//! rule is not a fact about one of them), the PATH AWS files each member under (the account
//! root, `/service-role/`, and the `/aws-service-role/` path it reserves), the ROLE the
//! member goes on (an instance profile's role or the service's own role), and the form of an
//! ARN that names no policy.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::role_permissions_boundary::create_role;
use crate::user_lifecycle::{call, element, elements, error_code, router};

/// The path the roles of this suite are created at: the account root.
const ROLE_PATH: &str = "/";

/// The paths AWS publishes managed policies under, as the catalog carries them. SOURCE: the
/// `path` of the entries of `state::AWS_MANAGED_POLICIES`.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// The path AWS reserves for the service-linked role a policy was written for, so a policy
/// filed under it goes on no role of an account's own. SOURCE: the `/aws-service-role/`
/// family of `state::AWS_MANAGED_POLICIES`, whose reservation
/// `AwsManagedPolicy::is_reserved_for_service_linked_role` reports.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// One member of a service's provisioning family: the path AWS files it under and the
/// friendly name it publishes it as, which together are the ARN a client addresses it by.
struct FamilyMember {
    /// The service whose identities this policy is part of provisioning, for the case label.
    service: &'static str,
    path: &'static str,
    policy_name: &'static str,
}

impl FamilyMember {
    /// The ARN AWS publishes this member at.
    fn arn(&self) -> String {
        format!("arn:aws:iam::aws:policy{}{}", self.path, self.policy_name)
    }

    /// Whether AWS reserves it for the service-linked role it was written for, so no role of
    /// this account may carry it.
    fn is_reserved(&self) -> bool {
        self.path == SERVICE_LINKED_ROLE_PATH
    }

    /// The label every assertion about this row names.
    fn case(&self) -> String {
        format!("{} {} at {}", self.service, self.policy_name, self.path)
    }
}

/// The provisioning families this suite walks.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path named
/// here, and each service's own user guide for which of them an identity is provisioned
/// with — for Elastic Beanstalk, the instance-profile policies (the web and worker tier
/// grants and the multi-container Docker one), the customer-side half of managed platform
/// updates and the read-only grant published with them, beside the service-role and
/// service-linked-role policies of the same family. The other three services' rows are
/// provisioning policies no Elastic Beanstalk flow names, so the rule is asserted away from
/// the family this suite was added for as well as on it.
fn families() -> Vec<FamilyMember> {
    vec![
        // Elastic Beanstalk: what a client attaches before it launches an environment.
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/",
            policy_name: "AWSElasticBeanstalkWebTier",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/",
            policy_name: "AWSElasticBeanstalkWorkerTier",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/",
            policy_name: "AWSElasticBeanstalkMulticontainerDocker",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/",
            policy_name: "AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/",
            policy_name: "AWSElasticBeanstalkReadOnly",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/service-role/",
            policy_name: "AWSElasticBeanstalkEnhancedHealth",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: "/service-role/",
            policy_name: "AWSElasticBeanstalkService",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: SERVICE_LINKED_ROLE_PATH,
            policy_name: "AWSElasticBeanstalkServiceRolePolicy",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: SERVICE_LINKED_ROLE_PATH,
            policy_name: "AWSElasticBeanstalkMaintenance",
        },
        FamilyMember {
            service: "Elastic Beanstalk",
            path: SERVICE_LINKED_ROLE_PATH,
            policy_name: "AWSElasticBeanstalkManagedUpdatesServiceRolePolicy",
        },
        // Amazon EMR: the instance-profile grant and the service role of a cluster.
        FamilyMember {
            service: "Amazon EMR",
            path: "/service-role/",
            policy_name: "AmazonElasticMapReduceforEC2Role",
        },
        FamilyMember {
            service: "Amazon EMR",
            path: "/service-role/",
            policy_name: "AmazonElasticMapReduceRole",
        },
        // Amazon CloudWatch: the grant an instance profile carries to report metrics and
        // logs from the instance, published at the account root.
        FamilyMember {
            service: "Amazon CloudWatch",
            path: "/",
            policy_name: "CloudWatchAgentServerPolicy",
        },
        // AWS Lambda: the execution role's grant, and the service-linked-role policy of the
        // load balancer a function sits behind.
        FamilyMember {
            service: "AWS Lambda",
            path: "/service-role/",
            policy_name: "AWSLambdaBasicExecutionRole",
        },
        FamilyMember {
            service: "Elastic Load Balancing",
            path: SERVICE_LINKED_ROLE_PATH,
            policy_name: "AWSElasticLoadBalancingServiceRolePolicy",
        },
    ]
}

/// IAM's `NoSuchEntityException` message for a READ of a policy it holds nothing under.
fn not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// The policy ARNs `ListAttachedRolePolicies` reports for `role_name`.
async fn attached_arns(router: &MultiServiceRouter, role_name: &str) -> Vec<String> {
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

/// RULE: every member of a service's published provisioning family resolves by the ARN AWS
/// publishes it at — the catalog carries it at that path and under that name, `GetPolicy`
/// reports the same identity, and `GetPolicyVersion` serves the version the read named as
/// the default.
#[tokio::test]
async fn every_published_family_member_resolves_by_its_arn() {
    let router = router();
    let rows = families();
    assert!(
        rows.len() >= 2,
        "the table must span more than one policy, got {}",
        rows.len()
    );

    for member in &rows {
        let case = member.case();
        let arn = member.arn();

        // MEMBERSHIP first: the catalog is the one resolution of this namespace, so an entry
        // it does not carry is a policy no reader and no attachment can resolve.
        let entry = state::aws_managed_policy(&arn);
        let Some(entry) = entry else {
            panic!(
                "case {case:?}: the catalog must carry the policy AWS publishes at {arn:?}, \
                 which a client cannot provision this service's identities without"
            );
        };
        assert_eq!(
            entry.path, member.path,
            "case {case:?}: expected the path AWS publishes it at, got {:?}",
            entry.path
        );
        assert_eq!(
            entry.policy_name, member.policy_name,
            "case {case:?}: expected the name AWS publishes it as, got {:?}",
            entry.policy_name
        );
        // A friendly name identifies ONE policy in AWS's namespace, so the name alone says
        // which policy an ARN means — and it resolves to this very entry.
        assert_eq!(
            state::aws_managed_policy_named(member.policy_name).map(|named| named.arn()),
            Some(arn.clone()),
            "case {case:?}: the friendly name must name this one policy"
        );

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicy must serve a published policy, got {status}: {body}"
        );
        for (tag, expected) in [
            ("Arn", arn.clone()),
            ("Path", member.path.to_string()),
            ("PolicyName", member.policy_name.to_string()),
            ("PolicyId", entry.policy_id.to_string()),
            ("IsAttachable", entry.is_attachable.to_string()),
        ] {
            let reported = element(&body, tag);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected <{tag}> {expected:?}, got {reported:?}: {body}"
            );
        }

        // The version the read names as the default is the one a client can fetch.
        let default_version = element(&body, "DefaultVersionId");
        assert_eq!(
            default_version, entry.default_version_id,
            "case {case:?}: expected the version the catalog publishes, got \
             {default_version:?}"
        );
        let (status, body) = call(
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
            "case {case:?}: GetPolicyVersion must serve the default version, got {status}: \
             {body}"
        );
        assert_eq!(
            element(&body, "VersionId"),
            default_version,
            "case {case:?}: expected the version asked for: {body}"
        );
        assert_eq!(
            element(&body, "IsDefaultVersion"),
            "true",
            "case {case:?}: the version the read named is the default one: {body}"
        );
    }
}

/// RULE: a published family member a client provisions an identity WITH goes onto a role by
/// that ARN and is reported as attached afterwards — unless AWS files it under the path it
/// reserves for a service-linked role, which no role of the account may carry.
#[tokio::test]
async fn a_published_family_member_goes_onto_the_role_it_provisions() {
    let router = router();

    for (index, member) in families().iter().enumerate() {
        let case = member.case();
        let arn = member.arn();
        // One role per row, so what a row observes is its own attachment and no other's.
        let role_name = format!("provisioned-role-{index}");
        create_role(&router, &role_name, ROLE_PATH).await;

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
        )
        .await;
        if member.is_reserved() {
            assert_eq!(
                status, 400,
                "case {case:?}: a policy AWS reserves for its service-linked role must be \
                 refused, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "PolicyNotAttachable",
                "case {case:?}: expected the reservation's modelled code, got {:?}: {body}",
                error_code(&body)
            );
            assert!(
                !attached_arns(&router, &role_name).await.contains(&arn),
                "case {case:?}: a refused attach must record nothing on the role"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: attaching a published policy must succeed, got {status}: {body}"
        );
        let attached = attached_arns(&router, &role_name).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the role must report the attachment it was given, got {attached:?}"
        );

        // And it comes off again, so the attachment is held state rather than a reading of
        // the request.
        let (status, body) = call(
            &router,
            "DetachRolePolicy",
            &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DetachRolePolicy must succeed, got {status}: {body}"
        );
        let attached = attached_arns(&router, &role_name).await;
        assert!(
            attached.is_empty(),
            "case {case:?}: the detach must leave the role carrying nothing, got {attached:?}"
        );
    }
}

/// RULE: the catalog's published ARN is what a READ of the policy resolves — a family
/// member's friendly name under any OTHER published path, and a name the catalog carries no
/// entry for, have no metadata to report — while an ATTACHMENT of such an ARN is served,
/// because AWS's namespace is AWS's to publish and this catalog only samples it. The one
/// attachment refused is from the path AWS reserves for service-linked roles.
#[tokio::test]
async fn a_name_outside_its_published_arn_is_unreadable_but_attachable() {
    let router = router();
    let role_name = "unresolved-arn-role";
    create_role(&router, role_name, ROLE_PATH).await;

    for member in families() {
        // Every path AWS publishes policies at EXCEPT the one this member is published at,
        // plus a name the catalog carries no entry for at the member's own path.
        let mut unresolved: Vec<(String, String)> = PUBLISHED_PATHS
            .iter()
            .filter(|path| **path != member.path)
            .map(|path| {
                (
                    format!("{} at {path}", member.case()),
                    format!("arn:aws:iam::aws:policy{path}{}", member.policy_name),
                )
            })
            .collect();
        unresolved.push((
            format!("{} with a suffix", member.case()),
            format!("{}2", member.arn()),
        ));

        for (case, arn) in unresolved {
            assert!(
                state::aws_managed_policy(&arn).is_none(),
                "case {case:?}: the row must name no catalog entry, got {arn:?}"
            );

            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a read of an unpublished ARN must answer 404, got {status}: \
                 {body}"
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
                "case {case:?}: expected the read's own sentence, got {:?}",
                element(&body, "Message")
            );

            let (status, body) = call(
                &router,
                "AttachRolePolicy",
                &[("RoleName", role_name), ("PolicyArn", arn.as_str())],
            )
            .await;
            if arn.contains(SERVICE_LINKED_ROLE_PATH) {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a policy of the path AWS reserves may not be put on an \
                     identity, got {status}: {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "PolicyNotAttachable",
                    "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
                    error_code(&body)
                );
                continue;
            }
            assert_eq!(
                status, 200,
                "case {case:?}: an ARN of AWS's namespace names a policy AWS owns, so the \
                 attachment is served, got {status}: {body}"
            );
            assert!(
                attached_arns(&router, role_name).await.contains(&arn),
                "case {case:?}: the role must report the policy it now holds, got {:?}",
                attached_arns(&router, role_name).await
            );
            let (status, body) = call(
                &router,
                "DetachRolePolicy",
                &[("RoleName", role_name), ("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: DetachRolePolicy must undo the attachment, got {status}: {body}"
            );
        }
    }

    // Every attachment above was undone, so the role carries nothing.
    let attached = attached_arns(&router, role_name).await;
    assert!(
        attached.is_empty(),
        "the detaches must leave the role carrying nothing, got {attached:?}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The AWS-managed policy families a client attaches to the roles it provisions for a managed
//! estate — AWS Backup for Amazon S3, Amazon Data Firehose, Amazon S3 Tables, Amazon DataZone,
//! Amazon Bedrock AgentCore, Amazon ECS managed instances and Express Gateway, and an Amazon EKS
//! cluster whose compute EKS manages — driven end to end over the awsQuery wire.
//!
//! RULE: an ARN in AWS's own managed-policy namespace (`arn:aws:iam::aws:policy/<path><name>`)
//! that names a policy AWS publishes resolves to that policy, so an attach of it answers HTTP
//! 200 and the attachment reads back off the identity and off `GetPolicy`; only an ARN of that
//! namespace naming a policy AWS publishes NOTHING under — a name it publishes nowhere, or a
//! published name under a path AWS does not file it at — is the missing entity
//! `NoSuchEntityException` names (HTTP 404, awsQuery code `NoSuchEntity`, the sentence
//! `Policy <PolicyArn> does not exist or is not attachable.`), and such a refusal attaches
//! nothing.
//!
//! Why it matters: a published, attachable ARN reported as nonexistent fails a correct template
//! or bootstrap script with an error that reads as a typo in the caller's ARN, and the identity
//! the caller meant to grant is never granted anything.
//!
//! The rows differ along what the rule generalises over: the service family a policy belongs to,
//! the PATH AWS files it under (the account root and the service-role path), whether this
//! project carries the policy's document, the identity kind the attach addresses (role, user and
//! group), and — for the refused half — the form of an ARN that resolves to no published policy.
//!
//! SOURCE for every path and friendly name below: the AWS Managed Policy Reference ("AWS managed
//! policies", IAM User Guide), which publishes each policy at the path and under the name this
//! table spells; the catalog (`state::AWS_MANAGED_POLICIES`) is asserted to agree.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every role an attachment case needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ecs.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The paths AWS files managed policies under, as the catalog carries them: the refusal table
/// takes each published name under every path that is NOT its own.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// One family of the reference: the service whose estate a client provisions, and the path and
/// friendly name of each policy AWS publishes for it.
struct Family {
    /// What the family grants, for the case label of every assertion about it.
    label: &'static str,
    /// The policies of the family: the path AWS files each at, and its friendly name.
    policies: &'static [(&'static str, &'static str)],
}

/// The families this suite drives, one row per service whose published policies a client of
/// this emulator attaches to a role it provisions before it calls that service at all.
const FAMILIES: &[Family] = &[
    Family {
        label: "AWS Backup for Amazon S3",
        policies: &[
            ("/", "AWSBackupServiceRolePolicyForS3Backup"),
            ("/", "AWSBackupServiceRolePolicyForS3Restore"),
        ],
    },
    Family {
        label: "Amazon Data Firehose",
        policies: &[
            ("/", "AmazonKinesisFirehoseFullAccess"),
            ("/", "AmazonKinesisFirehoseReadOnlyAccess"),
        ],
    },
    Family {
        label: "Amazon S3 Tables",
        policies: &[
            ("/", "AmazonS3TablesFullAccess"),
            ("/", "AmazonS3TablesReadOnlyAccess"),
        ],
    },
    Family {
        label: "Amazon DataZone",
        policies: &[
            ("/", "AmazonDataZoneFullAccess"),
            ("/", "AmazonDataZoneFullUserAccess"),
        ],
    },
    Family {
        label: "Amazon Bedrock AgentCore",
        policies: &[("/", "BedrockAgentCoreRuntimeInstancesOperatorRolePolicy")],
    },
    Family {
        label: "Amazon ECS managed instances",
        policies: &[
            ("/", "AmazonECSInfrastructureRolePolicyForManagedInstances"),
            ("/", "AmazonECSInstanceRolePolicyForManagedInstances"),
        ],
    },
    Family {
        // The one family of the table AWS files under the service-role path rather than at the
        // account root, which is why the path is carried per policy and not per family.
        label: "Amazon ECS Express Gateway",
        policies: &[(
            "/service-role/",
            "AmazonECSInfrastructureRoleforExpressGatewayServices",
        )],
    },
    Family {
        // The grant the infrastructure role carries that Amazon ECS creates and attaches a
        // task's Amazon EBS volume with, which AWS files under the same path.
        label: "Amazon ECS managed EBS volumes",
        policies: &[(
            "/service-role/",
            "AmazonECSInfrastructureRolePolicyForVolumes",
        )],
    },
    Family {
        label: "Amazon EKS managed compute",
        policies: &[
            // The Amazon ECR half of the node role of a cluster whose compute EKS manages.
            ("/", "AmazonEC2ContainerRegistryPullOnly"),
            ("/", "AmazonEKSBlockStoragePolicy"),
            ("/", "AmazonEKSBlockStoragePolicyV2"),
            ("/", "AmazonEKSComputePolicy"),
            ("/", "AmazonEKSLoadBalancingPolicy"),
            ("/", "AmazonEKSNetworkingPolicy"),
            ("/", "AmazonEKSWorkerNodeMinimalPolicy"),
        ],
    },
];

/// IAM's `NoSuchEntityException` sentence for a call addressed by an ARN it resolves no policy
/// under: the fixed text `Policy ` and ` does not exist or is not attachable.` around the value
/// the request supplied, spelled here rather than read from the crate because the text is what a
/// client branches on.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// The ARN AWS publishes `policy_name` at `path` under.
fn published_arn(path: &str, policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{path}{policy_name}")
}

/// Create a role, so every answer below is about the policy and never about the identity.
async fn given_role(router: &MultiServiceRouter, role_name: &str) {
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
        "case {role_name:?}: the fixture CreateRole must succeed, got {status}: {body}"
    );
}

/// The policy ARNs `ListAttachedRolePolicies` reports for `role_name`, sorted.
async fn attached_to_role(router: &MultiServiceRouter, role_name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListAttachedRolePolicies",
        &[("RoleName", role_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: ListAttachedRolePolicies must answer 200, got {status}: {body}"
    );
    let mut reported = elements(&body, "PolicyArn");
    reported.sort();
    reported
}

/// RULE, the served half: every published policy of every family attaches to a role, reads back
/// off that role, and reads back through `GetPolicy` at the path and name its ARN spells.
#[tokio::test]
async fn every_published_family_policy_attaches_to_a_role_and_reads_back() {
    let router = router();

    for family in FAMILIES {
        // One role per family, so no family's attachments reach the per-role quota and each
        // listing reports exactly the family under test.
        let role_name = format!(
            "estate-{}",
            family.label.to_ascii_lowercase().replace(' ', "-")
        );
        given_role(&router, &role_name).await;

        let mut expected: Vec<String> = Vec::new();
        for (path, policy_name) in family.policies {
            let case = format!("{} / {policy_name}", family.label);
            let arn = published_arn(path, policy_name);

            // The catalog is authoritative about WHERE AWS publishes the policy, so the entry
            // the ARN resolves to must be the one filed at the path this table spells.
            let entry = state::aws_managed_policy(&arn).unwrap_or_else(|| {
                panic!("case {case:?}: the catalog must publish {arn:?}");
            });
            assert_eq!(
                entry.path, *path,
                "case {case:?}: expected the policy at {path:?}, got {:?}",
                entry.path
            );
            assert_eq!(
                entry.arn(),
                arn,
                "case {case:?}: expected the entry's ARN to be {arn:?}, got {:?}",
                entry.arn()
            );

            let (status, body) = call(
                &router,
                "AttachRolePolicy",
                &[("RoleName", &role_name), ("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the ARN AWS publishes the policy at must attach, got {status}: \
                 {body}"
            );

            expected.push(arn.clone());
            let mut want = expected.clone();
            want.sort();
            assert_eq!(
                attached_to_role(&router, &role_name).await,
                want,
                "case {case:?}: the role must carry every ARN attached so far, once each"
            );

            // The attach resolved to a policy, which is what a read of that policy says: its
            // identity, the version it is published at, and the attachment just made.
            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a published policy must be readable, got {status}: {body}"
            );
            assert_eq!(
                element(&body, "Arn"),
                arn,
                "case {case:?}: the read must report the policy asked for, got {body}"
            );
            assert_eq!(
                element(&body, "PolicyName"),
                *policy_name,
                "case {case:?}: expected PolicyName {policy_name:?}, got {:?}",
                element(&body, "PolicyName")
            );
            assert_eq!(
                element(&body, "Path"),
                *path,
                "case {case:?}: expected Path {path:?}, got {:?}",
                element(&body, "Path")
            );
            assert_eq!(
                element(&body, "DefaultVersionId"),
                entry.default_version_id,
                "case {case:?}: expected DefaultVersionId {:?}, got {:?}",
                entry.default_version_id,
                element(&body, "DefaultVersionId")
            );
            assert_eq!(
                element(&body, "IsAttachable"),
                "true",
                "case {case:?}: AWS publishes this policy as attachable, got {body}"
            );
            assert_eq!(
                element(&body, "AttachmentCount"),
                "1",
                "case {case:?}: expected the one attachment just made, got {:?}",
                element(&body, "AttachmentCount")
            );
        }
    }
}

/// RULE, the same resolution through the OTHER identity entry points: a published policy of
/// each family attaches to a user and to a group as it does to a role, since what resolves the
/// ARN is the namespace it names and not the kind of identity it is put on.
#[tokio::test]
async fn every_published_family_policy_attaches_to_a_user_and_a_group() {
    let router = router();

    let (status, body) = call(&router, "CreateUser", &[("UserName", "estate-user")]).await;
    assert_eq!(
        status, 200,
        "the fixture CreateUser must succeed, got {status}: {body}"
    );
    let (status, body) = call(&router, "CreateGroup", &[("GroupName", "estate-group")]).await;
    assert_eq!(
        status, 200,
        "the fixture CreateGroup must succeed, got {status}: {body}"
    );

    // One policy per family — the first of each — so the per-identity quota is not the thing
    // under test while every family is still represented on both entry points.
    for family in FAMILIES {
        let (path, policy_name) = family.policies[0];
        let case = format!("{} / {policy_name}", family.label);
        let arn = published_arn(path, policy_name);

        let (status, body) = call(
            &router,
            "AttachUserPolicy",
            &[("UserName", "estate-user"), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published ARN must attach to a user, got {status}: {body}"
        );

        let (status, body) = call(
            &router,
            "AttachGroupPolicy",
            &[("GroupName", "estate-group"), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published ARN must attach to a group, got {status}: {body}"
        );
    }

    let (status, body) = call(
        &router,
        "ListAttachedUserPolicies",
        &[("UserName", "estate-user")],
    )
    .await;
    assert_eq!(
        status, 200,
        "ListAttachedUserPolicies must answer 200, got {status}: {body}"
    );
    let reported = elements(&body, "PolicyArn");
    assert_eq!(
        reported.len(),
        FAMILIES.len(),
        "the user must carry one policy per family, got {reported:?}"
    );
}

/// Every ARN of AWS's namespace this suite's refusal table spans: each published name of the
/// table under every OTHER published path, and a name AWS publishes nothing under.
fn unresolvable_arns() -> Vec<(String, String)> {
    let mut rows = vec![(
        "a name AWS publishes nothing under".to_string(),
        published_arn("/", "AmazonSimparityManagedEstateNeverPublished"),
    )];
    for family in FAMILIES {
        for (path, policy_name) in family.policies {
            for other in PUBLISHED_PATHS {
                if other == path {
                    continue;
                }
                rows.push((
                    format!("{policy_name} under {other}"),
                    published_arn(other, policy_name),
                ));
            }
        }
    }
    rows
}

/// RULE, the refused half: an ARN of AWS's namespace that resolves to no published policy — a
/// published name under a path AWS does not file it at, or a name it publishes nowhere — is
/// refused as the missing entity, and the role carries nothing.
#[tokio::test]
async fn an_arn_aws_publishes_no_policy_under_is_refused_and_attaches_nothing() {
    let router = router();
    given_role(&router, "estate-refusals").await;

    for (case, arn) in unresolvable_arns() {
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {case:?}: the row must resolve to no catalog entry, got {arn:?}"
        );

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", "estate-refusals"), ("PolicyArn", arn.as_str())],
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
            not_attachable(&arn),
            "case {case:?}: expected {:?}, got {:?}",
            not_attachable(&arn),
            element(&body, "Message")
        );
    }

    assert!(
        attached_to_role(&router, "estate-refusals").await.is_empty(),
        "every attach was refused, so the role must carry nothing"
    );
}

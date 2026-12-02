// SPDX-License-Identifier: CC0-1.0

//! The per-service FULL-ACCESS policy a client attaches to a service's execution role,
//! resolved and attached over the awsQuery wire.
//!
//! THE RULE UNDER TEST: an AWS-managed policy is "created and managed by AWS" and exists in
//! every account, so a call addressed by the ARN AWS publishes it under — a service's
//! full-access policy at the account root — RESOLVES: `GetPolicy` reports the identity that
//! ARN spells with the attachability AWS publishes for it, `AttachRolePolicy` puts it on a
//! role, and the role's own reader reports it. Only an ARN in that namespace AWS publishes
//! nothing under is the missing entity (HTTP 404 `NoSuchEntity`, `Policy <arn> does not exist
//! or is not attachable.`), so a policy a client can attach is never one a read of this
//! account reports as absent.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour (status, awsQuery error code, message, XML members) a client on the socket sees.
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns.
//!
//! The table spans what the rule generalises over: WHICH service's execution role the policy
//! is for — the policy an Amazon SageMaker role carries beside those of five other services,
//! so the rule is asserted across entries whose publication data and documents differ — and,
//! for the contrast row, an ARN of the same shape that names no published policy.

use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — the fixture role needs one to exist at all.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"sagemaker.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The path AWS publishes every policy in the table at.
const ROOT_PATH: &str = "/";

/// The full-access policies this table resolves and attaches, by the friendly name AWS
/// publishes each under at the account root.
///
/// SOURCE: the AWS Managed Policy Reference (the per-service pages of the IAM User Guide),
/// which publishes each of these at the account root as the grant that service's own console
/// and SDK helpers put on an execution role. The first row is the one a SageMaker execution
/// role carries; the rest are services whose own clients do the same, so the rule is asserted
/// past the single policy any one fixture names.
const SERVICE_FULL_ACCESS: &[&str] = &[
    "AmazonSageMakerFullAccess",
    "AmazonS3FullAccess",
    "AmazonBedrockFullAccess",
    "AmazonDynamoDBFullAccess",
    "AmazonOpenSearchServiceFullAccess",
    "AmazonSESFullAccess",
];

/// A friendly name of the same shape AWS does not publish anything under, so the contrast row
/// differs from the served ones only in whether AWS publishes the policy.
const UNPUBLISHED: &str = "AmazonNeverPublishedServiceFullAccess";

/// The ARN a published policy of the account root is addressed by.
fn published_arn(policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{ROOT_PATH}{policy_name}")
}

/// Hold the role every row attaches to.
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
        "the fixture CreateRole must succeed, got {status}: {body}"
    );
}

/// The managed policy ARNs `ListAttachedRolePolicies` reports for `role_name`.
async fn attached(router: &MultiServiceRouter, role_name: &str) -> Vec<String> {
    let (status, body) = call(router, "ListAttachedRolePolicies", &[("RoleName", role_name)]).await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: ListAttachedRolePolicies must succeed, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// RULE: a service's published full-access policy resolves by its published ARN and can be
/// attached to a role, which then reports it.
#[tokio::test]
async fn a_published_service_full_access_policy_resolves_and_attaches() {
    let router = router();
    let role_name = "ServiceExecutionRole";
    given_role(&router, role_name).await;

    for policy_name in SERVICE_FULL_ACCESS {
        let arn = published_arn(policy_name);
        let case = arn.clone();

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicy must serve a policy AWS publishes, got {status}: {body}"
        );
        assert_eq!(
            element(&body, "PolicyName"),
            *policy_name,
            "case {case:?}: expected the name the ARN spells, got {body}"
        );
        assert_eq!(
            element(&body, "Path"),
            ROOT_PATH,
            "case {case:?}: expected the path AWS publishes it at, got {body}"
        );
        assert_eq!(
            element(&body, "Arn"),
            arn,
            "case {case:?}: expected the ARN the request addressed, got {body}"
        );
        assert_eq!(
            element(&body, "IsAttachable"),
            "true",
            "case {case:?}: AWS publishes a service's full-access policy as attachable, got \
             {body}"
        );

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role_name), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: AttachRolePolicy must serve a published policy, got {status}: {body}"
        );
        let held = attached(&router, role_name).await;
        assert!(
            held.contains(&arn),
            "case {case:?}: the role must report the policy it now holds, got {held:?}"
        );
    }

    // Every row's attachment persisted, so the role holds the whole set rather than the last
    // one attached.
    let held = attached(&router, role_name).await;
    for policy_name in SERVICE_FULL_ACCESS {
        let arn = published_arn(policy_name);
        assert!(
            held.contains(&arn),
            "case {arn:?}: the role must still hold every attached policy, got {held:?}"
        );
    }
}

/// RULE (the other half): the catalog is what this emulator knows AWS's namespace holds, so an
/// ARN of the same shape it does not carry resolves to nothing — the attachment of it is
/// refused as the missing entity and the role holds nothing, which is the same answer a read of
/// the policy itself gives.
#[tokio::test]
async fn an_arn_the_catalog_does_not_carry_is_neither_attachable_nor_readable() {
    let router = router();
    let role_name = "UnpublishedPolicyRole";
    given_role(&router, role_name).await;

    let arn = published_arn(UNPUBLISHED);
    let case = arn.clone();
    let (status, body) = call(
        &router,
        "AttachRolePolicy",
        &[("RoleName", role_name), ("PolicyArn", arn.as_str())],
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
        "case {case:?}: expected the modelled NoSuchEntity, got {body}"
    );
    assert!(
        attached(&router, role_name).await.is_empty(),
        "case {case:?}: a refused attachment must leave the role holding nothing, got {:?}",
        attached(&router, role_name).await
    );

    let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
    assert_eq!(
        status, 404,
        "case {case:?}: the catalog carries no policy under this ARN, so the read has \
         nothing to report, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "NoSuchEntity",
        "case {case:?}: expected the modelled NoSuchEntity, got {body}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The published grants a client puts on the role it hands a service to OPERATE COMPUTE on
//! its behalf, read and attached out of AWS's own namespace (`arn:aws:iam::aws:policy/...`).
//!
//! THE RULE UNDER TEST: a policy AWS publishes in that namespace exists in every account, so
//! a client's call that names it by the ARN AWS publishes it at resolves — the catalog
//! carries it at that path under that name, `GetPolicy` reports that identity,
//! `GetPolicyVersion` serves the version the read names as the default, and
//! `AttachRolePolicy` puts it on a role, which then reports it. Being short of AWS's full
//! list is a gap in WHAT this emulator knows AWS publishes, closed by ADDING the entry: an
//! ARN the catalog does not carry resolves to no policy at all, so the attachment of a grant
//! AWS really publishes would be refused as an entity that does not exist and the role a
//! client provisions with it could never be built
//! (`state::ComAmazonawsIamAwsidentitymanagementv20100508State::managed_policy_exists`, the
//! ONE resolution every member taking a `PolicyArn` goes through).
//!
//! The same resolution decides the negatives: a friendly name the catalog carries names ONE
//! policy, so that name under any other published path — and a spelling the catalog carries
//! no entry for — names no policy, for a read and for an attachment alike.
//!
//! The rows span what the rule generalises over: the ROLE each grant is published for (the
//! operator role a Lambda managed-EC2 capacity provider is given, the operator role of a
//! Lambda network connector, and two execution roles a function itself runs under), the PATH
//! AWS files each under (the account root and `/service-role/`), and whether the entry
//! carries the text of its grant or only its publication.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, so what is under test is the HTTP behaviour (status, awsQuery error
//! code, message, XML members) a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns and the other suites in this crate share.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::role_permissions_boundary::create_role;
use crate::user_lifecycle::{call, element, elements, error_code, router};

/// The path the roles of this suite are created at: the account root.
const ROLE_PATH: &str = "/";

/// The paths AWS publishes managed policies under, as the catalog carries them. SOURCE: the
/// `path` of the entries of `state::AWS_MANAGED_POLICIES`.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// One published grant: the path AWS files it under and the friendly name it publishes it as,
/// which together are the ARN a client addresses it by.
struct PublishedGrant {
    /// The role this grant is published for, for the case label.
    role: &'static str,
    path: &'static str,
    policy_name: &'static str,
}

impl PublishedGrant {
    /// The ARN AWS publishes this grant at.
    fn arn(&self) -> String {
        format!("arn:aws:iam::aws:policy{}{}", self.path, self.policy_name)
    }

    /// The label every assertion about this row names.
    fn case(&self) -> String {
        format!("{} {} at {}", self.role, self.policy_name, self.path)
    }
}

/// The grants this suite walks.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path named
/// here. The first row is the operator grant a client attaches to the role it hands Lambda as
/// a managed-EC2 capacity provider's operator role; the rest are grants no capacity-provider
/// flow names, so the rule is asserted away from the row it was added for as well as on it.
const PUBLISHED_GRANTS: &[PublishedGrant] = &[
    PublishedGrant {
        role: "a managed-EC2 capacity provider's operator role",
        path: "/",
        policy_name: "AWSLambdaManagedEC2ResourceOperator",
    },
    PublishedGrant {
        role: "a network connector's operator role",
        path: "/",
        policy_name: "AWSLambdaNetworkConnectorOperatorPolicy",
    },
    PublishedGrant {
        role: "a function's own execution role",
        path: "/service-role/",
        policy_name: "AWSLambdaBasicExecutionRole",
    },
    PublishedGrant {
        role: "a VPC-attached function's execution role",
        path: "/service-role/",
        policy_name: "AWSLambdaVPCAccessExecutionRole",
    },
];

/// IAM's `NoSuchEntityException` message for a policy ARN an attachment resolves nothing
/// under: fixed text `Policy ` and ` does not exist or is not attachable.` around the ARN the
/// request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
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

/// RULE: every published grant resolves by the ARN AWS publishes it at — the catalog carries
/// it at that path under that name, and `GetPolicy` reports the same identity and publication
/// data, naming the version `GetPolicyVersion` then serves as the default.
#[tokio::test]
async fn every_published_operator_grant_resolves_by_its_arn() {
    let router = router();
    assert!(
        PUBLISHED_GRANTS.len() >= 2,
        "the table must span more than one grant, got {}",
        PUBLISHED_GRANTS.len()
    );

    for grant in PUBLISHED_GRANTS {
        let case = grant.case();
        let arn = grant.arn();

        // MEMBERSHIP first: the catalog is the one resolution of this namespace, so an entry
        // it does not carry is a policy no reader and no attachment can resolve.
        let Some(entry) = state::aws_managed_policy(&arn) else {
            panic!(
                "case {case:?}: the catalog must carry the policy AWS publishes at {arn:?}, \
                 which a client cannot provision this role without"
            );
        };
        assert_eq!(
            entry.path, grant.path,
            "case {case:?}: expected the path AWS publishes it at, got {:?}",
            entry.path
        );
        assert_eq!(
            entry.policy_name, grant.policy_name,
            "case {case:?}: expected the name AWS publishes it as, got {:?}",
            entry.policy_name
        );
        // A friendly name identifies ONE policy in AWS's namespace, so the name alone says
        // which policy an ARN means — and it resolves to this very entry.
        assert_eq!(
            state::aws_managed_policy_named(grant.policy_name).map(|named| named.arn()),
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
            ("Path", grant.path.to_string()),
            ("PolicyName", grant.policy_name.to_string()),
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
            "case {case:?}: expected the version the catalog publishes, got {default_version:?}"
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
            element(&body, "IsDefaultVersion"),
            "true",
            "case {case:?}: the version the read named is the default one: {body}"
        );
    }
}

/// RULE: a published grant a client provisions a role WITH goes onto that role by its ARN, is
/// reported as attached afterwards, and comes off again — so the attachment is held state and
/// not a reading of the request.
#[tokio::test]
async fn a_published_operator_grant_goes_onto_the_role_it_provisions() {
    let router = router();

    for (index, grant) in PUBLISHED_GRANTS.iter().enumerate() {
        let case = grant.case();
        let arn = grant.arn();
        // One role per row, so what a row observes is its own attachment and no other's.
        let role_name = format!("compute-operator-role-{index}");
        create_role(&router, &role_name, ROLE_PATH).await;

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: attaching a published grant must succeed, got {status}: {body}"
        );
        let attached = attached_arns(&router, &role_name).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the role must report the attachment it was given, got {attached:?}"
        );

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

/// RULE: the resolution is the published ARN and nothing looser, for a READ and for an
/// ATTACHMENT alike — a grant's friendly name under any OTHER published path, and a spelling
/// the catalog carries no entry for, name no policy.
#[tokio::test]
async fn a_name_outside_its_published_arn_names_no_operator_grant() {
    let router = router();

    for (ordinal, grant) in PUBLISHED_GRANTS.iter().enumerate() {
        // One role per grant, so what each row's refusal leaves behind is read on a role of
        // its own.
        let role_name = format!("compute-operator-unresolved-{ordinal}");
        create_role(&router, &role_name, ROLE_PATH).await;

        // Every path AWS publishes policies at EXCEPT the one this grant is published at,
        // plus two spellings of its name the catalog carries no entry for at its own path.
        let mut unresolved: Vec<(String, String)> = PUBLISHED_PATHS
            .iter()
            .filter(|path| **path != grant.path)
            .map(|path| {
                (
                    format!("{} at {path}", grant.case()),
                    format!("arn:aws:iam::aws:policy{path}{}", grant.policy_name),
                )
            })
            .collect();
        unresolved.push((
            format!("{} with a suffix", grant.case()),
            format!("{}2", grant.arn()),
        ));
        unresolved.push((
            format!("{} without its last character", grant.case()),
            grant.arn()[..grant.arn().len() - 1].to_string(),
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
                &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?}: an attachment of an unpublished ARN must answer 404, got \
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
                "case {case:?}: expected the attachment's own sentence, got {:?}",
                element(&body, "Message")
            );
        }

        // Every call above was refused, so the role carries nothing.
        let attached = attached_arns(&router, &role_name).await;
        assert!(
            attached.is_empty(),
            "case {:?}: a refused attach must record nothing on the role, got {attached:?}",
            grant.case()
        );
    }
}

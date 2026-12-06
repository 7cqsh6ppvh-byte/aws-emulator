// SPDX-License-Identifier: CC0-1.0

//! A managed-policy ARN of AWS's OWN namespace, read and written through the WHOLE family of
//! members that take a `PolicyArn`, end to end over the awsQuery wire.
//!
//! RULE: an operation addressed by a `PolicyArn` resolves that ARN before it does anything with
//! the policy, and in AWS's own namespace (`arn:aws:iam::aws:policy<path><name>`) what resolves
//! it is the catalog of policies AWS publishes (`state::AWS_MANAGED_POLICIES`) — so EVERY member
//! taking such an ARN serves a published policy: the version reads (`GetPolicyVersion` of the
//! version `GetPolicy` reports as the default, and `ListPolicyVersions`), the attachment family
//! over each identity kind (`AttachGroupPolicy`/`DetachGroupPolicy` beside the role and user
//! attaches) and the relation report (`ListEntitiesForPolicy`, and the `AttachmentCount` the same
//! relations are counted into). `NoSuchEntityException` (HTTP 404, awsQuery code `NoSuchEntity`)
//! stays reserved for an ARN of that namespace which resolves to NO published policy, and each
//! family keeps its own sentence.
//!
//! Why it matters: a deploying toolkit's bootstrap creates its roles by naming such ARNs, so one
//! member of that family which cannot resolve a published grant stops a whole environment from
//! being provisioned — and a member that answers for an ARN resolving to nothing would report a
//! grant no read of the account can see.
//!
//! What this adds to its siblings: `published_policy_arns_a_toolkit_attaches.rs` drives the same
//! grant set through `GetPolicy`, the role and user attaches and the permissions-boundary put, and
//! `managed_policy_arn_membership.rs` drives the user attach; neither reads a published policy's
//! VERSIONS, attaches one to a GROUP, detaches it again, or checks that the relation shows up in
//! `ListEntitiesForPolicy` and in the policy's own `AttachmentCount`. `entities_for_policy.rs`
//! relates roles only, to one published policy.
//!
//! The rows differ along what the rule generalises over: the path AWS files the policy under (the
//! account root, `/service-role/`, `/job-function/`), the access family its name belongs to
//! (a service's read-only grant, the account-wide read-only grant, a service-role execution
//! grant, a job function), which MEMBER names the ARN, and — for the refused half — the form of a
//! name AWS publishes nothing under and the path it is spelled at.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns and the other suites in this crate share.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist at all.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"cloudformation.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// One published grant, as the `(path, friendly name)` its ARN spells.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path named here.
/// They are the grants a deployment toolkit's bootstrap roles name — the CloudFormation read-only
/// grant its deployment role carries and the account-wide read-only grant its lookup role carries
/// — beside a `/service-role/` execution grant and a `/job-function/` entry, so the rows span the
/// path depth and the access family as well as the name.
const PUBLISHED_GRANTS: &[(&str, &str)] = &[
    ("/", "AWSCloudFormationReadOnlyAccess"),
    ("/", "ReadOnlyAccess"),
    ("/service-role/", "AWSLambdaBasicExecutionRole"),
    ("/job-function/", "ViewOnlyAccess"),
];

/// Friendly names in AWS's own namespace that AWS publishes no policy under, for the refused half.
///
/// SOURCE: names chosen to be absent from the AWS Managed Policy Reference — one reading like a
/// member of the published CloudFormation family, one that is plainly nobody's policy — spelled at
/// two of the paths AWS does publish policies at.
const UNPUBLISHED_GRANTS: &[(&str, &str)] = &[
    ("/", "AWSCloudFormationNoSuchAccess"),
    ("/service-role/", "Sim2realNotAPublishedGrant"),
];

/// A version identifier the refused half asks for: a value `policyVersionIdType` admits
/// (`^v[1-9][0-9]*(\.[A-Za-z0-9-]*)?$`), so what the refusal is about is the absent policy and
/// never the form of the member.
const SOME_VERSION_ID: &str = "v1";

/// The ARN AWS publishes a managed policy under: `arn:aws:iam::aws:policy<path><name>`.
fn published_arn(path: &str, policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{path}{policy_name}")
}

/// IAM's `NoSuchEntityException` sentence for a member of the policy-ATTACHMENT family addressed
/// by an ARN it resolves no policy under: the fixed text `Policy ` and ` does not exist or is not
/// attachable.` around the value the request supplied.
///
/// Spelled here rather than read from the crate, because the text is what a client branches on.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// The same refusal for a request addressed to one VERSION of such a policy: the fixed text
/// `Policy `, ` version ` and ` does not exist or is not attachable.` around the two values the
/// request supplied.
fn version_not_attachable(policy_arn: &str, version_id: &str) -> String {
    format!("Policy {policy_arn} version {version_id} does not exist or is not attachable.")
}

/// Create the group `name`, which every group attachment needs.
async fn create_group(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(router, "CreateGroup", &[("GroupName", name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreateGroup must succeed, got {status}: {body}"
    );
}

/// Create the role `name`, which the relation report needs a role for.
async fn create_role(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreateRole must succeed, got {status}: {body}"
    );
}

/// Create the user `name`, which the relation report needs a user for.
async fn create_user(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(router, "CreateUser", &[("UserName", name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreateUser must succeed, got {status}: {body}"
    );
}

/// `GetPolicy` for `arn`, asserted served, answered with its body.
async fn get_policy(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let (status, body) = call(router, "GetPolicy", &[("PolicyArn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPolicy must serve a published policy, got {status}: {body}"
    );
    body
}

/// How many identities the policy `arn` is attached to, as the policy's own report of it.
async fn attachment_count(router: &MultiServiceRouter, case: &str, arn: &str) -> i64 {
    let body = get_policy(router, case, arn).await;
    let reported = element(&body, "AttachmentCount");
    reported
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: AttachmentCount must be a number: {reported:?}"))
}

/// The `(PolicyName, PolicyArn)` pairs an attached-policy listing reports, in document order.
fn attached(body: &str) -> Vec<(String, String)> {
    let names = elements(body, "PolicyName");
    let arns = elements(body, "PolicyArn");
    assert_eq!(
        names.len(),
        arns.len(),
        "every attached policy must carry both members: {body}"
    );
    names.into_iter().zip(arns).collect()
}

/// RULE: a published grant's VERSIONS are readable through the members addressed by its ARN — the
/// version `GetPolicy` names as the default is the one `GetPolicyVersion` serves and the one
/// `ListPolicyVersions` reports in force — because all three resolve the ARN through the same
/// published namespace.
#[tokio::test]
async fn a_published_grants_versions_read_back_through_every_member_that_names_its_arn() {
    let router = router();

    for (path, policy_name) in PUBLISHED_GRANTS {
        let arn = published_arn(path, policy_name);
        let case = arn.clone();

        // The catalog is this emulator's statement of the namespace's membership, and what every
        // resolution of a `PolicyArn` answers from.
        assert!(
            state::aws_managed_policy(&arn).is_some(),
            "case {case:?}: the published catalog must carry this policy"
        );

        let described = get_policy(&router, &case, &arn).await;
        let default_version = element(&described, "DefaultVersionId");
        assert_eq!(
            element(&described, "IsAttachable"),
            "true",
            "case {case:?}: a published policy is reported attachable, got {described}"
        );

        let (status, version) = call(
            &router,
            "GetPolicyVersion",
            &[("PolicyArn", arn.as_str()), ("VersionId", &default_version)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicyVersion must serve the default version of a published \
             policy, got {status}: {version}"
        );
        let reported = element(&version, "VersionId");
        assert_eq!(
            reported, default_version,
            "case {case:?}: expected the version {default_version:?} the policy names as its \
             default, got {reported:?}"
        );
        let reported = element(&version, "IsDefaultVersion");
        assert_eq!(
            reported, "true",
            "case {case:?}: the version a policy names as its default is flagged so, got \
             {reported:?}: {version}"
        );

        let (status, listed) =
            call(&router, "ListPolicyVersions", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListPolicyVersions must serve a published policy, got {status}: \
             {listed}"
        );
        let reported = elements(&listed, "VersionId");
        assert!(
            reported.contains(&default_version),
            "case {case:?}: expected the listing to report the default version \
             {default_version:?}, got {reported:?}"
        );
        let flagged: Vec<String> = reported
            .iter()
            .zip(elements(&listed, "IsDefaultVersion"))
            .filter(|(_, is_default)| is_default == "true")
            .map(|(version_id, _)| version_id.clone())
            .collect();
        assert_eq!(
            flagged,
            vec![default_version.clone()],
            "case {case:?}: exactly the default version is flagged in force, got {flagged:?}: \
             {listed}"
        );

        // A read must not change what a later caller sees.
        let again = get_policy(&router, &case, &arn).await;
        assert_eq!(
            element(&again, "DefaultVersionId"),
            default_version,
            "case {case:?}: a read changed which version the next caller is served: {again}"
        );
    }
}

/// RULE: the attachment family resolves a published ARN whichever identity kind it addresses, so
/// the grant goes on a group as it does on a role and a user, the policy's own `AttachmentCount`
/// counts each of those relations, `ListEntitiesForPolicy` reports them, and the detach takes
/// exactly the one relation away.
#[tokio::test]
async fn a_published_grant_attaches_to_every_identity_kind_and_is_reported_as_related() {
    let router = router();

    for (index, (path, policy_name)) in PUBLISHED_GRANTS.iter().enumerate() {
        let arn = published_arn(path, policy_name);
        let case = arn.clone();
        let group_name = format!("toolkit-grant-group-{index}");
        let role_name = format!("toolkit-grant-role-{index}");
        let user_name = format!("toolkit-grant-user-{index}");
        create_group(&router, &case, &group_name).await;
        create_role(&router, &case, &role_name).await;
        create_user(&router, &case, &user_name).await;

        // The count the account's own relations make it, before this fixture relates anything.
        let baseline = attachment_count(&router, &case, &arn).await;

        for (operation, identity_member, identity) in [
            ("AttachGroupPolicy", "GroupName", group_name.as_str()),
            ("AttachRolePolicy", "RoleName", role_name.as_str()),
            ("AttachUserPolicy", "UserName", user_name.as_str()),
        ] {
            let (status, body) = call(
                &router,
                operation,
                &[(identity_member, identity), ("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: {operation} must accept a published policy, got {status}: {body}"
            );
        }

        // The group's own listing: the one identity kind the sibling suites do not attach to.
        let (status, listed) = call(
            &router,
            "ListAttachedGroupPolicies",
            &[("GroupName", group_name.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAttachedGroupPolicies must succeed, got {status}: {listed}"
        );
        let expected = vec![((*policy_name).to_string(), arn.clone())];
        let reported = attached(&listed);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the group to carry {expected:?}, got {reported:?}"
        );

        // The policy's own count of what it is attached to, derived from those relations.
        let counted = attachment_count(&router, &case, &arn).await;
        assert_eq!(
            counted,
            baseline + 3,
            "case {case:?}: expected the three new relations to be counted (baseline \
             {baseline}), got {counted}"
        );

        // And the relation report, which resolves the same ARN through the same namespace.
        let (status, related) = call(
            &router,
            "ListEntitiesForPolicy",
            &[("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListEntitiesForPolicy must serve a published policy, got {status}: \
             {related}"
        );
        for (member, expected) in [
            ("GroupName", group_name.as_str()),
            ("RoleName", role_name.as_str()),
            ("UserName", user_name.as_str()),
        ] {
            let reported = elements(&related, member);
            assert!(
                reported.contains(&expected.to_string()),
                "case {case:?}: expected <{member}> {expected:?} among the related entities, got \
                 {reported:?}"
            );
        }

        // The detach addresses the same published ARN, and takes away exactly its own relation.
        let (status, body) = call(
            &router,
            "DetachGroupPolicy",
            &[
                ("GroupName", group_name.as_str()),
                ("PolicyArn", arn.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DetachGroupPolicy must accept a published policy, got {status}: \
             {body}"
        );
        let (status, listed) = call(
            &router,
            "ListAttachedGroupPolicies",
            &[("GroupName", group_name.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAttachedGroupPolicies must succeed, got {status}: {listed}"
        );
        let reported = attached(&listed);
        assert!(
            reported.is_empty(),
            "case {case:?}: the detached group must carry nothing, got {reported:?}"
        );
        let counted = attachment_count(&router, &case, &arn).await;
        assert_eq!(
            counted,
            baseline + 2,
            "case {case:?}: expected the detach to leave two relations counted (baseline \
             {baseline}), got {counted}"
        );
        let (status, related) = call(
            &router,
            "ListEntitiesForPolicy",
            &[("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListEntitiesForPolicy must succeed, got {status}: {related}"
        );
        let reported = elements(&related, "GroupName");
        assert!(
            !reported.contains(&group_name),
            "case {case:?}: the detached group must no longer be related, got {reported:?}"
        );
        for (member, expected) in [
            ("RoleName", role_name.as_str()),
            ("UserName", user_name.as_str()),
        ] {
            let reported = elements(&related, member);
            assert!(
                reported.contains(&expected.to_string()),
                "case {case:?}: the detach must leave <{member}> {expected:?} related, got \
                 {reported:?}"
            );
        }
    }
}

/// RULE's other side: an ARN of the same namespace that resolves to no published policy is refused
/// by every one of those members as the missing entity — each in its own family's wording — and
/// nothing is attached, so the identity carries nothing afterwards.
#[tokio::test]
async fn an_arn_resolving_to_no_published_policy_is_refused_by_every_member() {
    let router = router();
    let group_name = "unresolved-grant-group";
    create_group(&router, group_name, group_name).await;

    for (path, policy_name) in UNPUBLISHED_GRANTS {
        let arn = published_arn(path, policy_name);
        let case = arn.clone();
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {case:?}: this row is about an ARN the published catalog carries no entry for"
        );

        // The version read words the absence of one VERSION of such a policy; every other member
        // here words the absence of the policy its attachment would have been made with.
        for (operation, params, expected) in [
            (
                "GetPolicyVersion",
                vec![
                    ("PolicyArn", arn.as_str()),
                    ("VersionId", SOME_VERSION_ID),
                ],
                version_not_attachable(&arn, SOME_VERSION_ID),
            ),
            (
                "ListPolicyVersions",
                vec![("PolicyArn", arn.as_str())],
                not_attachable(&arn),
            ),
            (
                "ListEntitiesForPolicy",
                vec![("PolicyArn", arn.as_str())],
                not_attachable(&arn),
            ),
            (
                "AttachGroupPolicy",
                vec![("GroupName", group_name), ("PolicyArn", arn.as_str())],
                not_attachable(&arn),
            ),
        ] {
            let (status, body) = call(&router, operation, &params).await;
            assert_eq!(
                status, 404,
                "case {case:?}: {operation} must refuse an ARN naming no published policy with \
                 404, got {status}: {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "NoSuchEntity",
                "case {case:?}: {operation} must refuse with NoSuchEntity, got {code:?}: {body}"
            );
            let message = element(&body, "Message");
            assert_eq!(
                message, expected,
                "case {case:?}: {operation} expected the message {expected:?}, got {message:?}"
            );
        }

        // And the refused attach wrote nothing.
        let (status, listed) = call(
            &router,
            "ListAttachedGroupPolicies",
            &[("GroupName", group_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAttachedGroupPolicies must succeed, got {status}: {listed}"
        );
        let reported = attached(&listed);
        assert!(
            reported.is_empty(),
            "case {case:?}: the group must carry nothing, got {reported:?}"
        );
    }
}

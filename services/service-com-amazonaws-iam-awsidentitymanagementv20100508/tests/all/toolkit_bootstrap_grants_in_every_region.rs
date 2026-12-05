// SPDX-License-Identifier: CC0-1.0

//! The AWS-managed grants a deployment toolkit's bootstrap roles carry, resolved from EVERY
//! Region a client bootstraps from, end to end over the awsQuery wire.
//!
//! RULE: a policy in AWS's own managed-policy namespace is owned by AWS rather than by a
//! Region's copy of an account — its ARN (`arn:aws:iam::aws:policy<path><name>`) carries the
//! publisher in its account segment and no Region at all — so an ARN the published catalog
//! (`state::AWS_MANAGED_POLICIES`) carries resolves to the SAME policy whichever Region a
//! request's SigV4 credential scope names: every operation addressed by a `PolicyArn` answers
//! alike in each of them (the attaches and the permissions-boundary put answer 200 and the
//! identity then lists the attachment, `GetPolicy` reports the one publication record), the
//! account state those writes reach is one global account, and only an ARN that resolves to NO
//! policy is refused — HTTP 404, awsQuery code `NoSuchEntity`, in the sentence the family it
//! was named by words that absence in — with the same wording in every Region.
//!
//! Why it matters: a client that provisions the same roles once per Region (a CDK-style
//! toolkit bootstrap) names these ARNs in every environment it bootstraps, so an ARN this
//! emulator resolves in one Region and not in another, or at all, stops the provisioning of
//! the role in that environment.
//!
//! The rows span what the rule generalises over: the REGION the request is signed for
//! (including the global endpoint's own and far ones), WHICH published grant is named (both
//! halves of the CloudFormation access family, the two account-wide grants, and entries under
//! the `/service-role/` and `/job-function/` paths, so the rows differ in path depth and in
//! publication data), the OPERATION FAMILY the ARN is named by (attach to a role, attach to a
//! user, a role's permissions boundary, a read), and — for the refused half — the FORM of an
//! ARN of the same shape that names no published policy.
//!
//! What this suite adds over `tests/all/published_policy_arns_a_toolkit_attaches.rs`, which
//! asserts the same rule for an unsigned client, is the REGION dimension of it: every call
//! here is PRESENTED AS SIGNED ([`SIGNING_KEY_ID`]), and the SigV4 credential scope that
//! header carries is the one place a request states the Region it addressed, so the rows
//! really do differ on the wire — an attachment made under one Region's scope is read back
//! under another's (IAM is one global account, not a copy per Region), and the absence of a
//! published policy is worded the same way under each of them by every family that can name
//! it.
//!
//! The awsQuery harness (`router`, `call_signed_in_region`, `element`, `elements`,
//! `error_code`) is the one `tests/all/user_lifecycle.rs` owns and every suite in this crate
//! shares.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::identity_policy_enforcement::{principal, statement};
use crate::user_lifecycle::{call_signed_in_region, element, elements, error_code, router};

/// A trust policy with a single statement — every fixture role needs one to exist at all.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"cloudformation.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The Regions a request's credential scope names: the Region IAM's one global endpoint lives
/// in, two a client commonly deploys an estate across, and one far from both.
///
/// SOURCE: Region codes of the AWS General Reference; the rule is about the ARN carrying no
/// Region, so what the rows need is Regions that differ, including the global endpoint's own.
const REGIONS: &[&str] = &["us-east-1", "us-west-2", "eu-west-1", "ap-southeast-2"];

/// The published grants a toolkit bootstrap names on the roles it creates, as
/// `(path, friendly name)`.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path named here:
/// both halves of the AWS CloudFormation access family (the read-only one a deployment action
/// role carries and the full-access one published beside it), the two account-wide grants a
/// toolkit's lookup and execution roles carry, and one entry from each of the other two paths
/// a bootstrap can name, so the rows differ in path depth as well as in name.
const BOOTSTRAP_GRANTS: &[(&str, &str)] = &[
    ("/", "AWSCloudFormationReadOnlyAccess"),
    ("/", "AWSCloudFormationFullAccess"),
    ("/", "ReadOnlyAccess"),
    ("/", "AdministratorAccess"),
    ("/service-role/", "AWSLambdaBasicExecutionRole"),
    ("/job-function/", "ViewOnlyAccess"),
];

/// Friendly names in AWS's namespace that AWS publishes no policy under, spanning the forms
/// such a name takes: one spelled like a member of the CloudFormation family, one spelled like
/// a per-service family, and a published name carrying a suffix.
///
/// SOURCE: names chosen to be absent from the AWS Managed Policy Reference.
const UNPUBLISHED_GRANTS: &[(&str, &str)] = &[
    ("/", "AWSCloudFormationNoSuchAccess"),
    ("/", "AmazonNeverPublishedByAwsFullAccess"),
    ("/", "AdministratorAccess2"),
];

/// The ARN AWS publishes a managed policy under: `arn:aws:iam::aws:policy<path><name>`.
fn published_arn(path: &str, policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{path}{policy_name}")
}

/// IAM's `NoSuchEntityException` sentence for a call addressed by an ARN it resolves no policy
/// under: the fixed text `Policy ` and ` does not exist or is not attachable.` around the value
/// the request supplied, spelled here rather than read from the crate because the text is what
/// a client branches on.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// The same sentence as [`not_attachable`] for the permissions-boundary family, which words
/// the absence about the SCOPE the request named: the fixed text `Scope ARN: ` and ` does not
/// exist or is not attachable.` around the value the request supplied.
fn scope_not_attachable(policy_arn: &str) -> String {
    format!("Scope ARN: {policy_arn} does not exist or is not attachable.")
}

/// IAM's `NoSuchEntityException` sentence for a READ of the policy resource addressed by an
/// ARN it resolves no policy under: the fixed text `Policy ` and ` was not found.` around the
/// value the request supplied — the read family's own wording of the same absence.
fn policy_not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// The IAM user every call below is signed by, and the inline grant it holds.
///
/// A signed call is what puts an `Authorization` header on the wire at all, and the SigV4
/// credential scope that header carries is the ONE place a request states the Region it
/// addressed — so signing is what makes the Region rows below differ on the wire. The key is
/// MINTED for this user by `CreateAccessKey`, so the caller the service resolves comes off the
/// header: the nameless `GetUser` probe below reports this user, which it can only do by
/// reading the credential the request presented.
///
/// IAM authorizes its own API against the caller's identity-based policies, so the user holds
/// the grant the calls under test need; that grant is a FIXTURE and not what the rows are
/// about, which is why it is one `Allow` of every action of this service.
const SIGNING_USER: &str = "toolkit-bootstrap-caller";

/// The inline policy that one `Allow` is filed under on [`SIGNING_USER`].
const SIGNING_GRANT_NAME: &str = "allow-iam";

/// Mint the key [`SIGNING_USER`] signs with, answering its access key id.
async fn given_caller(router: &MultiServiceRouter) -> String {
    principal(
        router,
        SIGNING_USER,
        SIGNING_USER,
        &[(
            SIGNING_GRANT_NAME.to_string(),
            statement("Allow", "iam:*", "*"),
        )],
    )
    .await
}

/// One awsQuery call presented as signed by `akid` with a credential scope naming `region`.
async fn call_in(
    router: &MultiServiceRouter,
    akid: &str,
    region: &str,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    call_signed_in_region(router, Some(akid), region, action, params).await
}

/// Create the role and the user one row attaches to, signed for `region`.
async fn given_identities(
    router: &MultiServiceRouter,
    akid: &str,
    case: &str,
    region: &str,
    role_name: &str,
    user_name: &str,
) {
    for (action, params) in [
        (
            "CreateRole",
            vec![
                ("RoleName", role_name),
                ("AssumeRolePolicyDocument", TRUST_POLICY),
            ],
        ),
        ("CreateUser", vec![("UserName", user_name)]),
    ] {
        let (status, body) = call_in(router, akid, region, action, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture {action} must succeed, got {status}: {body}"
        );
    }
}

/// The policy ARNs a listing of an identity's attached policies reports, signed for `region`.
async fn attached(
    router: &MultiServiceRouter,
    akid: &str,
    case: &str,
    region: &str,
    listing: &str,
    identity_member: &str,
    identity: &str,
) -> Vec<String> {
    let (status, body) =
        call_in(router, akid, region, listing, &[(identity_member, identity)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {listing} must answer 200, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// The publication record a read of one policy reports, as `(member, value)` pairs.
fn publication_record(body: &str) -> Vec<(&'static str, String)> {
    ["PolicyId", "DefaultVersionId", "CreateDate", "UpdateDate"]
        .into_iter()
        .map(|member| (member, element(body, member)))
        .collect()
}

/// RULE, the served half: an ARN the published catalog carries resolves to that policy in every
/// Region — the two attaches and the permissions-boundary put are served and read back, and the
/// read reports the one publication record whichever Region asked for it.
#[tokio::test]
async fn a_published_grant_resolves_in_every_region() {
    let router = router();
    let akid = given_caller(&router).await;

    // The credential header this suite sends is READ: the nameless `GetUser` resolves its
    // caller from the signing key alone, and it reports the user this minted key belongs to
    // under every Region's scope. A request carrying no such header names no caller at all, so
    // this is what says the credential scope the Region rows differ in travels on the wire.
    for region in REGIONS {
        let case = format!("the caller a request signed for {region} resolves to");
        let (status, body) = call_in(&router, &akid, region, "GetUser", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetUser must resolve the signing key's own user, got {status}: {body}"
        );
        let reported = element(&body, "UserName");
        assert_eq!(
            reported, SIGNING_USER,
            "case {case:?}: expected {SIGNING_USER:?}, got {reported:?}"
        );
    }

    for (grant_index, (path, policy_name)) in BOOTSTRAP_GRANTS.iter().enumerate() {
        let arn = published_arn(path, policy_name);
        // The catalog is this emulator's statement of the namespace's membership, and what
        // every resolution of a `PolicyArn` answers from.
        assert!(
            state::aws_managed_policy(&arn).is_some(),
            "case {arn:?}: the published catalog must carry this policy"
        );

        let mut records: Vec<(String, Vec<(&'static str, String)>)> = Vec::new();
        for (region_index, region) in REGIONS.iter().enumerate() {
            let case = format!("{arn} signed for {region}");
            let role_name = format!("bootstrap-role-{grant_index}-{region}");
            let user_name = format!("bootstrap-user-{grant_index}-{region}");
            given_identities(&router, &akid, &case, region, &role_name, &user_name).await;

            for (operation, identity_member, identity, listing) in [
                (
                    "AttachRolePolicy",
                    "RoleName",
                    role_name.as_str(),
                    "ListAttachedRolePolicies",
                ),
                (
                    "AttachUserPolicy",
                    "UserName",
                    user_name.as_str(),
                    "ListAttachedUserPolicies",
                ),
            ] {
                let (status, body) = call_in(
                    &router,
                    &akid,
                    region,
                    operation,
                    &[(identity_member, identity), ("PolicyArn", arn.as_str())],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: {operation} must serve a published policy, got {status}: \
                     {body}"
                );
                let reported = attached(
                    &router,
                    &akid,
                    &case,
                    region,
                    listing,
                    identity_member,
                    identity,
                )
                .await;
                assert_eq!(
                    reported,
                    vec![arn.clone()],
                    "case {case:?}: expected {listing} to report {arn:?}, got {reported:?}"
                );

                // IAM is one global account, not a copy per Region: the attachment just made
                // is the attachment a client of another Region reads. One other Region per
                // row, at an offset the grant's index turns, so the table covers every ordered
                // pair of Regions without re-reading the same listing from all of them.
                let elsewhere = REGIONS[(region_index + 1 + grant_index % (REGIONS.len() - 1))
                    % REGIONS.len()];
                let elsewhere_case =
                    format!("{arn} attached signed for {region}, listed signed for {elsewhere}");
                let reported = attached(
                    &router,
                    &akid,
                    &elsewhere_case,
                    elsewhere,
                    listing,
                    identity_member,
                    identity,
                )
                .await;
                assert_eq!(
                    reported,
                    vec![arn.clone()],
                    "case {elsewhere_case:?}: expected {listing} to report {arn:?}, got \
                     {reported:?}"
                );
            }

            // The same resolution a permissions-boundary put goes through: the ceiling it sets
            // is the policy the published ARN names.
            let (status, body) = call_in(
                &router,
                &akid,
                region,
                "PutRolePermissionsBoundary",
                &[
                    ("RoleName", role_name.as_str()),
                    ("PermissionsBoundary", arn.as_str()),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: PutRolePermissionsBoundary must serve a published policy, got \
                 {status}: {body}"
            );
            let (status, fetched) = call_in(
                &router,
                &akid,
                region,
                "GetRole",
                &[("RoleName", role_name.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetRole must answer 200, got {status}: {fetched}"
            );
            let reported = elements(&fetched, "PermissionsBoundaryArn");
            assert_eq!(
                reported,
                vec![arn.clone()],
                "case {case:?}: expected the role to carry the boundary {arn:?}, got {reported:?}"
            );

            // And the read of the policy itself: its identity as the ARN spells it, plus the
            // publication record, which is catalog data and so one value per ARN.
            let (status, body) = call_in(
                &router,
                &akid,
                region,
                "GetPolicy",
                &[("PolicyArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetPolicy must serve a published policy, got {status}: {body}"
            );
            for (member, expected) in [
                ("Arn", arn.as_str()),
                ("PolicyName", policy_name),
                ("Path", path),
                ("IsAttachable", "true"),
            ] {
                let reported = element(&body, member);
                assert_eq!(
                    reported, expected,
                    "case {case:?}: expected <{member}> {expected:?}, got {reported:?}"
                );
            }
            records.push(((*region).to_string(), publication_record(&body)));
        }

        let (first_region, first_record) = records
            .first()
            .cloned()
            .expect("the Region table is not empty");
        for (region, record) in &records {
            assert_eq!(
                record, &first_record,
                "case {arn:?}: expected the record read in {first_region:?} to be what \
                 {region:?} reports too, got {record:?}"
            );
        }
    }
}

/// RULE, the refused half: an ARN of AWS's namespace that resolves to no published policy is
/// refused as the missing entity in every Region, in one wording, and nothing is attached.
#[tokio::test]
async fn an_unpublished_grant_is_refused_alike_in_every_region() {
    let router = router();
    let akid = given_caller(&router).await;
    let role_name = "bootstrap-unpublished-role";
    let user_name = "bootstrap-unpublished-user";
    given_identities(
        &router,
        &akid,
        "the unpublished table's identities",
        REGIONS[0],
        role_name,
        user_name,
    )
    .await;

    for (path, policy_name) in UNPUBLISHED_GRANTS {
        let arn = published_arn(path, policy_name);
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {arn:?}: this row is about an ARN the catalog carries no entry for"
        );

        for region in REGIONS {
            // Each family words the absence of the policy its own way, and the sentence is
            // the same in every Region: the attachment family states that the ARN names
            // nothing attachable, the permissions-boundary put states it of the scope the
            // request named, and a read of the policy resource states that it was not found.
            for (operation, identity_member, identity, member, expected) in [
                (
                    "AttachRolePolicy",
                    "RoleName",
                    role_name,
                    "PolicyArn",
                    not_attachable(&arn),
                ),
                (
                    "AttachUserPolicy",
                    "UserName",
                    user_name,
                    "PolicyArn",
                    not_attachable(&arn),
                ),
                (
                    "PutRolePermissionsBoundary",
                    "RoleName",
                    role_name,
                    "PermissionsBoundary",
                    scope_not_attachable(&arn),
                ),
                (
                    "GetPolicy",
                    // A read names no identity, so this row carries no identity pair.
                    "",
                    "",
                    "PolicyArn",
                    policy_not_found(&arn),
                ),
            ] {
                let case = format!("{arn} named by {operation} signed for {region}");
                let mut params: Vec<(&str, &str)> = Vec::new();
                if !identity_member.is_empty() {
                    params.push((identity_member, identity));
                }
                params.push((member, arn.as_str()));
                let (status, body) = call_in(&router, &akid, region, operation, &params).await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: an ARN AWS publishes no policy under names nothing, got \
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
                    expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    element(&body, "Message")
                );
            }
        }
    }

    // Every attach was refused, in every Region, so neither identity carries anything.
    for (listing, identity_member, identity) in [
        ("ListAttachedRolePolicies", "RoleName", role_name),
        ("ListAttachedUserPolicies", "UserName", user_name),
    ] {
        for region in REGIONS {
            let case = format!("{listing} signed for {region}");
            let reported = attached(
                &router,
                &akid,
                &case,
                region,
                listing,
                identity_member,
                identity,
            )
            .await;
            assert!(
                reported.is_empty(),
                "case {case:?}: every attach was refused, so nothing must be attached, got \
                 {reported:?}"
            );
        }
    }
}

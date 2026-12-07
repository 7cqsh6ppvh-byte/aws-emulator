// SPDX-License-Identifier: CC0-1.0

//! The REVISION data a policy AWS owns is reported from: the id AWS assigned it, the version
//! it is currently published at, and the two instants of its publication history.
//!
//! RULE: for a policy in AWS's own namespace (`arn:aws:iam::aws:policy/…`) the reported
//! `PolicyId`, `DefaultVersionId`, `CreateDate` and `UpdateDate` are that ARN's PUBLISHED
//! values — facts of the global catalog, identical for the same ARN in every account — and
//! they are consistent with each other: a policy still at its first version reports its
//! publication instant as its revision instant ("when a policy has only one version, this
//! field contains the date and time when the policy was created",
//! `Policy$UpdateDate`), a revised one reports a revision no earlier than its publication,
//! and a family's instants are the policies' own rather than one instant stamped on the
//! family at seed time.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the family
//! the policy is published under (all four paths a recorded enumeration pages), which of the
//! four members the row is about, whether the policy has ever been revised, and the
//! projection the value is read through (a single read and the family's enumeration, which
//! must agree).
//!
//! What the sibling suites own and this one does not repeat: that the data is one constant per
//! ARN across Regions and instances (`tests/all/published_catalog_constants.rs`), the
//! catalog's MEMBERSHIP (`tests/all/published_catalog_membership.rs`) and the whole-catalog
//! projection in order (`tests/all/aws_reference_catalog_metadata.rs`).
//!
//! The awsQuery harness (`router`, `call`, `element`) is the one `tests/all/user_lifecycle.rs`
//! owns and every suite in this crate shares.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::published_policy_families::walk_policies;
use crate::user_lifecycle::{call, element, router};

/// The paths AWS publishes its managed policies under that a recorded enumeration pages.
///
/// SOURCE: the AWS Managed Policy Reference, which files the policies this suite is about
/// under `/aws-service-role/`, `/job-function/`, `/root-task/` and `/service-role/`.
const FAMILIES: &[&str] = &[
    "/aws-service-role/",
    "/job-function/",
    "/root-task/",
    "/service-role/",
];

/// Members of the published catalog written out literally: `(path, name, member, value)`.
///
/// SOURCE: the published catalog as the recorded AWS `ListPolicies` answers for the
/// `/aws-service-role/`, `/job-function/`, `/root-task/` and `/service-role/` pages carry it.
/// The rows span all four families and all four members, and they span both an unrevised
/// policy (one whose `DefaultVersionId` is `v1`, so its two instants are one instant) and
/// policies revised many times over.
const PUBLISHED_MEMBERS: &[(&str, &str, &str, &str)] = &[
    (
        "/aws-service-role/",
        "AWSElasticBeanstalkServiceRolePolicy",
        "PolicyId",
        "ANPAIID62QSI3OSIPQXTM",
    ),
    (
        "/aws-service-role/",
        "AWSEC2SpotServiceRolePolicy",
        "CreateDate",
        "2017-09-18T18:51:54Z",
    ),
    (
        "/aws-service-role/",
        "AmazonRedshiftServiceLinkedRolePolicy",
        "DefaultVersionId",
        "v15",
    ),
    (
        "/job-function/",
        "SystemAdministrator",
        "PolicyId",
        "ANPAITJPEZXCYCBXANDSW",
    ),
    (
        "/job-function/",
        "DatabaseAdministrator",
        "PolicyId",
        "ANPAIGBMAW4VUQKOQNVT6",
    ),
    (
        "/job-function/",
        "DatabaseAdministrator",
        "DefaultVersionId",
        "v5",
    ),
    (
        "/job-function/",
        "ViewOnlyAccess",
        "CreateDate",
        "2016-11-10T17:20:15Z",
    ),
    (
        "/job-function/",
        "SupportUser",
        "CreateDate",
        "2016-11-10T17:21:53Z",
    ),
    (
        "/root-task/",
        "IAMAuditRootUserCredentials",
        "CreateDate",
        "2024-11-06T22:27:58Z",
    ),
    (
        "/root-task/",
        "IAMAuditRootUserCredentials",
        "UpdateDate",
        "2024-11-06T22:27:58Z",
    ),
    (
        "/root-task/",
        "IAMCreateRootUserPassword",
        "CreateDate",
        "2024-11-06T22:32:59Z",
    ),
    (
        "/root-task/",
        "IAMDeleteRootUserCredentials",
        "CreateDate",
        "2024-11-06T22:47:58Z",
    ),
    (
        "/root-task/",
        "IAMDeleteRootUserCredentials",
        "UpdateDate",
        "2024-11-06T22:47:58Z",
    ),
    (
        "/service-role/",
        "AWSLambdaDynamoDBExecutionRole",
        "DefaultVersionId",
        "v1",
    ),
    (
        "/service-role/",
        "AWSLambdaDynamoDBExecutionRole",
        "UpdateDate",
        "2015-04-09T15:09:29Z",
    ),
    (
        "/service-role/",
        "AWSLambdaKinesisExecutionRole",
        "DefaultVersionId",
        "v2",
    ),
    (
        "/service-role/",
        "AWSCodeDeployRole",
        "DefaultVersionId",
        "v12",
    ),
    (
        "/service-role/",
        "AWSCodeDeployRole",
        "CreateDate",
        "2015-05-04T18:05:37Z",
    ),
    (
        "/service-role/",
        "AmazonEC2RoleforAWSCodeDeploy",
        "PolicyId",
        "ANPAIAZKXZ27TAJ4PVWGK",
    ),
];

/// The version number AWS publishes a policy at that it has never revised —
/// `policyVersionIdType`'s first value, which is what makes the policy's two instants one
/// instant.
const FIRST_VERSION: &str = "v1";

/// How much of an ISO 8601 instant names the MINUTE it falls in: `YYYY-MM-DDTHH:MM`.
const MINUTE_PREFIX: usize = 16;

/// The ARN AWS publishes a managed policy under: `arn:aws:iam::aws:policy<path><name>`.
fn published_arn(path: &str, policy_name: &str) -> String {
    format!("arn:aws:iam::aws:policy{path}{policy_name}")
}

/// What `GetPolicy` reports for one member of `arn`, which must resolve.
async fn read_member(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    member: &str,
) -> String {
    let (status, body) = call(router, "GetPolicy", &[("PolicyArn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPolicy must serve a published policy, got {status}: {body}"
    );
    element(&body, member)
}

/// What the enumeration of `path` reports for `member` against each ARN of the family, paged
/// small enough that the walk really pages.
async fn walk_family(
    router: &MultiServiceRouter,
    case: &str,
    path: &str,
    member: &str,
) -> Vec<(String, String)> {
    let params = [("Scope", "AWS"), ("PathPrefix", path), ("MaxItems", "7")];
    let arns = walk_policies(router, case, &params, "Arn").await;
    let values = walk_policies(router, case, &params, member).await;
    assert_eq!(
        arns.len(),
        values.len(),
        "case {case:?}: every member of the page carries {member}, got {} ARNs and {} values",
        arns.len(),
        values.len()
    );
    assert!(
        !arns.is_empty(),
        "case {case:?}: the family must enumerate at least one policy"
    );
    arns.into_iter().zip(values).collect()
}

/// RULE: a published policy's `PolicyId`, `DefaultVersionId`, `CreateDate` and `UpdateDate`
/// are the values AWS publishes for that ARN, and the single read and the family's
/// enumeration report the same value — they are two projections of one catalog entry.
#[tokio::test]
async fn published_members_are_the_values_aws_publishes_for_the_arn() {
    let router = router();

    for (path, policy_name, member, value) in PUBLISHED_MEMBERS {
        let arn = published_arn(path, policy_name);
        let case = format!("{arn} <{member}>");
        let read = read_member(&router, &case, &arn, member).await;
        assert_eq!(
            read, *value,
            "case {case:?}: expected the value AWS publishes, got {read:?}"
        );

        let listed = walk_family(&router, &case, path, member).await;
        let reported = listed
            .iter()
            .find(|(reported_arn, _)| reported_arn == &arn)
            .map(|(_, reported)| reported.as_str())
            .unwrap_or_else(|| {
                panic!("case {case:?}: the family's enumeration must report this policy")
            });
        assert_eq!(
            reported, *value,
            "case {case:?}: expected the enumeration to report the same published value, got \
             {reported:?}"
        );
    }
}

/// RULE: a policy AWS has never revised reports its publication instant as its revision
/// instant, and a revised one reports a revision no earlier than its publication — asserted
/// over EVERY entry of the catalog, not only the ones a recorded page reads.
#[tokio::test]
async fn an_unrevised_policy_reports_one_instant_for_both_members() {
    for entry in state::AWS_MANAGED_POLICIES {
        let case = entry.arn();
        assert!(
            entry.published <= entry.revised,
            "case {case:?}: a policy is revised no earlier than it is published, got {:?} and \
             {:?}",
            entry.published,
            entry.revised
        );
        if entry.default_version_id == FIRST_VERSION {
            assert_eq!(
                entry.published, entry.revised,
                "case {case:?}: a policy with one version reports the instant it was created \
                 as its UpdateDate, got {:?}",
                entry.revised
            );
        }
    }

    // And the same holds of what a reader serves, for one unrevised entry and one revised
    // one, so the rule is asserted over the wire and not only over the table.
    let router = router();
    for (path, policy_name) in [
        ("/service-role/", "AWSLambdaDynamoDBExecutionRole"),
        ("/service-role/", "AWSCodeDeployRole"),
    ] {
        let arn = published_arn(path, policy_name);
        let case = arn.clone();
        let version = read_member(&router, &case, &arn, "DefaultVersionId").await;
        let created = read_member(&router, &case, &arn, "CreateDate").await;
        let updated = read_member(&router, &case, &arn, "UpdateDate").await;
        if version == FIRST_VERSION {
            assert_eq!(
                created, updated,
                "case {case:?}: a policy at {FIRST_VERSION} reports one instant for both \
                 members, got {created:?} and {updated:?}"
            );
        } else {
            assert!(
                created < updated,
                "case {case:?}: a revised policy was revised after it was published, got \
                 {created:?} and {updated:?}"
            );
        }
    }
}

/// RULE: a family's instants are each policy's OWN publication history, so a family of more
/// than one policy reports more than one distinct instant and its instants do not all fall
/// inside one minute — which is what an instant minted when the catalog was seeded would make
/// them. A family holding a single policy has nothing to compare, so it is not a row.
#[tokio::test]
async fn a_family_reports_an_instant_per_policy_not_one_seed_instant() {
    let router = router();

    for path in FAMILIES {
        let case = format!("the {path} family");
        let created = walk_family(&router, &case, path, "CreateDate").await;
        let instants: Vec<String> = created.into_iter().map(|(_, value)| value).collect();
        if instants.len() < 2 {
            continue;
        }
        let distinct: ::std::collections::BTreeSet<&String> = instants.iter().collect();
        assert!(
            distinct.len() > 1,
            "case {case:?}: expected each policy's own publication instant, got one instant \
             across {} policies",
            instants.len()
        );
        let earliest = instants
            .iter()
            .min()
            .expect("the family enumerates at least two policies");
        let latest = instants
            .iter()
            .max()
            .expect("the family enumerates at least two policies");
        assert!(
            earliest.len() >= MINUTE_PREFIX && latest.len() >= MINUTE_PREFIX,
            "case {case:?}: every instant is an ISO 8601 date-time, got {earliest:?} and \
             {latest:?}"
        );
        assert_ne!(
            earliest[..MINUTE_PREFIX],
            latest[..MINUTE_PREFIX],
            "case {case:?}: expected instants spread over the family's own publication \
             history, got {} instants inside one minute",
            instants.len()
        );
    }
}

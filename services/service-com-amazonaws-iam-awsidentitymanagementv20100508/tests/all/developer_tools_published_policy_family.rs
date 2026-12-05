// SPDX-License-Identifier: CC0-1.0

//! The AWS-managed policy families AWS publishes for its developer-tools services — source
//! control (AWS CodeCommit), deployment (AWS CodeDeploy) and delivery (AWS CodePipeline) —
//! driven end to end over the awsQuery wire.
//!
//! RULE: an ARN in AWS's own managed-policy namespace (`arn:aws:iam::aws:policy/<path><name>`)
//! that names a policy AWS publishes resolves to that policy whether or not this project
//! carries the policy's TEXT, so an attach of it answers HTTP 200 and the attachment reads back
//! off the identity and off `GetPolicy`; only an ARN of that namespace naming a policy AWS
//! publishes NOTHING under — a name it publishes nowhere, or a published name under a path AWS
//! does not file it at — is the missing entity `NoSuchEntityException` names (HTTP 404, awsQuery
//! code `NoSuchEntity`, the sentence `Policy <PolicyArn> does not exist or is not attachable.`),
//! and such a refusal attaches nothing.
//!
//! Why it matters: a second principal is given a service's permissions by attaching that
//! service's published policy to a role, so a published ARN answered as nonexistent stops a
//! correct bootstrap script (or template) at its first grant, with an error that reads as a typo
//! in the caller's ARN, and the identity the caller meant to grant is never granted anything.
//! "Absent from this project's document store" is a different fact from "absent from AWS's
//! namespace", and only the second is a missing entity.
//!
//! The rows differ along what the rule generalises over: the service family a policy belongs to,
//! the PATH AWS files it under (the account root and the service-role path), whether the catalog
//! carries the policy's document, the punctuation its friendly name carries, the identity kind
//! the attach addresses (role, user and group), and — for the refused half — the form of an ARN
//! that resolves to no published policy.
//!
//! SOURCE for every path and friendly name below: the AWS Managed Policy Reference ("AWS managed
//! policies", IAM User Guide), which publishes each policy at the path and under the name this
//! table spells; the catalog (`state::AWS_MANAGED_POLICIES`) is asserted to agree.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns, and the catalog pager is the one
//! `tests/all/published_policy_families.rs` owns.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::aws_reference_catalog_metadata::assert_published_policy_id;
use crate::published_policy_families::walk_policies;
use crate::user_lifecycle::{call, element, elements, error_code, router};

/// A trust policy with a single statement — every role an attachment case needs one to exist.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"codecommit.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The paths AWS files managed policies under, as the catalog carries them: the refusal table
/// takes each published name under every path that is NOT its own.
const PUBLISHED_PATHS: &[&str] = &[
    "/",
    "/service-role/",
    "/aws-service-role/",
    "/job-function/",
    "/root-task/",
];

/// One developer-tools family of the reference: the service its grants are about, and the path
/// and friendly name of each policy AWS publishes for it.
struct Family {
    /// A label with no spaces, used both for the case of every assertion about the family and
    /// for the fixture role's name (`roleNameType`'s pattern admits no space).
    label: &'static str,
    /// The policies of the family: the path AWS files each at, and its friendly name.
    policies: &'static [(&'static str, &'static str)],
}

/// The families this suite drives: source control first, the family a client attaches before it
/// can give a second principal any repository permission at all, then the deployment and
/// delivery families published beside it.
const FAMILIES: &[Family] = &[
    Family {
        label: "codecommit",
        policies: &[
            ("/", "AWSCodeCommitFullAccess"),
            ("/", "AWSCodeCommitPowerUser"),
            ("/", "AWSCodeCommitReadOnly"),
        ],
    },
    Family {
        // The one family of the table whose members AWS files at BOTH the account root and the
        // service-role path, which is why the path is carried per policy and not per family.
        label: "codedeploy",
        policies: &[
            ("/", "AWSCodeDeployFullAccess"),
            ("/", "AWSCodeDeployReadOnlyAccess"),
            ("/service-role/", "AWSCodeDeployRole"),
            ("/service-role/", "AWSCodeDeployRoleForLambdaLimited"),
        ],
    },
    Family {
        // The family whose published friendly names carry punctuation (`_`), so the name a
        // published ARN spells is taken as written rather than as an alphanumeric token.
        label: "codepipeline",
        policies: &[
            ("/", "AWSCodePipeline_FullAccess"),
            ("/", "AWSCodePipeline_ReadOnlyAccess"),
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
    let (status, body) = call(router, "ListAttachedRolePolicies", &[("RoleName", role_name)]).await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: ListAttachedRolePolicies must answer 200, got {status}: {body}"
    );
    let mut reported = elements(&body, "PolicyArn");
    reported.sort();
    reported
}

/// RULE, the served half: every published policy of every developer-tools family attaches to a
/// role, reads back off that role, and reads back through the catalog's readers at the path and
/// name its ARN spells — a policy whose document the catalog carries and one whose document it
/// does not alike.
#[tokio::test]
async fn every_published_developer_tools_policy_attaches_to_a_role_and_reads_back() {
    let router = router();
    assert!(
        FAMILIES.len() >= 2,
        "the table must span more than one family, got {}",
        FAMILIES.len()
    );

    for family in FAMILIES {
        // One role per family, so no family's attachments reach the per-role quota and each
        // listing reports exactly the family under test.
        let role_name = format!("devtools-{}", family.label);
        given_role(&router, &role_name).await;

        let mut expected: Vec<String> = Vec::new();
        for (path, policy_name) in family.policies {
            let case = format!("{} / {policy_name}", family.label);
            let arn = published_arn(path, policy_name);

            // The catalog is authoritative about WHERE AWS publishes the policy, so the entry
            // the ARN resolves to must be the one filed at the path this table spells.
            let entry = state::aws_managed_policy(&arn)
                .unwrap_or_else(|| panic!("case {case:?}: the catalog must publish {arn:?}"));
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
            // The ANPA form every published policy's id carries, asserted through the one
            // statement of it this crate shares
            // (`tests/all/aws_reference_catalog_metadata.rs`).
            assert_published_policy_id(&case, &element(&body, "PolicyId"));
            let default_version = element(&body, "DefaultVersionId");
            assert_eq!(
                default_version, entry.default_version_id,
                "case {case:?}: expected DefaultVersionId {:?}, got {default_version:?}",
                entry.default_version_id
            );

            // The version `GetPolicy` named is one a reader can serve, which is what says the
            // ARN resolved to a policy and not merely to a name the account recorded.
            let (status, version) = call(
                &router,
                "GetPolicyVersion",
                &[("PolicyArn", arn.as_str()), ("VersionId", &default_version)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetPolicyVersion must serve the default version \
                 {default_version:?}, got {status}: {version}"
            );
            assert_eq!(
                element(&version, "IsDefaultVersion"),
                "true",
                "case {case:?}: the version GetPolicy named is the default one, got {version}"
            );

            // And the policy is DISCOVERABLE in AWS's own scope, not merely addressable.
            assert!(
                walk_policies(&router, &case, &[("Scope", "AWS")], "Arn")
                    .await
                    .contains(&arn),
                "case {case:?}: ListPolicies(Scope=AWS) must report a policy AWS publishes"
            );
        }
    }
}

/// RULE, on the half of it a catalog gap used to decide: whether this project carries a
/// policy's TEXT says nothing about whether the policy EXISTS, so every published entry
/// attaches and reads back the same way — the one whose document the catalog holds and the one
/// whose document it does not, with every row's case naming which it is so a failure says which
/// half moved.
#[tokio::test]
async fn a_published_policy_exists_whether_or_not_its_document_is_carried() {
    let router = router();
    given_role(&router, "devtools-document").await;

    let mut exercised = 0_usize;
    for family in FAMILIES {
        for (path, policy_name) in family.policies {
            let arn = published_arn(path, policy_name);
            let entry = state::aws_managed_policy(&arn).unwrap_or_else(|| {
                panic!("case {}/{policy_name}: the catalog must publish {arn:?}", family.label)
            });
            let carried = if entry.document.is_some() {
                "document carried"
            } else {
                "document not carried"
            };
            let case = format!("{} / {policy_name} ({carried})", family.label);
            exercised += 1;

            let (status, body) = call(
                &router,
                "AttachRolePolicy",
                &[
                    ("RoleName", "devtools-document"),
                    ("PolicyArn", arn.as_str()),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a published policy exists however much of its text is held, so \
                 the attach must succeed, got {status}: {body}"
            );
            assert!(
                attached_to_role(&router, "devtools-document")
                    .await
                    .contains(&arn),
                "case {case:?}: the role must carry the ARN that was attached"
            );

            let (status, read) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the policy must read back, got {status}: {read}"
            );
            assert_eq!(
                element(&read, "Arn"),
                arn,
                "case {case:?}: the read must report the policy asked for, got {read}"
            );
        }
    }

    let rows: usize = FAMILIES.iter().map(|family| family.policies.len()).sum();
    assert_eq!(
        exercised, rows,
        "every row of the table must be exercised, got {exercised} of {rows}"
    );
}

/// RULE, the same resolution through the OTHER identity entry points: a published policy of each
/// family attaches to a user and to a group as it does to a role, since what resolves the ARN is
/// the namespace it names and not the kind of identity it is put on.
#[tokio::test]
async fn every_published_developer_tools_policy_attaches_to_a_user_and_a_group() {
    let router = router();

    let (status, body) = call(&router, "CreateUser", &[("UserName", "devtools-user")]).await;
    assert_eq!(
        status, 200,
        "the fixture CreateUser must succeed, got {status}: {body}"
    );
    let (status, body) = call(&router, "CreateGroup", &[("GroupName", "devtools-group")]).await;
    assert_eq!(
        status, 200,
        "the fixture CreateGroup must succeed, got {status}: {body}"
    );

    // One policy per family — the first of each — so the per-identity quota is not the thing
    // under test while every family is still represented on both entry points.
    let mut expected: Vec<String> = Vec::new();
    for family in FAMILIES {
        let (path, policy_name) = family.policies[0];
        let case = format!("{} / {policy_name}", family.label);
        let arn = published_arn(path, policy_name);
        expected.push(arn.clone());

        let (status, body) = call(
            &router,
            "AttachUserPolicy",
            &[("UserName", "devtools-user"), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published ARN must attach to a user, got {status}: {body}"
        );

        let (status, body) = call(
            &router,
            "AttachGroupPolicy",
            &[("GroupName", "devtools-group"), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published ARN must attach to a group, got {status}: {body}"
        );
    }
    expected.sort();

    for (action, member, name) in [
        ("ListAttachedUserPolicies", "UserName", "devtools-user"),
        ("ListAttachedGroupPolicies", "GroupName", "devtools-group"),
    ] {
        let (status, body) = call(&router, action, &[(member, name)]).await;
        assert_eq!(
            status, 200,
            "case {action:?}: the attachment listing must answer 200, got {status}: {body}"
        );
        let mut reported = elements(&body, "PolicyArn");
        reported.sort();
        assert_eq!(
            reported, expected,
            "case {action:?}: the identity must carry one published policy per family, once each"
        );
    }
}

/// RULE, as an invariant: an attach is idempotent — a policy is either on the identity or it is
/// not, so attaching a published policy that is already attached leaves the identity exactly as
/// it was rather than reporting it twice or consuming a second slot.
#[tokio::test]
async fn attaching_a_published_policy_twice_leaves_one_attachment() {
    let router = router();
    given_role(&router, "devtools-idempotent").await;

    for family in FAMILIES {
        let (path, policy_name) = family.policies[0];
        let case = format!("{} / {policy_name}", family.label);
        let arn = published_arn(path, policy_name);

        for attempt in 1..=3 {
            let (status, body) = call(
                &router,
                "AttachRolePolicy",
                &[
                    ("RoleName", "devtools-idempotent"),
                    ("PolicyArn", arn.as_str()),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?} attempt {attempt}: every attach of a published policy must \
                 succeed, got {status}: {body}"
            );
        }

        let reported = attached_to_role(&router, "devtools-idempotent").await;
        assert_eq!(
            reported.iter().filter(|held| *held == &arn).count(),
            1,
            "case {case:?}: the role must carry the policy exactly once, got {reported:?}"
        );

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the policy must still be readable, got {status}: {body}"
        );
        assert_eq!(
            element(&body, "AttachmentCount"),
            "1",
            "case {case:?}: three attaches of one policy are one attachment, got {:?}",
            element(&body, "AttachmentCount")
        );
    }
}

/// Every ARN of AWS's namespace this suite's refusal table spans: each published name of the
/// table under every OTHER published path, a name AWS publishes nothing under, and a published
/// name carrying a suffix.
fn unresolvable_arns() -> Vec<(String, String)> {
    let mut rows = vec![
        (
            "a name AWS publishes nothing under".to_string(),
            published_arn("/", "AWSCodeCommitNeverPublishedByAws"),
        ),
        (
            "a published name carrying a suffix".to_string(),
            published_arn("/", "AWSCodeCommitPowerUser2"),
        ),
    ];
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
    given_role(&router, "devtools-refusals").await;

    for (case, arn) in unresolvable_arns() {
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {case:?}: the row must resolve to no catalog entry, got {arn:?}"
        );

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[
                ("RoleName", "devtools-refusals"),
                ("PolicyArn", arn.as_str()),
            ],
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
        attached_to_role(&router, "devtools-refusals")
            .await
            .is_empty(),
        "every attach was refused, so the role must carry nothing"
    );
}

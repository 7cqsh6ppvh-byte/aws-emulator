// SPDX-License-Identifier: CC0-1.0

//! What a `PolicyArn` in AWS's own managed-policy namespace RESOLVES to, driven end to end
//! through the user entry point over the awsQuery wire.
//!
//! RULE: an operation addressed by a `PolicyArn` resolves that ARN before it does anything
//! with the policy, and in AWS's own namespace (`arn:aws:iam::aws:policy/...`) what resolves it
//! is the catalog of policies AWS publishes: an entry's identity is the PATH and the friendly
//! name its ARN spells, both parts of the published identifier. An ARN that resolves to a
//! published policy is attached and reads back off the identity; an ARN that resolves to no
//! policy is refused as the missing entity `NoSuchEntityException` names — HTTP 404, awsQuery
//! code `NoSuchEntity`, the sentence `Policy <PolicyArn> does not exist or is not attachable.`
//! — and NOTHING is attached, so a following `ListAttachedUserPolicies` does not report it.
//!
//! Why it matters: an attachment answered 200 for an ARN no read of this account can resolve
//! leaves a user carrying a grant that resolves to nothing, so the user has none of the
//! permissions the caller believes it granted and no response ever says so.
//!
//! The rows differ along what the rule generalises over. For the served half: WHICH published
//! policy is named, spanning the paths AWS files them under (the account root, the service-role
//! path and the job-function family) and reaching a policy no other suite of this crate cites.
//! For the refused half: the FORM of the ARN that resolves to nothing — a name AWS publishes
//! nothing under, a published name carrying a suffix, a published name under each OTHER
//! published path, and a name of every character `policyNameType` admits.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, exactly as the production router does, so what is under test is the HTTP
//! behaviour a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::user_lifecycle::{call, element, elements, error_code, router};

/// The user every row attaches to, created once per test.
const USER: &str = "policy-arn-membership-user";

/// The friendly names of published policies this suite attaches, one per path AWS files
/// managed policies under. SOURCE: the AWS Managed Policy Reference, as the catalog
/// (`state::AWS_MANAGED_POLICIES`) carries each.
const PUBLISHED: &[&str] = &[
    // The account root: the grant AWS publishes for a user to change its own console
    // password, which no other suite of this crate attaches.
    "IAMUserChangePassword",
    // The service-role path.
    "AWSLambdaBasicExecutionRole",
    // The job-function family.
    "ViewOnlyAccess",
];

/// IAM's `NoSuchEntityException` sentence for an attachment addressed by an ARN it resolves no
/// policy under: the fixed text `Policy ` and ` does not exist or is not attachable.` around
/// the value the request supplied, spelled here rather than read from the crate because the
/// text is what a client branches on.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// Create the user, so every answer below is about the policy and never about the identity.
async fn given_user(router: &MultiServiceRouter) {
    let (status, body) = call(router, "CreateUser", &[("UserName", USER)]).await;
    assert_eq!(
        status, 200,
        "the fixture CreateUser must succeed, got {status}: {body}"
    );
}

/// The policy ARNs `ListAttachedUserPolicies` reports for the suite's user.
async fn attached(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(router, "ListAttachedUserPolicies", &[("UserName", USER)]).await;
    assert_eq!(
        status, 200,
        "ListAttachedUserPolicies must answer 200, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// RULE, the served half: an ARN the catalog publishes a policy at attaches, and the
/// attachment reads back off the user under the ARN it was made with.
#[tokio::test]
async fn an_arn_aws_publishes_a_policy_at_attaches_and_reads_back() {
    let router = router();
    given_user(&router).await;

    let mut expected: Vec<String> = Vec::new();
    for policy_name in PUBLISHED {
        let entry = state::aws_managed_policy_named(policy_name).unwrap_or_else(|| {
            panic!("the catalog must carry {policy_name:?} for this table")
        });
        let arn = entry.arn();
        let case = arn.clone();

        let (status, body) = call(
            &router,
            "AttachUserPolicy",
            &[("UserName", USER), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the ARN AWS publishes the policy at must attach, got {status}: \
             {body}"
        );

        expected.push(arn);
        let mut reported = attached(&router).await;
        reported.sort();
        let mut want = expected.clone();
        want.sort();
        assert_eq!(
            reported, want,
            "case {case:?}: the user must carry every ARN attached so far, once each"
        );
    }

    // And each published policy is readable, which is what says the ARN resolved to a policy
    // rather than to a name the account merely recorded.
    for arn in &expected {
        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {arn:?}: a published policy must be readable, got {status}: {body}"
        );
        assert_eq!(
            element(&body, "Arn"),
            *arn,
            "case {arn:?}: the read must report the policy asked for, got {body}"
        );
    }
}

/// Every ARN of AWS's namespace this suite's refusal table spans: a name AWS publishes nothing
/// under, a published name with a suffix, every published name under each OTHER published path,
/// and a name of every character `policyNameType` admits.
fn unresolvable_arns() -> Vec<(String, String)> {
    // The paths AWS files managed policies under, as the catalog carries them.
    let paths = ["/", "/service-role/", "/aws-service-role/", "/job-function/"];
    let mut rows = vec![
        (
            "a name AWS publishes nothing under".to_string(),
            "arn:aws:iam::aws:policy/AmazonNeverPublishedByAwsFullAccess".to_string(),
        ),
        (
            "a published name carrying a suffix".to_string(),
            "arn:aws:iam::aws:policy/IAMUserChangePassword2".to_string(),
        ),
        (
            "every character policyNameType admits".to_string(),
            "arn:aws:iam::aws:policy/Policy.Name+With=Every,Allowed@Char-9_".to_string(),
        ),
    ];
    for policy_name in PUBLISHED {
        let entry = state::aws_managed_policy_named(policy_name)
            .unwrap_or_else(|| panic!("the catalog must carry {policy_name:?} for this table"));
        for path in paths {
            if path == entry.path {
                continue;
            }
            rows.push((
                format!("{policy_name} under {path}"),
                format!("arn:aws:iam::aws:policy{path}{policy_name}"),
            ));
        }
    }
    rows
}

/// RULE, the refused half: an ARN of AWS's namespace that resolves to no published policy is
/// refused as the missing entity, and the user carries nothing.
#[tokio::test]
async fn an_arn_aws_publishes_no_policy_under_is_refused_and_attaches_nothing() {
    let router = router();
    given_user(&router).await;

    for (case, arn) in unresolvable_arns() {
        assert!(
            state::aws_managed_policy(&arn).is_none(),
            "case {case:?}: the row must resolve to no catalog entry, got {arn:?}"
        );

        let (status, body) = call(
            &router,
            "AttachUserPolicy",
            &[("UserName", USER), ("PolicyArn", arn.as_str())],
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

    let reported = attached(&router).await;
    assert!(
        reported.is_empty(),
        "every attach was refused, so the user must carry nothing, got {reported:?}"
    );
}

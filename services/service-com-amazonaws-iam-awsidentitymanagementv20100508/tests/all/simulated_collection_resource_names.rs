// SPDX-License-Identifier: CC0-1.0

//! What a simulation's own result names as the resource it is ABOUT where the request names
//! no resource, end to end over the awsQuery wire.
//!
//! RULE: "the ARN template for the simulated resource type (for example,
//! `arn:${Partition}:s3:::${BucketName}/${KeyName}`), or `*` if no ARN format is defined for
//! the action. This is not a specific customer-provided resource ARN. To find the decision for
//! a specific resource, use `ResourceSpecificResults`"
//! (`EvaluationResult$EvalResourceName`, `ResourceNameType` @length 1..2048). A request that
//! supplies no `ResourceArns` — or only the wildcard — simulates each action over EVERY
//! resource it can be performed on, so an action performed over the whole COLLECTION of one
//! resource type is simulated against that collection, and the collection has an ARN of its
//! own: the resource type's ARN up to the separator its resources are named after, with no
//! resource name. An action performed on ONE resource of a type was simulated against no
//! resource at all, so there is no ARN for its result to name and the wildcard is what it
//! reports.
//!
//! Why it matters: a caller simulating several actions in one request reads `EvalResourceName`
//! to label which resource type each result is about before reading its decision or
//! descending into `ResourceSpecificResults`. A blanket `*` erases that distinction, so a
//! consumer that groups the results of one request per resource type cannot tell an
//! account-wide read from a read of one resource.
//!
//! The suites are TABLES whose rows differ along what the rule generalises over: whether the
//! action is performed over a collection or on one resource, which resource type the
//! collection holds (one word, a dashed type, a type the operations name by an initialism),
//! whether the action belongs to this service or another, the casing the action is written in,
//! how many resources the request names, and which of the two simulations serves it — the
//! projection is shared, so `SimulateCustomPolicy` answers the same as
//! `SimulatePrincipalPolicy`.
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s, the principal-policy request
//! spelling `tests/all/policy_simulation.rs`'s and the custom-policy one
//! `tests/all/custom_policy_simulation.rs`'s.

use crate::user_lifecycle::{account_id, elements};

/// A grant of every action the rows ask about, written on the wildcard so no row's decision
/// turns on how the statement is scoped: what the rows differ along is the ACTION, not what
/// the document says about it.
const ALLOW_EVERY_ACTION: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#;

/// One row: the action simulated, and what the action's own result must name as the resource
/// it is about when the request names no resource.
struct About {
    case: &'static str,
    action: &'static str,
    /// The resource type whose collection the action is performed over, or `None` for an
    /// action performed over no collection, whose result names the wildcard.
    collection: Option<&'static str>,
}

/// Rows spanning the actions a simulation reports a collection for and the actions it reports
/// the wildcard for.
///
/// The resource types are the ones this account mints the ARNs of (`user`, `group`, `role`,
/// `policy`, `instance-profile`, `mfa`, `oidc-provider`, `saml-provider`), each named by the
/// account-wide reader of its collection.
const ABOUT: &[About] = &[
    About {
        case: "the account's users",
        action: "iam:ListUsers",
        collection: Some("user"),
    },
    About {
        case: "the account's groups",
        action: "iam:ListGroups",
        collection: Some("group"),
    },
    About {
        case: "the account's roles",
        action: "iam:ListRoles",
        collection: Some("role"),
    },
    About {
        case: "the account's managed policies",
        action: "iam:ListPolicies",
        collection: Some("policy"),
    },
    About {
        case: "a collection whose resource type is spelled with a dash",
        action: "iam:ListInstanceProfiles",
        collection: Some("instance-profile"),
    },
    About {
        case: "a collection whose reader names the type by an initialism",
        action: "iam:ListVirtualMFADevices",
        collection: Some("mfa"),
    },
    About {
        case: "the account's SAML identity providers",
        action: "iam:ListSAMLProviders",
        collection: Some("saml-provider"),
    },
    About {
        case: "the account's OIDC identity providers",
        action: "iam:ListOpenIDConnectProviders",
        collection: Some("oidc-provider"),
    },
    About {
        case: "an account-wide reader written in another casing",
        action: "IAM:listservercertificates",
        collection: Some("server-certificate"),
    },
    About {
        case: "a read of one user",
        action: "iam:GetUser",
        collection: None,
    },
    About {
        case: "a read of one user's own access keys",
        action: "iam:ListAccessKeys",
        collection: None,
    },
    About {
        case: "a read spanning several resource types at once",
        action: "iam:GetAccountAuthorizationDetails",
        collection: None,
    },
    About {
        case: "an account-wide reader of another service",
        action: "s3:ListAllMyBuckets",
        collection: None,
    },
    About {
        case: "a read of one resource of another service",
        action: "s3:GetObject",
        collection: None,
    },
];

/// What each row's result must name, in row order.
fn expected_names() -> Vec<String> {
    let account = account_id();
    ABOUT
        .iter()
        .map(|row| match row.collection {
            Some(resource_type) => format!("arn:aws:iam::{account}:{resource_type}/"),
            None => "*".to_string(),
        })
        .collect()
}

/// The `EvalResourceName` of each ACTION's own result, in report order: each result opens with
/// the action it is about, and the first resource name after that opening is the action's own —
/// the ones inside its `ResourceSpecificResults` belong to the resources a request named.
fn reported_names(body: &str) -> Vec<String> {
    const OPENS: &str = "<EvalActionName>";
    body.split(OPENS)
        .skip(1)
        .map(|part| {
            elements(part, "EvalResourceName")
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("every result names the resource it is about: {body}"))
        })
        .collect()
}

/// Assert the names one response reports are the rows', each row named by its case.
fn assert_names(simulation: &str, body: &str) {
    let reported = reported_names(body);
    let expected = expected_names();
    assert_eq!(
        reported.len(),
        ABOUT.len(),
        "expected {simulation} to report one result per action, got {reported:?}: {body}"
    );
    for (at, row) in ABOUT.iter().enumerate() {
        assert_eq!(
            reported[at], expected[at],
            "case {:?}: expected {simulation} to report {} as about {:?}, got {:?}: {body}",
            row.case, row.action, expected[at], reported[at]
        );
    }
}

/// Every row's action, in row order.
fn actions() -> Vec<&'static str> {
    ABOUT.iter().map(|row| row.action).collect()
}

/// RULE through `SimulatePrincipalPolicy`: each result of a request naming no resource names
/// the collection its action is performed over, and the wildcard for an action performed over
/// none.
#[tokio::test]
async fn a_principal_simulation_names_the_collection_each_action_reads() {
    let router = crate::user_lifecycle::router();
    let arn = crate::policy_simulation::principal(
        &router,
        "collections",
        "simulated-collections",
        &[("allow-every-action", ALLOW_EVERY_ACTION)],
    )
    .await;

    // The two spellings of "every resource": a request carrying no `ResourceArns` member at
    // all, and one naming the wildcard explicitly.
    for resources in [&[][..], &["*"][..]] {
        let (status, body) =
            crate::policy_simulation::simulate(&router, &arn, &actions(), resources, &[]).await;
        assert_eq!(
            status, 200,
            "resources {resources:?}: SimulatePrincipalPolicy must succeed, got {status}: {body}"
        );
        assert_names("SimulatePrincipalPolicy", &body);
    }
}

/// RULE through `SimulateCustomPolicy`, which shares the projection: the same request over the
/// same documents names the same collections.
#[tokio::test]
async fn a_custom_simulation_names_the_collection_each_action_reads() {
    let router = crate::user_lifecycle::router();

    for resources in [&[][..], &["*"][..]] {
        let (status, body) = crate::custom_policy_simulation::simulate(
            &router,
            &[ALLOW_EVERY_ACTION],
            &actions(),
            resources,
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "resources {resources:?}: SimulateCustomPolicy must succeed, got {status}: {body}"
        );
        assert_names("SimulateCustomPolicy", &body);
    }
}

/// RULE for the other two shapes a request can name resources in, which the collection answer
/// does not disturb: the ONE resource a request named is what that request's result is about,
/// and several resources leave the result about the action's resource type.
#[tokio::test]
async fn a_request_naming_resources_is_about_what_it_named() {
    let router = crate::user_lifecycle::router();
    let arn = crate::policy_simulation::principal(
        &router,
        "named resources",
        "simulated-named",
        &[("allow-every-action", ALLOW_EVERY_ACTION)],
    )
    .await;
    let account = account_id();
    let one_role = format!("arn:aws:iam::{account}:role/deployer");
    let other_role = format!("arn:aws:iam::{account}:role/builder");

    // (the case, the action, the resources the request names, what its result is about): one
    // resource of this service and one of another, then several of each — where several
    // resources leave the result about the ARN FORM the service that owns them publishes them
    // under, IAM's own included.
    let rows: &[(&str, &str, Vec<&str>, String)] = &[
        (
            "one role",
            "iam:PassRole",
            vec![one_role.as_str()],
            one_role.clone(),
        ),
        (
            "two roles",
            "iam:PassRole",
            vec![one_role.as_str(), other_role.as_str()],
            "arn:aws:iam::${Account}:${ResourceType}/${ResourceName}".to_string(),
        ),
        (
            "one object",
            "s3:GetObject",
            vec!["arn:aws:s3:::reports/june.csv"],
            "arn:aws:s3:::reports/june.csv".to_string(),
        ),
        (
            "two objects",
            "s3:GetObject",
            vec!["arn:aws:s3:::reports/june.csv", "arn:aws:s3:::reports/may.csv"],
            "arn:aws:s3:::${BucketName}/${KeyName}".to_string(),
        ),
    ];

    for (case, action, resources, expected) in rows {
        let (status, body) =
            crate::policy_simulation::simulate(&router, &arn, &[action], resources, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: SimulatePrincipalPolicy must succeed, got {status}: {body}"
        );
        // The action's own result comes first, each resource's own result after it.
        let reported = elements(&body, "EvalResourceName");
        assert_eq!(
            reported.len(),
            1 + resources.len(),
            "case {case:?}: expected the action's result and one per resource, got \
             {reported:?}: {body}"
        );
        assert_eq!(
            reported[0], *expected,
            "case {case:?}: expected the action's result to be about {expected:?}, got {:?}: \
             {body}",
            reported[0]
        );
        let per_resource: Vec<String> = reported[1..].to_vec();
        let named: Vec<String> = resources.iter().map(|one| (*one).to_string()).collect();
        assert_eq!(
            per_resource, named,
            "case {case:?}: expected each resource to name itself {named:?}, got \
             {per_resource:?}: {body}"
        );
    }
}

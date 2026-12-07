// SPDX-License-Identifier: CC0-1.0

//! What label a simulation puts on a request the permissions boundary of a ROLE withheld, end
//! to end over the awsQuery wire.
//!
//! RULE: a permissions boundary is a ceiling no identity-based grant can raise — "a value of
//! false means that either the requested action is not allowed (implicitly denied) or that the
//! action is explicitly denied by the permissions boundary. In both of these cases, the action
//! is not allowed, regardless of the identity-based policy"
//! (`smithy_query(query="shape",shape="PermissionsBoundaryDecisionDetail")`) — so a request the
//! identity-based policies allow and the boundary does not is reported as `explicitDeny`,
//! whether the boundary states a `Deny` about it or simply never admits it. `implicitDeny` is
//! what a MISSING Allow reads as, which is the one case left: a request nothing granted that the
//! boundary does not state either. Either way the boundary withheld the request, which is what
//! `PermissionsBoundaryDecisionDetail$AllowedByPermissionsBoundary` reports as `false`, and a
//! ceiling is no grant: a request only it admits is still no better than what the
//! identity-based policies say.
//!
//! The rows are the ones `tests/all/boundary_deny_is_an_explicit_deny.rs` does not hold, and they
//! differ along what the rule generalises over: how the ceiling admits the action (a whole
//! service as a wildcard run, a list of two literal actions, an allow scoped to one resource),
//! how broad the identity-based grant is (every action, a list of two, another action entirely),
//! the service the action belongs to, and whether the request names a resource. The PRINCIPAL is
//! a role carrying a customer-managed boundary, where that suite's is a user, and the row's
//! table shape, its two broad identity documents and the reader of its answers are shared with
//! it so the two tables cannot drift apart.
//!
//! Each row is decided twice — against the boundary ATTACHED to the role and against one
//! supplied in the request — because the ceiling is the same ceiling whichever of them named it.
//!
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns and the other suites in
//! this crate share, as are the `SimulatePrincipalPolicy` request builder
//! (`tests/all/policy_simulation.rs`) and the role fixtures
//! (`tests/all/role_permissions_boundary.rs`).

use smithy_server_runtime::MultiServiceRouter;

use crate::boundary_deny_is_an_explicit_deny::{
    assert_decision, resources, Case, ALLOWS_EVERYTHING, GRANTS_SOMETHING_ELSE,
};
use crate::policy_simulation::{reported, simulate, ALLOWED, EXPLICIT_DENY, IMPLICIT_DENY};
use crate::role_permissions_boundary::{create_role, put_boundary, reported_boundary};
use crate::user_lifecycle::{call, element, elements, router};

/// A narrower identity-based grant than [`ALLOWS_EVERYTHING`]: two actions of two services,
/// named literally.
const ALLOWS_TWO_ACTIONS: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:ListAllMyBuckets","iam:ListRoles"],"Resource":"*"}]}"#;

/// A ceiling admitting one whole service as a wildcard run.
const ADMITS_ONE_SERVICE: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:*","Resource":"*"}]}"#;

/// A ceiling admitting two actions by name and stating nothing about any other.
const ADMITS_TWO_ACTIONS: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:ListAllMyBuckets","iam:ListRoles"],"Resource":"*"}]}"#;

/// A ceiling admitting one action for the objects of ONE bucket.
const ADMITS_ONE_BUCKET: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"s3:GetObject","Resource":"arn:aws:s3:::reports/*"}]}"#;

/// The two objects the resource-scoped rows ask about: one inside that bucket and one outside
/// it.
const ADMITTED_OBJECT: &str = "arn:aws:s3:::reports/q1.csv";
const WITHHELD_OBJECT: &str = "arn:aws:s3:::audit/q1.csv";

const CASES: &[Case] = &[
    Case {
        case: "the ceiling admits the action as part of a service",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_SERVICE,
        action: "s3:ListAllMyBuckets",
        resource: None,
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the ceiling admits another service than the action's",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_SERVICE,
        action: "sns:CreateTopic",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the ceiling lists two actions and the request asks about a third",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_TWO_ACTIONS,
        action: "iam:ListUsers",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the ceiling admits the action for the resource the request names",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_BUCKET,
        action: "s3:GetObject",
        resource: Some(ADMITTED_OBJECT),
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the ceiling admits the action for another resource than the one named",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_BUCKET,
        action: "s3:GetObject",
        resource: Some(WITHHELD_OBJECT),
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "a narrow identity grant the ceiling admits",
        identity: ALLOWS_TWO_ACTIONS,
        boundary: ADMITS_TWO_ACTIONS,
        action: "iam:ListRoles",
        resource: None,
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "a narrow identity grant the ceiling withholds",
        identity: ALLOWS_TWO_ACTIONS,
        boundary: ADMITS_ONE_SERVICE,
        action: "iam:ListRoles",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "nothing granted the action and the ceiling states nothing about it either",
        identity: GRANTS_SOMETHING_ELSE,
        boundary: ADMITS_TWO_ACTIONS,
        action: "iam:ListUsers",
        resource: None,
        expected: IMPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "nothing granted an action the ceiling does admit, the ceiling being no grant",
        identity: GRANTS_SOMETHING_ELSE,
        boundary: ADMITS_TWO_ACTIONS,
        action: "iam:ListRoles",
        resource: None,
        expected: IMPLICIT_DENY,
        allowed_by_boundary: "true",
    },
];

/// Create the role `role_name` carrying `identity` as an inline policy, answering the ARN the
/// account holds it under — which is what a simulation addresses it by.
async fn bounded_role(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    identity: &str,
) -> String {
    create_role(router, role_name, "/").await;
    let (status, put) = call(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", "identity-policies"),
            ("PolicyDocument", identity),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture PutRolePolicy must succeed, got {status}: {put}"
    );
    let (status, fetched) = call(router, "GetRole", &[("RoleName", role_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture GetRole must succeed, got {status}: {fetched}"
    );
    element(&fetched, "Arn")
}

/// Create the managed policy `policy_name` carrying `document` and attach it to `role_name` as
/// its permissions boundary, proving through `GetRole` that the account PERSISTED it.
///
/// The role counterpart of `permissions_boundary_ceiling::attach_boundary`, which puts a user
/// under a ceiling: the two operations that set a boundary take a different entity and are
/// answered by a different reader, so each suite drives the one its principal has.
async fn attach_ceiling(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    policy_name: &str,
    document: &str,
) {
    let (status, created) = call(
        router,
        "CreatePolicy",
        &[("PolicyName", policy_name), ("PolicyDocument", document)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreatePolicy must succeed, got {status}: {created}"
    );
    let arn = element(&created, "Arn");
    let (status, put) = put_boundary(router, role_name, &arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture PutRolePermissionsBoundary must succeed, got {status}: {put}"
    );
    let reported = reported_boundary(router, role_name).await;
    assert_eq!(
        reported.as_ref().map(|(_, reported)| reported.as_str()),
        Some(arn.as_str()),
        "case {case:?}: the role must carry the ceiling {arn:?}, got {reported:?}"
    );
}

/// RULE: the boundary ATTACHED to the role is the ceiling its permissions have, so a simulation
/// that supplies none decides against it — and a request it withheld from what the
/// identity-based policies allow is reported as the explicit deny.
#[tokio::test]
async fn the_attached_ceiling_denies_a_withheld_request_explicitly() {
    let router = router();

    for (index, row) in CASES.iter().enumerate() {
        let role_name = format!("attached-ceiling-role-{index}");
        let arn = bounded_role(&router, row.case, &role_name, row.identity).await;
        attach_ceiling(
            &router,
            row.case,
            &role_name,
            &format!("attached-ceiling-{index}"),
            row.boundary,
        )
        .await;

        let (status, body) = simulate(&router, &arn, &[row.action], &resources(row), &[]).await;
        assert_decision(row, "the attached ceiling of a role", status, &body);
    }
}

/// RULE: the same decision when the request names the ceiling itself — "if a permissions
/// boundary is attached to an entity and you pass in a different permissions boundary policy
/// using this parameter, then the new permissions boundary policy is used for the simulation"
/// (`SimulatePrincipalPolicy$PermissionsBoundaryPolicyInputList`).
#[tokio::test]
async fn a_supplied_ceiling_denies_a_withheld_request_explicitly() {
    let router = router();

    for (index, row) in CASES.iter().enumerate() {
        let role_name = format!("supplied-ceiling-role-{index}");
        let arn = bounded_role(&router, row.case, &role_name, row.identity).await;
        let supplied = vec![(
            "PermissionsBoundaryPolicyInputList.member.1".to_string(),
            row.boundary.to_string(),
        )];

        let (status, body) =
            simulate(&router, &arn, &[row.action], &resources(row), &supplied).await;
        assert_decision(row, "a ceiling supplied for a role", status, &body);
    }
}

/// RULE over ONE request: the actions a request names are each decided on their own, so a
/// request naming an action the ceiling admits beside ones it withholds is answered with the
/// allow for the first and the explicit deny for the others — the shape a review tool asks in,
/// where the two deny labels are what tells a ceiling apart from a missing grant.
#[tokio::test]
async fn one_request_tells_an_admitted_action_from_the_withheld_ones() {
    let router = router();
    let case = "one request, several actions";
    let role_name = "mixed-ceiling-role";
    let arn = bounded_role(&router, case, role_name, ALLOWS_EVERYTHING).await;
    attach_ceiling(&router, case, role_name, "mixed-ceiling", ADMITS_ONE_SERVICE).await;

    let actions = ["s3:ListAllMyBuckets", "sns:CreateTopic", "iam:ListRoles"];
    let (status, body) = simulate(&router, &arn, &actions, &[], &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the simulation must be served, got {status}: {body}"
    );
    let expected = vec![
        ("s3:ListAllMyBuckets".to_string(), ALLOWED.to_string()),
        ("sns:CreateTopic".to_string(), EXPLICIT_DENY.to_string()),
        ("iam:ListRoles".to_string(), EXPLICIT_DENY.to_string()),
    ];
    assert_eq!(
        reported(&body),
        expected,
        "case {case:?}: expected {expected:?}, got {body}"
    );
    assert_eq!(
        elements(&body, "AllowedByPermissionsBoundary"),
        vec![
            "true".to_string(),
            "false".to_string(),
            "false".to_string(),
        ],
        "case {case:?}: expected the ceiling's own verdict per action, got {body}"
    );
}

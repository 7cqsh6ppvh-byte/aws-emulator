// SPDX-License-Identifier: CC0-1.0

//! What a permissions boundary's own `Deny` makes a simulated decision, end to end over the
//! awsQuery wire — `SimulatePrincipalPolicy` and `SimulateCustomPolicy`.
//!
//! RULE: a request the permissions boundary in force WITHHELD — one its documents deny, and one
//! they merely do not allow — is reported as `explicitDeny`, because "in both of these cases,
//! the action is not allowed, regardless of the identity-based policy"
//! (`PermissionsBoundaryDecisionDetail$AllowedByPermissionsBoundary`), so no Allow added to the
//! identity-based policies can lift it; `implicitDeny` is what a MISSING Allow reads as. The
//! boundary "sets the maximum permissions that the entity can have"
//! (`SimulatePrincipalPolicy$PermissionsBoundaryPolicyInputList`) and is no grant itself, so a
//! request only it allows is still no better than what the identity-based policies say — and
//! one nothing allowed, that the boundary does not state either, is still the implicit deny.
//! Either way the boundary withheld the request, which is what
//! `PermissionsBoundaryDecisionDetail$AllowedByPermissionsBoundary` reports as `false`.
//!
//! The rows differ along what the rule generalises over: what the boundary says about the
//! request (allows it, says nothing, denies it literally, denies a wildcard run of actions,
//! denies it for one resource only), what the identity-based policies say (allow everything,
//! state nothing), the service the action belongs to, and whether the request names a resource.
//! Each row is decided through all three ways a boundary reaches a simulation — the one
//! ATTACHED to the entity, the one `SimulatePrincipalPolicy` is given for it, and the one
//! `SimulateCustomPolicy` is given — because the ceiling is the same ceiling whichever of them
//! named it.
//!
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns and the other suites in
//! this crate share, as are the two simulation request builders
//! (`tests/all/policy_simulation.rs`, `tests/all/custom_policy_simulation.rs`).

use smithy_server_runtime::MultiServiceRouter;

use crate::custom_policy_simulation::simulate as simulate_custom;
use crate::permissions_boundary_ceiling::attach_boundary;
use crate::policy_simulation::{reported, simulate, ALLOWED, EXPLICIT_DENY, IMPLICIT_DENY};
use crate::user_lifecycle::{call, element, elements, router};

/// The identity-based grant a deployment role carries: every action on every resource, which is
/// what makes the boundary the only thing that can withhold a request.
///
/// `pub(crate)` because the sibling suite that decides the same rule against the ceiling of a
/// ROLE takes the same documents and the same table shape
/// (`tests/all/boundary_ceiling_denies_explicitly.rs`).
pub(crate) const ALLOWS_EVERYTHING: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#;

/// Identity-based policies that grant ANOTHER request and state nothing about the ones this
/// table asks about, for the rows where the boundary alone says anything about the request.
pub(crate) const GRANTS_SOMETHING_ELSE: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"iam:GetAccountSummary","Resource":"*"}]}"#;

/// A ceiling that admits one action and states nothing about any other.
const ADMITS_ONE_ACTION: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"iam:ListRoles","Resource":"*"}]}"#;

/// A ceiling that admits everything and then denies ONE action by name — the shape a bootstrap
/// boundary takes when it forbids its own removal.
const DENIES_ONE_ACTION: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"},{"Effect":"Deny","Action":"iam:DeleteRolePermissionsBoundary","Resource":"*"}]}"#;

/// A ceiling that admits everything and then denies a whole SERVICE as a wildcard run.
const DENIES_A_SERVICE: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"},{"Effect":"Deny","Action":"sns:*","Resource":"*"}]}"#;

/// A ceiling that admits everything and denies one action for the objects of ONE bucket.
const DENIES_ONE_RESOURCE: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"},{"Effect":"Deny","Action":"s3:GetObject","Resource":"arn:aws:s3:::reports/*"}]}"#;

/// The two objects the resource-scoped rows ask about: one the boundary's deny covers and one it
/// does not.
const DENIED_OBJECT: &str = "arn:aws:s3:::reports/q1.csv";
const ADMITTED_OBJECT: &str = "arn:aws:s3:::audit/q1.csv";

/// One row of the decision table.
///
/// `pub(crate)` with the two helpers below because the sibling suite that decides the same rule
/// against the ceiling attached to a ROLE builds its rows and reads its answers exactly this way
/// (`tests/all/boundary_ceiling_denies_explicitly.rs`).
pub(crate) struct Case {
    pub(crate) case: &'static str,
    /// The identity-based policies in force on the simulated principal.
    pub(crate) identity: &'static str,
    /// The permissions boundary in force on it.
    pub(crate) boundary: &'static str,
    pub(crate) action: &'static str,
    /// The resource the request names, where the row is about a scoped statement.
    pub(crate) resource: Option<&'static str>,
    /// The decision the simulation must report.
    pub(crate) expected: &'static str,
    /// What `AllowedByPermissionsBoundary` must report for it.
    pub(crate) allowed_by_boundary: &'static str,
}

const CASES: &[Case] = &[
    Case {
        case: "the boundary admits the action",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_ACTION,
        action: "iam:ListRoles",
        resource: None,
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the boundary states nothing about the action",
        identity: ALLOWS_EVERYTHING,
        boundary: ADMITS_ONE_ACTION,
        action: "iam:ListGroups",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the boundary denies the action by name",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_ONE_ACTION,
        action: "iam:DeleteRolePermissionsBoundary",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the sibling action that deny does not name",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_ONE_ACTION,
        action: "iam:DeleteUserPermissionsBoundary",
        resource: None,
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the boundary denies the action as a wildcard run",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_A_SERVICE,
        action: "sns:CreateTopic",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "an action of another service that run does not cover",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_A_SERVICE,
        action: "sqs:CreateQueue",
        resource: None,
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the boundary denies the action for the resource the request names",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_ONE_RESOURCE,
        action: "s3:GetObject",
        resource: Some(DENIED_OBJECT),
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the same action on a resource that deny is not scoped to",
        identity: ALLOWS_EVERYTHING,
        boundary: DENIES_ONE_RESOURCE,
        action: "s3:GetObject",
        resource: Some(ADMITTED_OBJECT),
        expected: ALLOWED,
        allowed_by_boundary: "true",
    },
    Case {
        case: "the deny is the boundary's alone, the identity policies granting elsewhere",
        identity: GRANTS_SOMETHING_ELSE,
        boundary: DENIES_ONE_ACTION,
        action: "iam:DeleteRolePermissionsBoundary",
        resource: None,
        expected: EXPLICIT_DENY,
        allowed_by_boundary: "false",
    },
    Case {
        case: "the boundary admits an action nothing grants, and is no grant itself",
        identity: GRANTS_SOMETHING_ELSE,
        boundary: ADMITS_ONE_ACTION,
        action: "iam:ListRoles",
        resource: None,
        expected: IMPLICIT_DENY,
        allowed_by_boundary: "true",
    },
];

/// Create the user `user_name` carrying `identity` as an inline policy, answering the ARN the
/// account holds it under.
async fn principal(
    router: &MultiServiceRouter,
    case: &str,
    user_name: &str,
    identity: &str,
) -> String {
    let (status, body) = call(router, "CreateUser", &[("UserName", user_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture CreateUser must succeed, got {status}: {body}"
    );
    let arn = element(&body, "Arn");
    let (status, put) = call(
        router,
        "PutUserPolicy",
        &[
            ("UserName", user_name),
            ("PolicyName", "identity-policies"),
            ("PolicyDocument", identity),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture PutUserPolicy must succeed, got {status}: {put}"
    );
    arn
}

/// The resources one row's request names, as the simulation helpers take them.
pub(crate) fn resources(row: &Case) -> Vec<&'static str> {
    row.resource.into_iter().collect()
}

/// Assert one answer carries the row's decision and the boundary verdict it must report.
pub(crate) fn assert_decision(row: &Case, source: &str, status: u16, body: &str) {
    let case = row.case;
    assert_eq!(
        status, 200,
        "case {case:?} through {source}: the simulation must be served, got {status}: {body}"
    );
    let decisions = reported(body);
    let expected = vec![(row.action.to_string(), row.expected.to_string())];
    assert_eq!(
        decisions, expected,
        "case {case:?} through {source}: expected {expected:?}, got {decisions:?}"
    );
    let boundary_verdicts = elements(body, "AllowedByPermissionsBoundary");
    assert!(
        !boundary_verdicts.is_empty(),
        "case {case:?} through {source}: a simulated boundary reports its own verdict, got \
         none: {body}"
    );
    assert!(
        boundary_verdicts
            .iter()
            .all(|verdict| verdict == row.allowed_by_boundary),
        "case {case:?} through {source}: expected AllowedByPermissionsBoundary {:?}, got {:?}",
        row.allowed_by_boundary,
        boundary_verdicts
    );
}

/// RULE: the boundary ATTACHED to the entity is the ceiling its permissions have, so a
/// simulation that supplies none decides against it — and a statement of it that denies the
/// request is reported as the explicit deny.
#[tokio::test]
async fn the_attached_boundary_decides_a_simulation_that_supplies_none() {
    let router = router();

    for (index, row) in CASES.iter().enumerate() {
        let user_name = format!("attached-boundary-{index}");
        let arn = principal(&router, row.case, &user_name, row.identity).await;
        attach_boundary(
            &router,
            row.case,
            &user_name,
            &format!("attached-ceiling-{index}"),
            row.boundary,
        )
        .await;

        let (status, body) = simulate(&router, &arn, &[row.action], &resources(row), &[]).await;
        assert_decision(row, "the attached boundary", status, &body);
    }
}

/// RULE: the same decision when the request names the boundary itself — "if a permissions
/// boundary is attached to an entity and you pass in a different permissions boundary policy
/// using this parameter, then the new permissions boundary policy is used for the simulation"
/// (`SimulatePrincipalPolicy$PermissionsBoundaryPolicyInputList`) — for a principal's policies
/// and for documents supplied whole.
#[tokio::test]
async fn a_supplied_boundary_decides_the_same_way() {
    let router = router();

    for (index, row) in CASES.iter().enumerate() {
        let user_name = format!("supplied-boundary-{index}");
        let arn = principal(&router, row.case, &user_name, row.identity).await;
        let boundary = vec![(
            "PermissionsBoundaryPolicyInputList.member.1".to_string(),
            row.boundary.to_string(),
        )];

        let (status, body) =
            simulate(&router, &arn, &[row.action], &resources(row), &boundary).await;
        assert_decision(row, "a supplied boundary", status, &body);

        let (status, body) = simulate_custom(
            &router,
            &[row.identity],
            &[row.action],
            &resources(row),
            &boundary,
        )
        .await;
        assert_decision(row, "a custom-policy simulation", status, &body);
    }
}

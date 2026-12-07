// SPDX-License-Identifier: CC0-1.0

//! The PERMISSIONS BOUNDARY a stack declares on an IAM identity, end to end: the stack is
//! deployed through CloudFormation and the identity is read back through IAM's own wire, the
//! only side that can say what the identity really carries.
//!
//! RULE: the `PermissionsBoundary` an `AWS::IAM::Role` or `AWS::IAM::User` declaration RESOLVED
//! to is the managed policy IAM holds as that identity's boundary — `GetRole`/`GetUser` report
//! it as `PermissionsBoundary.PermissionsBoundaryArn` with
//! `PermissionsBoundaryType = Policy`, the single value the attachment type has — and an
//! identity whose declaration resolved the property AWAY carries none; the boundary is the
//! ceiling in force rather than a record nothing applied, so the policy it names reports one
//! `PermissionsBoundaryUsageCount` per identity bounded by it and a simulation of the bounded
//! identity is decided under it however wide that identity's own policies are. A later
//! revision that names ANOTHER boundary, or none, moves or removes it on the identity the
//! stack already has, which keeps its name and its unique id.
//!
//! That is the declaration `cdk bootstrap --custom-permissions-boundary` gives the toolkit's
//! roles: the boundary is named by an `Fn::If` over a condition read off a parameter, whose
//! other branch is `AWS::NoValue` ("removes the corresponding resource property"), and only the
//! execution role's condition holds while the template's apply-to-all flag is `false` — so the
//! same deployment carries both a bounded and an unbounded identity.
//!
//! The rows differ along what the rule generalises over: the PATH the boundary policy is filed
//! under (the account root, one path segment, a deeper path), which identities one deployment
//! bounds (one role and a user, every role, none at all), and whether the declaration names a
//! boundary at all.
//!
//! `role_with_published_managed_policies.rs` already pins one case of the create: a role
//! declaring a boundary as a LITERAL ARN of an AWS-published policy. What this suite adds is
//! everything else the rule covers — the boundary named through an `Fn::If`/`Fn::Sub` over a
//! parameter and resolved away by `AWS::NoValue`, a CUSTOMER-managed boundary policy filed under
//! a path, the `AWS::IAM::User` arm, the usage count the bounded identities add up to, the
//! decision taken under the ceiling, and the revision that moves or removes it in place — so the
//! overlap on that one row is deliberate and the rest is new.
//!
//! Nothing here waits for a span: every wait polls for the CONDITION the shared stack waiter
//! is about.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    acknowledging_iam, call, create_stack, iam, member, output_value, router, settled_stack,
    xml_text, xml_texts, ACCOUNT_ID, REGION,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The one value `PermissionsBoundaryType` ever reports
/// (`smithy_query(query="shape",shape="PermissionsBoundaryAttachmentType")` declares the single
/// entry, which IAM answers as `Policy`).
const BOUNDARY_TYPE: &str = "Policy";

/// The three decisions `PolicyEvaluationDecisionType` declares, of which these cases read two
/// (`smithy_query(query="shape",shape="PolicyEvaluationDecisionType")`).
const ALLOWED: &str = "allowed";
const EXPLICIT_DENY: &str = "explicitDeny";

/// The AWS-published policy every identity here carries as its own grant: "Allow * on *", so
/// nothing but the ceiling can withhold a simulated call.
const ADMINISTRATOR_ACCESS: &str = "arn:aws:iam::aws:policy/AdministratorAccess";

/// The action the boundary documents below deny, and one they leave admitted: a simulation of
/// the bounded identity must differ between the two while its own grant allows both.
const DENIED_ACTION: &str = "sns:CreateTopic";
const ADMITTED_ACTION: &str = "s3:GetObject";

/// The logical ids the template declares, and the stack outputs that publish each identity's
/// name.
const EXEC_ROLE: &str = "CloudFormationExecutionRole";
const DEPLOY_ROLE: &str = "DeploymentActionRole";
const PUBLISHING_USER: &str = "FilePublishingUser";

/// A boundary document that admits everything and then denies one whole service as a wildcard
/// run — the shape a delegation boundary takes when it forbids a service outright.
fn denying(service: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {"Effect": "Allow", "Action": "*", "Resource": "*"},
            {"Effect": "Deny", "Action": format!("{service}:*"), "Resource": "*"},
        ],
    })
    .to_string()
}

/// Create the managed policy a declaration will name as a boundary, under `path`, and answer the
/// ARN IAM persisted for it — which is the ARN the template's own `Fn::Sub` must compose.
async fn boundary_policy(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    path: &str,
    document: &str,
) -> String {
    let (http_status, created) = iam(
        router,
        "CreatePolicy",
        &[
            ("PolicyName", name),
            ("Path", path),
            ("PolicyDocument", document),
        ],
    )
    .await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: CreatePolicy({name:?}) must answer 200, got {http_status} {created}"
    );
    let arn = xml_text(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreatePolicy reported no Arn: {created}"));
    assert_eq!(
        arn,
        format!("arn:aws:iam::{ACCOUNT_ID}:policy{path}{name}"),
        "case {case:?}: the boundary policy's ARN must keep the path it was filed under"
    );
    arn
}

/// The `PermissionsBoundary` member as a toolkit template names it: the ARN composed from the
/// request's own values when `condition` holds, and nothing at all when it does not.
fn declared_boundary(condition: &str) -> Value {
    json!({
        "Fn::If": [
            condition,
            {"Fn::Sub": "arn:${AWS::Partition}:iam::${AWS::AccountId}:policy/${InputPermissionsBoundary}"},
            {"Ref": "AWS::NoValue"},
        ],
    })
}

/// A trust policy naming one service principal, the document `AssumeRolePolicyDocument` requires.
fn trusts(service: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": service},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// The template every case deploys: two roles and a user, each granted everything by the same
/// published policy, with the execution role and the user bounded whenever a boundary is named
/// and the deployment role bounded only while the apply-to-all flag asks for it.
fn template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "The toolkit identities a bootstrap installs",
        "Parameters": {
            "Qualifier": {"Type": "String", "Default": "hnb659fds"},
            "InputPermissionsBoundary": {"Type": "String", "Default": ""},
            "ApplyPermissionsBoundaryToAllRoles": {
                "Type": "String",
                "Default": "false",
                "AllowedValues": ["true", "false"],
            },
        },
        "Conditions": {
            "PermissionsBoundarySet": {
                "Fn::Not": [{"Fn::Equals": ["", {"Ref": "InputPermissionsBoundary"}]}],
            },
            "ApplyBoundaryToAllRoles": {
                "Fn::And": [
                    {"Condition": "PermissionsBoundarySet"},
                    {"Fn::Equals": ["true", {"Ref": "ApplyPermissionsBoundaryToAllRoles"}]},
                ],
            },
        },
        "Resources": {
            EXEC_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": {
                        "Fn::Sub": "cdk-${Qualifier}-cfn-exec-role-${AWS::AccountId}-${AWS::Region}",
                    },
                    "AssumeRolePolicyDocument": trusts("cloudformation.amazonaws.com"),
                    "ManagedPolicyArns": [ADMINISTRATOR_ACCESS],
                    "PermissionsBoundary": declared_boundary("PermissionsBoundarySet"),
                },
            },
            DEPLOY_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": {
                        "Fn::Sub": "cdk-${Qualifier}-deploy-role-${AWS::AccountId}-${AWS::Region}",
                    },
                    "AssumeRolePolicyDocument": trusts("cloudformation.amazonaws.com"),
                    "ManagedPolicyArns": [ADMINISTRATOR_ACCESS],
                    "PermissionsBoundary": declared_boundary("ApplyBoundaryToAllRoles"),
                },
            },
            PUBLISHING_USER: {
                "Type": "AWS::IAM::User",
                "Properties": {
                    "UserName": {
                        "Fn::Sub": "cdk-${Qualifier}-publisher-${AWS::AccountId}-${AWS::Region}",
                    },
                    "ManagedPolicyArns": [ADMINISTRATOR_ACCESS],
                    "PermissionsBoundary": declared_boundary("PermissionsBoundarySet"),
                },
            },
        },
        "Outputs": {
            "ExecRoleName": {"Value": {"Ref": EXEC_ROLE}},
            "DeployRoleName": {"Value": {"Ref": DEPLOY_ROLE}},
            "PublishingUserName": {"Value": {"Ref": PUBLISHING_USER}},
        },
    })
    .to_string()
}

/// The parameters a deployment supplies: the qualifier the names are composed from, the boundary
/// the roles are to be capped by (empty for a deployment that names none) and the apply-to-all
/// flag.
fn parameters(qualifier: &str, boundary: &str, apply_to_all: bool) -> Vec<(String, String)> {
    acknowledging_iam(&[
        member("Parameters.member.1.ParameterKey", "Qualifier"),
        member("Parameters.member.1.ParameterValue", qualifier),
        member(
            "Parameters.member.2.ParameterKey",
            "InputPermissionsBoundary",
        ),
        member("Parameters.member.2.ParameterValue", boundary),
        member(
            "Parameters.member.3.ParameterKey",
            "ApplyPermissionsBoundaryToAllRoles",
        ),
        member(
            "Parameters.member.3.ParameterValue",
            match apply_to_all {
                true => "true",
                false => "false",
            },
        ),
    ])
}

/// Deploy the template under `stack` with `action`, wait for the stack to settle and hold it to
/// `wanted`, answering the `DescribeStacks` body that reported it.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    stack: &str,
    wanted: &str,
    members: &[(String, String)],
) -> String {
    let (http_status, answered) = match action {
        "CreateStack" => create_stack(router, stack, &template(), members).await,
        _ => {
            let mut all = vec![
                member("StackName", stack),
                member("TemplateBody", &template()),
            ];
            all.extend_from_slice(members);
            call(router, action, &all).await
        }
    };
    assert_eq!(
        http_status, 200,
        "case {case:?}: {action} must answer 200, got {http_status} {answered}"
    );
    let described = settled_stack(router, case, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    if settled != wanted {
        let (_, events) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
        panic!("case {case:?}: {action} must reach {wanted}, got {settled:?}; events {events}");
    }
    described
}

/// The boundary IAM reports for one identity, as the pair a client reads
/// (`PermissionsBoundaryArn`, `PermissionsBoundaryType`), or `None` where it reports no boundary
/// member at all.
async fn reported_boundary(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    key: &str,
    name: &str,
) -> Option<(String, String)> {
    let (http_status, body) = iam(router, action, &[(key, name)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: {action}({name:?}) must answer 200, got {http_status} {body}"
    );
    match (
        xml_text(&body, "PermissionsBoundaryArn"),
        xml_text(&body, "PermissionsBoundaryType"),
    ) {
        (Some(arn), kind) => Some((arn, kind.unwrap_or_default())),
        (None, Some(kind)) => panic!(
            "case {case:?}: {action}({name:?}) reported a boundary type {kind:?} and no ARN: \
             {body}"
        ),
        (None, None) => None,
    }
}

/// The unique id IAM minted for one identity (`RoleId`, `UserId`), which an in-place change must
/// leave alone.
async fn unique_id(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    key: &str,
    name: &str,
    member_name: &str,
) -> String {
    let (http_status, body) = iam(router, action, &[(key, name)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: {action}({name:?}) must answer 200, got {http_status} {body}"
    );
    xml_text(&body, member_name).unwrap_or_else(|| {
        panic!("case {case:?}: {action}({name:?}) reported no {member_name}: {body}")
    })
}

/// How many identities IAM counts as bounded by the policy — `Policy$PermissionsBoundaryUsageCount`,
/// "the number of entities (users and roles) for which the policy is used to set the permissions
/// boundary".
async fn boundary_usage_count(router: &MultiServiceRouter, case: &str, policy_arn: &str) -> i64 {
    let (http_status, body) = iam(router, "GetPolicy", &[("PolicyArn", policy_arn)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: GetPolicy({policy_arn:?}) must answer 200, got {http_status} {body}"
    );
    xml_text(&body, "PermissionsBoundaryUsageCount")
        .unwrap_or_else(|| panic!("case {case:?}: GetPolicy reported no usage count: {body}"))
        .parse()
        .unwrap_or_else(|error| panic!("case {case:?}: the usage count must be a number: {error}"))
}

/// Hold `SimulatePrincipalPolicy` for `principal_arn` to the decisions the rule owes: the action
/// the boundary denies is `explicitDeny` for a bounded identity and `allowed` for one carrying no
/// ceiling, while the action the boundary leaves admitted is `allowed` either way — the identity's
/// own grant allows both throughout.
async fn assert_simulated_decisions(
    router: &MultiServiceRouter,
    case: &str,
    principal_arn: &str,
    bounded: bool,
) {
    let params = [
        ("PolicySourceArn".to_string(), principal_arn.to_string()),
        ("ActionNames.member.1".to_string(), DENIED_ACTION.to_string()),
        (
            "ActionNames.member.2".to_string(),
            ADMITTED_ACTION.to_string(),
        ),
    ];
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (http_status, body) = iam(router, "SimulatePrincipalPolicy", &borrowed).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: SimulatePrincipalPolicy({principal_arn:?}) must answer 200, got \
         {http_status} {body}"
    );
    let reported: Vec<(String, String)> = xml_texts(&body, "EvalActionName")
        .into_iter()
        .zip(xml_texts(&body, "EvalDecision"))
        .collect();
    let denied = match bounded {
        true => EXPLICIT_DENY,
        false => ALLOWED,
    };
    let expected = vec![
        (DENIED_ACTION.to_string(), denied.to_string()),
        (ADMITTED_ACTION.to_string(), ALLOWED.to_string()),
    ];
    assert_eq!(
        reported, expected,
        "case {case:?}: {principal_arn:?} must be decided under the ceiling in force on it, got \
         {reported:?} ({body})"
    );
}

/// One deployment: the identities it declares, the boundary policy it names and which of them
/// that boundary caps.
struct Row {
    case: &'static str,
    stack: &'static str,
    qualifier: &'static str,
    /// The path the boundary policy is filed under, as IAM spells a policy path.
    policy_path: &'static str,
    /// Whether the deployment names the boundary at all.
    names_boundary: bool,
    /// The apply-to-all flag the deployment supplies.
    apply_to_all: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a boundary policy at the account root bounds the exec role and the user",
        stack: "boundary-at-the-root",
        qualifier: "rootbnd",
        policy_path: "/",
        names_boundary: true,
        apply_to_all: false,
    },
    Row {
        case: "a boundary policy under a path keeps that path in the ARN",
        stack: "boundary-under-a-path",
        qualifier: "pathbnd",
        policy_path: "/cdk-boundary/with/",
        names_boundary: true,
        apply_to_all: false,
    },
    Row {
        case: "the apply-to-all flag bounds every role of the deployment",
        stack: "boundary-for-all-roles",
        qualifier: "allrolesbnd",
        policy_path: "/cdk/boundaries/team-a/",
        names_boundary: true,
        apply_to_all: true,
    },
    Row {
        case: "no boundary named at all leaves every identity uncapped",
        stack: "boundary-not-named",
        qualifier: "nobnd",
        policy_path: "/",
        names_boundary: false,
        apply_to_all: false,
    },
];

/// The value the deployment supplies for `InputPermissionsBoundary`: the policy as the template's
/// `policy/${InputPermissionsBoundary}` names it, which for a policy under a path carries that
/// path, and nothing at all for a deployment naming no boundary.
fn supplied_boundary(row: &Row, policy_name: &str) -> String {
    match row.names_boundary {
        true => format!("{}{policy_name}", row.policy_path.trim_start_matches('/')),
        false => String::new(),
    }
}

/// The identity names the row's deployment composes, as the stack publishes them.
fn declared_names(described: &str, case: &str) -> (String, String, String) {
    let read = |key: &str| {
        output_value(described, key)
            .unwrap_or_else(|| panic!("case {case:?}: the stack published no {key}: {described}"))
    };
    (
        read("ExecRoleName"),
        read("DeployRoleName"),
        read("PublishingUserName"),
    )
}

/// RULE: every identity a deployment declared with a `PermissionsBoundary` is the one IAM holds
/// that boundary for, with the path the named policy was filed under kept in the ARN; one whose
/// declaration resolved the property away carries none; the policy counts one usage per bounded
/// identity; and a simulation of each identity is decided under the ceiling in force on it.
#[tokio::test]
async fn a_stack_declared_identity_carries_the_boundary_its_template_named() {
    let router = router();

    for row in ROWS {
        let case = row.case;
        let policy_name = format!("cdk-boundary-{}", row.qualifier);
        let boundary_arn = boundary_policy(
            &router,
            case,
            &policy_name,
            row.policy_path,
            &denying("sns"),
        )
        .await;

        let described = deploy(
            &router,
            case,
            "CreateStack",
            row.stack,
            status::CREATE_COMPLETE,
            &parameters(
                row.qualifier,
                &supplied_boundary(row, &policy_name),
                row.apply_to_all,
            ),
        )
        .await;
        let (exec_role, deploy_role, user) = declared_names(&described, case);

        // The boundary each declaration resolved to, as IAM reports it for the identity it
        // created: the policy the template named, with its path, under the one attachment type —
        // and nothing at all where the conditional resolved the property away.
        let bound = Some((boundary_arn.clone(), BOUNDARY_TYPE.to_string()));
        for (identity, action, key, name, expected) in [
            (
                "the execution role",
                "GetRole",
                "RoleName",
                &exec_role,
                match row.names_boundary {
                    true => bound.clone(),
                    false => None,
                },
            ),
            (
                "the deployment role",
                "GetRole",
                "RoleName",
                &deploy_role,
                match row.names_boundary && row.apply_to_all {
                    true => bound.clone(),
                    false => None,
                },
            ),
            (
                "the publishing user",
                "GetUser",
                "UserName",
                &user,
                match row.names_boundary {
                    true => bound.clone(),
                    false => None,
                },
            ),
        ] {
            let reported = reported_boundary(&router, case, action, key, name).await;
            assert_eq!(
                reported, expected,
                "case {case:?}: {identity} ({name:?}) must carry the boundary its declaration \
                 resolved to, got {reported:?}"
            );
        }

        // The boundary is the ceiling in force rather than a record nothing applied: the policy
        // counts the identities it caps, and each identity's simulated decision follows from
        // whether it is one of them.
        let bounded_identities: i64 = match (row.names_boundary, row.apply_to_all) {
            (false, _) => 0,
            (true, false) => 2,
            (true, true) => 3,
        };
        let counted = boundary_usage_count(&router, case, &boundary_arn).await;
        assert_eq!(
            counted, bounded_identities,
            "case {case:?}: {boundary_arn:?} must count one usage per bounded identity, got \
             {counted}"
        );

        for (identity, arn, bounded) in [
            (
                "the execution role",
                format!("arn:aws:iam::{ACCOUNT_ID}:role/{exec_role}"),
                row.names_boundary,
            ),
            (
                "the deployment role",
                format!("arn:aws:iam::{ACCOUNT_ID}:role/{deploy_role}"),
                row.names_boundary && row.apply_to_all,
            ),
            (
                "the publishing user",
                format!("arn:aws:iam::{ACCOUNT_ID}:user/{user}"),
                row.names_boundary,
            ),
        ] {
            assert_simulated_decisions(&router, &format!("{case} / {identity}"), &arn, bounded)
                .await;
        }
    }
}

/// RULE: a later revision that names ANOTHER boundary, or none, moves or removes the ceiling on
/// the identity the stack already has — which keeps its name and the unique id IAM minted for it,
/// because the pair of calls that moves a boundary on an existing identity touches neither.
#[tokio::test]
async fn a_later_declaration_moves_and_removes_the_boundary_in_place() {
    let router = router();
    let case = "the boundary a revision moves";
    let stack = "boundary-moved-in-place";
    let qualifier = "movedbnd";
    let first = "cdk-boundary-first";
    let second = "cdk-boundary-second";
    let first_arn = boundary_policy(&router, case, first, "/", &denying("sns")).await;
    let second_arn = boundary_policy(
        &router,
        case,
        second,
        "/cdk-boundary/second/",
        &denying("ssm"),
    )
    .await;

    let described = deploy(
        &router,
        case,
        "CreateStack",
        stack,
        status::CREATE_COMPLETE,
        &parameters(qualifier, first, false),
    )
    .await;
    let (exec_role, _, user) = declared_names(&described, case);
    let role_id = unique_id(&router, case, "GetRole", "RoleName", &exec_role, "RoleId").await;
    let user_id = unique_id(&router, case, "GetUser", "UserName", &user, "UserId").await;

    // The revision that names ANOTHER boundary: the identity is capped by the new policy, and the
    // one that capped it before counts no usage.
    deploy(
        &router,
        case,
        "UpdateStack",
        stack,
        status::UPDATE_COMPLETE,
        &parameters(
            qualifier,
            &format!("cdk-boundary/second/{second}"),
            false,
        ),
    )
    .await;
    for (identity, action, key, name) in [
        ("the execution role", "GetRole", "RoleName", &exec_role),
        ("the publishing user", "GetUser", "UserName", &user),
    ] {
        let reported = reported_boundary(&router, case, action, key, name).await;
        assert_eq!(
            reported,
            Some((second_arn.clone(), BOUNDARY_TYPE.to_string())),
            "case {case:?}: {identity} ({name:?}) must carry the boundary the revision named, \
             got {reported:?}"
        );
    }
    for (policy_arn, expected) in [(&first_arn, 0_i64), (&second_arn, 2_i64)] {
        let counted = boundary_usage_count(&router, case, policy_arn).await;
        assert_eq!(
            counted, expected,
            "case {case:?}: {policy_arn:?} must count {expected} usages after the move, got \
             {counted}"
        );
    }

    // The revision that names NO boundary: the conditional resolves the property away, so the
    // ceiling is removed and the simulated decision is no longer taken under it.
    deploy(
        &router,
        case,
        "UpdateStack",
        stack,
        status::UPDATE_COMPLETE,
        &parameters(qualifier, "", false),
    )
    .await;
    for (identity, action, key, name) in [
        ("the execution role", "GetRole", "RoleName", &exec_role),
        ("the publishing user", "GetUser", "UserName", &user),
    ] {
        let reported = reported_boundary(&router, case, action, key, name).await;
        assert_eq!(
            reported, None,
            "case {case:?}: {identity} ({name:?}) must carry no boundary once the revision names \
             none, got {reported:?}"
        );
    }
    let counted = boundary_usage_count(&router, case, &second_arn).await;
    assert_eq!(
        counted, 0,
        "case {case:?}: {second_arn:?} must count no usage once nothing is bounded by it, got \
         {counted}"
    );
    assert_simulated_decisions(
        &router,
        &format!("{case} / the uncapped execution role"),
        &format!("arn:aws:iam::{ACCOUNT_ID}:role/{exec_role}"),
        false,
    )
    .await;

    // Both changes were made IN PLACE: the identity the stack created is the one that carries
    // them, under the same name and the same unique id.
    assert_eq!(
        unique_id(&router, case, "GetRole", "RoleName", &exec_role, "RoleId").await,
        role_id,
        "case {case:?}: the role must keep the unique id IAM minted for it"
    );
    assert_eq!(
        unique_id(&router, case, "GetUser", "UserName", &user, "UserId").await,
        user_id,
        "case {case:?}: the user must keep the unique id IAM minted for it"
    );
    assert_eq!(
        exec_role,
        format!("cdk-{qualifier}-cfn-exec-role-{ACCOUNT_ID}-{REGION}"),
        "case {case:?}: the role must keep the name its declaration composed"
    );
}

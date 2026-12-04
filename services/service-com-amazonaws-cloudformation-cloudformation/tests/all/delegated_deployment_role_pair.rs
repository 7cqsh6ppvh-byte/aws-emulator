// SPDX-License-Identifier: CC0-1.0

//! The ROLE PAIR a template declares for a service that deploys on the account's behalf — an
//! administration role a service assumes, and an execution role that administration role
//! assumes, whose permissions are AWS-published managed policies named in `ManagedPolicyArns`.
//!
//! RULE: an `AWS::IAM::Role` whose `ManagedPolicyArns` names ARNs of AWS's own published
//! managed-policy namespace (`arn:aws:iam::aws:policy<path><name>`) is provisioned — every
//! attachment the declaration implies resolves against that published namespace and is served
//! with an empty success — so the resource reaches `CREATE_COMPLETE`, the stack reaches
//! `CREATE_COMPLETE`, and IAM reports exactly the attachments the declaration named. Only an
//! ARN of that namespace that resolves to NO published policy is the missing entity IAM's
//! `NoSuchEntityException` names, and that is what fails the resource and rolls the stack back.
//! What the role's trust document GRANTS is not part of that resolution: a declaration trusting
//! a service principal and one trusting another role of the same stack by ARN are provisioned
//! alike.
//!
//! Why it matters: an attachment of a real, published, attachable ARN reported as nonexistent
//! fails a conforming template, and the client sees a whole-stack rollback instead of the one
//! resource that stopped — with the only signal it does get reading as though the template's
//! author had mistyped an ARN AWS does publish.
//!
//! The rows differ along what the rule generalises over: WHICH published policies one
//! declaration names, HOW MANY it names (one, and several), the PATH AWS files each under (the
//! account root, `/service-role/`, `/job-function/`), and whether every ARN it names resolves to
//! a published policy. The pair's shape is the same in every row, so the trust forms — a list of
//! service principals on the administration role, the sibling role's ARN on the execution role —
//! are exercised by all of them.
//!
//! Everything goes over the wire each service speaks — awsQuery for CloudFormation and for IAM —
//! through the router `tests/all/stack_lifecycle.rs` builds, which mounts IAM beside
//! CloudFormation on one engine exactly as the production router does. The catalog of AWS's
//! published namespace is read from the IAM crate that owns it, so a row cannot claim a
//! publication that crate does not carry.

use std::collections::BTreeMap;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_catalog;

use crate::iam_identity_resources::xml_policy_document;
use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, iam, output_value, resource_event_reason,
    resource_event_statuses, router, settled_stack, xml_blocks, xml_text,
};

/// The logical ids the pair is declared under.
const ADMIN_LOGICAL_ID: &str = "AdminRole";
const EXEC_LOGICAL_ID: &str = "ExecRole";

/// The outputs the template publishes: the administration role's ARN, which is what the
/// execution role's trust document has to name, and the execution role's own name, which is
/// what IAM is called with.
const ADMIN_ARN_OUTPUT: &str = "AdminRoleArn";
const EXEC_NAME_OUTPUT: &str = "ExecRoleName";

/// The service principals the administration role trusts, as a LIST — the deploying service and
/// the control plane that drives it.
const ADMIN_PRINCIPALS: &[&str] = &[
    "cloudformation.amazonaws.com",
    "ssm-quicksetup.amazonaws.com",
];

/// Managed policies AWS publishes, as the ARNs a declaration names them by.
///
/// SOURCE: the AWS Managed Policy Reference ("AWS managed policies", IAM User Guide), which
/// files each of these at the path its ARN spells — the three account-root grants an execution
/// role of a CloudFormation-driven deployment carries, one further root-path grant, and one entry
/// each from the two other paths AWS publishes under, so the rows span the path as well as the
/// name. Each row asserts the catalog the attach path resolves against agrees.
const CLOUDFORMATION_FULL: &str = "arn:aws:iam::aws:policy/AWSCloudFormationFullAccess";
const SSM_FULL: &str = "arn:aws:iam::aws:policy/AmazonSSMFullAccess";
const IAM_FULL: &str = "arn:aws:iam::aws:policy/IAMFullAccess";
const SSM_MANAGED_INSTANCE_CORE: &str = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore";
const LAMBDA_BASIC_EXECUTION: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";
const VIEW_ONLY: &str = "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess";

/// An ARN of AWS's own namespace that resolves to no published policy: a friendly name the
/// published catalog carries no entry for, which is the one case the rule's refused half covers.
const UNPUBLISHED: &str = "arn:aws:iam::aws:policy/AmazonSimparityNeverPublishedDeploymentGrant";

/// IAM's sentence for a `PolicyArn` it resolves no policy under, which is what the failed
/// resource's reason relays: the fixed text around the ARN the request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// One deployment: the stack it installs, the grants its execution role declares, and whether
/// every one of them resolves to a published policy.
struct Row {
    case: &'static str,
    stack: &'static str,
    grants: &'static [&'static str],
    published: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the three account-root grants a CloudFormation-driven execution role carries",
        stack: "deployment-pair-three-root-grants",
        grants: &[CLOUDFORMATION_FULL, SSM_FULL, IAM_FULL],
        published: true,
    },
    Row {
        case: "a single account-root grant",
        stack: "deployment-pair-one-grant",
        grants: &[SSM_MANAGED_INSTANCE_CORE],
        published: true,
    },
    Row {
        case: "grants spanning the three paths AWS publishes under",
        stack: "deployment-pair-every-path",
        grants: &[CLOUDFORMATION_FULL, LAMBDA_BASIC_EXECUTION, VIEW_ONLY],
        published: true,
    },
    Row {
        case: "a published grant beside an ARN AWS publishes no policy under",
        stack: "deployment-pair-unpublished-grant",
        grants: &[SSM_FULL, UNPUBLISHED],
        published: false,
    },
];

/// The administration role's name for a row, and the execution role's: role names are
/// account-global, so each row's pair carries the row's own stack name.
fn admin_role_name(row: &Row) -> String {
    format!("{}-admin", row.stack)
}
fn exec_role_name(row: &Row) -> String {
    format!("{}-exec", row.stack)
}

/// The template one row deploys: the administration role, trusted by the deploying services and
/// carrying an inline policy, and the execution role, trusted by the administration role's own
/// ARN and carrying the row's managed policies.
fn template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            ADMIN_LOGICAL_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": admin_role_name(row),
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": ADMIN_PRINCIPALS},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    // An inline policy, the other way a role declaration states permissions:
                    // it names no sibling resource, so the pair's one dependency is the
                    // execution role's trust document on this role's ARN.
                    "Policies": [{
                        "PolicyName": "assume-the-execution-role",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": "sts:AssumeRole",
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            EXEC_LOGICAL_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": exec_role_name(row),
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"AWS": {"Fn::GetAtt": [ADMIN_LOGICAL_ID, "Arn"]}},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "ManagedPolicyArns": row.grants,
                },
            },
        },
        "Outputs": {
            ADMIN_ARN_OUTPUT: {"Value": {"Fn::GetAtt": [ADMIN_LOGICAL_ID, "Arn"]}},
            EXEC_NAME_OUTPUT: {"Value": {"Ref": EXEC_LOGICAL_ID}},
        },
    })
    .to_string()
}

/// Deploy a row's stack and answer the `DescribeStacks` body it settled with.
async fn deploy(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let (http_status, created) =
        create_stack(router, row.stack, &template(row), &acknowledging_iam(&[])).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: CreateStack must answer 200, got {http_status} {created}"
    );
    settled_stack(router, case, row.stack).await
}

/// One keyed list of an awsQuery answer as the map a client reads it as: each pair taken from the
/// `<member>` carrying BOTH halves, so a member missing one contributes nothing instead of
/// misaligning the rest.
fn pairs_of(body: &str, key: &str, value: &str) -> BTreeMap<String, String> {
    xml_blocks(body, "member")
        .into_iter()
        .filter_map(|entry| Some((xml_text(&entry, key)?, xml_text(&entry, value)?)))
        .collect()
}

/// The policies IAM reports as attached to `name`, as the ARN -> friendly-name map.
async fn attached_policies(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> BTreeMap<String, String> {
    let (http_status, body) = iam(router, "ListAttachedRolePolicies", &[("RoleName", name)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: ListAttachedRolePolicies must answer 200, got {http_status} {body}"
    );
    pairs_of(&body, "PolicyArn", "PolicyName")
}

/// The friendly name a published policy ARN spells: the segment after its path.
fn policy_name_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .expect("a managed policy ARN carries a name")
        .to_string()
}

/// Assert the catalog the attach path resolves against publishes `arn` at the path and under the
/// name that ARN spells, so a row states a publication rather than assuming one.
fn assert_published(case: &str, arn: &str) {
    let entry = iam_catalog::aws_managed_policy(arn)
        .unwrap_or_else(|| panic!("case {case:?}: the catalog must publish {arn:?}"));
    assert_eq!(
        entry.arn(),
        arn,
        "case {case:?}: expected the entry published at {arn:?}, got {:?}",
        entry.arn()
    );
    assert!(
        entry.is_attachable,
        "case {case:?}: AWS publishes {arn:?} as attachable, so the entry must say so"
    );
}

/// RULE, the served half: a declaration naming published managed policies is provisioned, so the
/// pair completes and IAM reports exactly the attachments the declaration named — whatever the
/// count of ARNs, the paths they are filed under, or the principal the role's trust document
/// grants.
#[tokio::test]
async fn an_execution_role_naming_published_grants_completes_with_those_attachments() {
    for row in ROWS.iter().filter(|row| row.published) {
        // A router of its own per row: each deploys into the one account its engine holds.
        let router = router();
        let case = row.case;
        for arn in row.grants {
            assert_published(case, arn);
        }

        let described = deploy(&router, row).await;
        let recorded = resource_event_statuses(&router, case, row.stack, EXEC_LOGICAL_ID).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the pair must deploy, got {described}; the execution role \
             recorded {recorded:?}",
        );

        // The resource itself, not only the stack: the execution role's own event stream must
        // record its create completing and no failure at all.
        assert!(
            recorded.contains(&resource_status::CREATE_COMPLETE.to_string()),
            "case {case:?}: the execution role must record its create completing, got {recorded:?}"
        );
        assert!(
            !recorded
                .iter()
                .any(|reported| reported.ends_with("_FAILED")),
            "case {case:?}: no event of the execution role may be a failure, got {recorded:?}"
        );

        // The handles the stack published for the pair, which is what IAM is then called with.
        let admin_arn = output_value(&described, ADMIN_ARN_OUTPUT).unwrap_or_else(|| {
            panic!("case {case:?}: the stack must publish the administration role's ARN")
        });
        let exec_name = output_value(&described, EXEC_NAME_OUTPUT).unwrap_or_else(|| {
            panic!("case {case:?}: the stack must publish the execution role's name")
        });
        assert_eq!(
            exec_name,
            exec_role_name(row),
            "case {case:?}: expected the declared execution role name, got {exec_name:?}"
        );

        let expected: BTreeMap<String, String> = row
            .grants
            .iter()
            .map(|arn| ((*arn).to_string(), policy_name_of(arn)))
            .collect();
        let reported = attached_policies(&router, case, &exec_name).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: IAM must report exactly the declared attachments, got {reported:?}"
        );

        // And the role IAM holds is the one the declaration described: its trust document names
        // the sibling role's ARN, the form a role assumed by another role carries.
        let (http_status, fetched) = iam(&router, "GetRole", &[("RoleName", &exec_name)]).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetRole must answer 200, got {http_status} {fetched}"
        );
        let trust = xml_policy_document(&fetched, "AssumeRolePolicyDocument").unwrap_or_default();
        assert!(
            trust.contains(&admin_arn),
            "case {case:?}: the execution role must trust {admin_arn:?}, got {trust:?}"
        );
    }
}

/// RULE, the refused half: an ARN of AWS's namespace that resolves to no published policy fails
/// the resource with IAM's own refusal, so the namespace is resolved rather than served wholesale
/// — and the stack does not complete over a role that never carried what it declared.
#[tokio::test]
async fn an_execution_role_naming_an_unpublished_grant_fails_that_resource() {
    for row in ROWS.iter().filter(|row| !row.published) {
        let router = router();
        let case = row.case;
        assert!(
            iam_catalog::aws_managed_policy(UNPUBLISHED).is_none(),
            "case {case:?}: the row's ARN must resolve to no published policy, so what this \
             asserts is the resolution of an unpublished one"
        );

        let described = deploy(&router, row).await;
        assert_ne!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: a declaration naming no policy must not complete: {described}"
        );

        let reason = resource_event_reason(
            &router,
            row.stack,
            EXEC_LOGICAL_ID,
            resource_status::CREATE_FAILED,
        )
        .await;
        assert!(
            reason.contains(&not_attachable(UNPUBLISHED)),
            "case {case:?}: expected the failed resource to relay {:?}, got {reason:?}",
            not_attachable(UNPUBLISHED)
        );
    }
}

/// RULE, read through the one surface that decides it: the ARNs these declarations name are the
/// catalog's own, so the ARN AWS publishes a policy at resolves and the same friendly name under
/// any other published path resolves to nothing — which is why a row's grants are asserted
/// against the catalog rather than against a list spelled twice.
#[tokio::test]
async fn every_declared_grant_resolves_only_at_the_path_aws_publishes_it_at() {
    // The paths AWS files managed policies under, as the catalog carries them.
    const PUBLISHED_PATHS: &[&str] = &[
        "/",
        "/service-role/",
        "/aws-service-role/",
        "/job-function/",
    ];

    for row in ROWS {
        for arn in row.grants.iter().filter(|arn| **arn != UNPUBLISHED) {
            let case = format!("{} / {arn}", row.case);
            assert_published(&case, arn);
            let name = policy_name_of(arn);
            let published_path = iam_catalog::aws_managed_policy(arn)
                .expect("the ARN resolves, as just asserted")
                .path;
            for path in PUBLISHED_PATHS.iter().filter(|path| **path != published_path) {
                let misspelled = format!("arn:aws:iam::aws:policy{path}{name}");
                assert!(
                    iam_catalog::aws_managed_policy(&misspelled).is_none(),
                    "case {case:?}: the path is part of the published identifier, so \
                     {misspelled:?} must resolve to nothing"
                );
            }
        }
    }
}

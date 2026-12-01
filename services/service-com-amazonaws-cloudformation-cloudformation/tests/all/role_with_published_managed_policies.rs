// SPDX-License-Identifier: CC0-1.0

//! A stack-declared IAM role that names AWS-PUBLISHED managed policies: the stack is deployed
//! through CloudFormation and the role is read back through IAM's own wire, the only side that
//! can say what the role really carries.
//!
//! RULE: an `AWS::IAM::Role` whose declaration names managed policies AWS publishes —
//! `ManagedPolicyArns`, and `PermissionsBoundary` for the ceiling — reaches `CREATE_COMPLETE`,
//! and the role IAM holds then reports exactly those attachments and that boundary; a
//! declaration naming an ARN that resolves to NO policy fails that resource with IAM's own
//! refusal. Resolving an ARN of AWS's own namespace is a property of that PUBLISHED namespace
//! rather than of the account: `arn:aws:iam::aws:policy<path><name>` names a policy AWS owns, so
//! the attach the role's provider makes is served and the deployment completes. An ARN of THIS
//! account is the account's own to resolve, and one it holds no policy under is what fails.
//!
//! The same deployment is where a stack's PARAMETERS are read back: CloudFormation reports
//! every parameter the template declares with the value in effect, so one the deployment
//! supplied no value for is reported with the template's own `Default`.
//!
//! The rows differ along what the rule generalises over: the path AWS files each named policy
//! under (the account root, `/service-role/`, `/job-function/`), how many policies one
//! declaration names, whether it names a permissions boundary at all, and whether every ARN it
//! names resolves to a policy.
//!
//! The awsQuery harness, the IAM caller and the stack waiter are this target's shared ones
//! (`tests/all/harness.rs`, re-exported through `tests/all/stack_lifecycle.rs`), so a request
//! here is built and read exactly as every other suite's is.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    create_stack, iam, member, router, settled_stack, xml_blocks, xml_text,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The Region this target's harness signs for, and so the Region the role's name carries.
const REGION: &str = "us-east-1";

/// The logical id the role is declared under.
const ROLE_LOGICAL_ID: &str = "DeploymentRole";

/// The parameter the deployment supplies, and the two the rows leave to their declared
/// `Default` — the values CloudFormation puts in force where a deployment passes none.
const SUPPLIED_PARAMETER: (&str, &str) = ("NamePrefix", "deploy-role");
const DEFAULTED_PARAMETERS: &[(&str, &str)] = &[
    ("ApplyBoundaryToAllRoles", "false"),
    ("Qualifier", "hnb659fds"),
];

/// Managed policies AWS publishes, as the ARNs a declaration names them by.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path its ARN
/// spells — the CloudFormation access family a deploying toolkit's roles carry, beside one
/// `/service-role/` and one `/job-function/` entry, so the rows span the path depth as well as
/// the name.
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";
const CLOUDFORMATION_FULL: &str = "arn:aws:iam::aws:policy/AWSCloudFormationFullAccess";
const LAMBDA_BASIC_EXECUTION: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";
const VIEW_ONLY: &str = "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess";
const POWER_USER: &str = "arn:aws:iam::aws:policy/PowerUserAccess";
const S3_READ_ONLY: &str = "arn:aws:iam::aws:policy/AmazonS3ReadOnlyAccess";

/// A policy ARN of THIS ACCOUNT that names no policy the account holds, for the row about a
/// declaration naming nothing.
///
/// The account is the authority on its own policies, so this is the ARN an attachment resolves
/// nothing under. An ARN in AWS's own namespace is not such a value: that namespace is AWS's to
/// publish and this emulator's catalogue of it only samples it, so an attachment of one is
/// served whether the catalogue carries the name or not.
const UNRESOLVED_POLICY: &str = "arn:aws:iam::000000000000:policy/sim2real-never-created-policy";

/// The sentence IAM refuses a `PolicyArn` that resolves to no policy with, which is what the
/// failed resource's reason carries.
const NOT_ATTACHABLE: &str = "does not exist or is not attachable.";

/// The one attachment type a permissions boundary has
/// (`smithy_query(query="shape",shape="PermissionsBoundaryAttachmentType")` declares the single
/// value AWS reports).
const BOUNDARY_TYPE: &str = "Policy";

/// One deployment: the stack it installs, the policies its role declares, and the boundary the
/// declaration names.
struct Row {
    case: &'static str,
    stack: &'static str,
    managed_policies: &'static [&'static str],
    permissions_boundary: Option<&'static str>,
    /// Whether every ARN the declaration names resolves to a policy.
    published: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "one published policy at the account root, and no boundary",
        stack: "role-one-root-policy",
        managed_policies: &[CLOUDFORMATION_READ_ONLY],
        permissions_boundary: None,
        published: true,
    },
    Row {
        case: "two published policies, one of them under /service-role/, under a boundary",
        stack: "role-two-policies",
        managed_policies: &[CLOUDFORMATION_FULL, LAMBDA_BASIC_EXECUTION],
        permissions_boundary: Some(POWER_USER),
        published: true,
    },
    Row {
        case: "a /job-function/ policy under a boundary of its own",
        stack: "role-job-function-policy",
        managed_policies: &[VIEW_ONLY],
        permissions_boundary: Some(S3_READ_ONLY),
        published: true,
    },
    Row {
        case: "a published policy beside an ARN this account holds no policy under",
        stack: "role-unpublished-policy",
        managed_policies: &[CLOUDFORMATION_READ_ONLY, UNRESOLVED_POLICY],
        permissions_boundary: None,
        published: false,
    },
];

/// The name the declaration's `Fn::Sub` resolves to, with the value in force for each parameter
/// it reads: what the deployment supplied for the prefix, and the template's own `Default` for
/// the qualifier, which no deployment here supplies.
fn role_name() -> String {
    format!(
        "{}-{}-{REGION}",
        SUPPLIED_PARAMETER.1, DEFAULTED_PARAMETERS[1].1
    )
}

/// The template one row deploys: a single role naming the row's managed policies and, where the
/// row states one, its permissions boundary.
fn template(row: &Row) -> String {
    let arns = row
        .managed_policies
        .iter()
        .map(|arn| format!("\"{arn}\""))
        .collect::<Vec<String>>()
        .join(",");
    let boundary = match row.permissions_boundary {
        Some(arn) => format!(",\"PermissionsBoundary\":\"{arn}\""),
        None => String::new(),
    };
    format!(
        r#"{{"AWSTemplateFormatVersion":"2010-09-09",
            "Parameters":{{
              "{supplied}":{{"Type":"String","Default":"stack-role"}},
              "{flag}":{{"Type":"String","Default":"{flag_default}",
                         "AllowedValues":["true","false"]}},
              "{qualifier}":{{"Type":"String","Default":"{qualifier_default}"}}}},
            "Resources":{{"{logical}":{{"Type":"AWS::IAM::Role","Properties":{{
              "RoleName":{{"Fn::Sub":"${{{supplied}}}-${{{qualifier}}}-${{AWS::Region}}"}},
              "AssumeRolePolicyDocument":{{"Version":"2012-10-17","Statement":[{{
                 "Effect":"Allow",
                 "Principal":{{"Service":"cloudformation.amazonaws.com"}},
                 "Action":"sts:AssumeRole"}}]}},
              "ManagedPolicyArns":[{arns}]{boundary}}}}}}},
            "Outputs":{{"RoleName":{{"Value":{{"Ref":"{logical}"}}}}}}}}"#,
        supplied = SUPPLIED_PARAMETER.0,
        flag = DEFAULTED_PARAMETERS[0].0,
        flag_default = DEFAULTED_PARAMETERS[0].1,
        qualifier = DEFAULTED_PARAMETERS[1].0,
        qualifier_default = DEFAULTED_PARAMETERS[1].1,
        logical = ROLE_LOGICAL_ID,
    )
}

/// Deploy a row's stack and answer the `DescribeStacks` body it settled with.
async fn deploy(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let extra = vec![
        // The declaration names the role it creates, which is what this capability covers.
        member("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        member("Parameters.member.1.ParameterKey", SUPPLIED_PARAMETER.0),
        member("Parameters.member.1.ParameterValue", SUPPLIED_PARAMETER.1),
    ];
    let (http_status, created) = create_stack(router, row.stack, &template(row), &extra).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: CreateStack must answer 200, got {http_status} {created}"
    );
    settled_stack(router, case, row.stack).await
}

/// The stack's own events, which is where the reason a failed deployment stopped is read.
async fn stack_events(router: &MultiServiceRouter, row: &Row) -> String {
    let (_, body) = crate::stack_lifecycle::call(
        router,
        "DescribeStackEvents",
        &[member("StackName", row.stack)],
    )
    .await;
    body
}

/// One keyed list of an awsQuery answer as the map a client reads it as: each pair taken from
/// the `<member>` that carries BOTH halves, so a member missing one contributes nothing instead
/// of misaligning the rest.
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

/// The friendly name an AWS-published policy ARN spells: the segment after its path.
fn policy_name_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .expect("a managed policy ARN carries a name")
        .to_string()
}

/// RULE: a stack-declared role naming published managed policies completes, and IAM reports
/// exactly the attachments and the boundary the declaration named.
#[tokio::test]
async fn a_stack_declared_role_carries_the_published_policies_it_named() {
    for row in ROWS.iter().filter(|row| row.published) {
        // A router of its own per row: each row deploys into the one account its engine holds,
        // and every role here carries the same name.
        let router = router();
        let case = row.case;
        let described = deploy(&router, row).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the stack must reach CREATE_COMPLETE, got {described}; events {}",
            stack_events(&router, row).await,
        );

        // The role the stack published, read back by the name its intrinsics resolved to.
        let name = role_name();
        let outputs = pairs_of(&described, "OutputKey", "OutputValue");
        assert_eq!(
            outputs.get("RoleName").map(String::as_str),
            Some(name.as_str()),
            "case {case:?}: the stack must publish the role's name, got {outputs:?}"
        );

        let expected: BTreeMap<String, String> = row
            .managed_policies
            .iter()
            .map(|arn| ((*arn).to_string(), policy_name_of(arn)))
            .collect();
        let reported = attached_policies(&router, case, &name).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: IAM must report the declared attachments, got {reported:?}"
        );

        let (http_status, fetched) = iam(&router, "GetRole", &[("RoleName", &name)]).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetRole must answer 200, got {http_status} {fetched}"
        );
        assert_eq!(
            xml_text(&fetched, "PermissionsBoundaryArn").as_deref(),
            row.permissions_boundary,
            "case {case:?}: the role must carry the boundary the declaration named, got {fetched}"
        );
        assert_eq!(
            xml_text(&fetched, "PermissionsBoundaryType").as_deref(),
            row.permissions_boundary.map(|_| BOUNDARY_TYPE),
            "case {case:?}: a bounded role reports the boundary's attachment type, got {fetched}"
        );
    }
}

/// RULE: a stack reports every parameter its template declares with the value in effect, so one
/// the deployment supplied no value for is reported with the template's `Default`.
#[tokio::test]
async fn a_stack_reports_the_declared_default_of_a_parameter_it_was_not_given() {
    for row in ROWS.iter().filter(|row| row.published) {
        let router = router();
        let case = row.case;
        let described = deploy(&router, row).await;

        let mut expected: BTreeMap<String, String> = DEFAULTED_PARAMETERS
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        expected.insert(
            SUPPLIED_PARAMETER.0.to_string(),
            SUPPLIED_PARAMETER.1.to_string(),
        );
        let reported = pairs_of(&described, "ParameterKey", "ParameterValue");
        assert_eq!(
            reported, expected,
            "case {case:?}: every declared parameter must be reported with the value in force, \
             got {reported:?}"
        );
    }
}

/// RULE: a declaration naming an ARN that resolves to no policy fails that resource with IAM's
/// own refusal, so the deployment does not complete reporting a role that never carried what it
/// declared.
#[tokio::test]
async fn a_role_naming_a_policy_that_resolves_to_nothing_fails_the_resource() {
    for row in ROWS.iter().filter(|row| !row.published) {
        let router = router();
        let case = row.case;
        let described = deploy(&router, row).await;
        assert_ne!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: a declaration naming no policy must not complete: {described}"
        );

        let events = stack_events(&router, row).await;
        assert!(
            events.contains(UNRESOLVED_POLICY) && events.contains(NOT_ATTACHABLE),
            "case {case:?}: the failed resource's reason must carry IAM's refusal of \
             {UNRESOLVED_POLICY:?}, got {events}"
        );
    }
}

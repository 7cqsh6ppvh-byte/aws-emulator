// SPDX-License-Identifier: CC0-1.0

//! The roles a deploying toolkit's bootstrap stack installs, each declaring the AWS-PUBLISHED
//! managed policies its grant is made of, on the assembled emulator.
//!
//! The rule under test: **a managed-policy ARN in AWS's own namespace
//! (`arn:aws:iam::aws:policy<path><name>`) names a policy that is published for every account
//! rather than created in one, so every entry of a stack-declared role's `ManagedPolicyArns` is
//! attached and that role reaches `CREATE_COMPLETE`, and IAM — the only side that can say what a
//! role carries — then reports exactly the policies the declaration named; the missing-entity
//! refusal stays reserved for an ARN that names no policy at all.**
//!
//! Two crates have to agree for that to hold — CloudFormation makes the attach per declared ARN,
//! IAM publishes the namespace and owns the role — so the suite mounts both on one engine the way
//! `core/router/src/lib.rs` does. A bootstrap installs SEVERAL roles in one deployment, each with
//! a grant of its own, and a single ARN its catalog cannot resolve stops the whole environment,
//! so the rows here are one deployment's worth of such roles rather than one role.
//!
//! The rows differ along what the rule generalises over: how many policies one declaration names
//! (one, two, three), the path AWS files each named policy under (the account root,
//! `/service-role/`, `/job-function/`), the access family the name belongs to (a service's
//! full-access policy, its read-only counterpart, the account-wide grants), and whether the
//! declaration names a permissions boundary at all. The last test is the other side of the rule:
//! an ARN of the same namespace that AWS publishes nothing under resolves to no policy, so the
//! resource naming it fails with IAM's own refusal.
//!
//! Two sibling suites read the same rule over narrower estates, and what this one adds to each is
//! the breadth above: `stack_role_with_published_managed_policies.rs` deploys ONE role carrying
//! ONE grant, and `cloudformation_beanstalk_identity_estate.rs` spans the account root and
//! `/service-role/` for the identities one Elastic Beanstalk environment runs on. Neither covers
//! a deployment that installs SEVERAL roles each with a grant of its own — the shape a toolkit
//! bootstrap has, where one unresolvable ARN stops the whole environment — nor a three-policy
//! declaration, the `/job-function/` path, a permissions boundary beside the attachments, or the
//! namespace read (`GetPolicy`) that each attach resolves through. The bootstrap suite
//! `cdk_bootstrap_qualifier_provisions_its_resources.rs` installs a toolkit's roles but declares
//! no `ManagedPolicyArns` at all.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element, pairs_of, physical_ids_of};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The API versions the two awsQuery wires carry.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";
const IAM_VERSION: &str = "2010-05-08";

/// How a stack read waits for the deployment's clock-owed span to come due: look again, with a
/// deadline generous enough that a loaded host still reaches it.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const POLL_ATTEMPTS: usize = 600;

/// The terminal status a created stack and each of its created resources reports.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The conclusion a failed create reaches: CloudFormation removes what the create had made and
/// the stack settles here, through the `ROLLBACK_IN_PROGRESS` the removal runs under.
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The one attachment type a permissions boundary has
/// (`smithy_query(query="shape",shape="PermissionsBoundaryAttachmentType")` declares the single
/// value AWS reports).
const BOUNDARY_TYPE: &str = "Policy";

/// Managed policies AWS publishes, as the ARNs a declaration names them by.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path its ARN
/// spells — the CloudFormation read-only grant a deploying toolkit gives its deployment role and
/// the account-wide ones it gives its execution and lookup roles, beside the service-role and
/// job-function entries an extract-transform-load application's own roles carry, so the rows span
/// the path depth and the access family as well as the name.
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";
const ADMINISTRATOR_ACCESS: &str = "arn:aws:iam::aws:policy/AdministratorAccess";
const READ_ONLY_ACCESS: &str = "arn:aws:iam::aws:policy/ReadOnlyAccess";
const POWER_USER_ACCESS: &str = "arn:aws:iam::aws:policy/PowerUserAccess";
const S3_FULL_ACCESS: &str = "arn:aws:iam::aws:policy/AmazonS3FullAccess";
const LOGS_FULL_ACCESS: &str = "arn:aws:iam::aws:policy/CloudWatchLogsFullAccess";
const STEP_FUNCTIONS_FULL_ACCESS: &str = "arn:aws:iam::aws:policy/AWSStepFunctionsFullAccess";
const VIEW_ONLY_ACCESS: &str = "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess";
const GLUE_SERVICE_ROLE: &str = "arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole";
const LAMBDA_BASIC_EXECUTION: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// A friendly name in AWS's own namespace that AWS publishes no policy under, for the rows about
/// the refusal that namespace reserves for an ARN naming nothing.
///
/// SOURCE: chosen to be absent from the AWS Managed Policy Reference while reading like a member
/// of the published CloudFormation family.
const UNPUBLISHED_POLICY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationNoSuchAccess";

/// The sentence IAM refuses a `PolicyArn` that resolves to no policy with: its fixed text around
/// the ARN the request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// One role a deployment declares: the grant its `ManagedPolicyArns` is made of, and the ceiling
/// its `PermissionsBoundary` names.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    role_name: &'static str,
    managed_policies: &'static [&'static str],
    permissions_boundary: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "the deployment role: one published policy at the account root, no boundary",
        logical_id: "DeploymentActionRole",
        role_name: "bootstrap-deploy-role",
        managed_policies: &[CLOUDFORMATION_READ_ONLY],
        permissions_boundary: None,
    },
    Row {
        case: "the execution role: the account-wide grant under a published boundary",
        logical_id: "CloudFormationExecutionRole",
        role_name: "bootstrap-cfn-exec-role",
        managed_policies: &[ADMINISTRATOR_ACCESS],
        permissions_boundary: Some(POWER_USER_ACCESS),
    },
    Row {
        case: "the lookup role: two read-only grants, one of them a job function",
        logical_id: "LookupRole",
        role_name: "bootstrap-lookup-role",
        managed_policies: &[READ_ONLY_ACCESS, VIEW_ONLY_ACCESS],
        permissions_boundary: None,
    },
    Row {
        case: "the extract-transform-load job role: a service-role grant beside a full-access one",
        logical_id: "EtlJobRole",
        role_name: "etl-glue-job-role",
        managed_policies: &[GLUE_SERVICE_ROLE, S3_FULL_ACCESS],
        permissions_boundary: None,
    },
    Row {
        case: "the workflow function role: three grants spanning two paths",
        logical_id: "EtlFunctionRole",
        role_name: "etl-function-role",
        managed_policies: &[
            LAMBDA_BASIC_EXECUTION,
            LOGS_FULL_ACCESS,
            STEP_FUNCTIONS_FULL_ACCESS,
        ],
        permissions_boundary: None,
    },
];

/// The two services this rule spans, over ONE engine exactly as `core/router/src/lib.rs` mounts
/// them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Post one awsQuery form body to `signing_name`.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudFormation operation.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    query(
        router,
        "cloudformation",
        CLOUDFORMATION_VERSION,
        action,
        members,
    )
    .await
}

/// Call one IAM operation.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    query(router, "iam", IAM_VERSION, action, members).await
}

/// The friendly name an AWS-published policy ARN spells: the segment after its path.
fn policy_name_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .expect("a managed policy ARN carries a name")
        .to_string()
}

/// The path an AWS-published policy ARN spells: what lies between its `policy` segment and the
/// friendly name, with both slashes kept, so the account root reads `/`.
fn policy_path_of(arn: &str) -> String {
    let after_policy = arn
        .split_once(":policy")
        .expect("a managed policy ARN carries a policy segment")
        .1;
    let name = policy_name_of(arn);
    after_policy[..after_policy.len() - name.len()].to_string()
}

/// One role declaration, as the template's `Resources` entry for it.
fn role_declaration(row: &Row) -> String {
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
        r#""{logical}":{{"Type":"AWS::IAM::Role","Properties":{{
             "RoleName":"{role}",
             "AssumeRolePolicyDocument":{{"Version":"2012-10-17","Statement":[{{
                "Effect":"Allow",
                "Principal":{{"Service":"cloudformation.amazonaws.com"}},
                "Action":"sts:AssumeRole"}}]}},
             "ManagedPolicyArns":[{arns}]{boundary}}}}}"#,
        logical = row.logical_id,
        role = row.role_name,
    )
}

/// The template a deployment installs: one role per row it covers.
fn template(rows: &[&Row]) -> String {
    let resources = rows
        .iter()
        .map(|row| role_declaration(row))
        .collect::<Vec<String>>()
        .join(",");
    format!(r#"{{"AWSTemplateFormatVersion":"2010-09-09","Resources":{{{resources}}}}}"#)
}

/// Deploy `rows` as one stack and answer the `DescribeStacks` body it settled with.
async fn deploy(router: &MultiServiceRouter, stack: &str, rows: &[&Row]) -> String {
    let (status, created) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack.to_string()),
            ("TemplateBody", template(rows)),
            // Every declaration here names the role it creates, which this capability covers.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "stack {stack:?}: CreateStack must answer 200, got {status} with body {created}"
    );

    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack.to_string())]).await;
        assert_eq!(
            status, 200,
            "stack {stack:?}: DescribeStacks must answer 200, got {status} with body {body}"
        );
        described = body;
        if !opt_element(&described, "StackStatus")
            .unwrap_or_default()
            .ends_with("_IN_PROGRESS")
        {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let settled = opt_element(&described, "StackStatus").unwrap_or_default();
    assert!(
        !settled.ends_with("_IN_PROGRESS"),
        "stack {stack:?}: expected the deployment to settle within {POLL_ATTEMPTS} looks, it is \
         still {settled:?}: {described}"
    );
    described
}

/// The stack's own events, which is where the reason a failed deployment stopped is read.
async fn stack_events(router: &MultiServiceRouter, stack: &str) -> String {
    let (_, body) = cloudformation(
        router,
        "DescribeStackEvents",
        &[("StackName", stack.to_string())],
    )
    .await;
    body
}

/// Look again at `stack` until it reports `target` as its `StackStatus`, and answer the body that
/// found it — the condition a deployment's conclusion is read through, never a fixed wait.
async fn settled_in(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    target: &str,
) -> String {
    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack.to_string())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {status} with body {body}"
        );
        described = body;
        if opt_element(&described, "StackStatus").as_deref() == Some(target) {
            return described;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: expected the stack to reach {target:?} within {POLL_ATTEMPTS} looks, last \
         read {described}"
    );
}

/// RULE: each entry of a stack-declared role's `ManagedPolicyArns` is attached, so the deployment
/// completes and IAM reports exactly the policies — and the boundary — the declaration named.
#[tokio::test]
async fn every_bootstrap_role_carries_the_published_grant_its_declaration_named() {
    let router = build_router();
    let stack = "bootstrap-roles";
    let rows: Vec<&Row> = ROWS.iter().collect();
    let described = deploy(&router, stack, &rows).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "the bootstrap deployment must reach {CREATE_COMPLETE}, got {described}; events {}",
        stack_events(&router, stack).await,
    );

    // Each declared role exists under the name its declaration gave it, which is the physical id
    // CloudFormation reports for the resource.
    let (status, resources) = cloudformation(
        &router,
        "DescribeStackResources",
        &[("StackName", stack.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeStackResources must answer 200, got {status} with body {resources}"
    );
    let reported = physical_ids_of(&resources);
    let expected: BTreeMap<String, String> = ROWS
        .iter()
        .map(|row| (row.logical_id.to_string(), row.role_name.to_string()))
        .collect();
    assert_eq!(
        reported, expected,
        "the stack must report one created role per declaration, got {reported:?}"
    );

    for row in ROWS {
        let case = row.case;
        let (status, listed) = iam(
            &router,
            "ListAttachedRolePolicies",
            &[("RoleName", row.role_name.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAttachedRolePolicies must answer 200, got {status} {listed}"
        );
        let expected: BTreeMap<String, String> = row
            .managed_policies
            .iter()
            .map(|arn| ((*arn).to_string(), policy_name_of(arn)))
            .collect();
        let reported = pairs_of(&listed, "PolicyArn", "PolicyName");
        assert_eq!(
            reported, expected,
            "case {case:?}: IAM must report the declared attachments, got {reported:?}"
        );

        let (status, fetched) = iam(
            &router,
            "GetRole",
            &[("RoleName", row.role_name.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRole must answer 200, got {status} {fetched}"
        );
        assert_eq!(
            opt_element(&fetched, "PermissionsBoundaryArn").as_deref(),
            row.permissions_boundary,
            "case {case:?}: the role must carry the boundary the declaration named, got {fetched}"
        );
        assert_eq!(
            opt_element(&fetched, "PermissionsBoundaryType").as_deref(),
            row.permissions_boundary.map(|_| BOUNDARY_TYPE),
            "case {case:?}: a bounded role reports the boundary's attachment type, got {fetched}"
        );
    }
}

/// RULE: a grant a deployment names is a policy of AWS's published namespace, so IAM resolves
/// every one of those ARNs on its own — under the friendly name and the path the ARN spells, and
/// as attachable — which is what makes the attach above serveable at all.
#[tokio::test]
async fn every_grant_a_bootstrap_role_names_resolves_in_the_published_namespace() {
    let router = build_router();

    let mut arns: Vec<&str> = ROWS
        .iter()
        .flat_map(|row| {
            row.managed_policies
                .iter()
                .copied()
                .chain(row.permissions_boundary)
        })
        .collect();
    arns.sort_unstable();
    arns.dedup();

    for arn in arns {
        let (status, body) = iam(&router, "GetPolicy", &[("PolicyArn", arn.to_string())]).await;
        assert_eq!(
            status, 200,
            "case {arn:?}: GetPolicy must serve a published policy, got {status}: {body}"
        );
        for (member, expected) in [
            ("Arn", arn.to_string()),
            ("PolicyName", policy_name_of(arn)),
            ("Path", policy_path_of(arn)),
            ("IsAttachable", "true".to_string()),
        ] {
            let reported = element(&body, member);
            assert_eq!(
                reported, expected,
                "case {arn:?}: expected <{member}> {expected:?}, got {reported:?}"
            );
        }
    }
}

/// RULE's other side: an ARN of the same namespace that AWS publishes nothing under resolves to no
/// policy, so IAM refuses the attach as the missing entity and the resource naming it does not
/// complete — the refusal is reserved for an ARN naming nothing, not spent on a published grant.
#[tokio::test]
async fn a_role_naming_an_unpublished_arn_is_refused_as_a_missing_policy() {
    let router = build_router();

    // The direct call first: the operation a deployment makes per declared ARN.
    let role_name = "unpublished-grant-role";
    let trust = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"cloudformation.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;
    let (status, created) = iam(
        &router,
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture CreateRole must answer 200, got {status} {created}"
    );

    let (status, refused) = iam(
        &router,
        "AttachRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyArn", UNPUBLISHED_POLICY.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 404,
        "case {UNPUBLISHED_POLICY:?}: an ARN naming no policy must be refused 404, got {status} \
         {refused}"
    );
    let code = element(&refused, "Code");
    assert_eq!(
        code, "NoSuchEntity",
        "case {UNPUBLISHED_POLICY:?}: expected code \"NoSuchEntity\", got {code:?}: {refused}"
    );
    let message = element(&refused, "Message");
    assert_eq!(
        message,
        not_attachable(UNPUBLISHED_POLICY),
        "case {UNPUBLISHED_POLICY:?}: expected the missing-policy sentence, got {message:?}"
    );

    // And the deployment that names it: the resource fails carrying IAM's own refusal, rather
    // than completing over a grant that resolves to nothing.
    let row = Row {
        case: "a declaration naming an ARN AWS publishes nothing under",
        logical_id: "UnpublishedGrantRole",
        role_name: "stack-unpublished-grant-role",
        managed_policies: &[UNPUBLISHED_POLICY],
        permissions_boundary: None,
    };
    let stack = "bootstrap-role-unpublished-grant";
    let described = deploy(&router, stack, &[&row]).await;
    assert_ne!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {:?}: a declaration naming no policy must not complete: {described}",
        row.case
    );
    // The conclusion such a create reaches: the failed resource is removed again and the stack
    // settles in `ROLLBACK_COMPLETE`, so nothing of the deployment is left standing.
    let rolled_back = settled_in(&router, row.case, stack, ROLLBACK_COMPLETE).await;
    assert_eq!(
        opt_element(&rolled_back, "StackStatus").as_deref(),
        Some(ROLLBACK_COMPLETE),
        "case {:?}: expected the failed create to conclude {ROLLBACK_COMPLETE}, got {rolled_back}",
        row.case
    );
    let events = stack_events(&router, stack).await;
    assert!(
        events.contains(&not_attachable(UNPUBLISHED_POLICY)),
        "case {:?}: the failed resource's reason must carry IAM's refusal of \
         {UNPUBLISHED_POLICY:?}, got {events}",
        row.case
    );
}

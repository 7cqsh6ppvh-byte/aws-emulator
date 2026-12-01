// SPDX-License-Identifier: CC0-1.0

//! An `AWS::IAM::Role` whose `ManagedPolicyArns` name policies AWS publishes in its own
//! namespace is created with every one of them attached, so a stack that builds the
//! identities an Elastic Beanstalk environment runs on goes on to create the Elastic
//! Beanstalk resources that depend on them.
//!
//! The rule under test: **a `PolicyArn` in AWS's own managed-policy namespace
//! (`arn:aws:iam::aws:policy/…`) that names a policy AWS publishes — at the path AWS
//! publishes it at — is attachable in every account, so `AttachRolePolicy` puts it on a role
//! and `ListAttachedRolePolicies` then reports it; only an ARN of that namespace that names
//! NO published policy is refused HTTP 404 `NoSuchEntity`.** Through CloudFormation that
//! decides a whole deployment: a role declaring published ARNs reaches `CREATE_COMPLETE` and
//! the stack proceeds to the resources declared over it, while a role declaring an ARN the
//! namespace does not publish fails with that refusal quoted on its own resource — and the
//! resources that depend on it are never attempted.
//!
//! Three crates have to agree for that to hold (CloudFormation makes the calls, IAM serves
//! the role and resolves the namespace, Elastic Beanstalk serves the resources declared over
//! the identities), so the suite lives here rather than in any one of them.
//!
//! The rows differ along what the rule generalises over: WHICH published policies a role
//! declares and HOW MANY (one, two, and a set naming no Elastic Beanstalk policy at all, so
//! the rule is not a fact about one family), the PATH AWS publishes them at (the account root
//! and `/service-role/`), the identity the attachment is being prepared for (an instance
//! profile's role and a service role, which differ in the service their trust policy admits),
//! whether the template declares an `AWS::IAM::InstanceProfile` over the role, and the Region
//! the stack deploys in.
//!
//! Every expected value is computed here from what the row declares, never read back out of
//! the answer being checked.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam_crate;
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{element, elements, form_encode, members_of, opt_element, outputs_of};

/// Elastic Beanstalk's API version, as its model declares it (`version: 2010-12-01`).
const EB_API_VERSION: &str = "2010-12-01";

/// IAM's API version, as its model declares it (`version: 2010-05-08`).
const IAM_API_VERSION: &str = "2010-05-08";

/// CloudFormation's API version, as its model declares it (`version: 2010-05-15`).
const CFN_API_VERSION: &str = "2010-05-15";

/// How long a poll below waits for a stack to settle: generous, so a loaded host is not what
/// decides the outcome. The spans the services themselves owe are each service's own and far
/// shorter.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll below waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

// The AWS-managed policies these rows attach, each written as the ARN AWS publishes it at.
// SOURCE: the AWS Managed Policy Reference ("AWS managed policies", IAM User Guide), which
// files the Elastic Beanstalk instance-profile and customer-side grants at the account root
// and the service-role grants under `/service-role/`; the same paths the emulator's own
// catalog carries them at (`iam_crate::state::AWS_MANAGED_POLICIES`).

/// The grant a web-server tier environment's instance profile carries.
const WEB_TIER: &str = "arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier";

/// The grant a worker tier environment's instance profile carries.
const WORKER_TIER: &str = "arn:aws:iam::aws:policy/AWSElasticBeanstalkWorkerTier";

/// The grant a multi-container Docker environment's instance profile carries.
const MULTICONTAINER_DOCKER: &str = "arn:aws:iam::aws:policy/AWSElasticBeanstalkMulticontainerDocker";

/// The customer-side half of managed platform updates, carried by an environment's service
/// role.
const MANAGED_UPDATES_CUSTOMER_ROLE: &str =
    "arn:aws:iam::aws:policy/AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy";

/// The enhanced-health grant AWS publishes under the path it files service-role policies at.
const ENHANCED_HEALTH: &str =
    "arn:aws:iam::aws:policy/service-role/AWSElasticBeanstalkEnhancedHealth";

/// The service-role grant AWS publishes beside it, under the same path.
const BEANSTALK_SERVICE: &str = "arn:aws:iam::aws:policy/service-role/AWSElasticBeanstalkService";

/// A published policy of another service entirely, so no assertion here is a fact about one
/// family: the grant an instance profile carries to report metrics and logs.
const CLOUDWATCH_AGENT_SERVER: &str = "arn:aws:iam::aws:policy/CloudWatchAgentServerPolicy";

/// An ARN in the same namespace that names NO published policy: the web tier grant's name
/// with a suffix no publication carries. The test asserts the namespace resolves nothing
/// under it rather than assuming so.
const UNPUBLISHED: &str = "arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTierPolicy";

/// The service an instance profile's role admits, as every Elastic Beanstalk instance
/// profile's trust policy does.
const EC2_SERVICE: &str = "ec2.amazonaws.com";

/// The service an environment's own service role admits.
const BEANSTALK_SERVICE_PRINCIPAL: &str = "elasticbeanstalk.amazonaws.com";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(iam_crate::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(eb::EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one awsQuery operation of `service` in `region`, returning its status and body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    region: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = match service {
        // IAM is a global service, addressed at its own single host.
        "iam" => "iam.amazonaws.com".to_string(),
        service => format!("{service}.{region}.amazonaws.com"),
    };
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service, region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", region, CFN_API_VERSION, action, members).await
}

/// Call one IAM operation, failing the named case unless it answered 200.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, "iam", region, IAM_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from IAM {action}, got {status} with body {body}"
    );
    body
}

/// Call one Elastic Beanstalk operation, failing the named case unless it answered 200.
async fn elasticbeanstalk(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(
        router,
        "elasticbeanstalk",
        region,
        EB_API_VERSION,
        action,
        members,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// A trust policy admitting `service`, written as a template writes one: an inline object.
fn trust(service: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": service },
            "Action": "sts:AssumeRole"
        }]
    })
}

/// Create the stack `stack_name` from `template`, declaring the IAM capability a template
/// carrying IAM resources needs.
async fn create_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_name: &str,
    template: &str,
) {
    let (status, body) = cloudformation(
        router,
        region,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
}

/// Look again until the stack `stack_name` reports a status that is not in progress, and
/// answer the `DescribeStacks` body that reported it.
///
/// The CONDITION is what is waited on, never a fixed time: the spans the services owe are
/// their own, and this only fails where the stack never settles at all.
async fn settled(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_name: &str,
) -> String {
    let started = Instant::now();
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
             {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: the stack never settled, last status {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The policy ARNs IAM reports as attached to `role_name`.
async fn attached_arns(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    role_name: &str,
) -> BTreeSet<String> {
    let body = iam(
        router,
        case,
        region,
        "ListAttachedRolePolicies",
        &[("RoleName", role_name)],
    )
    .await;
    elements(&body, "PolicyArn").into_iter().collect()
}

/// One output of a settled stack, which the row's template publishes.
fn published(case: &str, described: &str, key: &str) -> String {
    outputs_of(described)
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {described}"))
        .clone()
}

/// One row of the attachment table: the policies the role declares, the identity they are
/// being prepared for, and the Region the stack deploys in.
struct Row {
    case: &'static str,
    region: &'static str,
    /// The published ARNs the row's role declares in `ManagedPolicyArns`.
    managed_policies: &'static [&'static str],
    /// The service the role's trust policy admits.
    trusted_service: &'static str,
    /// Whether the row declares an `AWS::IAM::InstanceProfile` over the role.
    instance_profile: bool,
}

/// The template one row deploys: the role carrying its declared ARNs, the instance profile
/// over it where the row declares one, and the names CloudFormation resolved for both.
fn identity_template(row: &Row) -> String {
    let mut resources = json!({
        "Role": {
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": trust(row.trusted_service),
                "ManagedPolicyArns": row.managed_policies
            }
        }
    });
    let mut outputs = json!({ "RoleName": { "Value": { "Ref": "Role" } } });
    if row.instance_profile {
        resources["Profile"] = json!({
            "Type": "AWS::IAM::InstanceProfile",
            "Properties": { "Roles": [{ "Ref": "Role" }] }
        });
        outputs["ProfileName"] = json!({ "Value": { "Ref": "Profile" } });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs
    })
    .to_string()
}

/// RULE: every published ARN a stack's role declares is attached to that role — the stack
/// reaches `CREATE_COMPLETE` and IAM's own reader reports exactly the declared set — and the
/// instance profile declared over such a role holds it.
#[tokio::test]
async fn a_stack_role_carries_every_published_policy_it_declares() {
    let rows = [
        Row {
            case: "one root-path policy on an instance profile's role",
            region: "us-west-2",
            managed_policies: &[WEB_TIER],
            trusted_service: EC2_SERVICE,
            instance_profile: true,
        },
        Row {
            case: "three root-path policies on an instance profile's role, one of another \
                   service's family",
            region: "us-east-1",
            managed_policies: &[WORKER_TIER, MULTICONTAINER_DOCKER, CLOUDWATCH_AGENT_SERVER],
            trusted_service: EC2_SERVICE,
            instance_profile: true,
        },
        Row {
            case: "a root-path policy on a service role, in another Region",
            region: "eu-west-1",
            managed_policies: &[MANAGED_UPDATES_CUSTOMER_ROLE],
            trusted_service: BEANSTALK_SERVICE_PRINCIPAL,
            instance_profile: false,
        },
        Row {
            case: "two policies published under the service-role path, on a service role",
            region: "ap-southeast-2",
            managed_policies: &[ENHANCED_HEALTH, BEANSTALK_SERVICE],
            trusted_service: BEANSTALK_SERVICE_PRINCIPAL,
            instance_profile: false,
        },
    ];
    assert!(
        rows.len() >= 2,
        "the table must span more than one declaration, got {}",
        rows.len()
    );

    let router = build_router();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack_name = format!("eb-identity-stack-{index}");
        create_stack(&router, case, region, &stack_name, &identity_template(row)).await;
        let described = settled(&router, case, region, &stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: a role declaring published policies must reach CREATE_COMPLETE, got \
             {described} with reasons {:?}",
            failure_reasons(&router, case, region, &stack_name).await
        );

        // THE defect this suite is about: each published ARN the declaration named really
        // went onto the role, as IAM's own reader reports it.
        let role_name = published(case, &described, "RoleName");
        let expected: BTreeSet<String> = row
            .managed_policies
            .iter()
            .map(|arn| (*arn).to_string())
            .collect();
        let attached = attached_arns(&router, case, region, &role_name).await;
        assert_eq!(
            attached, expected,
            "case {case:?}: expected the role to carry the declared policies, got {attached:?}"
        );

        // And the instance profile the row declared over it holds that role, which is what
        // an environment's instances are launched with.
        if row.instance_profile {
            let profile_name = published(case, &described, "ProfileName");
            let profile = iam(
                &router,
                case,
                region,
                "GetInstanceProfile",
                &[("InstanceProfileName", &profile_name)],
            )
            .await;
            assert!(
                elements(&profile, "RoleName").contains(&role_name),
                "case {case:?}: expected the instance profile to hold the role {role_name:?}, \
                 got {profile}"
            );
        }
    }
}

/// The `(LogicalResourceId, ResourceStatusReason)` of every failure the stack recorded,
/// which is what a deployment that did not complete has to be read through.
async fn failure_reasons(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_name: &str,
) -> Vec<(String, String)> {
    let (status, body) =
        cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body {body}"
    );
    members_of(&body)
        .into_iter()
        .filter(|event| {
            opt_element(event, "ResourceStatus")
                .is_some_and(|reported| reported.ends_with("_FAILED"))
        })
        .filter_map(|event| {
            Some((
                opt_element(event, "LogicalResourceId")?,
                opt_element(event, "ResourceStatusReason")?,
            ))
        })
        .collect()
}

/// The logical ids the estate template declares, so an assertion names the resource rather
/// than a literal repeated through the file.
const INSTANCE_ROLE: &str = "InstanceRole";
const SERVICE_ROLE: &str = "ServiceRole";
const ENVIRONMENT: &str = "Env";

/// The estate template: the two roles an Elastic Beanstalk environment needs, the instance
/// profile over one of them, and the application and environment declared over both — the
/// shape every published Elastic Beanstalk sample template has.
///
/// `instance_policy` is the ARN the instance role declares, which is what the negative case
/// below varies.
fn estate_template(instance_policy: &str, solution_stack: &str, environment_name: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            INSTANCE_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust(EC2_SERVICE),
                    "ManagedPolicyArns": [instance_policy]
                }
            },
            "InstanceProfile": {
                "Type": "AWS::IAM::InstanceProfile",
                "Properties": { "Roles": [{ "Ref": INSTANCE_ROLE }] }
            },
            SERVICE_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust(BEANSTALK_SERVICE_PRINCIPAL),
                    "ManagedPolicyArns": [MANAGED_UPDATES_CUSTOMER_ROLE]
                }
            },
            "App": {
                "Type": "AWS::ElasticBeanstalk::Application",
                "Properties": { "Description": "the application this estate deploys" }
            },
            ENVIRONMENT: {
                "Type": "AWS::ElasticBeanstalk::Environment",
                "Properties": {
                    "ApplicationName": { "Ref": "App" },
                    "EnvironmentName": environment_name,
                    "SolutionStackName": solution_stack,
                    "OptionSettings": [
                        {
                            "Namespace": "aws:autoscaling:launchconfiguration",
                            "OptionName": "IamInstanceProfile",
                            "Value": { "Ref": "InstanceProfile" }
                        },
                        {
                            "Namespace": "aws:elasticbeanstalk:environment",
                            "OptionName": "ServiceRole",
                            "Value": { "Ref": SERVICE_ROLE }
                        }
                    ]
                }
            }
        },
        "Outputs": {
            "InstanceRoleName": { "Value": { "Ref": INSTANCE_ROLE } },
            "ServiceRoleName": { "Value": { "Ref": SERVICE_ROLE } },
            "AppRef": { "Value": { "Ref": "App" } },
            "EnvRef": { "Value": { "Ref": ENVIRONMENT } }
        }
    })
    .to_string()
}

/// The solution stack the estate runs: the first row of the service's OWN published catalog
/// (`eb::state::SOLUTION_STACKS`, what `ListAvailableSolutionStacks` reports).
fn first_solution_stack() -> String {
    eb::state::SOLUTION_STACKS
        .first()
        .expect("the service publishes at least one solution stack")
        .name()
}

/// RULE, end to end: because every published ARN the estate's roles declare is attachable,
/// the IAM resources are created and the stack proceeds to the resources declared over
/// them — so a stack of the shape every Elastic Beanstalk sample template has reaches
/// `CREATE_COMPLETE` and Elastic Beanstalk itself holds the application and the environment,
/// ready to be acted on.
#[tokio::test]
async fn a_beanstalk_estate_stack_completes_over_its_published_role_policies() {
    let case = "an instance role, a service role and the environment declared over them";
    let region = "us-west-2";
    let environment_name = "estate-env";
    let solution_stack = first_solution_stack();
    let router = build_router();

    create_stack(
        &router,
        case,
        region,
        "eb-estate-stack",
        &estate_template(WEB_TIER, &solution_stack, environment_name),
    )
    .await;
    let described = settled(&router, case, region, "eb-estate-stack").await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: the estate must reach CREATE_COMPLETE, got {described} with reasons {:?}",
        failure_reasons(&router, case, region, "eb-estate-stack").await
    );

    // Each role carries what it declared, read through IAM's own reader.
    for (output, expected) in [
        ("InstanceRoleName", WEB_TIER),
        ("ServiceRoleName", MANAGED_UPDATES_CUSTOMER_ROLE),
    ] {
        let role_name = published(case, &described, output);
        let attached = attached_arns(&router, case, region, &role_name).await;
        assert_eq!(
            attached,
            BTreeSet::from([expected.to_string()]),
            "case {case:?}: expected {role_name:?} to carry {expected:?}, got {attached:?}"
        );
    }

    // And the stack got PAST the identities: the environment declared over them is one
    // Elastic Beanstalk itself holds, on the platform the template named.
    let application = published(case, &described, "AppRef");
    let environment = published(case, &described, "EnvRef");
    assert_eq!(
        environment, environment_name,
        "case {case:?}: expected the environment the template named"
    );
    let environments = elasticbeanstalk(
        &router,
        case,
        region,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", &environment)],
    )
    .await;
    for (member, expected) in [
        ("ApplicationName", application),
        ("SolutionStackName", solution_stack.clone()),
        ("Status", eb::state::STATUS_READY.to_string()),
    ] {
        assert_eq!(
            opt_element(&environments, member),
            Some(expected.clone()),
            "case {case:?}: expected the environment's {member} to be {expected:?}, got \
             {environments}"
        );
    }
    // The option settings the template declared over the identities really configure the
    // environment this service holds.
    let settings = elasticbeanstalk(
        &router,
        case,
        region,
        "DescribeConfigurationSettings",
        &[
            ("ApplicationName", &element(&environments, "ApplicationName")),
            ("EnvironmentName", &environment),
        ],
    )
    .await;
    let instance_role = published(case, &described, "InstanceRoleName");
    let carried = members_of(&settings).into_iter().any(|setting| {
        opt_element(setting, "Namespace").as_deref() == Some("aws:autoscaling:launchconfiguration")
            && opt_element(setting, "OptionName").as_deref() == Some("IamInstanceProfile")
            && opt_element(setting, "Value").is_some()
    });
    assert!(
        carried,
        "case {case:?}: expected the declared instance-profile option (the profile over \
         {instance_role:?}) in the environment's configuration, got {settings}"
    );
}

/// IAM's `NoSuchEntityException` message for a policy ARN an attachment resolves nothing
/// under: fixed text `Policy ` and ` does not exist or is not attachable.` around the ARN the
/// request supplied.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// RULE, the other half: an ARN of the same namespace that names NO published policy is the
/// one refused — the role resource fails carrying IAM's own sentence for that absence, the
/// stack does not complete, and the Elastic Beanstalk resources declared over it are never
/// created.
#[tokio::test]
async fn a_role_naming_an_unpublished_policy_fails_before_the_beanstalk_resources() {
    let case = "an instance role declaring an ARN the namespace does not publish";
    let region = "us-west-2";
    let environment_name = "unresolved-env";
    let router = build_router();

    // The row really names nothing: the one resolution of that namespace carries no entry
    // for it, which is what makes the refusal below correct rather than the defect.
    assert!(
        iam_crate::state::aws_managed_policy(UNPUBLISHED).is_none(),
        "case {case:?}: {UNPUBLISHED} must name no published policy"
    );

    create_stack(
        &router,
        case,
        region,
        "eb-unresolved-stack",
        &estate_template(UNPUBLISHED, &first_solution_stack(), environment_name),
    )
    .await;
    let described = settled(&router, case, region, "eb-unresolved-stack").await;
    let reported = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_ne!(
        reported, "CREATE_COMPLETE",
        "case {case:?}: a role declaring an unpublished ARN cannot be created, so the stack \
         must not complete, got {described}"
    );

    let failures = failure_reasons(&router, case, region, "eb-unresolved-stack").await;
    let role_failure = failures
        .iter()
        .find(|(logical_id, _)| logical_id == INSTANCE_ROLE)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected {INSTANCE_ROLE} to be the failing resource, got {failures:?}")
        });
    assert!(
        role_failure.1.contains(&not_attachable(UNPUBLISHED)),
        "case {case:?}: expected the role's failure to quote IAM's own sentence {:?}, got {:?}",
        not_attachable(UNPUBLISHED),
        role_failure.1
    );
    // And nothing was created in the service whose resources the stack never reached.
    assert!(
        !failures
            .iter()
            .any(|(logical_id, _)| logical_id == ENVIRONMENT),
        "case {case:?}: the environment must never be attempted, got {failures:?}"
    );
    let environments = elasticbeanstalk(
        &router,
        case,
        region,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", environment_name)],
    )
    .await;
    assert!(
        elements(&environments, "EnvironmentId").is_empty(),
        "case {case:?}: no environment may exist, got {environments}"
    );
}

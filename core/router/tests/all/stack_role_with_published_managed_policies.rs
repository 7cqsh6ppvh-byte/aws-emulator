// SPDX-License-Identifier: CC0-1.0

//! A stack-declared IAM role naming an AWS-PUBLISHED managed policy, on the assembled
//! emulator: CloudFormation deploys the role and IAM — the only side that can say what the
//! role carries — reports the attachment and the boundary the declaration named.
//!
//! The rule under test: **resolving a managed-policy ARN in AWS's own namespace
//! (`arn:aws:iam::aws:policy<path><name>`) is a property of the PUBLISHED namespace rather than
//! of the account, so an `AWS::IAM::Role` whose declaration names published policies in
//! `ManagedPolicyArns` and `PermissionsBoundary` reaches `CREATE_COMPLETE` and the role IAM
//! holds carries exactly them.** Two crates have to agree for that to hold — CloudFormation
//! makes the attach and the boundary put, IAM owns the published namespace and the role — so
//! this suite mounts both on one engine the way the emulator does.
//!
//! The table over the forms of that declaration (several policies, the paths AWS files them
//! under, a declaration naming an ARN AWS publishes nothing under) lives in the owning crate's
//! own suite (`services/service-com-amazonaws-cloudformation-cloudformation/tests/all/
//! role_with_published_managed_policies.rs`); what this suite adds is that the two services
//! agree about it when they are assembled into one emulator, over the two rows that differ in
//! whether the declaration names a boundary at all.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, pairs_of};

/// The Region every request here is signed for, and so the Region the role's name carries.
const REGION: &str = "us-east-1";

/// The API versions the two awsQuery wires carry.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";
const IAM_VERSION: &str = "2010-05-08";

/// How a stack read waits for the deployment's clock-owed span to come due: look again, with a
/// deadline generous enough that a loaded host still reaches it.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const POLL_ATTEMPTS: usize = 300;

/// The terminal status a created stack reports.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// Managed policies AWS publishes, as the ARNs a declaration names them by.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path its ARN
/// spells — the CloudFormation read-only grant a deploying toolkit gives its deployment role,
/// and the account-wide policy one row names as that role's ceiling.
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";
const POWER_USER: &str = "arn:aws:iam::aws:policy/PowerUserAccess";

/// One deployment: the stack and the role it declares, and the boundary the declaration names.
struct Row {
    case: &'static str,
    stack: &'static str,
    role: &'static str,
    permissions_boundary: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a deployment role carrying the published policy",
        stack: "assembled-role-plain",
        role: "assembled-deploy-role",
        permissions_boundary: None,
    },
    Row {
        case: "the same role under a published boundary",
        stack: "assembled-role-bounded",
        role: "assembled-bounded-role",
        permissions_boundary: Some(POWER_USER),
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

/// The template one row deploys: a single role naming the published policy and, where the row
/// states one, its permissions boundary.
fn template(row: &Row) -> String {
    let boundary = match row.permissions_boundary {
        Some(arn) => format!(",\"PermissionsBoundary\":\"{arn}\""),
        None => String::new(),
    };
    format!(
        r#"{{"AWSTemplateFormatVersion":"2010-09-09",
            "Resources":{{"DeploymentRole":{{"Type":"AWS::IAM::Role","Properties":{{
              "RoleName":"{role}",
              "AssumeRolePolicyDocument":{{"Version":"2012-10-17","Statement":[{{
                 "Effect":"Allow",
                 "Principal":{{"Service":"cloudformation.amazonaws.com"}},
                 "Action":"sts:AssumeRole"}}]}},
              "ManagedPolicyArns":["{policy}"]{boundary}}}}}}}}}"#,
        role = row.role,
        policy = CLOUDFORMATION_READ_ONLY,
    )
}

/// RULE: the assembled emulator deploys a role declaring published managed policies, and IAM
/// reports the attachment and the boundary the declaration named.
#[tokio::test]
async fn an_assembled_stack_role_carries_the_published_policy_it_named() {
    for row in ROWS {
        // A router of its own per row: each row deploys into the one account its engine holds.
        let router = build_router();
        let case = row.case;
        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", row.stack.to_string()),
                ("TemplateBody", template(row)),
                // The declaration names the role it creates, which this capability covers.
                ("Capabilities.member.1", "CAPABILITY_NAMED_IAM".to_string()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must answer 200, got {status} with body {created}"
        );

        let mut described = String::new();
        for _ in 0..POLL_ATTEMPTS {
            let (status, body) = cloudformation(
                &router,
                "DescribeStacks",
                &[("StackName", row.stack.to_string())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: DescribeStacks must answer 200, got {status} with body {body}"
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
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(CREATE_COMPLETE),
            "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {described}"
        );

        let (status, listed) = iam(
            &router,
            "ListAttachedRolePolicies",
            &[("RoleName", row.role.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAttachedRolePolicies must answer 200, got {status} {listed}"
        );
        let expected: BTreeMap<String, String> = [(
            CLOUDFORMATION_READ_ONLY.to_string(),
            "AWSCloudFormationReadOnlyAccess".to_string(),
        )]
        .into_iter()
        .collect();
        let reported = pairs_of(&listed, "PolicyArn", "PolicyName");
        assert_eq!(
            reported, expected,
            "case {case:?}: IAM must report the declared attachment, got {reported:?}"
        );

        let (status, fetched) = iam(
            &router,
            "GetRole",
            &[("RoleName", row.role.to_string())],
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
    }
}

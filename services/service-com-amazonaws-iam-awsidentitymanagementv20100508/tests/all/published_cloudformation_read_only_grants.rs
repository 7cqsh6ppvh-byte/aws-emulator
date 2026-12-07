// SPDX-License-Identifier: CC0-1.0

//! What a role carrying the AWS-published CLOUDFORMATION READ-ONLY managed policy is allowed,
//! reported by the simulation of its policies, end to end over the awsQuery wire.
//!
//! The RULE under test: **a managed policy this emulator publishes in AWS's own namespace
//! carries the document AWS publishes for it, so a decision taken about a principal the policy
//! is attached to is the decision AWS reaches — `allowed` for an action one of that document's
//! statements covers, and `implicitDeny` for every action no statement of it names.** A
//! published policy whose text is unheld is an attachment nothing can be decided about: every
//! gate in this tree reads such a principal as one it cannot bound, so an unheld document turns
//! a narrow published grant into an unlimited one.
//!
//! That is what makes a delegation chain demonstrable: a deploying role whose only managed
//! grant is this policy may READ stacks and may do nothing else, in this service and in every
//! other.
//!
//! The table spans the rule along the action's SERVICE NAMESPACE (the one the policy is about,
//! and two others), the VERB FAMILY the published document states (`Describe*`, `Get*`,
//! `List*`, `Detect*`, and the two literal actions it names beside them), and whether the
//! document covers the action at all (its read verbs against the write operations of the same
//! service).
//!
//! The awsQuery harness is the one `tests/all/user_lifecycle.rs` owns, and the decision is read
//! through the simulation harness `tests/all/policy_simulation.rs` owns — the same pair
//! `tests/all/published_policy_grants.rs` reads the service-role family's grants through.

use smithy_server_runtime::MultiServiceRouter;

use crate::policy_simulation::{reported, simulate, ALLOWED, IMPLICIT_DENY};
use crate::user_lifecycle::{account_id, call, element, router};

/// The published policy every row attaches: the read-only half of the AWS CloudFormation
/// family, which a deployment toolkit puts on the role it reads a stack's template and events
/// back as.
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";

/// The role every row is a simulation of, created once and attached once.
const ROLE_NAME: &str = "published-cfn-read-only";

/// A trust policy with a single statement, which the role needs to exist at all.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"cloudformation.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The Region every resource ARN of this suite names; IAM itself is global, so this is the
/// Region of the resource the simulated call would be made in.
const REGION: &str = "us-west-2";

/// An ARN of this account in [`REGION`].
fn resource(namespace: &str, resource: &str) -> String {
    format!("arn:aws:{namespace}:{REGION}:{}:{resource}", account_id())
}

/// One row: the action the simulation is asked about, the resource it is asked about, and the
/// decision the published document reaches for that pair.
struct Case {
    /// What this row is about, named in every assertion of it.
    name: &'static str,
    action: &'static str,
    resource_arn: String,
    expected: &'static str,
}

/// The table.
///
/// SOURCE: the AWS Managed Policy Reference entry for `AWSCloudFormationReadOnlyAccess`, whose
/// one statement allows the service's read, enumerate, cost-estimate, template-validation and
/// drift-detection families over every resource. The rows that expect `implicitDeny` are the
/// WRITE operations of the same service — which is what keeps a read-only grant read-only — and
/// two actions of other services, which a document about one namespace says nothing about.
fn cases() -> Vec<Case> {
    let stack = resource("cloudformation", "stack/orders/*");
    vec![
        Case {
            name: "a stack read, from the Describe family",
            action: "cloudformation:DescribeStacks",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            name: "a stack's events, from the same family",
            action: "cloudformation:DescribeStackEvents",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            name: "a template read, from the Get family",
            action: "cloudformation:GetTemplate",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            // An enumeration AWS publishes with no resource type, so it is performed on no
            // resource and a policy permits it on the wildcard resource alone
            // (`state::ACTIONS_WITHOUT_RESOURCE_TYPES` carries that catalog) — which is the
            // resource this row asks about.
            name: "an enumeration, from the List family",
            action: "cloudformation:ListStacks",
            resource_arn: "*".to_string(),
            expected: ALLOWED,
        },
        Case {
            name: "a drift detection, from the Detect family",
            action: "cloudformation:DetectStackDrift",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            name: "a template validated, one of the two literal actions named",
            action: "cloudformation:ValidateTemplate",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            name: "a template's cost estimated, the other literal action",
            action: "cloudformation:EstimateTemplateCost",
            resource_arn: stack.clone(),
            expected: ALLOWED,
        },
        Case {
            name: "a stack created, a write of the same service",
            action: "cloudformation:CreateStack",
            resource_arn: stack.clone(),
            expected: IMPLICIT_DENY,
        },
        Case {
            name: "a stack updated, another write of it",
            action: "cloudformation:UpdateStack",
            resource_arn: stack.clone(),
            expected: IMPLICIT_DENY,
        },
        Case {
            name: "a stack deleted, the third write",
            action: "cloudformation:DeleteStack",
            resource_arn: stack.clone(),
            expected: IMPLICIT_DENY,
        },
        Case {
            name: "a change set executed, a write whose name starts with neither read verb",
            action: "cloudformation:ExecuteChangeSet",
            resource_arn: stack,
            expected: IMPLICIT_DENY,
        },
        Case {
            name: "a bucket created, an action of another service",
            action: "s3:CreateBucket",
            resource_arn: "arn:aws:s3:::orders-assets".to_string(),
            expected: IMPLICIT_DENY,
        },
        Case {
            name: "a role handed over, an action of the identity service",
            action: "iam:PassRole",
            resource_arn: format!("arn:aws:iam::{}:role/orders-exec", account_id()),
            expected: IMPLICIT_DENY,
        },
    ]
}

/// Create the role and attach the published policy to it, answering the ARN IAM minted for the
/// role — read off the response rather than constructed, so the simulation is addressed to the
/// principal IAM actually holds.
async fn role_carrying_the_published_policy(router: &MultiServiceRouter) -> String {
    let (status, body) = call(
        router,
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole must succeed, got {status}: {body}"
    );
    let role_arn = element(&body, "Arn");
    let (status, attached) = call(
        router,
        "AttachRolePolicy",
        &[
            ("RoleName", ROLE_NAME),
            ("PolicyArn", CLOUDFORMATION_READ_ONLY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: AttachRolePolicy {CLOUDFORMATION_READ_ONLY} must succeed, got {status}: \
         {attached}"
    );
    role_arn
}

/// RULE: the grants this published policy carries are the grants AWS publishes for it, so the
/// simulation of a role carrying it allows every action its one statement covers and allows no
/// other — neither a write of the same service nor an action of another one.
#[tokio::test]
async fn the_published_cloudformation_read_only_policy_grants_what_aws_publishes() {
    let router = router();
    let role_arn = role_carrying_the_published_policy(&router).await;
    for case in cases() {
        let (status, body) = simulate(
            &router,
            &role_arn,
            &[case.action],
            &[case.resource_arn.as_str()],
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected SimulatePrincipalPolicy 200, got {status}: {body}",
            case.name
        );
        assert_eq!(
            reported(&body),
            vec![(case.action.to_string(), case.expected.to_string())],
            "case {:?}: expected {} for {} on {}, got {body}",
            case.name,
            case.expected,
            case.action,
            case.resource_arn
        );
    }
}

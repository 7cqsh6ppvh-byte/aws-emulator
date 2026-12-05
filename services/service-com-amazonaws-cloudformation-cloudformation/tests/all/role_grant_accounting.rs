// SPDX-License-Identifier: CC0-1.0

//! What a stack-declared IAM role really CARRIES, counted where IAM keeps each grant: the
//! managed policies attached to it — the ones AWS publishes and the ones this account's own
//! stack created — beside the inline policies embedded in it.
//!
//! RULE: an `AWS::IAM::Role` reaches `CREATE_COMPLETE` when every managed policy its
//! declaration names resolves, and the role IAM then holds reports each grant through the
//! reader that owns it: every `ManagedPolicyArns` entry, and every role an
//! `AWS::IAM::ManagedPolicy` lists, is reported ONCE by `ListAttachedRolePolicies` under the
//! ARN it was attached by, while an inline `Policies` entry is reported only by
//! `ListRolePolicies` — neither list reports the other's grants. An ARN of AWS's own
//! namespace (`arn:aws:iam::aws:policy<path><name>`) names a policy AWS publishes, so
//! attaching one is served, and an ARN of this account names the policy the stack itself
//! created: the two namespaces are what a client partitions the role's attached set by, and
//! an account that cannot resolve one of them cannot provision a role from a published grant
//! at all.
//!
//! Why it matters: a client provisions the roles of an estate first and grants them published
//! AWS-managed policies beside a customer-managed one of its own, so a published ARN reported
//! as nonexistent fails the whole deployment at its first stack, and a grant reported in the
//! wrong list reads as a role holding permissions it was never given.
//!
//! The rows differ along what the rule generalises over: how many published policies one
//! declaration names and under which path AWS files them, whether the stack's own
//! customer-managed policy is attached by the policy's `Roles` list or by a `Ref` in the
//! role's `ManagedPolicyArns`, and how many inline policies the role embeds (none, one, two).
//!
//! SOURCE for every published path and friendly name below: the AWS Managed Policy Reference
//! ("AWS managed policies", IAM User Guide), which files each at the path its ARN spells.
//!
//! The awsQuery harness, the IAM caller and the stack waiter are this target's shared ones
//! (`tests/all/harness.rs`, re-exported through `tests/all/stack_lifecycle.rs`), so a request
//! here is built and read exactly as every other suite's is.

use std::collections::{BTreeMap, BTreeSet};

use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, iam, router, settled_stack, xml_blocks, xml_text, xml_texts,
    ACCOUNT_ID,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical ids the rows declare their two resources under.
const ROLE_LOGICAL_ID: &str = "ApplicationRole";
const CUSTOMER_POLICY_LOGICAL_ID: &str = "ApplicationPolicy";

/// The trust policy every row's role is created with — one statement, so the role exists and
/// nothing here is about who may assume it.
const TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// Managed policies AWS publishes, as the ARNs a declaration names them by: the Amazon S3
/// Tables read-only grant and the account-wide read-only one a read-only estate role carries,
/// the full-access half of the same S3 Tables family, and two further entries that span a
/// second path and a second service family.
const S3_TABLES_READ_ONLY: &str = "arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess";
const S3_TABLES_FULL: &str = "arn:aws:iam::aws:policy/AmazonS3TablesFullAccess";
const READ_ONLY: &str = "arn:aws:iam::aws:policy/ReadOnlyAccess";
const S3_READ_ONLY: &str = "arn:aws:iam::aws:policy/AmazonS3ReadOnlyAccess";
const LAMBDA_BASIC_EXECUTION: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// The account field of AWS's own managed-policy namespace, which is what tells a published
/// policy from one of this account's own in an attached set.
const AWS_NAMESPACE: &str = "aws";

/// How a row's customer-managed policy — the one the stack itself creates — is put on the
/// role: AWS publishes both forms, and which one is used decides which resource depends on
/// which.
#[derive(PartialEq, Eq)]
enum CustomerAttachment {
    /// No `AWS::IAM::ManagedPolicy` at all: the role carries published grants only.
    None,
    /// `AWS::IAM::ManagedPolicy$Roles` names the role, so the policy depends on it.
    ByPolicyRolesList,
    /// `AWS::IAM::Role$ManagedPolicyArns` carries a `Ref` of the policy, so the role depends
    /// on it.
    ByRoleManagedPolicyArns,
}

/// One deployment: the stack it installs, the role it declares, the published policies that
/// role names, how its customer-managed policy is attached, and the inline policies it embeds.
struct Row {
    case: &'static str,
    stack: &'static str,
    role_name: &'static str,
    customer_policy_name: &'static str,
    published: &'static [&'static str],
    customer: CustomerAttachment,
    inline: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "two published policies, a customer-managed policy named by the policy's Roles \
               list, and no inline policy",
        stack: "grants-read-only-role",
        role_name: "application-read-only-role",
        customer_policy_name: "application-read-only-extras",
        published: &[S3_TABLES_READ_ONLY, READ_ONLY],
        customer: CustomerAttachment::ByPolicyRolesList,
        inline: &[],
    },
    Row {
        case: "one published policy, a customer-managed policy the role names by Ref, and one \
               inline policy",
        stack: "grants-writer-role",
        role_name: "application-writer-role",
        customer_policy_name: "application-writer-extras",
        published: &[S3_TABLES_FULL],
        customer: CustomerAttachment::ByRoleManagedPolicyArns,
        inline: &["LedgerWrite"],
    },
    Row {
        case: "no managed policy at all and two inline policies",
        stack: "grants-inline-only-role",
        role_name: "application-inline-only-role",
        customer_policy_name: "unused",
        published: &[],
        customer: CustomerAttachment::None,
        inline: &["LedgerRead", "LedgerWrite"],
    },
    Row {
        case: "three published policies spanning the account root and /service-role/, with no \
               customer-managed and no inline policy",
        stack: "grants-operator-role",
        role_name: "application-operator-role",
        customer_policy_name: "unused",
        published: &[READ_ONLY, S3_READ_ONLY, LAMBDA_BASIC_EXECUTION],
        customer: CustomerAttachment::None,
        inline: &[],
    },
];

/// A one-statement grant document, for the inline and customer-managed policies the rows
/// declare: what they allow is not what this suite is about, only where IAM reports them.
fn grant_document(action: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Action":"{action}","Resource":"*"}}]}}"#
    )
}

/// The template one row deploys: its role, the customer-managed policy where the row has one,
/// and the outputs the role's name and that policy's ARN are read back from.
fn template(row: &Row) -> String {
    let mut arns: Vec<String> = row
        .published
        .iter()
        .map(|arn| format!("\"{arn}\""))
        .collect();
    if row.customer == CustomerAttachment::ByRoleManagedPolicyArns {
        arns.push(format!("{{\"Ref\":\"{CUSTOMER_POLICY_LOGICAL_ID}\"}}"));
    }

    let mut role_properties = vec![
        format!("\"RoleName\":\"{}\"", row.role_name),
        format!("\"AssumeRolePolicyDocument\":{TRUST_POLICY}"),
    ];
    if !arns.is_empty() {
        role_properties.push(format!("\"ManagedPolicyArns\":[{}]", arns.join(",")));
    }
    if !row.inline.is_empty() {
        let embedded: Vec<String> = row
            .inline
            .iter()
            .map(|name| {
                format!(
                    "{{\"PolicyName\":\"{name}\",\"PolicyDocument\":{}}}",
                    grant_document("dynamodb:GetItem")
                )
            })
            .collect();
        role_properties.push(format!("\"Policies\":[{}]", embedded.join(",")));
    }

    let mut resources = vec![format!(
        "\"{ROLE_LOGICAL_ID}\":{{\"Type\":\"AWS::IAM::Role\",\"Properties\":{{{}}}}}",
        role_properties.join(",")
    )];
    let mut outputs = vec![format!(
        "\"RoleName\":{{\"Value\":{{\"Ref\":\"{ROLE_LOGICAL_ID}\"}}}}"
    )];
    if row.customer != CustomerAttachment::None {
        let mut policy_properties = vec![
            format!("\"ManagedPolicyName\":\"{}\"", row.customer_policy_name),
            format!("\"PolicyDocument\":{}", grant_document("s3:GetObject")),
        ];
        if row.customer == CustomerAttachment::ByPolicyRolesList {
            policy_properties.push(format!("\"Roles\":[{{\"Ref\":\"{ROLE_LOGICAL_ID}\"}}]"));
        }
        resources.push(format!(
            "\"{CUSTOMER_POLICY_LOGICAL_ID}\":{{\"Type\":\"AWS::IAM::ManagedPolicy\",\
             \"Properties\":{{{}}}}}",
            policy_properties.join(",")
        ));
        outputs.push(format!(
            "\"CustomerPolicyArn\":{{\"Value\":{{\"Ref\":\"{CUSTOMER_POLICY_LOGICAL_ID}\"}}}}"
        ));
    }

    format!(
        "{{\"AWSTemplateFormatVersion\":\"2010-09-09\",\"Resources\":{{{}}},\"Outputs\":{{{}}}}}",
        resources.join(","),
        outputs.join(",")
    )
}

/// One keyed list of an awsQuery answer as the map a client reads it as: each pair taken from
/// the `<member>` carrying BOTH halves, so a member missing one contributes nothing instead of
/// misaligning the rest.
fn pairs_of(body: &str, key: &str, value: &str) -> BTreeMap<String, String> {
    xml_blocks(body, "member")
        .into_iter()
        .filter_map(|entry| Some((xml_text(&entry, key)?, xml_text(&entry, value)?)))
        .collect()
}

/// The account field of a policy ARN — `arn:<partition>:iam::<account>:policy/…` — which is
/// `aws` for a policy AWS publishes and this account's id for one the account holds.
fn account_of(arn: &str) -> &str {
    arn.split(':').nth(4).unwrap_or_default()
}

/// The stack's own events, which is where the reason a deployment stopped is read.
async fn stack_events(router: &MultiServiceRouter, stack: &str) -> String {
    let (_, body) = crate::stack_lifecycle::call(
        router,
        "DescribeStackEvents",
        &[crate::stack_lifecycle::member("StackName", stack)],
    )
    .await;
    body
}

/// The ARNs IAM reports as ATTACHED to a role.
async fn attached_policy_arns(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
) -> BTreeSet<String> {
    let (http_status, body) =
        iam(router, "ListAttachedRolePolicies", &[("RoleName", role_name)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: ListAttachedRolePolicies must answer 200, got {http_status} {body}"
    );
    pairs_of(&body, "PolicyArn", "PolicyName")
        .into_keys()
        .collect()
}

/// The INLINE policy names IAM reports for a role, read inside the list's own block so no
/// sibling member can be swept up with them.
async fn inline_policy_names(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
) -> BTreeSet<String> {
    let (http_status, body) = iam(router, "ListRolePolicies", &[("RoleName", role_name)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: ListRolePolicies must answer 200, got {http_status} {body}"
    );
    match xml_blocks(&body, "PolicyNames").into_iter().next() {
        Some(block) => xml_texts(&block, "member").into_iter().collect(),
        None => BTreeSet::new(),
    }
}

/// RULE: every row's role completes, and IAM reports each grant where it keeps it — the
/// published and the account's own managed policies as ATTACHED, the embedded ones as INLINE,
/// and neither list carrying the other's.
#[tokio::test]
async fn a_stack_declared_role_reports_every_grant_where_iam_keeps_it() {
    // One router for every row: the role names differ, so the rows share one account, and
    // every stack is created before any is waited on so they settle on the clock together.
    let router = router();
    for row in ROWS {
        let (http_status, body) = create_stack(
            &router,
            row.stack,
            &template(row),
            &acknowledging_iam(&[]),
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {:?}: CreateStack must answer 200, got {http_status} {body}",
            row.case
        );
    }

    for row in ROWS {
        let case = row.case;
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the stack must reach CREATE_COMPLETE, got {described}; events {}",
            stack_events(&router, row.stack).await,
        );

        let outputs = pairs_of(&described, "OutputKey", "OutputValue");
        assert_eq!(
            outputs.get("RoleName").map(String::as_str),
            Some(row.role_name),
            "case {case:?}: the stack must publish the role it created, got {outputs:?}"
        );
        let customer_arn = outputs.get("CustomerPolicyArn").cloned();
        assert_eq!(
            customer_arn.is_some(),
            row.customer != CustomerAttachment::None,
            "case {case:?}: a row with a customer-managed policy must publish its ARN, got \
             {outputs:?}"
        );

        // Every managed policy the declaration named, whichever side named it, reported once.
        let mut expected: BTreeSet<String> =
            row.published.iter().map(|arn| (*arn).to_string()).collect();
        if let Some(arn) = &customer_arn {
            expected.insert(arn.clone());
        }
        let attached = attached_policy_arns(&router, case, row.role_name).await;
        assert_eq!(
            attached, expected,
            "case {case:?}: IAM must report exactly the managed policies the template named, \
             got {attached:?}"
        );

        // The two namespaces an attached set partitions into: AWS's published one, and this
        // account's own.
        let published_count = attached
            .iter()
            .filter(|arn| account_of(arn) == AWS_NAMESPACE)
            .count();
        assert_eq!(
            published_count,
            row.published.len(),
            "case {case:?}: expected {} policy of AWS's own namespace, got {attached:?}",
            row.published.len()
        );
        let own_count = attached
            .iter()
            .filter(|arn| account_of(arn) == ACCOUNT_ID)
            .count();
        assert_eq!(
            own_count,
            usize::from(row.customer != CustomerAttachment::None),
            "case {case:?}: expected the stack's own managed policies under account \
             {ACCOUNT_ID:?}, got {attached:?}"
        );
        assert_eq!(
            published_count + own_count,
            attached.len(),
            "case {case:?}: every attached ARN must be AWS's or this account's, got {attached:?}"
        );

        // An inline policy is the OTHER reader's, so the attached set never carries one and
        // this list carries exactly what the role embedded.
        let inline = inline_policy_names(&router, case, row.role_name).await;
        let expected_inline: BTreeSet<String> =
            row.inline.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(
            inline, expected_inline,
            "case {case:?}: ListRolePolicies must report exactly the embedded policies, got \
             {inline:?}"
        );

        // The customer-managed policy the stack created is a policy IAM can describe, and it
        // counts the attachment the deployment made.
        if let Some(arn) = &customer_arn {
            let (http_status, body) = iam(&router, "GetPolicy", &[("PolicyArn", arn)]).await;
            assert_eq!(
                http_status, 200,
                "case {case:?}: the policy the stack created must be readable, got \
                 {http_status} {body}"
            );
            assert_eq!(
                xml_text(&body, "PolicyName").as_deref(),
                Some(row.customer_policy_name),
                "case {case:?}: expected the policy the declaration named, got {body}"
            );
            assert_eq!(
                xml_text(&body, "AttachmentCount").as_deref(),
                Some("1"),
                "case {case:?}: expected the one attachment the deployment made, got {body}"
            );
        }
    }
}

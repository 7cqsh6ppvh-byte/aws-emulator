// SPDX-License-Identifier: CC0-1.0

//! `CreateChangeSet` given a `TemplateURL`, end to end over the awsQuery wire.
//!
//! RULE: a `TemplateURL` says WHERE the template is and CloudFormation goes and reads that
//! Amazon S3 object with the CALLER's own credentials, so the plan is computed only if the
//! calling principal's IAM policies allow that read — `s3:GetObject` for the current version
//! of the object the URL addresses, `s3:GetObjectVersion` for a reference that names a
//! version. A principal those policies do not allow it for is refused the call with the
//! refusal that read would have been, and no change set and no stack are created for it; a
//! principal they do allow it for gets the change set the staged object plans.
//!
//! The rows differ along what the rule generalises over: what the caller's policy says (no
//! Amazon S3 grant at all, a grant on the object the reference addresses, a grant on another
//! prefix of the same bucket, a grant on another bucket, a wildcard grant, a wildcard grant
//! with an explicit deny over the object), WHICH action the reference asks for (a plain
//! reference and one naming a `versionId`), and which `ChangeSetType` the call carries — the
//! `CREATE` that would bring a stack into existence and the `UPDATE` that plans against a
//! stack that is already there. Beside the table, the decision is asserted to be about the
//! OBJECT the reference addressed rather than about how the URL spells it: one caller granted
//! one key is served for that key in either documented addressing style and refused for a
//! second object staged beside it.

use serde_json::json;

use service_com_amazonaws_cloudformation_cloudformation::state::{
    change_action, change_set_status, change_set_type,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::settle_the_store;
use crate::harness::{call, call_as, member, router_with_engine, xml_text, xml_texts, REGION};
use crate::reference_read_authorization::access_denied;
use crate::stack_lifecycle::user_with_inline_policy;
use crate::template_by_reference::{create_staging_bucket, stage, STAGING_BUCKET};

/// The key the template every row submits by reference is staged under.
const TEMPLATE_KEY: &str = "plans/revised.json";

/// A second object staged beside it, which no row's caller is granted: the object a grant
/// scoped to [`TEMPLATE_KEY`] says nothing about.
const OTHER_TEMPLATE_KEY: &str = "plans/other/revised.json";

/// The inline policy every caller of this suite carries its grants in, as the request
/// spells the policy's name.
const POLICY_NAME: &str = "plan-template-read";

/// The logical ids the staged template declares. The request carries NO `TemplateBody`, so a
/// change set reporting these resources can only have been planned from the object that was
/// read.
const STAGED_RESOURCES: [&str; 2] = ["Gate", "Second"];

/// The one resource the stack the `UPDATE` rows plan against is deployed with, so the staged
/// template adds exactly one resource to it.
const DEPLOYED_RESOURCE: &str = "Gate";

/// The template staged in Amazon S3: two wait condition handles, so a plan computed from it
/// adds both resources to a stack that has none and one resource to the stack the `UPDATE`
/// rows deploy.
fn staged_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Gate": {"Type": "AWS::CloudFormation::WaitConditionHandle"},
            "Second": {"Type": "AWS::CloudFormation::WaitConditionHandle"},
        }
    })
    .to_string()
}

/// The template the stack an `UPDATE` row plans against is created with, submitted inline:
/// one of the two resources the staged object declares.
fn deployed_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Gate": {"Type": "AWS::CloudFormation::WaitConditionHandle"},
        }
    })
    .to_string()
}

/// The addressing styles one staged object may be addressed by.
///
/// Source: Amazon S3's documented request styles — path-style
/// (`https://s3.<region>.amazonaws.com/<bucket>/<key>`) and virtual-hosted
/// (`https://<bucket>.s3.<region>.amazonaws.com/<key>`).
#[derive(Clone, Copy, Debug)]
enum Style {
    PathStyle,
    VirtualHosted,
}

impl Style {
    /// The URL this style spells for one object of the staging bucket.
    fn url(self, key: &str) -> String {
        match self {
            Style::PathStyle => format!("https://s3.{REGION}.amazonaws.com/{STAGING_BUCKET}/{key}"),
            Style::VirtualHosted => {
                format!("https://{STAGING_BUCKET}.s3.{REGION}.amazonaws.com/{key}")
            }
        }
    }
}

/// The ARN of one staged object, which is the resource a policy statement names it by: an
/// Amazon S3 ARN carries no Region and no account segment.
fn object_arn(key: &str) -> String {
    format!("arn:aws:s3:::{STAGING_BUCKET}/{key}")
}

/// One inline policy document: the CloudFormation grant every caller needs to reach the
/// operation at all, plus whatever the row says about Amazon S3.
fn policy(s3: &serde_json::Value) -> String {
    let cloudformation =
        json!({"Effect": "Allow", "Action": "cloudformation:*", "Resource": "*"});
    let statements = std::iter::once(cloudformation)
        .chain(s3.as_array().cloned().unwrap_or_default())
        .collect::<Vec<_>>();
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// A router with the staging bucket created and both objects staged, as a client's own
/// `PutObject` stages a synthesized template before it plans a deployment of it.
async fn staged_router() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    stage(&router, TEMPLATE_KEY, &staged_template()).await;
    stage(&router, OTHER_TEMPLATE_KEY, &staged_template()).await;
    (router, engine)
}

/// `CreateChangeSet` signed as `access_key_id`, naming the staged object by reference.
async fn create_change_set_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    stack: &str,
    change_set: &str,
    change_set_type: &str,
    url: &str,
) -> (u16, String) {
    call_as(
        router,
        access_key_id,
        "CreateChangeSet",
        &[
            member("StackName", stack),
            member("ChangeSetName", change_set),
            member("ChangeSetType", change_set_type),
            member("TemplateURL", url),
        ],
    )
    .await
}

/// One row: what the caller's policy says about Amazon S3, which reference it submits, the
/// type of change set it asks for, and whether the read is then authorized.
struct Row {
    case: &'static str,
    user: &'static str,
    stack: &'static str,
    change_set: &'static str,
    change_set_type: &'static str,
    /// The Amazon S3 statements the caller's policy carries beside the CloudFormation grant.
    s3: serde_json::Value,
    /// The `versionId` the reference names, where the row names one.
    version: Option<&'static str>,
    /// Whether the read is authorized — the change set is created — or refused.
    readable: bool,
}

fn rows() -> Vec<Row> {
    let object = object_arn(TEMPLATE_KEY);
    vec![
        // The recorded trace's own case: a caller granted the CloudFormation action and
        // nothing in Amazon S3.
        Row {
            case: "no Amazon S3 grant at all, planning a new stack",
            user: "cfn-plan-nogrant",
            stack: "csplan-nogrant",
            change_set: "csplan-nogrant-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([]),
            version: None,
            readable: false,
        },
        Row {
            case: "no Amazon S3 grant at all, planning an update of a deployed stack",
            user: "cfn-plan-nogrant-update",
            stack: "csplan-deployed-refused",
            change_set: "csplan-deployed-refused-set",
            change_set_type: change_set_type::UPDATE,
            s3: json!([]),
            version: None,
            readable: false,
        },
        Row {
            case: "a grant of s3:GetObject on the object the reference addresses",
            user: "cfn-plan-granted",
            stack: "csplan-granted",
            change_set: "csplan-granted-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([{"Effect": "Allow", "Action": "s3:GetObject", "Resource": object}]),
            version: None,
            readable: true,
        },
        Row {
            case: "a wildcard grant of every Amazon S3 action, planning an update",
            user: "cfn-plan-wildcard",
            stack: "csplan-deployed-served",
            change_set: "csplan-deployed-served-set",
            change_set_type: change_set_type::UPDATE,
            s3: json!([{"Effect": "Allow", "Action": "s3:*", "Resource": "*"}]),
            version: None,
            readable: true,
        },
        Row {
            case: "a grant on a prefix of the same bucket the object is not under",
            user: "cfn-plan-otherprefix",
            stack: "csplan-otherprefix",
            change_set: "csplan-otherprefix-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([{
                "Effect": "Allow",
                "Action": "s3:GetObject",
                "Resource": object_arn("elsewhere/*"),
            }]),
            version: None,
            readable: false,
        },
        Row {
            case: "a grant on another bucket's objects",
            user: "cfn-plan-otherbucket",
            stack: "csplan-otherbucket",
            change_set: "csplan-otherbucket-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([{
                "Effect": "Allow",
                "Action": "s3:GetObject",
                "Resource": "arn:aws:s3:::another-staging-bucket/*",
            }]),
            version: None,
            readable: false,
        },
        Row {
            case: "a wildcard grant with an explicit deny over the object",
            user: "cfn-plan-denied",
            stack: "csplan-denied",
            change_set: "csplan-denied-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([
                {"Effect": "Allow", "Action": "s3:*", "Resource": "*"},
                {"Effect": "Deny", "Action": "s3:GetObject", "Resource": object},
            ]),
            version: None,
            readable: false,
        },
        Row {
            case: "a reference naming a version, under a grant of the unversioned action alone",
            user: "cfn-plan-unversioned",
            stack: "csplan-unversioned",
            change_set: "csplan-unversioned-set",
            change_set_type: change_set_type::CREATE,
            s3: json!([{"Effect": "Allow", "Action": "s3:GetObject", "Resource": object}]),
            version: Some("Q7mXr2PfLb9ZaN4yTc1KdWsEoVhJu6Gi"),
            readable: false,
        },
    ]
}

/// The change set as `DescribeChangeSet` reads it back for `access_key_id`, once the
/// creation the clock owes has been made due.
async fn describe_change_set_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    stack: &str,
    change_set: &str,
) -> (u16, String) {
    call_as(
        router,
        access_key_id,
        "DescribeChangeSet",
        &[
            member("ChangeSetName", change_set),
            member("StackName", stack),
        ],
    )
    .await
}

/// RULE: the object a `TemplateURL` addresses is read as the CALLER, so a `CreateChangeSet`
/// whose template the calling principal's own policies do not let it read is refused with the
/// refusal that read would be — leaving no change set and no stack behind — and one it may
/// read answers the plan the staged object computes.
#[tokio::test]
async fn a_change_sets_template_reference_is_read_with_the_callers_permissions() {
    let (router, engine) = staged_router().await;
    // The stacks the UPDATE rows plan against, deployed with a template submitted inline and
    // settled before anything plans an update of them.
    for row in rows() {
        if row.change_set_type != change_set_type::UPDATE {
            continue;
        }
        let (code, body) = call(
            &router,
            "CreateStack",
            &[
                member("StackName", row.stack),
                member("TemplateBody", &deployed_template()),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: the stack the update plans against must be created, got {code} {body}",
            row.case
        );
    }
    settle_the_store(&router, &engine).await;

    for row in rows() {
        let document = policy(&row.s3);
        let access_key_id =
            user_with_inline_policy(&router, row.case, row.user, POLICY_NAME, &document).await;
        let mut url = Style::PathStyle.url(TEMPLATE_KEY);
        if let Some(version) = row.version {
            url.push_str(&format!("?versionId={version}"));
        }
        let (code, body) = create_change_set_as(
            &router,
            &access_key_id,
            row.stack,
            row.change_set,
            row.change_set_type,
            &url,
        )
        .await;

        if row.readable {
            assert_eq!(
                code, 200,
                "case {:?}: the change set must be created, got {code} {body}",
                row.case
            );
            assert!(
                xml_text(&body, "Id").is_some() && xml_text(&body, "StackId").is_some(),
                "case {:?}: an accepted create answers a change set id and a stack id, got {body}",
                row.case
            );
            // ...and the plan is the staged object's: the request carried no body, so the
            // resources the change set reports came out of the object that was read.
            settle_the_store(&router, &engine).await;
            let (code, described) =
                describe_change_set_as(&router, &access_key_id, row.stack, row.change_set).await;
            assert_eq!(
                code, 200,
                "case {:?}: the created change set must be describable, got {code} {described}",
                row.case
            );
            assert_eq!(
                xml_text(&described, "Status").as_deref(),
                Some(change_set_status::CREATE_COMPLETE),
                "case {:?}: expected a completed change set, got {described}",
                row.case
            );
            let planned = xml_texts(&described, "LogicalResourceId");
            let expected: Vec<&str> = if row.change_set_type == change_set_type::UPDATE {
                // The deployed stack already carries one of the two staged resources, so the
                // plan adds the other one.
                STAGED_RESOURCES
                    .iter()
                    .copied()
                    .filter(|logical_id| *logical_id != DEPLOYED_RESOURCE)
                    .collect()
            } else {
                STAGED_RESOURCES.to_vec()
            };
            for logical_id in &expected {
                assert!(
                    planned.iter().any(|reported| reported == logical_id),
                    "case {:?}: expected the staged resource {logical_id:?} in the plan, got \
                     {planned:?}",
                    row.case
                );
            }
            assert!(
                xml_texts(&described, "Action")
                    .iter()
                    .all(|action| action == change_action::ADD),
                "case {:?}: expected the staged resources to be planned as adds, got {described}",
                row.case
            );
            continue;
        }

        assert_eq!(
            code, 400,
            "case {:?}: the call must be refused, got {code} {body}",
            row.case
        );
        assert_eq!(
            xml_text(&body, "Code").as_deref(),
            Some("ValidationError"),
            "case {:?}: expected a ValidationError, got {body}",
            row.case
        );
        assert_eq!(
            xml_text(&body, "Message"),
            Some(access_denied()),
            "case {:?}: expected the refusal Amazon S3 would have given the read, got {body}",
            row.case
        );
        // ...and nothing was recorded for the refused call: the change set it named is not
        // there, and a CREATE that was refused brought no stack into existence either. WHICH
        // refusal a read of an absent change set earns depends on what the read could resolve
        // — the change set of a stack that is there is reported as the absent change set it
        // is, and a read naming no stack either is refused for the stack — so what this
        // asserts is that the read is refused and reports no change set.
        let (code, described) =
            describe_change_set_as(&router, &access_key_id, row.stack, row.change_set).await;
        assert!(
            (400..500).contains(&code) && xml_text(&described, "ChangeSetId").is_none(),
            "case {:?}: a refused call must leave no change set, got {code} {described}",
            row.case
        );
        if row.change_set_type == change_set_type::CREATE {
            let (code, stacks) = call_as(
                &router,
                &access_key_id,
                "DescribeStacks",
                &[member("StackName", row.stack)],
            )
            .await;
            assert!(
                (400..500).contains(&code) && xml_text(&stacks, "StackId").is_none(),
                "case {:?}: a refused CREATE must leave no stack, got {code} {stacks}",
                row.case
            );
        } else {
            let (code, listed) = call_as(
                &router,
                &access_key_id,
                "ListChangeSets",
                &[member("StackName", row.stack)],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {:?}: the deployed stack's change sets must be listable, got {code} {listed}",
                row.case
            );
            assert!(
                !xml_texts(&listed, "ChangeSetName")
                    .iter()
                    .any(|name| name == row.change_set),
                "case {:?}: a refused UPDATE must leave no change set on the stack, got {listed}",
                row.case
            );
        }
    }
}

/// RULE: the read is decided on the OBJECT the reference addressed, not on the text of the
/// URL — so one caller granted one key is served for that key in either documented addressing
/// style, and refused for a second object staged beside it in either style.
#[tokio::test]
async fn the_decision_is_about_the_object_and_not_about_how_the_url_spells_it() {
    let (router, _engine) = staged_router().await;
    let document = policy(&json!([{
        "Effect": "Allow",
        "Action": "s3:GetObject",
        "Resource": object_arn(TEMPLATE_KEY),
    }]));
    let access_key_id = user_with_inline_policy(
        &router,
        "one granted key",
        "cfn-plan-onekey",
        POLICY_NAME,
        &document,
    )
    .await;

    // (case, the key the reference addresses, the style it is spelled in, whether the read is
    // authorized, the stack and change-set names the call carries)
    let cases: &[(&str, &str, Style, bool, &str, &str)] = &[
        (
            "the granted object, path-style",
            TEMPLATE_KEY,
            Style::PathStyle,
            true,
            "csplan-onekey-path",
            "csplan-onekey-path-set",
        ),
        (
            "the granted object, virtual-hosted",
            TEMPLATE_KEY,
            Style::VirtualHosted,
            true,
            "csplan-onekey-vhost",
            "csplan-onekey-vhost-set",
        ),
        (
            "an object the grant does not name, path-style",
            OTHER_TEMPLATE_KEY,
            Style::PathStyle,
            false,
            "csplan-onekey-other-path",
            "csplan-onekey-other-path-set",
        ),
        (
            "an object the grant does not name, virtual-hosted",
            OTHER_TEMPLATE_KEY,
            Style::VirtualHosted,
            false,
            "csplan-onekey-other-vhost",
            "csplan-onekey-other-vhost-set",
        ),
    ];
    for (case, key, style, readable, stack, change_set) in cases {
        let (code, body) = create_change_set_as(
            &router,
            &access_key_id,
            stack,
            change_set,
            change_set_type::CREATE,
            &style.url(key),
        )
        .await;
        if *readable {
            assert_eq!(
                code, 200,
                "case {case:?}: the change set must be created, got {code} {body}"
            );
            assert!(
                xml_text(&body, "Id").is_some(),
                "case {case:?}: an accepted create answers a change set id, got {body}"
            );
            continue;
        }
        assert_eq!(
            code, 400,
            "case {case:?}: the call must be refused, got {code} {body}"
        );
        assert_eq!(
            xml_text(&body, "Message"),
            Some(access_denied()),
            "case {case:?}: expected the refusal Amazon S3 would have given the read, got {body}"
        );
    }
}

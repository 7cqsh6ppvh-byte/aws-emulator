// SPDX-License-Identifier: CC0-1.0

//! What a parent reports for a nested stack that has begun UNDOING its own update, end to end
//! over the awsQuery wire.
//!
//! RULE: a stack reports a rollback only once the operation it was asked for has failed, so a
//! child stack CloudFormation reports in one has already failed and the parent's
//! `AWS::CloudFormation::Stack` resource fails at that reading rather than waiting for the
//! rollback to finish. What that resource records is the child's own account AS IT STANDS THEN
//! — the child's stack id, the status it is in, and the reason its own operation failed for.
//! The parent's own rollback is then the child's: a child undoing its failed update is
//! restoring exactly the configuration the parent is putting back, so it is asked for nothing
//! and the parent waits for it — which is what lets every level of a nesting reach
//! `UPDATE_ROLLBACK_COMPLETE`, with the previous configuration really back in the services that
//! own the resources, instead of parking in a rollback nothing could carry out.
//!
//! The rows differ along what the rule generalises over: WHICH of the child's own operations
//! failed, since that is what the child's reason — carried into the parent's — is about: a
//! resource the child's update CHANGED, and one it ADDED.
//!
//! The refusal itself is Amazon RDS's own, as `nested_update_failure_rolls_back_every_level.rs`
//! takes it: the `Parameters` a stack declares for an `AWS::RDS::DBParameterGroup` reach that
//! service as `ModifyDBParameterGroup`, which refuses a value outside the range the parameter
//! publishes — on the change of a group that exists and on the one that follows the create of
//! a group the update adds.

use serde_json::json;

use crate::harness::{
    call, create_stack, failed_resource_reason, member, physical_resource_id, router_with_engine,
    settled_stack_status, stack_event_reasons, xml_texts, REGION,
};
use crate::nested_stacks::{staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::rds;
use crate::template_by_reference::{create_staging_bucket, stage};
use service_com_amazonaws_cloudformation_cloudformation::state::{
    failed_action, resource_failure_summary, resource_status, status,
};
use smithy_server_runtime::MultiServiceRouter;

/// The engine family every parameter group here is created in.
const FAMILY: &str = "mysql8.0";

/// The parameter every group sets: the value in force after the create, the one the accepted
/// change states, and the one outside the domain `DescribeEngineDefaultParameters` publishes
/// for this family — which is what Amazon RDS refuses.
const PARAMETER: &str = "max_connections";
const CREATED_VALUE: &str = "150";
const UPDATED_VALUE: &str = "300";
const REFUSED_VALUE: &str = "200000";

/// The logical id the parent declares its nested stack under, the one the child declares the
/// group it ALREADY HAS under, and the one it declares the group its update ADDS under.
const CHILD: &str = "Child";
const GROUP: &str = "Group";
const ADDED: &str = "Added";

/// One row: which of the child's own resources Amazon RDS refuses, and what the child's own
/// failure is therefore about.
struct Row {
    case: &'static str,
    /// The prefix every stack and group name of the row is built from, so the rows share one
    /// router without colliding.
    name: &'static str,
    /// Whether the refused value is on the group the child's update ADDS rather than on the
    /// one it already has.
    refused_on_the_added_group: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a resource the child's update changed",
            name: "nest-reason-change",
            refused_on_the_added_group: false,
        },
        Row {
            // The recorded shape of the defect: the child's update adds a resource that cannot
            // be brought up, so the child's own reason is about a failed CREATE.
            case: "a resource the child's update added",
            name: "nest-reason-add",
            refused_on_the_added_group: true,
        },
    ]
}

/// The group a row declares, by the name Amazon RDS holds it under.
fn group_name(row: &Row, logical_id: &str) -> String {
    format!("{}-{}", row.name, logical_id.to_lowercase())
}

/// The staged object key the child's template is submitted by, per revision.
fn child_key(row: &Row, revision: &str) -> String {
    format!("{}-child-{revision}.json", row.name)
}

/// One parameter group declaration, setting the one parameter to `value`.
fn group(row: &Row, logical_id: &str, value: &str) -> serde_json::Value {
    json!({
        "Type": "AWS::RDS::DBParameterGroup",
        "Properties": {
            "Description": format!("the {} {logical_id} probe", row.name),
            "Family": FAMILY,
            "DBParameterGroupName": group_name(row, logical_id),
            "Parameters": {PARAMETER: value},
        }
    })
}

/// The child's template, in the revision in force and in the one its update states.
///
/// The row decides which resource carries the value Amazon RDS refuses: the group that already
/// exists, whose change is refused, or the group the update adds, whose create is.
fn child_template(row: &Row, updated: bool) -> String {
    if !updated {
        return json!({"Resources": {GROUP: group(row, GROUP, CREATED_VALUE)}}).to_string();
    }
    if row.refused_on_the_added_group {
        return json!({
            "Resources": {
                GROUP: group(row, GROUP, UPDATED_VALUE),
                ADDED: group(row, ADDED, REFUSED_VALUE),
            }
        })
        .to_string();
    }
    json!({"Resources": {GROUP: group(row, GROUP, REFUSED_VALUE)}}).to_string()
}

/// The parent's template: one nested stack, addressing the revision of the child this
/// deployment deploys.
fn parent_template(row: &Row, updated: bool) -> String {
    let revision = if updated { "v2" } else { "v1" };
    json!({
        "Resources": {
            CHILD: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {"TemplateURL": staged_url(&child_key(row, revision))}
            }
        }
    })
    .to_string()
}

/// The value Amazon RDS reports for one group's parameter, read through its own API as a client
/// reads it.
async fn value_in_rds(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let (code, body) = rds(
        router,
        "DescribeDBParameters",
        &[("DBParameterGroupName", name), ("Source", "user")],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeDBParameters({name}) must answer 200, got {code} {body}"
    );
    xml_texts(&body, "ParameterName")
        .into_iter()
        .zip(xml_texts(&body, "ParameterValue"))
        .find(|(parameter, _)| parameter == PARAMETER)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

#[tokio::test]
async fn a_child_undoing_its_own_update_fails_its_parent_at_that_reading() {
    let (router, _engine) = router_with_engine();
    create_staging_bucket(&router).await;

    for row in rows() {
        let case = row.case;
        stage(&router, &child_key(&row, "v1"), &child_template(&row, false)).await;
        stage(&router, &child_key(&row, "v2"), &child_template(&row, true)).await;

        let (code, body) =
            create_stack(&router, row.name, &parent_template(&row, false), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {body}"
        );
        let created = settled_stack_status(case, &router, REGION, row.name).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the parent and its child created, got {created:?}"
        );
        let child_stack = physical_resource_id(&router, case, row.name, CHILD).await;

        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", row.name),
                member("TemplateBody", &parent_template(&row, true)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must answer 200, got {code} {body}"
        );

        // The parent's resource records the child's own account as it stood when the parent
        // read it: the child undoing its failed update, naming the resources it could not carry
        // through.
        let failed_action = if row.refused_on_the_added_group {
            failed_action::CREATE
        } else {
            failed_action::UPDATE
        };
        let failing_resource = if row.refused_on_the_added_group {
            ADDED
        } else {
            GROUP
        };
        let expected = format!(
            "Embedded stack {child_stack} was not successfully updated. Currently in {} with \
             reason: {}",
            status::UPDATE_ROLLBACK_IN_PROGRESS,
            resource_failure_summary(failed_action, [failing_resource]),
        );
        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.name,
            CHILD,
            resource_status::UPDATE_FAILED,
        )
        .await;
        assert_eq!(
            reason, expected,
            "case {case:?}: expected the parent to report the child as it stood then, got \
             {reason:?}"
        );

        // ...and BOTH stacks complete their rollback: the child's own undoing is what the
        // parent is putting back, so neither is left in a rollback that could not be carried
        // out.
        for stack in [child_stack.as_str(), row.name] {
            let settled = settled_stack_status(case, &router, REGION, stack).await;
            assert_eq!(
                settled,
                status::UPDATE_ROLLBACK_COMPLETE,
                "case {case:?}: expected {stack} to complete its rollback, got {settled:?} with \
                 the reasons {:?}",
                stack_event_reasons(&router, REGION, stack).await
            );
        }

        // ...and the configuration really is back in the service that owns the resources: the
        // group the child already had carries the value it had before the update.
        let name = group_name(&row, GROUP);
        let held = value_in_rds(case, &router, &name).await;
        assert_eq!(
            held, CREATED_VALUE,
            "case {case:?}: expected Amazon RDS to hold {CREATED_VALUE:?} for {name} after the \
             rollback, got {held:?}"
        );
    }
}

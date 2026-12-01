// SPDX-License-Identifier: CC0-1.0

//! The AWS Systems Manager resource types a stack declares BESIDE a parameter, a document and
//! a maintenance window, end to end over the awsQuery wire.
//!
//! RULE: a CloudFormation resource type the registry publishes is one `CreateStack` accepts
//! and provisions — the resource is created in the service that OWNS it, through that
//! service's own API, so a client that deployed the stack and then calls that service with the
//! identifier the stack published reads the resource back. `Template format error:
//! Unrecognized resource types: [...]` is the answer for a type that does not exist at all,
//! and it is the one answer a published type must never get.
//!
//! The rows span the class the rule generalises over — four types of one service, differing in
//! what their create IS and where their identity comes from:
//!
//! * `AWS::SSM::MaintenanceWindowTask` is REGISTERED with the window its `WindowId` names
//!   (`RegisterTaskWithMaintenanceWindow`), and carries the `WindowTaskId` that service
//!   minted;
//! * `AWS::SSM::OpsItem` is CREATED (`CreateOpsItem`) and carries the `OpsItemArn` it built
//!   around the `oi-…` id it minted;
//! * `AWS::SSM::ResourcePolicy` is PUT on the resource its `ResourceArn` names
//!   (`PutResourcePolicy`) and carries the `PolicyId` it minted;
//! * `AWS::SSM::ServiceSetting` is an account-level setting nothing creates: the deployment
//!   OVERWRITES its value (`UpdateServiceSetting`) under the `SettingId` the declaration
//!   states, which is the resource's own identity, and deleting the resource puts the service
//!   team's default back (`ResetServiceSetting`).
//!
//! The other half of the rule is asserted too: where the owning service REFUSES the create,
//! the resource fails and the stack rolls back, carrying that service's own refusal — which is
//! what a setting id no service team provisions is.

use serde_json::{json, Value};

use crate::harness::{
    call, create_stack, member, physical_resource_id, router_with_engine, settled_stack_status,
    xml_text, REGION,
};
use crate::update_rollback_recovery::ssm;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The account every emulated ARN names, which an OpsItemGroup ARN carries.
const ACCOUNT: &str = "000000000000";

/// The OpsItemGroup a resource policy is stored on: "the following resources support Systems
/// Manager resource policies … `OpsItemGroup`", which is the account's own OpsCenter grouping
/// rather than a resource a template creates.
fn ops_item_group_arn() -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitemgroup/default")
}

/// The setting the stack puts a value in force for, the value the service team provisions it
/// with, and the two values the stack's revisions declare for it.
///
/// Source: that setting's own published value set
/// (`/ssm/parameter-store/default-parameter-tier`, whose default is `Standard` and whose other
/// values are `Advanced` and `Intelligent-Tiering`). A setting with THREE values is what makes
/// the delete observable: each revision declares a value that is not the default, so the value
/// in force differs from the default right up to the delete that resets it.
const SETTING_ID: &str = "/ssm/parameter-store/default-parameter-tier";
const SETTING_DEFAULT: &str = "Standard";
const SETTING_CREATED: &str = "Advanced";
const SETTING_UPDATED: &str = "Intelligent-Tiering";

/// A setting id no service team provisions, which `UpdateServiceSetting` refuses
/// `ServiceSettingNotFound`.
const UNKNOWN_SETTING_ID: &str = "/ssm/not-a-setting-any-team-provisions";

/// The logical ids the template declares its resources under.
const WINDOW: &str = "Window";
const TASK: &str = "Task";
const ITEM: &str = "Item";
const POLICY: &str = "Policy";
const SETTING: &str = "Setting";

/// The policy document a row stores on the OpsItemGroup, whose `Sid` is what one revision
/// differs from the next by.
fn policy_document(sid: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": sid,
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
            "Action": "ssm:GetOpsItem",
            "Resource": "*"
        }]
    })
}

/// The template the round-trip test deploys, in the revision `updated` picks: the four
/// Systems Manager types beside the maintenance window the task belongs to.
fn template(stack: &str, updated: bool) -> String {
    let priority = if updated { 2 } else { 1 };
    let title = if updated {
        "the revised operational item"
    } else {
        "the operational item"
    };
    let sid = if updated { "RevisedGrant" } else { "FirstGrant" };
    let setting_value = if updated {
        SETTING_UPDATED
    } else {
        SETTING_CREATED
    };
    json!({
        "Resources": {
            WINDOW: {
                "Type": "AWS::SSM::MaintenanceWindow",
                "Properties": {
                    "Name": format!("{stack}-window"),
                    "Schedule": "cron(0 3 ? * SUN *)",
                    "Duration": 2,
                    "Cutoff": 1,
                    "AllowUnassociatedTargets": true
                }
            },
            TASK: {
                "Type": "AWS::SSM::MaintenanceWindowTask",
                "Properties": {
                    "WindowId": {"Ref": WINDOW},
                    "TaskArn": "AWS-RunPatchBaseline",
                    "TaskType": "RUN_COMMAND",
                    "Name": format!("{stack}-task"),
                    "Priority": priority,
                    "MaxConcurrency": "2",
                    "MaxErrors": "1",
                    "Targets": [{"Key": "InstanceIds", "Values": ["i-0123456789abcdef0"]}],
                    "TaskInvocationParameters": {
                        "MaintenanceWindowRunCommandParameters": {
                            "Comment": "the weekly run",
                            "TimeoutSeconds": 600
                        }
                    }
                }
            },
            ITEM: {
                "Type": "AWS::SSM::OpsItem",
                "Properties": {
                    "Title": title,
                    "Description": "raised by the stack under test",
                    "Source": "cloudformation-ssm-suite",
                    "Priority": 3
                }
            },
            POLICY: {
                "Type": "AWS::SSM::ResourcePolicy",
                "Properties": {
                    "ResourceArn": ops_item_group_arn(),
                    "Policy": policy_document(sid)
                }
            },
            SETTING: {
                "Type": "AWS::SSM::ServiceSetting",
                "Properties": {"Id": SETTING_ID, "Value": setting_value}
            }
        }
    })
    .to_string()
}

/// One Systems Manager read, as `(status, body)` — the front door a client reads these
/// resources back through.
async fn read(
    router: &smithy_server_runtime::MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    ssm(router, operation, request).await
}

/// The value Systems Manager holds for [`SETTING_ID`].
async fn setting_value(router: &smithy_server_runtime::MultiServiceRouter, case: &str) -> String {
    let (status, body) = read(router, "GetServiceSetting", &json!({"SettingId": SETTING_ID})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetServiceSetting({SETTING_ID}) must answer 200, got {status} {body}"
    );
    body.pointer("/ServiceSetting/SettingValue")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The policy ids Systems Manager holds on the OpsItemGroup right now.
async fn policy_ids(router: &smithy_server_runtime::MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, body) = read(
        router,
        "GetResourcePolicies",
        &json!({"ResourceArn": ops_item_group_arn()}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetResourcePolicies must answer 200, got {status} {body}"
    );
    body.get("Policies")
        .and_then(Value::as_array)
        .map(|policies| {
            policies
                .iter()
                .filter_map(|held| held.get("PolicyId").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every `(LogicalResourceId, ResourceStatus, ResourceStatusReason)` the stack's event stream
/// carries, which is what says WHICH resource a deployment could not carry through and why.
async fn events(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String)> {
    let (code, body) = call(
        router,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackEvents must answer 200, got {code} {body}"
    );
    crate::harness::xml_blocks(&body, "member")
        .iter()
        .map(|entry| {
            (
                xml_text(entry, "LogicalResourceId").unwrap_or_default(),
                xml_text(entry, "ResourceStatus").unwrap_or_default(),
                xml_text(entry, "ResourceStatusReason").unwrap_or_default(),
            )
        })
        .collect()
}

#[tokio::test]
async fn every_declared_systems_manager_resource_is_created_in_that_service() {
    const CASE: &str = "the four Systems Manager types of one stack";
    const STACK: &str = "ssm-operations-types";
    let (router, _engine) = router_with_engine();

    let (code, body) = create_stack(
        &router,
        STACK,
        &template(STACK, false),
        // A stack-level tag, which CloudFormation propagates to the resources it creates — a
        // maintenance window among them, that type publishing a `Tags` property its create
        // takes.
        &[
            member("Tags.member.1.Key", "owner"),
            member("Tags.member.1.Value", "platform"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: CreateStack must answer 200 — a published resource type is not an \
         unrecognized one — got {code} {body}"
    );
    let created = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        created,
        status::CREATE_COMPLETE,
        "case {CASE:?}: expected the stack to complete, got {created:?} with the events {:?}",
        events(&router, CASE, STACK).await
    );

    // Each resource, read back through the API of the service that owns it, by the identifier
    // the stack published for it.
    let window_id = physical_resource_id(&router, CASE, STACK, WINDOW).await;
    let task_id = physical_resource_id(&router, CASE, STACK, TASK).await;
    let (status_code, task) = read(
        &router,
        "GetMaintenanceWindowTask",
        &json!({"WindowId": window_id, "WindowTaskId": task_id}),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {CASE:?}: the registered task must be readable at ({window_id}, {task_id}), got \
         {status_code} {task}"
    );
    assert_eq!(
        task.get("TaskArn").and_then(Value::as_str),
        Some("AWS-RunPatchBaseline"),
        "case {CASE:?}: expected the task the template declared, got {task}"
    );
    assert_eq!(
        task.get("Priority").and_then(Value::as_i64),
        Some(1),
        "case {CASE:?}: expected the declared priority, got {task}"
    );
    // The invocation parameters the type spells with the resource noun of each shape reach
    // that service under the member its own task type carries.
    assert_eq!(
        task.pointer("/TaskInvocationParameters/RunCommand/TimeoutSeconds")
            .and_then(Value::as_i64),
        Some(600),
        "case {CASE:?}: expected the declared invocation parameters, got {task}"
    );

    // ...and the window carries the tags CloudFormation gives the resources it creates: the
    // stack-level one the operation supplied, beside the three naming the stack.
    let (status_code, tags) = read(
        &router,
        "ListTagsForResource",
        &json!({"ResourceType": "MaintenanceWindow", "ResourceId": window_id.clone()}),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {CASE:?}: the window's tags must be readable, got {status_code} {tags}"
    );
    let carried: Vec<(String, String)> = tags
        .get("TagList")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get("Key").and_then(Value::as_str)?.to_string(),
                        tag.get("Value").and_then(Value::as_str)?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(
        carried.contains(&("owner".to_string(), "platform".to_string())),
        "case {CASE:?}: expected the stack's own tag on the window, got {carried:?}"
    );
    assert!(
        carried
            .iter()
            .any(|(key, value)| key == "aws:cloudformation:stack-name" && value == STACK),
        "case {CASE:?}: expected CloudFormation's own records on the window, got {carried:?}"
    );

    let ops_item_ref = physical_resource_id(&router, CASE, STACK, ITEM).await;
    // "Ref returns the OpsItem ARN": the identifier Systems Manager built around the id it
    // minted, which is what a client addresses the item by.
    let ops_item_id = ops_item_ref
        .rsplit_once('/')
        .map(|(_, id)| id.to_string())
        .unwrap_or_default();
    assert_eq!(
        ops_item_ref,
        format!("arn:aws:ssm:{REGION}:{ACCOUNT}:opsitem/{ops_item_id}"),
        "case {CASE:?}: expected the OpsItem's ARN as its identifier, got {ops_item_ref:?}"
    );
    let (status_code, item) = read(&router, "GetOpsItem", &json!({"OpsItemId": ops_item_id})).await;
    assert_eq!(
        status_code, 200,
        "case {CASE:?}: the created OpsItem must be readable at {ops_item_id}, got \
         {status_code} {item}"
    );
    assert_eq!(
        item.pointer("/OpsItem/Title").and_then(Value::as_str),
        Some("the operational item"),
        "case {CASE:?}: expected the OpsItem the template declared, got {item}"
    );

    let policy_ref = physical_resource_id(&router, CASE, STACK, POLICY).await;
    // The type's primary identifier is COMPOSITE — the id that service minted and the resource
    // the policy is on — which is what `Ref` returns.
    let (policy_id, held_on) = policy_ref.split_once('|').unwrap_or_else(|| {
        panic!(
            "case {CASE:?}: expected the composite <PolicyId>|<ResourceArn> identifier, got \
             {policy_ref:?}"
        )
    });
    assert_eq!(
        held_on,
        ops_item_group_arn(),
        "case {CASE:?}: expected the identifier to carry the resource the policy is on, got \
         {policy_ref:?}"
    );
    let held = policy_ids(&router, CASE).await;
    assert!(
        held.iter().any(|id| id == policy_id),
        "case {CASE:?}: expected the OpsItemGroup to hold the stored policy {policy_id}, got \
         {held:?}"
    );

    let in_force = setting_value(&router, CASE).await;
    assert_eq!(
        in_force, SETTING_CREATED,
        "case {CASE:?}: expected the declared setting value to be in force, got {in_force:?}"
    );

    // A CHANGED declaration is applied through each owning service's own update API, so what
    // those services hold afterwards is what the new revision states.
    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", STACK),
            member("TemplateBody", &template(STACK, true)),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: UpdateStack must answer 200, got {code} {body}"
    );
    let updated = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        updated,
        status::UPDATE_COMPLETE,
        "case {CASE:?}: expected the update to complete, got {updated:?}"
    );
    let (status_code, task) = read(
        &router,
        "GetMaintenanceWindowTask",
        &json!({"WindowId": window_id, "WindowTaskId": task_id}),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {CASE:?}: the task must still be readable after the update, got {status_code} \
         {task}"
    );
    assert_eq!(
        task.get("Priority").and_then(Value::as_i64),
        Some(2),
        "case {CASE:?}: expected the updated priority in Systems Manager, got {task}"
    );
    let (status_code, item) = read(
        &router,
        "GetOpsItem",
        &json!({"OpsItemId": ops_item_id.clone()}),
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {CASE:?}: the OpsItem must still be readable after the update, got \
         {status_code} {item}"
    );
    assert_eq!(
        item.pointer("/OpsItem/Title").and_then(Value::as_str),
        Some("the revised operational item"),
        "case {CASE:?}: expected the updated title in Systems Manager, got {item}"
    );
    let in_force = setting_value(&router, CASE).await;
    assert_eq!(
        in_force, SETTING_UPDATED,
        "case {CASE:?}: expected the updated setting value to be in force, got {in_force:?}"
    );
    // ...and that value is not the one the service team provisions, so the reset the delete
    // below owes is observable rather than a no-op that reads the same either way.
    assert_ne!(
        in_force, SETTING_DEFAULT,
        "case {CASE:?}: expected the value in force before the delete to differ from the \
         service team's default"
    );

    // ...and the stack's deletion takes each of them back out of that service: the task is
    // deregistered, the OpsItem deleted, the policy removed, the association removed, and the
    // setting put back to the value the service team provisions.
    let (code, body) = call(&router, "DeleteStack", &[member("StackName", STACK)]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DeleteStack must answer 200, got {code} {body}"
    );
    let deleted = crate::harness::settled_stack(CASE, &router, REGION, STACK).await;
    let deleted = xml_text(&deleted, "StackStatus").unwrap_or_default();
    assert!(
        deleted.is_empty() || deleted == status::DELETE_COMPLETE,
        "case {CASE:?}: expected the stack to be deleted, got {deleted:?}"
    );
    let (status_code, task) = read(
        &router,
        "GetMaintenanceWindowTask",
        &json!({"WindowId": window_id, "WindowTaskId": task_id}),
    )
    .await;
    assert_ne!(
        status_code, 200,
        "case {CASE:?}: expected the task to be deregistered with the stack, got {task}"
    );
    // "This operation uses an eventual consistency model, which means the system can take a
    // few minutes to complete this operation": the delete is reported before the item stops
    // answering, so what is waited for is the CONDITION — a read that no longer resolves the
    // item — under a generous deadline.
    let deadline = tokio::time::Instant::now() + crate::harness::SETTLE_DEADLINE;
    loop {
        let (status_code, item) =
            read(&router, "GetOpsItem", &json!({"OpsItemId": ops_item_id.clone()})).await;
        if status_code != 200 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {CASE:?}: expected the OpsItem to be deleted with the stack, it still \
             answers with {item}"
        );
        tokio::time::sleep(crate::harness::SETTLE_POLL_INTERVAL).await;
    }
    let held = policy_ids(&router, CASE).await;
    assert!(
        !held.iter().any(|id| id == policy_id),
        "case {CASE:?}: expected the stored policy {policy_id} to be removed with the stack, \
         got {held:?}"
    );
    let in_force = setting_value(&router, CASE).await;
    assert_eq!(
        in_force, SETTING_DEFAULT,
        "case {CASE:?}: expected the setting to be reset to the service team's default, got \
         {in_force:?}"
    );
}

#[tokio::test]
async fn a_setting_no_service_team_provisions_fails_the_resource() {
    const CASE: &str = "a service setting id Systems Manager holds nothing for";
    const STACK: &str = "ssm-unknown-service-setting";
    let (router, _engine) = router_with_engine();
    let body = json!({
        "Resources": {
            SETTING: {
                "Type": "AWS::SSM::ServiceSetting",
                "Properties": {"Id": UNKNOWN_SETTING_ID, "Value": "true"}
            }
        }
    })
    .to_string();
    let (code, answered) = create_stack(&router, STACK, &body, &[]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: the template is one CloudFormation deploys — the refusal is the \
         owning service's, not the template's — got {code} {answered}"
    );
    let settled = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::ROLLBACK_COMPLETE,
        "case {CASE:?}: expected the stack to roll back on that service's refusal, got \
         {settled:?}"
    );
    let (code, events) = call(
        &router,
        "DescribeStackEvents",
        &[member("StackName", STACK)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DescribeStackEvents must answer 200, got {code} {events}"
    );
    let failed = crate::harness::xml_blocks(&events, "member")
        .into_iter()
        .filter(|entry| {
            xml_text(entry, "LogicalResourceId").as_deref() == Some(SETTING)
                && xml_text(entry, "ResourceStatus").as_deref() == Some("CREATE_FAILED")
        })
        .filter_map(|entry| xml_text(&entry, "ResourceStatusReason"))
        .collect::<Vec<String>>();
    // `ServiceSettingNotFound` carries no message of its own — the code alone states that the
    // setting is not one Systems Manager holds — so what the resource's failure reports is the
    // handler envelope: the call that was refused, and the class that refusal falls in.
    assert!(
        failed.iter().any(|reason| reason
            .contains("Error occurred during operation 'UpdateServiceSetting'")
            && reason.contains("HandlerErrorCode: NotFound")),
        "case {CASE:?}: expected the resource's failure to carry that service's own refusal of \
         the call, got {failed:?}"
    );
}

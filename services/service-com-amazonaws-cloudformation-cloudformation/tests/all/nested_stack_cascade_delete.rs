// SPDX-License-Identifier: CC0-1.0

//! Deleting a stack that OWNS nested stacks, end to end over the awsQuery wire.
//!
//! RULE: a stack's deletion deletes the stacks its `AWS::CloudFormation::Stack` resources
//! created, and everything those stacks created in the services that own it, BEFORE the
//! stack's own deletion completes. So the deletion of such a stack reaches `DELETE_COMPLETE`
//! rather than `DELETE_FAILED` when no owning service refuses a resource, the stack is
//! thereafter not found by NAME (`ValidationError`, "Stack with id <name> does not exist")
//! while each stack of the hierarchy still answers by its own stack id reporting
//! `DELETE_COMPLETE`, and nothing a child created outlives the cascade.
//!
//! Termination protection is read over the same hierarchy: it belongs to the stack at the TOP
//! of it, so a request to change it on a stack another stack's resource created is refused
//! `400 ValidationError` naming that substack and nothing else, a protected root refuses the
//! deletion, and clearing it on the root lets the cascade through — which is the sequence a
//! client that tears down what it deployed drives.
//!
//! The rows differ along what the rule generalises over: how the parent was DEPLOYED
//! (`CreateStack`, and the `CREATE` change set a deploy tool executes), HOW MANY nested stacks
//! one parent declares (one and two), whether the parent declares a resource of its OWN beside
//! them, and whether the deletion ADDRESSES the parent by name or by its stack id. The
//! substack whose protection is refused is addressed both ways across the rows.
//!
//! Nothing here sleeps for a span the emulator owes: the store's due instants are pulled into
//! the past and an ordinary read settles it ([`settle_the_store`]), and every status is read
//! through the harness's poll-for-the-condition waiter.

use serde_json::{json, Value};

use crate::application_signals_resource_types::output;
use crate::change_set_lifecycle::{create_change_set, execute_change_set, settle_the_store};
use crate::harness::{
    call, create_stack, member, refusal, router_with_engine, settled_stack, xml_blocks, xml_text,
    xml_texts, REGION,
};
use crate::nested_stacks::{physical_resource_id, staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::describe_stack;
use crate::template_by_reference::{create_staging_bucket, stage};
use crate::update_rollback_recovery::ssm;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The error code every awsQuery refusal of this service carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// The error AWS Systems Manager refuses a read of a parameter it does not hold with, which is
/// what says the parameter a deleted child created is gone.
const PARAMETER_NOT_FOUND: &str = "ParameterNotFound";

/// The output key every child template publishes the parameter it created under.
const PARAM_NAME_OUTPUT: &str = "ParamName";

/// How a request names the stack it is about: both forms `StackName` takes.
#[derive(Clone, Copy, Debug)]
enum Named {
    ByName,
    ById,
}

/// How the parent was deployed.
#[derive(Clone, Copy, Debug)]
enum Deployed {
    /// `CreateStack` with the template inline.
    Created,
    /// A `CREATE` change set, then `ExecuteChangeSet` — the path a deploy tool takes.
    ThroughAChangeSet,
}

/// One row: the parent, the nested stacks it declares and how the case drives it.
#[derive(Debug)]
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The logical ids the parent declares its nested stacks under.
    children: &'static [&'static str],
    /// Whether the parent declares a parameter of its OWN beside the nested stacks.
    own_parameter: bool,
    deployed: Deployed,
    /// How the deletion addresses the parent.
    deleted: Named,
    /// How the refused protection request addresses the substack.
    protection_names: Named,
}

const ROWS: &[Row] = &[
    Row {
        case: "one nested stack, created inline, deleted by name",
        stack: "cascade-one",
        children: &["Child"],
        own_parameter: false,
        deployed: Deployed::Created,
        deleted: Named::ByName,
        protection_names: Named::ById,
    },
    Row {
        case: "one nested stack beside a resource of the parent's own, deployed through a \
               change set, deleted by stack id",
        stack: "cascade-mixed",
        children: &["ChildNestedStackChildNestedStackResourceC40294CA"],
        own_parameter: true,
        deployed: Deployed::ThroughAChangeSet,
        deleted: Named::ById,
        protection_names: Named::ByName,
    },
    Row {
        case: "two nested stacks under one parent, created inline, deleted by name",
        stack: "cascade-two",
        children: &["First", "Second"],
        own_parameter: false,
        deployed: Deployed::Created,
        deleted: Named::ByName,
        protection_names: Named::ById,
    },
];

/// The key one row's child template is staged under.
fn child_key(row: &Row, logical_id: &str) -> String {
    format!("{}-{logical_id}-child.json", row.stack)
}

/// A child template: one Systems Manager parameter, whose generated name it publishes.
///
/// The parameter is what says the cascade really reached the child's own resources — it lives
/// in the service that OWNS it, so that service's read decides whether it is still there.
fn child_template(value: &str) -> String {
    json!({
        "Resources": {
            "Param": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {"Type": "String", "Value": value}
            }
        },
        "Outputs": {PARAM_NAME_OUTPUT: {"Value": {"Ref": "Param"}}}
    })
    .to_string()
}

/// The parent's template: one nested stack per declared child, each child's published parameter
/// name re-published as an output of the parent's own, and — where the row asks for it — a
/// parameter the parent itself declares beside them.
fn parent_template(row: &Row) -> String {
    let mut resources = json!({});
    let mut outputs = json!({});
    let resource_members = resources.as_object_mut().expect("an object");
    let output_members = outputs.as_object_mut().expect("an object");
    for logical_id in row.children {
        resource_members.insert(
            (*logical_id).to_string(),
            json!({
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {"TemplateURL": staged_url(&child_key(row, logical_id))},
                "UpdateReplacePolicy": "Delete",
                "DeletionPolicy": "Delete"
            }),
        );
        output_members.insert(
            format!("{logical_id}{PARAM_NAME_OUTPUT}"),
            json!({"Value": {"Fn::GetAtt": [logical_id, format!("Outputs.{PARAM_NAME_OUTPUT}")]}}),
        );
    }
    if row.own_parameter {
        resource_members.insert(
            "OwnParam".to_string(),
            json!({
                "Type": "AWS::SSM::Parameter",
                "Properties": {"Type": "String", "Value": row.stack}
            }),
        );
        output_members.insert(
            "OwnParamName".to_string(),
            json!({"Value": {"Ref": "OwnParam"}}),
        );
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// Deploy one row's parent, either way a client deploys a template, and answer the
/// `DescribeStacks` body of the settled stack.
async fn deploy(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    row: &Row,
) -> String {
    let case = row.case;
    let template = parent_template(row);
    match row.deployed {
        Deployed::Created => {
            let (code, body) = create_stack(router, row.stack, &template, &[]).await;
            assert_eq!(
                code, 200,
                "case {case:?}: CreateStack must be accepted, got {code} {body}"
            );
        }
        Deployed::ThroughAChangeSet => {
            let change_set = format!("{}-changeset", row.stack);
            let (code, body) = create_change_set(
                router,
                row.stack,
                &change_set,
                &[
                    member("ChangeSetType", "CREATE"),
                    member("TemplateBody", &template),
                ],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: CreateChangeSet must be accepted, got {code} {body}"
            );
            settle_the_store(router, engine).await;
            let (code, body) = execute_change_set(router, &change_set, Some(row.stack)).await;
            assert_eq!(
                code, 200,
                "case {case:?}: ExecuteChangeSet must be accepted, got {code} {body}"
            );
        }
    }
    // The hierarchy settles level by level, each level's transition due an instant after the
    // call that started it: the due instants are pulled into the past and read until the
    // parent reports a status that is not an operation in flight.
    for _ in 0..=row.children.len() * 2 {
        settle_the_store(router, engine).await;
    }
    let described = settled_stack(case, router, REGION, row.stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: expected the parent to come up, got {described}; failures {:?}",
        reported_failures(router, row.stack).await
    );
    described
}

/// Every resource failure the stack recorded: what a case whose stack did not settle as the
/// rule says needs in order to say WHY.
async fn reported_failures(
    router: &smithy_server_runtime::MultiServiceRouter,
    stack: &str,
) -> Vec<String> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    if code != 200 {
        return Vec::new();
    }
    xml_blocks(&body, "member")
        .into_iter()
        .filter(|event| {
            xml_text(event, "ResourceStatus").is_some_and(|status| status.contains("FAILED"))
        })
        .map(|event| {
            format!(
                "{}={}",
                xml_text(&event, "LogicalResourceId").unwrap_or_default(),
                xml_text(&event, "ResourceStatusReason").unwrap_or_default()
            )
        })
        .collect()
}

/// Ask `UpdateTerminationProtection` for one stack.
async fn protect(
    router: &smithy_server_runtime::MultiServiceRouter,
    stack: &str,
    enable: bool,
) -> (u16, String) {
    call(
        router,
        "UpdateTerminationProtection",
        &[
            member("StackName", stack),
            member(
                "EnableTerminationProtection",
                if enable { "true" } else { "false" },
            ),
        ],
    )
    .await
}

/// One Systems Manager `GetParameter`, answered with the HTTP status and the error code the
/// answer carries (empty for a parameter the service holds).
async fn read_parameter(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
) -> (u16, String, Value) {
    let (code, body) = ssm(router, "GetParameter", &json!({"Name": name})).await;
    let error_code = body
        .get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit(['#', '/']).next().unwrap_or(code).to_string())
        .unwrap_or_default();
    (code, error_code, body)
}

#[tokio::test]
async fn deleting_a_parent_cascades_to_every_nested_stack_it_owns() {
    for row in ROWS {
        let case = row.case;
        let (router, engine) = router_with_engine();
        create_staging_bucket(&router).await;
        for logical_id in row.children {
            stage(
                &router,
                &child_key(row, logical_id),
                &child_template(logical_id),
            )
            .await;
        }
        let described = deploy(&router, &engine, row).await;
        let parent_id = xml_text(&described, "StackId").unwrap_or_default();
        assert!(
            parent_id.starts_with("arn:"),
            "case {case:?}: expected the parent to report its own id, got {parent_id:?}"
        );

        // Each nested-stack resource reports the stack it created, by that stack's own id, and
        // each of those stacks really created its parameter in the service that owns it.
        let mut children: Vec<(String, String, String)> = Vec::new();
        for logical_id in row.children {
            let child_id = physical_resource_id(case, &router, row.stack, logical_id).await;
            assert!(
                child_id.starts_with("arn:"),
                "case {case:?}: expected {logical_id} to report a nested stack id, got \
                 {child_id:?}"
            );
            let child = describe_stack(&router, &child_id).await.1;
            let child_name = xml_text(&child, "StackName").unwrap_or_default();
            let parameter = output(case, &described, &format!("{logical_id}{PARAM_NAME_OUTPUT}"));
            let (code, error_code, body) = read_parameter(&router, &parameter).await;
            assert_eq!(
                (code, error_code.as_str()),
                (200, ""),
                "case {case:?}: expected the parameter {parameter:?} the child created to be \
                 held, got {code} with {body}"
            );
            children.push((child_id, child_name, parameter));
        }
        let own_parameter = row
            .own_parameter
            .then(|| output(case, &described, "OwnParamName"));

        // Termination protection belongs to the stack at the TOP of the hierarchy: the same
        // request against a stack below it is refused, naming that substack and nothing else.
        let (child_id, child_name, _) = &children[0];
        let names = match row.protection_names {
            Named::ById => child_id.clone(),
            Named::ByName => child_name.clone(),
        };
        let (code, body) = protect(&router, &names, true).await;
        assert_eq!(
            code, 400,
            "case {case:?}: protecting a substack must be refused, got {code} {body}"
        );
        let expected = format!(
            "Termination protection cannot be updated due to stack [{child_id}] being a substack"
        );
        assert_eq!(
            refusal(&body),
            (VALIDATION_ERROR.to_string(), expected.clone()),
            "case {case:?}: expected the refusal to read {expected:?}, got {:?}",
            refusal(&body)
        );

        // A protected root refuses the deletion, and clearing the flag on the root — the one
        // stack that carries it — lets the same deletion through.
        let (code, body) = protect(&router, row.stack, true).await;
        assert_eq!(
            code, 200,
            "case {case:?}: protecting the root must be carried out, got {code} {body}"
        );
        let (code, body) = call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 400,
            "case {case:?}: a protected root's deletion must be refused, got {code} {body}"
        );
        let (code, body) = protect(&router, row.stack, false).await;
        assert_eq!(
            code, 200,
            "case {case:?}: clearing the root's protection must be carried out, got {code} \
             {body}"
        );

        // THE CASCADE: the deletion takes the nested stacks and their resources with it, and
        // completes.
        let addressed = match row.deleted {
            Named::ByName => row.stack.to_string(),
            Named::ById => parent_id.clone(),
        };
        let (code, body) = call(&router, "DeleteStack", &[member("StackName", &addressed)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DeleteStack({addressed}) must be accepted, got {code} {body}"
        );
        for _ in 0..=row.children.len() * 2 {
            settle_the_store(&router, &engine).await;
        }
        let settled = settled_stack(case, &router, REGION, &parent_id).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::DELETE_COMPLETE),
            "case {case:?}: expected the parent's deletion to complete, got {settled}; failures \
             {:?}",
            reported_failures(&router, &parent_id).await
        );
        // ...and no resource of the hierarchy reports a failed deletion, in any of its stacks.
        for stack in [parent_id.as_str()]
            .into_iter()
            .chain(children.iter().map(|(id, _, _)| id.as_str()))
        {
            let failures = reported_failures(&router, stack).await;
            assert!(
                failures.is_empty(),
                "case {case:?}: expected nothing of {stack} to fail, got {failures:?}"
            );
        }
        // A stack whose deletion completed is no longer found by NAME.
        let (code, body) = describe_stack(&router, row.stack).await;
        assert_eq!(code, 400, "case {case:?}: got {code} {body}");
        assert_eq!(
            refusal(&body),
            (
                VALIDATION_ERROR.to_string(),
                format!("Stack with id {} does not exist", row.stack)
            ),
            "case {case:?}: expected the not-found refusal for the deleted parent, got {:?}",
            refusal(&body)
        );
        // Each child still answers by its own stack id, reporting the deletion completed, and
        // the parameter it created is gone from the service that owned it.
        for (child_id, child_name, parameter) in &children {
            let settled = settled_stack(case, &router, REGION, child_id).await;
            assert_eq!(
                xml_text(&settled, "StackStatus").as_deref(),
                Some(status::DELETE_COMPLETE),
                "case {case:?}: expected {child_name} to be deleted with its parent, got \
                 {settled}; failures {:?}",
                reported_failures(&router, child_id).await
            );
            let (code, error_code, body) = read_parameter(&router, parameter).await;
            assert_eq!(
                (code, error_code.as_str()),
                (400, PARAMETER_NOT_FOUND),
                "case {case:?}: expected the parameter {parameter:?} of {child_name} to be gone, \
                 got {code} with {body}"
            );
        }
        // The parent's own resources went with it too, where the row declared one.
        if let Some(parameter) = own_parameter {
            let (code, error_code, body) = read_parameter(&router, &parameter).await;
            assert_eq!(
                (code, error_code.as_str()),
                (400, PARAMETER_NOT_FOUND),
                "case {case:?}: expected the parent's own parameter {parameter:?} to be gone, got \
                 {code} with {body}"
            );
        }
        // ...and the whole hierarchy is reported as deleted, which is what a client reads
        // a status-filtered listing for.
        let (code, body) = call(
            &router,
            "ListStacks",
            &[member("StackStatusFilter.member.1", status::DELETE_COMPLETE)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: ListStacks must answer, got {code} {body}"
        );
        let reported = xml_texts(&body, "StackName");
        for expected in [row.stack.to_string()]
            .into_iter()
            .chain(children.iter().map(|(_, name, _)| name.clone()))
        {
            assert!(
                reported.contains(&expected),
                "case {case:?}: expected {expected:?} among the deleted stacks, got {reported:?}"
            );
        }
    }
}

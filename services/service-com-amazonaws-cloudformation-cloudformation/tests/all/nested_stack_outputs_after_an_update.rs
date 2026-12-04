// SPDX-License-Identifier: CC0-1.0

//! What a parent stack reads off a nested stack AFTER the child has been changed, end to end
//! over the awsQuery wire.
//!
//! RULE: an `AWS::CloudFormation::Stack` resource's `Fn::GetAtt` return values are the OUTPUTS
//! of the stack CloudFormation created for it, addressed `Outputs.<NestedStackOutputName>`, and
//! they are the child's outputs AS THEY STAND — so a deployment that changes what the child
//! publishes leaves the parent reporting the child's NEW value, never the one it published
//! before.
//!
//! `nested_stack_output_attributes.rs` and `nested_stack_output_values.rs` hold the rule over a
//! deployment that CREATES the parent; this suite holds it over a deployment that CHANGES one
//! that already exists.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{create_change_set, execute_change_set, settle_the_store};
use crate::dynamic_references::ssm;
use crate::harness::{call, create_stack, member, router_with_engine};
use crate::nested_stacks::{staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::describe_stack;
use crate::stack_outputs::{output_for, wire_outputs};
use crate::template_by_reference::{create_staging_bucket, stage};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical id the parent declares its nested stack under.
const CHILD: &str = "Child";

/// The template parameter whose value the parent passes down to the child, and which decides
/// the name of the parameter the child creates.
const PARAM_NAME: &str = "ParamName";

/// The child's template: one `AWS::SSM::Parameter` named by the value passed down, and two
/// outputs over it — the name it was created under (`Ref`) and a value composed from it.
fn child_template() -> String {
    json!({
        "Parameters": {PARAM_NAME: {"Type": "String"}},
        "Resources": {
            "Param": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": {"Ref": PARAM_NAME},
                    "Type": "String",
                    "Value": "held-by-the-child"
                }
            }
        },
        "Outputs": {
            "ParamName": {"Value": {"Ref": "Param"}},
            "ParamLabel": {"Value": {"Fn::Sub": "${Param}-label"}}
        }
    })
    .to_string()
}

/// The parent's template: the nested stack, with the parent's own parameter passed down, and
/// outputs over the child's stack id and both of its outputs.
fn parent_template(child_key: &str) -> String {
    json!({
        "Parameters": {PARAM_NAME: {"Type": "String"}},
        "Resources": {
            CHILD: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {
                    "TemplateURL": staged_url(child_key),
                    "Parameters": {PARAM_NAME: {"Ref": PARAM_NAME}}
                }
            }
        },
        "Outputs": {
            "ChildId": {"Value": {"Ref": CHILD}},
            "ChildParam": {"Value": {"Fn::GetAtt": format!("{CHILD}.Outputs.ParamName")}},
            "ChildLabel": {"Value": {"Fn::GetAtt": [CHILD, "Outputs.ParamLabel"]}}
        }
    })
    .to_string()
}

/// The `Parameters` members one deployment carries: the single parameter the parent declares.
fn passed_down(value: &str) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", PARAM_NAME),
        member("Parameters.member.1.ParameterValue", value),
    ]
}

/// Let every transition this store owes come due, repeatedly: each level of nesting is one
/// span of the clock, so the parent's own completion is several passes away from the call.
async fn settle(router: &MultiServiceRouter, engine: &std::sync::Arc<engine::InMemoryEngine>) {
    for _ in 0..8 {
        settle_the_store(router, engine).await;
    }
}

/// The value Parameter Store holds under `name`, or `None` where it holds no such parameter.
async fn parameter_value(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (code, body) = ssm(router, "GetParameter", &json!({"Name": name})).await;
    if code != 200 {
        return None;
    }
    body.pointer("/Parameter/Value")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The physical resource id the parent reports for its nested-stack resource — the child's own
/// stack id.
async fn child_stack_id(case: &str, router: &MultiServiceRouter, parent: &str) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", parent),
            member("LogicalResourceId", CHILD),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the parent's nested-stack resource must be readable, got {code} {body}"
    );
    crate::harness::xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// Assert the parent reports, for the state the child is in, exactly what the child publishes.
async fn assert_the_parent_reports_the_child(
    case: &str,
    router: &MultiServiceRouter,
    parent: &str,
    expected_status: &str,
    expected_name: &str,
) -> String {
    let child_id = child_stack_id(case, router, parent).await;

    let (code, parent_body) = describe_stack(router, parent).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStacks({parent}) must answer, got {code} {parent_body}"
    );
    assert_eq!(
        crate::harness::xml_text(&parent_body, "StackStatus").as_deref(),
        Some(expected_status),
        "case {case:?}: expected the parent {expected_status}, got {parent_body}"
    );

    let (code, child_body) = describe_stack(router, &child_id).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStacks({child_id}) must answer, got {code} {child_body}"
    );
    let child_outputs = wire_outputs(&child_body);
    let parent_outputs = wire_outputs(&parent_body);

    assert_eq!(
        output_for(&parent_outputs, "ChildId").and_then(|output| output.value.clone()),
        Some(child_id.clone()),
        "case {case:?}: expected the parent's ChildId to be the child's stack id {child_id:?}, \
         got {parent_outputs:?}"
    );
    for (parent_key, child_key) in [("ChildParam", "ParamName"), ("ChildLabel", "ParamLabel")] {
        let published = output_for(&child_outputs, child_key)
            .and_then(|output| output.value.clone())
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the child must publish {child_key:?}, got {child_outputs:?}"
                )
            });
        let reported = output_for(&parent_outputs, parent_key)
            .and_then(|output| output.value.clone());
        assert_eq!(
            reported.as_deref(),
            Some(published.as_str()),
            "case {case:?}: expected the parent's {parent_key:?} to carry the child's \
             {child_key:?} {published:?}, got {reported:?}"
        );
    }
    let reported_name = output_for(&parent_outputs, "ChildParam")
        .and_then(|output| output.value.clone())
        .unwrap_or_default();
    assert_eq!(
        reported_name, expected_name,
        "case {case:?}: expected the parent's ChildParam to name the parameter the child \
         created, got {reported_name:?}"
    );
    assert_eq!(
        parameter_value(router, expected_name).await.as_deref(),
        Some("held-by-the-child"),
        "case {case:?}: expected Parameter Store to hold the parameter {expected_name:?} the \
         output names"
    );
    child_id
}

/// RULE: an in-place `UpdateStack` of the parent that re-values what it passes down changes
/// what the child publishes, and the parent's outputs over `Outputs.<key>` report the child's
/// NEW values — against the same child stack.
#[tokio::test]
async fn an_updated_parent_reports_the_childs_new_outputs() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    let child_key = "nest-update-outputs-child.json";
    stage(&router, child_key, &child_template()).await;

    let parent = "nest-update-outputs";
    let template = parent_template(child_key);
    let first = "/nest-update-outputs/first";
    let (code, body) = create_stack(&router, parent, &template, &passed_down(first)).await;
    assert_eq!(code, 200, "the parent must be created, got {code} {body}");
    settle(&router, &engine).await;
    let created_child = assert_the_parent_reports_the_child(
        "the parent as created",
        &router,
        parent,
        status::CREATE_COMPLETE,
        first,
    )
    .await;

    let second = "/nest-update-outputs/second";
    let mut members = vec![
        member("StackName", parent),
        member("TemplateBody", &template),
    ];
    members.extend(passed_down(second));
    let (code, body) = call(&router, "UpdateStack", &members).await;
    assert_eq!(code, 200, "the parent must be updated, got {code} {body}");
    settle(&router, &engine).await;

    let updated_child = assert_the_parent_reports_the_child(
        "the parent after an in-place update",
        &router,
        parent,
        status::UPDATE_COMPLETE,
        second,
    )
    .await;
    assert_eq!(
        updated_child, created_child,
        "the child must be updated in place as the same stack, got {updated_child:?} after \
         {created_child:?}"
    );
}

/// RULE: a child revision that publishes FEWER outputs leaves the parent with nothing to
/// report for the key it dropped — the attributes of the nested-stack resource are the child's
/// outputs as they stand, not the union of every set it ever published.
#[tokio::test]
async fn an_output_the_child_stops_publishing_is_reported_no_longer() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    let child_key = "nest-dropped-output-child.json";
    stage(&router, child_key, &child_template()).await;

    let parent = "nest-dropped-output";
    let template = parent_template(child_key);
    let first = "/nest-dropped-output/first";
    let (code, body) = create_stack(&router, parent, &template, &passed_down(first)).await;
    assert_eq!(code, 200, "the parent must be created, got {code} {body}");
    settle(&router, &engine).await;
    assert_the_parent_reports_the_child(
        "the parent as created",
        &router,
        parent,
        status::CREATE_COMPLETE,
        first,
    )
    .await;

    // The same child template with `ParamLabel` taken out: the key the parent's `ChildLabel`
    // output reads is one the child no longer publishes.
    let revised = json!({
        "Parameters": {PARAM_NAME: {"Type": "String"}},
        "Resources": {
            "Param": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": {"Ref": PARAM_NAME},
                    "Type": "String",
                    "Value": "held-by-the-child"
                }
            }
        },
        "Outputs": {"ParamName": {"Value": {"Ref": "Param"}}}
    })
    .to_string();
    let revised_key = "nest-dropped-output-child-revised.json";
    stage(&router, revised_key, &revised).await;

    let mut members = vec![
        member("StackName", parent),
        member("TemplateBody", &parent_template(revised_key)),
    ];
    members.extend(passed_down(first));
    let (code, body) = call(&router, "UpdateStack", &members).await;
    assert_eq!(code, 200, "the parent must be updated, got {code} {body}");
    settle(&router, &engine).await;

    let case = "a child revision that dropped an output";
    let child_id = child_stack_id(case, &router, parent).await;
    let (_, child_body) = describe_stack(&router, &child_id).await;
    let child_outputs = wire_outputs(&child_body);
    assert_eq!(
        output_for(&child_outputs, "ParamLabel").map(|output| output.value.clone()),
        None,
        "case {case:?}: this case's premise is that the child no longer publishes ParamLabel, \
         got {child_outputs:?}"
    );
    let (_, parent_body) = describe_stack(&router, parent).await;
    assert_eq!(
        crate::harness::xml_text(&parent_body, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: expected the parent updated, got {parent_body}"
    );
    let parent_outputs = wire_outputs(&parent_body);
    let reported =
        output_for(&parent_outputs, "ChildLabel").and_then(|output| output.value.clone());
    assert_eq!(
        reported, None,
        "case {case:?}: expected no OutputValue for an output the child no longer publishes, \
         got {reported:?}"
    );
    // ...and the key the child still publishes is still reported: what the read replaces is the
    // set of names, not the values in it.
    let surviving =
        output_for(&parent_outputs, "ChildParam").and_then(|output| output.value.clone());
    assert_eq!(
        surviving.as_deref(),
        Some(first),
        "case {case:?}: expected the output over the key the child still publishes to carry \
         {first:?}, got {surviving:?}"
    );
}

/// RULE: the same holds however the revision reached the stack — a change set executed over the
/// parent is the other way a client deploys one.
#[tokio::test]
async fn a_change_set_over_the_parent_reports_the_childs_new_outputs() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    let child_key = "nest-update-outputs-cs-child.json";
    stage(&router, child_key, &child_template()).await;

    let parent = "nest-update-outputs-cs";
    let template = parent_template(child_key);
    let first = "/nest-update-outputs-cs/first";
    let (code, body) = create_stack(&router, parent, &template, &passed_down(first)).await;
    assert_eq!(code, 200, "the parent must be created, got {code} {body}");
    settle(&router, &engine).await;
    let created_child = assert_the_parent_reports_the_child(
        "the parent as created",
        &router,
        parent,
        status::CREATE_COMPLETE,
        first,
    )
    .await;

    let second = "/nest-update-outputs-cs/second";
    let mut extra = vec![member("TemplateBody", &template)];
    extra.extend(passed_down(second));
    let (code, body) = create_change_set(&router, parent, "revalue-the-child", &extra).await;
    assert_eq!(
        code, 200,
        "the change set must be created, got {code} {body}"
    );
    settle_the_store(&router, &engine).await;
    let (code, body) = execute_change_set(&router, "revalue-the-child", Some(parent)).await;
    assert_eq!(
        code, 200,
        "the change set must be executed, got {code} {body}"
    );
    settle(&router, &engine).await;

    let updated_child = assert_the_parent_reports_the_child(
        "the parent after a change set",
        &router,
        parent,
        status::UPDATE_COMPLETE,
        second,
    )
    .await;
    assert_eq!(
        updated_child, created_child,
        "the child must be updated in place as the same stack, got {updated_child:?} after \
         {created_child:?}"
    );
}

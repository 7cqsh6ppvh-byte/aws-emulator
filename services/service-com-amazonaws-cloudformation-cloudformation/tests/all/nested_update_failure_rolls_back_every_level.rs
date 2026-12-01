// SPDX-License-Identifier: CC0-1.0

//! A failed update INSIDE a nested stack, end to end over the awsQuery wire.
//!
//! RULE: a nested stack's failure is its parent's failure. A child stack that could not carry
//! its update through fails the `AWS::CloudFormation::Stack` resource that provisions it, and
//! a stack whose resource failed rolls back — so a failure at any level of a nesting rolls
//! every level AT OR ABOVE it back, each of those stacks ending
//! `UPDATE_ROLLBACK_COMPLETE` with the configuration its last completed operation left. A
//! parent is never reported as updated over a child that was not.
//!
//! A level BELOW the one that failed never failed: its own update went through, and the
//! rollback of the level above it put the previous configuration back through an update of its
//! own, so it rests in `UPDATE_COMPLETE` carrying that configuration.
//!
//! The rollback is what puts the estate back, so what the services that own the resources
//! hold afterwards is the previous configuration: the parameter value every level had before
//! the update.
//!
//! The rows differ along what the rule generalises over: how DEEP the nesting is (one level
//! below the root, and two), and WHICH level's own resource the owning service refuses the
//! change of (the deepest, and the middle one of a three-level tree).
//!
//! The refusal itself is Amazon RDS's own, as `update_rollback_of_a_refused_update.rs` takes
//! it: the `Parameters` a stack declares for an `AWS::RDS::DBParameterGroup` reach that
//! service as `ModifyDBParameterGroup`, which refuses a value outside the range the parameter
//! publishes.

use serde_json::{json, Map, Value};

use crate::harness::{
    call, create_stack, member, physical_resource_id, router_with_engine, settled_stack_status,
    xml_text, xml_texts, REGION,
};
use crate::nested_stacks::{staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::rds;
use crate::template_by_reference::{create_staging_bucket, stage};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The engine family every parameter group here is created in.
const FAMILY: &str = "mysql8.0";

/// The parameter every level's group sets, and the value in force after the create.
///
/// Its published domain is what `DescribeEngineDefaultParameters` reports for this family
/// under `AllowedValues`: a bounded range, so [`REFUSED_VALUE`] being outside it is what
/// Amazon RDS refuses.
const PARAMETER: &str = "max_connections";
const CREATED_VALUE: &str = "150";

/// The value the update states for the level whose change is ACCEPTED, and the one it states
/// for the level whose change Amazon RDS refuses.
const UPDATED_VALUE: &str = "300";
const REFUSED_VALUE: &str = "200000";

/// The logical id every level declares its child stack under, and the one it declares its own
/// parameter group under.
const CHILD: &str = "Child";
const GROUP: &str = "Group";

/// One row: a nesting of `levels` stacks below the root and the level whose own resource the
/// owning service refuses the change of (1 is the first stack below the root).
struct Row {
    case: &'static str,
    /// The prefix every stack name and parameter-group name of the row is built from, so the
    /// rows share one router without colliding.
    name: &'static str,
    levels: usize,
    fails_at: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one level below the root, which is the level that fails",
            name: "nest-roll-one",
            levels: 1,
            fails_at: 1,
        },
        Row {
            // The recorded shape of the defect: three levels, the grandchild failing.
            case: "two levels below the root, the deepest failing",
            name: "nest-roll-deep",
            levels: 2,
            fails_at: 2,
        },
        Row {
            case: "two levels below the root, the middle one failing",
            name: "nest-roll-middle",
            levels: 2,
            fails_at: 1,
        },
    ]
}

/// The parameter group a level declares, by the name Amazon RDS holds it under.
fn group_name(row: &Row, level: usize) -> String {
    format!("{}-group-{level}", row.name)
}

/// The staged object key one level's template is submitted by, per revision.
fn key(row: &Row, level: usize, revision: &str) -> String {
    format!("{}-level-{level}-{revision}.json", row.name)
}

/// The template one level deploys: its own parameter group, and — unless it is the deepest
/// level — the nested stack that deploys the level below it.
///
/// `updated` picks the revision: the value every level states after the update is the accepted
/// one, except the level the row fails at, which states the value Amazon RDS refuses.
fn level_template(row: &Row, level: usize, updated: bool) -> String {
    let value = match (updated, level == row.fails_at) {
        (false, _) => CREATED_VALUE,
        (true, false) => UPDATED_VALUE,
        (true, true) => REFUSED_VALUE,
    };
    let mut resources = Map::new();
    resources.insert(
        GROUP.to_string(),
        json!({
            "Type": "AWS::RDS::DBParameterGroup",
            "Properties": {
                "Description": format!("the {} level {level} probe", row.name),
                "Family": FAMILY,
                "DBParameterGroupName": group_name(row, level),
                "Parameters": {PARAMETER: value},
            }
        }),
    );
    if level < row.levels {
        let revision = if updated { "v2" } else { "v1" };
        resources.insert(
            CHILD.to_string(),
            json!({
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {"TemplateURL": staged_url(&key(row, level + 1, revision))}
            }),
        );
    }
    Value::Object(Map::from_iter([(
        "Resources".to_string(),
        Value::Object(resources),
    )]))
    .to_string()
}

/// The ROOT template of a row, which declares the first nested stack and a group of its own.
/// The root is level 0, which no row fails at: what is asserted is that a failure BELOW it
/// rolls it back.
fn root_template(row: &Row, updated: bool) -> String {
    let revision = if updated { "v2" } else { "v1" };
    let value = if updated { UPDATED_VALUE } else { CREATED_VALUE };
    json!({
        "Resources": {
            GROUP: {
                "Type": "AWS::RDS::DBParameterGroup",
                "Properties": {
                    "Description": format!("the {} root probe", row.name),
                    "Family": FAMILY,
                    "DBParameterGroupName": group_name(row, 0),
                    "Parameters": {PARAMETER: value},
                }
            },
            CHILD: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {"TemplateURL": staged_url(&key(row, 1, revision))}
            }
        }
    })
    .to_string()
}

/// Stage both revisions of every level's template of a row.
async fn stage_the_levels(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) {
    for level in 1..=row.levels {
        stage(router, &key(row, level, "v1"), &level_template(row, level, false)).await;
        stage(router, &key(row, level, "v2"), &level_template(row, level, true)).await;
    }
}

/// The stack id of every stack of the tree, from the root down: each level's child stack is
/// the `PhysicalResourceId` its parent reports for the nested-stack resource.
async fn tree(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &Row,
) -> Vec<String> {
    let mut stacks = vec![row.name.to_string()];
    for _ in 0..row.levels {
        let parent = stacks.last().expect("the root is always there").clone();
        stacks.push(physical_resource_id(router, case, &parent, CHILD).await);
    }
    stacks
}

/// Every `(LogicalResourceId, ResourceStatus, ResourceStatusReason)` one stack's event stream
/// carries, which is what says WHY a level did not reach the status the rule asks for.
async fn events(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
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
        "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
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

/// The value Amazon RDS reports for one group's parameter, read through its own API as a
/// client reads it.
async fn value_in_rds(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
) -> String {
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
async fn a_failed_update_inside_a_nested_stack_rolls_every_level_back() {
    let (router, _engine) = router_with_engine();
    create_staging_bucket(&router).await;

    for row in rows() {
        let case = row.case;
        stage_the_levels(&router, &row).await;
        let (code, body) = create_stack(&router, row.name, &root_template(&row, false), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {body}"
        );
        let created = settled_stack_status(case, &router, REGION, row.name).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the whole nesting to be created, got {created:?}"
        );
        let stacks = tree(case, &router, &row).await;
        assert_eq!(
            stacks.len(),
            row.levels + 1,
            "case {case:?}: expected one stack per level, got {stacks:?}"
        );
        for (level, stack) in stacks.iter().enumerate() {
            let settled = settled_stack_status(case, &router, REGION, stack).await;
            assert_eq!(
                settled,
                status::CREATE_COMPLETE,
                "case {case:?}: expected level {level} to be created, got {settled:?}"
            );
        }

        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", row.name),
                member("TemplateBody", &root_template(&row, true)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must answer 200, got {code} {body}"
        );

        // Every level AT OR ABOVE the one that failed ends in the rolled-back status: the
        // failure is one stack's, and the verdict is every ancestor's. A level BELOW it never
        // failed — its own update went through, and the rollback of the level above it put
        // the previous configuration back through an update of its own — so it rests in
        // `UPDATE_COMPLETE` with that configuration in force.
        for (level, stack) in stacks.iter().enumerate() {
            let expected = if level <= row.fails_at {
                status::UPDATE_ROLLBACK_COMPLETE
            } else {
                status::UPDATE_COMPLETE
            };
            let settled = settled_stack_status(case, &router, REGION, stack).await;
            assert_eq!(
                settled, expected,
                "case {case:?}: expected level {level} ({stack}) to settle at {expected}, got \
                 {settled:?} with the events {:?}",
                events(case, &router, stack).await
            );
        }

        // ...and the rollback really put the previous configuration back in the service that
        // owns the resources: every level's parameter is the value it had before the update,
        // including the levels whose change that service had accepted.
        for level in 0..=row.levels {
            let name = group_name(&row, level);
            let held = value_in_rds(case, &router, &name).await;
            assert_eq!(
                held, CREATED_VALUE,
                "case {case:?}: expected Amazon RDS to hold {CREATED_VALUE:?} for level \
                 {level} ({name}) after the rollback, got {held:?}"
            );
        }
    }
}

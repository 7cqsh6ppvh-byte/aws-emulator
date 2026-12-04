// SPDX-License-Identifier: CC0-1.0

//! The DB SUBNET GROUP an `AWS::RDS::DBSubnetGroup` declares, across the stack UPDATE that
//! changes it.
//!
//! RULE under test: **a changed declaration of a resource is applied to the resource the
//! stack already has through the owning service's own update call, and the ARN the stack
//! publishes for it is the ARN that service reports for it — before and after the change.**
//! For this type that call is `ModifyDBSubnetGroup`, which takes the group's description and
//! its subnet list ("Modifies an existing DB subnet group" —
//! `smithy_query(query="operation", operation="ModifyDBSubnetGroup",
//! model_path="services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json")`),
//! which is everything the type declares beside the name it is addressed by and its tags. So
//! such an update changes the group where it stands: its name — and so the handle every DB
//! instance placed in it names it by — is untouched, and the `DBSubnetGroupArn` its
//! `Fn::GetAtt` answers is the one `DescribeDBSubnetGroups` reports for the same group.
//!
//! Why it matters: an ARN is an identity. A client that takes a stack output and uses it in a
//! policy resource, a tagging call or a comparison against the owning service's own read is
//! holding an ARN that must name the very resource the stack created — and a change the stack
//! reports as applied has to be a change that service really made, or every later read of the
//! group disagrees with the template that deployed it.
//!
//! The rows differ along what the revision CHANGES: the description alone, the subnet list
//! alone, both together with the list GROWN, and a control row the revision leaves exactly as
//! it was — and along whether the template NAMES the group or lets CloudFormation generate
//! its name. `a_replaced_db_subnet_group_publishes_the_new_groups_own_arn` is the other half
//! of the rule: a revision that RENAMES the group asks for a different resource, so the stack
//! publishes the ARN of the group it created and the retained one keeps its own.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::harness::stack_event_reasons;
use crate::rds_stack_resources::physical_id;
use crate::stack_lifecycle::{
    call, create_stack, describe_stack, member, output_value, rds, router, settled_stack,
    xml_blocks, xml_text, xml_texts, ACCOUNT_ID, REGION,
};

/// The stack every row of the in-place table is deployed in.
const STACK: &str = "cfn-rds-db-subnet-group-in-place";

/// The stack the replacement case is deployed in.
const REPLACEMENT_STACK: &str = "cfn-rds-db-subnet-group-replaced";

/// The two Availability Zones every group below spans: "DB subnet groups must contain at
/// least one subnet in at least two AZs in the Amazon Web Services Region"
/// (`ModifyDBSubnetGroup`'s own documentation), so each list names subnets of both.
const ZONES: [&str; 2] = ["us-east-1a", "us-east-1b"];

/// How many subnets the stack declares for the table's groups to be built out of. Each is
/// placed in `ZONES[index % 2]`, so any two consecutive subnets span both zones.
const SUBNETS: usize = 11;

/// One row: the group a stack deploys, what the first revision declares for it, and what the
/// second does.
struct Row {
    case: &'static str,
    /// The logical id the group is declared under, which is what the stack publishes its
    /// identity for.
    group_id: &'static str,
    /// The name the template declares for the group, or `None` where CloudFormation generates
    /// one.
    declared_name: Option<&'static str>,
    /// The `OutputKey` whose `Value` is `!GetAtt <group_id>.DBSubnetGroupArn`.
    arn_output_key: &'static str,
    /// The description each revision declares.
    first_description: &'static str,
    revised_description: &'static str,
    /// The indices into the stack's own subnets each revision's `SubnetIds` names.
    first_subnets: &'static [usize],
    revised_subnets: &'static [usize],
}

const ROWS: &[Row] = &[
    Row {
        case: "a named group whose revision changes only its description",
        group_id: "DescriptionOnly",
        declared_name: Some("cfn-dbsg-inplace-description"),
        arn_output_key: "DescriptionOnlyArn",
        first_description: "the group before its description changed",
        revised_description: "the group after its description changed",
        first_subnets: &[0, 1],
        revised_subnets: &[0, 1],
    },
    Row {
        case: "a generated-name group whose revision changes only its subnet list",
        group_id: "SubnetsOnly",
        declared_name: None,
        arn_output_key: "SubnetsOnlyArn",
        first_description: "the group whose subnets are swapped",
        revised_description: "the group whose subnets are swapped",
        first_subnets: &[2, 3],
        revised_subnets: &[4, 5],
    },
    Row {
        case: "a named group whose revision changes its description and grows its subnet list",
        group_id: "DescriptionAndSubnets",
        declared_name: Some("cfn-dbsg-inplace-both"),
        arn_output_key: "DescriptionAndSubnetsArn",
        first_description: "the group over two of the stack's subnets",
        revised_description: "the group over three of the stack's subnets",
        first_subnets: &[6, 7],
        revised_subnets: &[6, 7, 8],
    },
    Row {
        // The CONTROL row: the revision states this group exactly as the first one did, so
        // nothing is asked of Amazon RDS about it and everything the stack publishes for it
        // stands still.
        case: "a generated-name group the revision leaves exactly as it was",
        group_id: "Unchanged",
        declared_name: None,
        arn_output_key: "UnchangedArn",
        first_description: "the group no revision touches",
        revised_description: "the group no revision touches",
        first_subnets: &[9, 10],
        revised_subnets: &[9, 10],
    },
];

/// The logical id of the stack's `index`th subnet.
fn subnet_id(index: usize) -> String {
    format!("Subnet{index}")
}

/// One `AWS::RDS::DBSubnetGroup` declaration, as one revision states it.
fn group(
    declared_name: Option<&str>,
    description: &str,
    subnets: &[usize],
) -> Value {
    let mut properties = Map::new();
    if let Some(name) = declared_name {
        properties.insert(
            "DBSubnetGroupName".to_string(),
            Value::String(name.to_string()),
        );
    }
    properties.insert(
        "DBSubnetGroupDescription".to_string(),
        Value::String(description.to_string()),
    );
    properties.insert(
        "SubnetIds".to_string(),
        Value::Array(
            subnets
                .iter()
                .map(|index| json!({"Ref": subnet_id(*index)}))
                .collect(),
        ),
    );
    json!({
        "Type": "AWS::RDS::DBSubnetGroup",
        "Properties": Value::Object(properties),
    })
}

/// The network every group of a stack sits in: one VPC and [`SUBNETS`] subnets spanning both
/// Availability Zones.
fn network(resources: &mut Value, subnets: usize) {
    resources["Vpc"] = json!({
        "Type": "AWS::EC2::VPC",
        "Properties": {"CidrBlock": "10.0.0.0/16"},
    });
    for index in 0..subnets {
        resources[subnet_id(index)] = json!({
            "Type": "AWS::EC2::Subnet",
            "Properties": {
                "VpcId": {"Ref": "Vpc"},
                "CidrBlock": format!("10.0.{}.0/24", index + 1),
                "AvailabilityZone": ZONES[index % ZONES.len()],
            },
        });
    }
}

/// The whole in-place stack at one revision: the network, every row's group as that revision
/// declares it, and one `Fn::GetAtt` output per group carrying the group's ARN.
fn template(revised: bool) -> String {
    let mut resources = json!({});
    network(&mut resources, SUBNETS);
    let mut outputs = Map::new();
    for row in ROWS {
        let (description, subnets) = if revised {
            (row.revised_description, row.revised_subnets)
        } else {
            (row.first_description, row.first_subnets)
        };
        resources[row.group_id] = group(row.declared_name, description, subnets);
        outputs.insert(
            row.arn_output_key.to_string(),
            json!({"Value": {"Fn::GetAtt": [row.group_id, "DBSubnetGroupArn"]}}),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// The ONE record `DescribeDBSubnetGroups` reports for the group named `name`, left exactly as
/// Amazon RDS answered it.
async fn reported_group(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let (status_code, body) = rds(
        router,
        "DescribeDBSubnetGroups",
        &[("DBSubnetGroupName", name)],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: DescribeDBSubnetGroups({name}) must answer 200, got {status_code} \
         {body}"
    );
    let records = xml_blocks(&body, "DBSubnetGroup");
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: expected DescribeDBSubnetGroups({name}) to report exactly one group, \
         got {body}"
    );
    records.into_iter().next().unwrap_or_default()
}

/// The ARN Amazon RDS reports for the group `name`, held to the form that service's own ARN
/// for a DB subnet group takes — the `subgrp` resource type, with the group's stored name as
/// the resource (`DBSubnetGroup$DBSubnetGroupArn`, "The Amazon Resource Name (ARN) for the DB
/// subnet group").
async fn reported_arn(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let record = reported_group(case, router, name).await;
    let arn = xml_text(&record, "DBSubnetGroupArn").unwrap_or_default();
    assert_eq!(
        arn,
        format!("arn:aws:rds:{REGION}:{ACCOUNT_ID}:subgrp:{name}"),
        "case {case:?}: expected Amazon RDS to report the group's own subgrp ARN, got {arn:?}"
    );
    arn
}

/// The subnet identifiers Amazon RDS reports the group `name` covers, sorted — the group's
/// membership as a set, which is what a declaration's `SubnetIds` states.
async fn reported_subnets(case: &str, router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let record = reported_group(case, router, name).await;
    let mut reported = xml_texts(&record, "SubnetIdentifier");
    reported.sort();
    reported
}

/// The subnet identifiers the stack published for the subnets `indices` names, sorted.
async fn declared_subnets(router: &MultiServiceRouter, stack: &str, indices: &[usize]) -> Vec<String> {
    let mut declared = Vec::with_capacity(indices.len());
    for index in indices {
        declared.push(physical_id(router, stack, &subnet_id(*index)).await);
    }
    declared.sort();
    declared
}

/// Everything the stack and Amazon RDS must agree on about one group at one revision: the
/// group's description, the subnets it covers, and the ARN the stack's own output carries.
async fn assert_group_in_force(
    case: &str,
    router: &MultiServiceRouter,
    described: &str,
    row: &Row,
    description: &str,
    subnets: &[usize],
) -> String {
    let name = physical_id(router, STACK, row.group_id).await;
    assert!(
        !name.is_empty(),
        "case {case:?}: the stack must publish a name for {}",
        row.group_id
    );
    let record = reported_group(case, router, &name).await;
    assert_eq!(
        xml_text(&record, "DBSubnetGroupDescription").as_deref(),
        Some(description),
        "case {case:?}: expected Amazon RDS to report the declared description, got {record}"
    );
    assert_eq!(
        reported_subnets(case, router, &name).await,
        declared_subnets(router, STACK, subnets).await,
        "case {case:?}: expected the group to cover the subnets the revision declared, got \
         {record}"
    );
    // The rule's own statement: the ARN the stack publishes for the group is the ARN the
    // owning service reports for it.
    let arn = reported_arn(case, router, &name).await;
    assert_eq!(
        output_value(described, row.arn_output_key).as_deref(),
        Some(arn.as_str()),
        "case {case:?}: expected the GetAtt output {} to be the ARN Amazon RDS reports \
         ({arn:?}), got {described}",
        row.arn_output_key
    );
    name
}

/// `DescribeStacks` for a stack that has settled, held to `expected`.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str, expected: &str) {
    let described = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(expected),
        "case {case:?}: expected the stack to report {expected}, got {described} (reasons \
         {:?})",
        stack_event_reasons(router, REGION, stack).await
    );
}

/// The stack's outputs as `DescribeStacks` reports them now.
async fn described_outputs(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (status_code, described) = describe_stack(router, stack).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: DescribeStacks must answer 200, got {status_code} {described}"
    );
    described
}

#[tokio::test]
async fn an_update_changes_the_declared_db_subnet_group_where_it_stands() {
    let router = router();

    let (status_code, body) = create_stack(&router, STACK, &template(false), &[]).await;
    assert_eq!(
        status_code, 200,
        "CreateStack must answer 200, got {status_code} {body}"
    );
    settled(&router, "the create", STACK, status::CREATE_COMPLETE).await;

    // What the CREATE put in force, which is what the update's own change is observable
    // against — and the identity the in-place change must leave alone.
    let described = described_outputs("the create", &router, STACK).await;
    let mut created_names: Vec<String> = Vec::new();
    for row in ROWS {
        created_names.push(
            assert_group_in_force(
                row.case,
                &router,
                &described,
                row,
                row.first_description,
                row.first_subnets,
            )
            .await,
        );
    }

    let (status_code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", STACK),
            member("TemplateBody", &template(true)),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "UpdateStack must answer 200, got {status_code} {body}"
    );
    settled(&router, "the update", STACK, status::UPDATE_COMPLETE).await;

    let described = described_outputs("the update", &router, STACK).await;
    for (row, created_name) in ROWS.iter().zip(created_names.iter()) {
        let name = assert_group_in_force(
            row.case,
            &router,
            &described,
            row,
            row.revised_description,
            row.revised_subnets,
        )
        .await;
        // The change is applied to the group that exists, so the handle every DB instance
        // placed in it names it by — and the identity the stack published — stands still.
        assert_eq!(
            &name, created_name,
            "case {:?}: the change must leave the group's own name alone, got {name:?} after \
             {created_name:?}",
            row.case
        );
    }
}

/// The group the replacement case declares, at each revision: the name it is declared under
/// and the description that goes with it.
const REPLACED_NAMES: [&str; 2] = ["cfn-dbsg-replaced-one", "cfn-dbsg-replaced-two"];

/// The replacement stack at one revision: one group, declared under the revision's own name,
/// over two of the stack's subnets — with `UpdateReplacePolicy: Retain`, so the group the
/// replacement supersedes goes on serving its own clients.
fn replacement_template(revision: usize) -> String {
    let mut resources = json!({});
    network(&mut resources, 2);
    let mut group = group(
        Some(REPLACED_NAMES[revision]),
        "the group a revision renames",
        &[0, 1],
    );
    group["UpdateReplacePolicy"] = Value::String("Retain".to_string());
    resources["Group"] = group;
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            "GroupArn": {"Value": {"Fn::GetAtt": ["Group", "DBSubnetGroupArn"]}},
        },
    })
    .to_string()
}

#[tokio::test]
async fn a_replaced_db_subnet_group_publishes_the_new_groups_own_arn() {
    let case = "a revision that renames the group it declares";
    let router = router();

    let (status_code, body) =
        create_stack(&router, REPLACEMENT_STACK, &replacement_template(0), &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
    );
    settled(&router, case, REPLACEMENT_STACK, status::CREATE_COMPLETE).await;

    let created = physical_id(&router, REPLACEMENT_STACK, "Group").await;
    assert_eq!(
        created, REPLACED_NAMES[0],
        "case {case:?}: expected the stack to publish the declared name, got {created:?}"
    );
    let first_arn = reported_arn(case, &router, &created).await;
    let described = described_outputs(case, &router, REPLACEMENT_STACK).await;
    assert_eq!(
        output_value(&described, "GroupArn").as_deref(),
        Some(first_arn.as_str()),
        "case {case:?}: expected the GetAtt output to be the ARN Amazon RDS reports \
         ({first_arn:?}), got {described}"
    );

    let (status_code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", REPLACEMENT_STACK),
            member("TemplateBody", &replacement_template(1)),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: UpdateStack must answer 200, got {status_code} {body}"
    );
    settled(&router, case, REPLACEMENT_STACK, status::UPDATE_COMPLETE).await;

    // The revision asked for a group of another name, which is a different resource: the
    // stack publishes the one it created, and its ARN is that group's own.
    let replacement = physical_id(&router, REPLACEMENT_STACK, "Group").await;
    assert_eq!(
        replacement, REPLACED_NAMES[1],
        "case {case:?}: expected the stack to publish the renamed group, got {replacement:?}"
    );
    let second_arn = reported_arn(case, &router, &replacement).await;
    assert_ne!(
        second_arn, first_arn,
        "case {case:?}: the replacement's ARN must be its own, got {second_arn:?}"
    );
    let described = described_outputs(case, &router, REPLACEMENT_STACK).await;
    assert_eq!(
        output_value(&described, "GroupArn").as_deref(),
        Some(second_arn.as_str()),
        "case {case:?}: expected the GetAtt output to be the ARN Amazon RDS reports for the \
         replacement ({second_arn:?}), got {described}"
    );
    // `Retain` "keeps the resource without deleting it", so the group the replacement
    // superseded is still Amazon RDS's to serve, under its own ARN.
    assert_eq!(
        reported_arn(case, &router, &created).await,
        first_arn,
        "case {case:?}: expected the retained group to keep its own ARN"
    );
}

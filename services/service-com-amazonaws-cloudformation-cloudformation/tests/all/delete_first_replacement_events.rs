// SPDX-License-Identifier: CC0-1.0

//! What a stack's event stream reports for a REPLACEMENT whose old physical resource has to be
//! deleted BEFORE the one that replaces it is created, end to end over the awsQuery wire.
//!
//! RULE: an update that replaces a resource whose owning service cannot hold two of it at once
//! deletes the resource the stack has before creating the replacement, and its records say so:
//! the logical resource's UPDATE opens on the instance it still carries, the delete pair of
//! that instance carries CloudFormation's own account of why it is being deleted and of which
//! instance was deleted, the CREATE pair of the instance that replaces it carries the new
//! identifier, and the logical resource closes on the UPDATE the deployment asked for. A
//! replacement whose service CAN hold both is the other case and keeps the UPDATE records that
//! announce a create-before-delete replacement, with no `CREATE_*` record of its own.
//!
//! The rows differ along what the rule generalises over: WHICH type is replaced (two owning
//! services, one of them reached over a wire of its own), and WHICH create-only property the
//! revision restates — so the rule is asserted on the class of delete-first replacements
//! rather than on the one declaration a trace happened to carry. The last case is the
//! boundary: a create-before-delete replacement, which must report none of it.
//!
//! Every expected record is computed from the identifiers the stack itself published before and
//! after the update, never read back out of the stream being checked.

use serde_json::json;
use service_com_amazonaws_cloudformation_cloudformation::state::{
    resource_delete_complete, resource_status, status, RESOURCE_CREATION_INITIATED,
    RESOURCE_REPLACEMENT_DELETES_FIRST, RESOURCE_REPLACEMENT_IN_PROGRESS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::application_signals_resource_types::{
    minimal_capture, INSTRUMENTATION_CONFIG, SNAPSHOT,
};
use crate::harness::{physical_resource_id, stack_event_reasons, xml_blocks, REGION};
use crate::stack_lifecycle::{call, create_stack, member, router, settled_stack, xml_text};

/// One recorded event of one logical resource, as the three members a replacement's account of
/// itself is read off: `StackEvent$ResourceStatus`, `ResourceStatusReason` ("success/failure
/// message associated with the resource") and `PhysicalResourceId` ("the name or unique
/// identifier associated with the physical instance of the resource").
///
/// A member the stack reports no value for reads as the empty string, which is what a client's
/// `event.get(member, "")` sees.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    status: String,
    reason: String,
    physical_id: String,
}

impl Record {
    fn of(status: &str, reason: &str, physical_id: &str) -> Self {
        Self {
            status: status.to_string(),
            reason: reason.to_string(),
            physical_id: physical_id.to_string(),
        }
    }
}

/// Every event the stack recorded for `logical_id`, OLDEST FIRST — `DescribeStackEvents`
/// "returns all stack related events for a specified stack in reverse chronological order", so
/// the stream is un-reversed here to read as the walk made it.
async fn records_of(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> Vec<Record> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackEvents({stack}) to answer 200, got {code} {body}"
    );
    let mut oldest_first: Vec<Record> = xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .map(|event| Record {
            status: xml_text(event, "ResourceStatus").unwrap_or_default(),
            reason: xml_text(event, "ResourceStatusReason").unwrap_or_default(),
            physical_id: xml_text(event, "PhysicalResourceId").unwrap_or_default(),
        })
        .collect();
    oldest_first.reverse();
    oldest_first
}

/// Deploy `template` as `stack`, wait for its create to settle, and assert it completed.
async fn created(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) {
    let (code, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to answer 200, got {code} {body}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: expected the create to complete, got {settled} (reasons {:?})",
        stack_event_reasons(router, REGION, stack).await
    );
}

/// Deploy `template` over the stack `stack` already has, wait for the update to settle, and
/// assert it completed.
async fn updated(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) {
    let (code, body) = call(
        router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", template),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected UpdateStack to answer 200, got {code} {body}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: expected the replacement to complete, got {settled} (reasons {:?})",
        stack_event_reasons(router, REGION, stack).await
    );
}

/// A template whose `AWS::EC2::SubnetRouteTableAssociation` — a resource a subnet may hold
/// exactly one of — puts the subnet `subnet` names on the route table `table` names, declared
/// `UpdateReplacePolicy: Retain` so the case also shows that a delete-first replacement keeps
/// nothing.
fn association_template(subnet: &str, table: &str) -> String {
    json!({
        "Resources": {
            "Vpc": { "Type": "AWS::EC2::VPC", "Properties": { "CidrBlock": "10.60.0.0/16" } },
            "SubnetA": { "Type": "AWS::EC2::Subnet", "Properties": {
                "VpcId": { "Ref": "Vpc" }, "CidrBlock": "10.60.1.0/24" } },
            "SubnetB": { "Type": "AWS::EC2::Subnet", "Properties": {
                "VpcId": { "Ref": "Vpc" }, "CidrBlock": "10.60.2.0/24" } },
            "First": { "Type": "AWS::EC2::RouteTable", "Properties": {
                "VpcId": { "Ref": "Vpc" } } },
            "Second": { "Type": "AWS::EC2::RouteTable", "Properties": {
                "VpcId": { "Ref": "Vpc" } } },
            "Replaced": {
                "Type": "AWS::EC2::SubnetRouteTableAssociation",
                "UpdateReplacePolicy": "Retain",
                "Properties": {
                    "SubnetId": { "Ref": subnet },
                    "RouteTableId": { "Ref": table },
                },
            },
        }
    })
    .to_string()
}

/// A template whose `AWS::ApplicationSignals::InstrumentationConfig` — a resource one code
/// location holds exactly one of, every property of it being create-only — instruments
/// `environment`.
fn instrumentation_template(environment: &str) -> String {
    json!({
        "Resources": {
            "Replaced": {
                "Type": INSTRUMENTATION_CONFIG,
                "Properties": {
                    "InstrumentationType": "PROBE",
                    "Service": "checkout",
                    "Environment": environment,
                    "SignalType": SNAPSHOT,
                    "Location": {
                        "CodeLocation": {
                            "Language": "Python",
                            "CodeUnit": "app.checkout.cart",
                            "MethodName": "total",
                            "FilePath": "app/checkout/cart.py",
                        },
                    },
                    "CaptureConfiguration": minimal_capture(),
                },
            },
        }
    })
    .to_string()
}

/// A one-topic template, whose `AWS::SNS::Topic` names itself `topic`: Amazon SNS holds two
/// topics of different names at once, so a rename is a CREATE-before-delete replacement.
fn topic_template(topic: &str) -> String {
    json!({
        "Resources": {
            "Replaced": { "Type": "AWS::SNS::Topic", "Properties": { "TopicName": topic } },
        }
    })
    .to_string()
}

/// One row of the delete-first replacement table.
struct Row {
    case: &'static str,
    stack: &'static str,
    created: String,
    revised: String,
}

/// RULE: a replacement whose owning service cannot hold two of the resource at once deletes the
/// instance the stack has before creating the one that replaces it, and reports exactly six
/// records for the logical resource — the UPDATE opening on the instance being replaced, that
/// instance's delete pair with CloudFormation's own reasons, the replacement's CREATE pair, and
/// the UPDATE the logical resource closes on.
#[tokio::test]
async fn a_replacement_that_deletes_first_reports_the_delete_then_the_create_then_the_update() {
    let rows = vec![
        Row {
            case: "an association re-pointed at another subnet",
            stack: "deletes-first-subnet",
            created: association_template("SubnetA", "First"),
            revised: association_template("SubnetB", "First"),
        },
        Row {
            case: "an association re-pointed at another route table",
            stack: "deletes-first-table",
            created: association_template("SubnetA", "First"),
            revised: association_template("SubnetA", "Second"),
        },
        Row {
            case: "an instrumentation configuration moved to another environment",
            stack: "deletes-first-instrumentation",
            created: instrumentation_template("ec2:staging"),
            revised: instrumentation_template("ec2:production"),
        },
    ];

    for row in rows {
        let case = row.case;
        let router = router();
        created(&router, case, row.stack, &row.created).await;
        let replaced = physical_resource_id(&router, case, row.stack, "Replaced").await;
        let before = records_of(&router, case, row.stack, "Replaced").await.len();

        updated(&router, case, row.stack, &row.revised).await;
        let replacement = physical_resource_id(&router, case, row.stack, "Replaced").await;
        assert_ne!(
            replacement, replaced,
            "case {case:?}: expected the replacement to be an instance of its own, both are \
             {replacement:?}"
        );

        let recorded: Vec<Record> = records_of(&router, case, row.stack, "Replaced")
            .await
            .split_off(before);
        let expected = vec![
            Record::of(resource_status::UPDATE_IN_PROGRESS, "", &replaced),
            Record::of(
                resource_status::DELETE_IN_PROGRESS,
                RESOURCE_REPLACEMENT_DELETES_FIRST,
                &replaced,
            ),
            Record::of(
                resource_status::DELETE_COMPLETE,
                &resource_delete_complete(&replaced),
                &replaced,
            ),
            Record::of(
                resource_status::CREATE_IN_PROGRESS,
                RESOURCE_CREATION_INITIATED,
                &replacement,
            ),
            Record::of(resource_status::CREATE_COMPLETE, "", &replacement),
            Record::of(resource_status::UPDATE_COMPLETE, "", &replacement),
        ];
        assert_eq!(
            recorded, expected,
            "case {case:?}: expected the records of a delete-first replacement, got {recorded:?}"
        );
    }
}

/// RULE, the boundary: a replacement whose owning service CAN hold both resources at once is
/// create-before-delete, so the logical resource keeps the UPDATE records that announce one —
/// none of the delete-first account above is reported for it, and the resource it replaced is
/// taken down by the deployment's cleanup phase instead.
#[tokio::test]
async fn a_replacement_that_creates_first_reports_none_of_the_delete_first_records() {
    let case = "a topic renamed";
    let stack = "creates-first-topic";
    let router = router();
    created(&router, case, stack, &topic_template("replaced-topic")).await;
    let replaced = physical_resource_id(&router, case, stack, "Replaced").await;
    let before = records_of(&router, case, stack, "Replaced").await.len();

    updated(&router, case, stack, &topic_template("replacement-topic")).await;
    let replacement = physical_resource_id(&router, case, stack, "Replaced").await;
    assert_ne!(
        replacement, replaced,
        "case {case:?}: expected the replacement to be a topic of its own, both are \
         {replacement:?}"
    );

    let recorded: Vec<Record> = records_of(&router, case, stack, "Replaced")
        .await
        .split_off(before);
    assert_eq!(
        recorded.first().map(|record| record.reason.as_str()),
        Some(RESOURCE_REPLACEMENT_IN_PROGRESS),
        "case {case:?}: expected the create-before-delete announcement to open the records, got \
         {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .all(|record| !record.status.starts_with("CREATE_")),
        "case {case:?}: expected the replacement to be reported as the UPDATE's own records, got \
         {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .all(|record| record.reason != RESOURCE_REPLACEMENT_DELETES_FIRST
                && record.reason != resource_delete_complete(&replaced)),
        "case {case:?}: expected none of the delete-first reasons, got {recorded:?}"
    );
}

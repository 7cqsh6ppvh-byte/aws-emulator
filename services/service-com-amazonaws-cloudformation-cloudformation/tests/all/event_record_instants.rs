// SPDX-License-Identifier: CC0-1.0

//! WHEN a stack's event stream says each of its records happened, and what each record says
//! the resource was created with — end to end over the awsQuery wire.
//!
//! RULE: **`DescribeStackEvents` "returns all stack related events for a specified stack in
//! reverse chronological order", and `StackEvent$Timestamp` is "time the status was updated",
//! so the records of resources a deployment's walk acted on TOGETHER — one level of the
//! dependency graph, which is scheduled and finishes at one instant — carry that one instant
//! and are reported in the order the walk made them, while records the walk made one after
//! another keep an instant each and are reported newest first.** `DescribeEvents` reads the
//! same log as the events of the OPERATIONS that caused them: inside one operation the
//! STACK's own records come first, newest first, and then the records of the resources it
//! walked; the record that reports the stack's own status SETTLING is the stack's own status
//! change (`EventType` `STACK_EVENT`) and every other record an operation makes while it runs
//! is a progress record (`PROGRESS`).
//!
//! RULE: **`StackEvent$ResourceProperties` is the "BLOB of the properties used to create the
//! resource", so every record about a resource carries the document that resource was created
//! with — the EMPTY document for a declaration that states no `Properties` at all, since that
//! is what the resource was created with, rather than no member at all.**
//!
//! Without them a client paging a stack's history reads sibling resources in an order the
//! deployment did not produce — so "which resource did the walk reach first" and "which event
//! caused the failure" are both wrong — and reads nothing at all about what each resource was
//! asked for.
//!
//! The rows differ along what the rules generalise over: HOW MANY resources one level of the
//! walk covers (one, two, five), whether the walk has levels at all (a chain of three
//! resources, each declared `DependsOn` the one before it), and the FORM the declaration
//! states its properties in (none at all, an empty document, a stated document whose keys are
//! written out of order). Every wait here is on the CONDITION the case needs — the stack
//! reporting a status that is no longer an operation in flight
//! ([`crate::harness::settled_stack_status`]) — and nothing asserts on elapsed time.

use service_com_amazonaws_cloudformation_cloudformation::state::{
    resource_status, status, RESOURCE_CREATION_INITIATED, USER_INITIATED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{settled_stack_status, REGION};
use crate::stack_lifecycle::{call, create_stack, member, router, xml_blocks};
use crate::stack_resources::element;

/// The `ResourceType` a stack's own events are reported under.
const STACK_RESOURCE_TYPE: &str = "AWS::CloudFormation::Stack";

/// A type whose declaration needs no properties at all, so a template can declare as many of
/// them as a row asks for: every one of them is created the moment the walk reaches it.
const HANDLE: &str = "AWS::CloudFormation::WaitConditionHandle";

/// The EMPTY properties document, which is what a resource whose declaration states no
/// `Properties` was created with.
const NO_PROPERTIES: &str = "{}";

/// One reported `StackEvent`, reduced to what these cases read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    logical_id: String,
    resource_type: String,
    status: String,
    reason: Option<String>,
    physical_id: Option<String>,
    properties: Option<String>,
}

/// Every event of one stack, in the order `DescribeStackEvents` lists them — newest first.
async fn events_of(case: &str, router: &MultiServiceRouter, stack: &str) -> Vec<Event> {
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
    xml_blocks(&body, "member")
        .iter()
        .map(|entry| Event {
            logical_id: element(entry, "LogicalResourceId").unwrap_or_default(),
            resource_type: element(entry, "ResourceType").unwrap_or_default(),
            status: element(entry, "ResourceStatus").unwrap_or_default(),
            reason: element(entry, "ResourceStatusReason"),
            physical_id: element(entry, "PhysicalResourceId"),
            properties: element(entry, "ResourceProperties"),
        })
        .collect()
}

/// A template declaring `names` resources of a type that states no properties, in the order
/// given, each declared `DependsOn` its predecessor when `chained`.
fn template(names: &[&str], chained: bool) -> String {
    let declarations: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(index, name)| match (chained, index) {
            (true, index) if index > 0 => format!(
                r#""{name}":{{"Type":"{HANDLE}","DependsOn":"{}"}}"#,
                names[index - 1]
            ),
            _ => format!(r#""{name}":{{"Type":"{HANDLE}"}}"#),
        })
        .collect();
    format!(r#"{{"Resources":{{{}}}}}"#, declarations.join(","))
}

/// One of the three records a resource's create owes, newest first: `place` 0 is the
/// completion, 1 the record that says the create was initiated and 2 the record that opened
/// the transition.
fn create_record(logical_id: &str, place: usize) -> (String, String, Option<String>) {
    let (status, reason) = match place {
        0 => (resource_status::CREATE_COMPLETE, None),
        1 => (
            resource_status::CREATE_IN_PROGRESS,
            Some(RESOURCE_CREATION_INITIATED.to_string()),
        ),
        _ => (resource_status::CREATE_IN_PROGRESS, None),
    };
    (logical_id.to_string(), status.to_string(), reason)
}

/// One row: the stack, the resources its template declares (in declaration order) and whether
/// each depends on the one before it.
struct Row {
    case: &'static str,
    stack: &'static str,
    names: &'static [&'static str],
    chained: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "one resource",
        stack: "levels-one",
        names: &["Handle0"],
        chained: false,
    },
    Row {
        case: "two resources of one level",
        stack: "levels-two",
        names: &["Handle0", "Handle1"],
        chained: false,
    },
    Row {
        case: "five resources of one level",
        stack: "levels-five",
        names: &["Handle0", "Handle1", "Handle2", "Handle3", "Handle4"],
        chained: false,
    },
    // The walk has LEVELS here: each resource is scheduled only once the one it depends on
    // has finished, so no two of these records share an instant and the stream is strictly
    // newest first.
    Row {
        case: "three resources, each behind the one before it",
        stack: "levels-chain",
        names: &["Handle0", "Handle1", "Handle2"],
        chained: true,
    },
];

/// The records of resources one level of the walk covers carry one instant and are reported
/// in the order the walk made them; records made one after another are reported newest first.
#[tokio::test]
async fn one_levels_records_are_reported_in_the_order_the_walk_made_them() {
    for row in ROWS {
        let Row {
            case,
            stack,
            names,
            chained,
        } = row;
        let router = router();
        let (code, body) = create_stack(&router, stack, &template(names, *chained), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to succeed, got {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {settled:?}"
        );

        // The sequence the whole stream must report, newest first: the stack's terminal
        // record, then — for resources of ONE level — every completion in the order the walk
        // made them, then every initiating record, then every opening record, and last the
        // stack's own opening record. A CHAINED row has one level per resource, so its
        // records run resource by resource from the last one the walk reached.
        let mut expected: Vec<(String, String, Option<String>)> = vec![(
            stack.to_string(),
            status::CREATE_COMPLETE.to_string(),
            None,
        )];
        if *chained {
            for name in names.iter().rev() {
                for place in 0..3 {
                    expected.push(create_record(name, place));
                }
            }
        } else {
            for place in 0..3 {
                for name in names.iter() {
                    expected.push(create_record(name, place));
                }
            }
        }
        expected.push((
            stack.to_string(),
            status::CREATE_IN_PROGRESS.to_string(),
            Some(USER_INITIATED.to_string()),
        ));

        let events = events_of(case, &router, stack).await;
        let reported: Vec<(String, String, Option<String>)> = events
            .iter()
            .map(|event| {
                (
                    event.logical_id.clone(),
                    event.status.clone(),
                    event.reason.clone(),
                )
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the stream {expected:?}, got {reported:?}"
        );

        // Every record about a resource carries the document it was created with — the empty
        // one, since these declarations state no properties — and the stack's own records
        // carry none: a stack is not a resource a template declared properties for.
        for event in &events {
            let expected_properties = match event.resource_type == STACK_RESOURCE_TYPE {
                true => None,
                false => Some(NO_PROPERTIES.to_string()),
            };
            assert_eq!(
                event.properties, expected_properties,
                "case {case:?}: expected {expected_properties:?} on {event:?}"
            );
        }

        // "The name or unique identifier associated with the physical instance of the
        // resource": the record that OPENS a create names an EMPTY one — nothing has been
        // created under it yet — and the records after it name the instance.
        for name in names.iter() {
            let of_resource: Vec<&Event> = events
                .iter()
                .filter(|event| &event.logical_id == name)
                .collect();
            let (opening, once_created) = of_resource
                .split_last()
                .unwrap_or_else(|| panic!("case {case:?}: no records for {name}"));
            assert_eq!(
                opening.physical_id.as_deref(),
                Some(""),
                "case {case:?}: {name} has no physical instance when its create opens, got \
                 {opening:?}"
            );
            for event in once_created {
                assert!(
                    event.physical_id.as_deref().is_some_and(|id| !id.is_empty()),
                    "case {case:?}: {name} names its instance once created, got {event:?}"
                );
            }
        }
    }
}

/// One properties row: the declaration a resource is given and the document its records must
/// carry.
struct Properties {
    case: &'static str,
    logical_id: &'static str,
    declaration: &'static str,
    reported: &'static str,
}

const PROPERTIES: &[Properties] = &[
    Properties {
        case: "a declaration that states no properties at all",
        logical_id: "Stated",
        declaration: r#"{"Type":"AWS::CloudFormation::WaitConditionHandle"}"#,
        reported: NO_PROPERTIES,
    },
    Properties {
        case: "a declaration whose properties document is empty",
        logical_id: "Empty",
        declaration: r#"{"Type":"AWS::CloudFormation::WaitConditionHandle","Properties":{}}"#,
        reported: NO_PROPERTIES,
    },
    Properties {
        case: "a stated document, whose members are reported in key order",
        logical_id: "Param",
        declaration: r#"{"Type":"AWS::SSM::Parameter","Properties":{"Value":"v","Type":"String"}}"#,
        reported: r#"{"Type":"String","Value":"v"}"#,
    },
];

/// Every record about a resource carries the properties document that resource was created
/// with, whichever form its declaration stated.
#[tokio::test]
async fn every_record_about_a_resource_reports_what_it_was_created_with() {
    const STACK: &str = "properties-reported";
    let router = router();
    let declarations: Vec<String> = PROPERTIES
        .iter()
        .map(|row| format!(r#""{}":{}"#, row.logical_id, row.declaration))
        .collect();
    let template = format!(r#"{{"Resources":{{{}}}}}"#, declarations.join(","));
    let (code, body) = create_stack(&router, STACK, &template, &[]).await;
    assert_eq!(
        code, 200,
        "expected CreateStack to succeed, got {code} {body}"
    );
    let settled = settled_stack_status("every form of declaration", &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "expected the create to complete, got {settled:?}"
    );

    let events = events_of("every form of declaration", &router, STACK).await;
    for row in PROPERTIES {
        let of_resource: Vec<&Event> = events
            .iter()
            .filter(|event| event.logical_id == row.logical_id)
            .collect();
        assert_eq!(
            of_resource.len(),
            3,
            "case {:?}: expected the three records of a create, got {of_resource:?}",
            row.case
        );
        for event in of_resource {
            assert_eq!(
                event.properties.as_deref(),
                Some(row.reported),
                "case {:?}: expected {:?}, got {event:?}",
                row.case,
                row.reported
            );
        }
    }
}

/// One reported `OperationEvent`, reduced to what the case below reads.
#[derive(Debug, Clone)]
struct OperationRecord {
    logical_id: String,
    resource_type: String,
    status: String,
    event_type: String,
}

/// `DescribeEvents` reports one operation's records with the stack's own first — newest first
/// — and then the resources the operation walked; the record that reports the stack's status
/// settling is the stack's own status change and every other record is a progress record.
#[tokio::test]
async fn an_operations_records_lead_with_the_stacks_own_newest_first() {
    const CASE: &str = "a create over two resources of one level";
    const STACK: &str = "operation-records-order";
    let router = router();
    let names = ["Handle0", "Handle1"];
    let (code, body) = create_stack(&router, STACK, &template(&names, false), &[]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected CreateStack to succeed, got {code} {body}"
    );
    let settled = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {CASE:?}: expected the create to complete, got {settled:?}"
    );

    let (code, body) = call(&router, "DescribeEvents", &[member("StackName", STACK)]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DescribeEvents must answer 200, got {code} {body}"
    );
    let records: Vec<OperationRecord> = xml_blocks(&body, "OperationEvents")
        .first()
        .map(|block| {
            xml_blocks(block, "member")
                .iter()
                .map(|entry| OperationRecord {
                    logical_id: element(entry, "LogicalResourceId").unwrap_or_default(),
                    resource_type: element(entry, "ResourceType").unwrap_or_default(),
                    status: element(entry, "ResourceStatus").unwrap_or_default(),
                    event_type: element(entry, "EventType").unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    // The stack's own two records open the operation's stream, newest first, and the records
    // of the resources it walked follow.
    let reported: Vec<(&str, &str, &str)> = records
        .iter()
        .map(|record| {
            (
                record.logical_id.as_str(),
                record.status.as_str(),
                record.event_type.as_str(),
            )
        })
        .collect();
    let expected: Vec<(&str, &str, &str)> = vec![
        (STACK, status::CREATE_COMPLETE, "STACK_EVENT"),
        (STACK, status::CREATE_IN_PROGRESS, "PROGRESS"),
        ("Handle0", resource_status::CREATE_COMPLETE, "PROGRESS"),
        ("Handle1", resource_status::CREATE_COMPLETE, "PROGRESS"),
        ("Handle0", resource_status::CREATE_IN_PROGRESS, "PROGRESS"),
        ("Handle1", resource_status::CREATE_IN_PROGRESS, "PROGRESS"),
        ("Handle0", resource_status::CREATE_IN_PROGRESS, "PROGRESS"),
        ("Handle1", resource_status::CREATE_IN_PROGRESS, "PROGRESS"),
    ];
    assert_eq!(
        reported, expected,
        "case {CASE:?}: expected the operation's records {expected:?}, got {records:?}"
    );
    // ...and no record about the stack itself follows one about a resource of it.
    let resources_from = records
        .iter()
        .position(|record| record.resource_type != STACK_RESOURCE_TYPE)
        .unwrap_or(records.len());
    assert!(
        records
            .iter()
            .skip(resources_from)
            .all(|record| record.resource_type != STACK_RESOURCE_TYPE),
        "case {CASE:?}: the stack's own records come before its resources', got {records:?}"
    );
}

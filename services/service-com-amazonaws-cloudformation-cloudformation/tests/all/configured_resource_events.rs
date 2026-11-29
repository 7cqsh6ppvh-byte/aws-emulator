// SPDX-License-Identifier: CC0-1.0

//! The record a resource's provisioning makes once its CONFIGURATION is applied, end to end
//! over the awsQuery wire.
//!
//! RULE: a resource the service that owns it does NOT hold usable the moment it accepts the
//! create reports one more `*_IN_PROGRESS` event between the record that says the create was
//! initiated there and the record that ends its transition: its `ResourceStatusReason` is
//! `Eventual consistency check initiated` and it is the one event of a provisioning that
//! carries a `DetailedStatus`, whose value is `CONFIGURATION_COMPLETE`. One such record per
//! accepted create of such a type, whatever then ends the transition — so a client that must
//! start dependent work as soon as a resource's configuration is settled has an event to key
//! on, ahead of the completion it would otherwise have to wait for. A type whose create leaves
//! the resource usable has no consistency stage and so reports nothing about one, and a create
//! NOTHING accepted has no such record either: nothing was configured.
//!
//! The rows differ along what the rule generalises over: whether the type HAS a consistency
//! stage (an Amazon SQS queue, which that service documents as not usable the instant
//! `CreateQueue` answers, against an Amazon SNS topic, an AWS Systems Manager parameter and a
//! type no owning service holds), HOW MANY resources one operation provisions, and a create the
//! owning service REFUSED, which is the row that makes the others mean something. The last case
//! adds the other operation that creates a physical resource: an update that REPLACES one,
//! whose create is reported under that update's own statuses.
//!
//! Every wait here is on the CONDITION the case needs — a stack status that is no longer an
//! operation in flight ([`crate::harness::settled_stack_status`]) — and nothing asserts on
//! elapsed time.

use std::sync::Arc;

use service_com_amazonaws_cloudformation_cloudformation::state::{
    resource_status, status, RESOURCE_CREATION_INITIATED, RESOURCE_EVENTUAL_CONSISTENCY_CHECK,
    RESOURCE_REPLACEMENT_IN_PROGRESS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, settled_stack_status, xml_blocks, xml_text, REGION,
};

/// A router carrying CloudFormation beside the services that own the types the rows below
/// declare, all on ONE engine — the shape `core/router/src/lib.rs` mounts every service in.
/// Amazon SQS is the owner of the type whose create leaves the resource becoming consistent
/// there; Amazon SNS and AWS Systems Manager own the types that have no such stage.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// The `DetailedStatus` the configured record carries, from the model's `DetailedStatus` enum
/// (`smithy_query(query="shape", shape="DetailedStatus")`, whose values are
/// `[CONFIGURATION_COMPLETE, VALIDATION_FAILED]`). Spelled out here rather than read from the
/// emulator's own constant, so the suite pins the model's value.
const CONFIGURATION_COMPLETE: &str = "CONFIGURATION_COMPLETE";

/// What a record's `ResourceStatusReason` must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// No reason at all: the status says what became of the resource.
    None,
    /// This exact sentence, which is CloudFormation's own fixed text.
    Fixed(&'static str),
    /// The OWNING SERVICE's own refusal, whose wording is that service's: only that the
    /// record carries one is asserted here.
    OwningService,
}

/// One `StackEvent` of one resource, reduced to the three members the rule is about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    status: String,
    reason: Option<String>,
    detailed_status: Option<String>,
}

/// What one record must report.
#[derive(Debug, Clone, Copy)]
struct Expected {
    status: &'static str,
    reason: Reason,
    detailed_status: Option<&'static str>,
}

/// Whether `reported` is what `expected` states.
fn matches(reported: &Record, expected: &Expected) -> bool {
    let reason_holds = match expected.reason {
        Reason::None => reported.reason.is_none(),
        Reason::Fixed(text) => reported.reason.as_deref() == Some(text),
        Reason::OwningService => reported
            .reason
            .as_deref()
            .is_some_and(|reason| !reason.is_empty()),
    };
    reported.status == expected.status
        && reason_holds
        && reported.detailed_status.as_deref() == expected.detailed_status
}

/// The records one logical resource has, OLDEST FIRST: `DescribeStackEvents` "returns all
/// stack related events for a specified stack in reverse chronological order", so the stream
/// is read back to front.
async fn records_of(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> Vec<Record> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackEvents to answer 200, got {code} {body}"
    );
    let mut records: Vec<Record> = xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .map(|event| Record {
            status: xml_text(event, "ResourceStatus").unwrap_or_default(),
            reason: xml_text(event, "ResourceStatusReason"),
            detailed_status: xml_text(event, "DetailedStatus"),
        })
        .collect();
    records.reverse();
    records
}

/// Assert that `logical_id` reports exactly `expected`, record for record.
fn reports(case: &str, logical_id: &str, reported: &[Record], expected: &[Expected]) {
    assert_eq!(
        reported.len(),
        expected.len(),
        "case {case:?}: expected {} records for {logical_id}, got {reported:?}",
        expected.len()
    );
    for (at, (record, wanted)) in reported.iter().zip(expected).enumerate() {
        assert!(
            matches(record, wanted),
            "case {case:?}: expected {logical_id}'s record {at} to be {wanted:?}, got \
             {record:?} in {reported:?}"
        );
    }
}

/// Every `(LogicalResourceId, DetailedStatus)` one reader reports a detailed status on,
/// sorted: what the rule is about is WHICH events carry one.
fn carried_in(body: &str) -> Vec<(String, String)> {
    let mut reported: Vec<(String, String)> = xml_blocks(body, "member")
        .iter()
        .filter_map(|event| {
            let detailed = xml_text(event, "DetailedStatus")?;
            Some((
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                detailed,
            ))
        })
        .collect();
    reported.sort();
    reported
}

/// The same scan over one reader of the log, by its action name.
async fn carried_by(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    stack: &str,
) -> Vec<(String, String)> {
    let (code, body) = call(router, action, &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected {action} to answer 200, got {code} {body}"
    );
    carried_in(&body)
}

/// The three records EVERY accepted create owes, in the order the walk makes them, under the
/// statuses `opening` and `completed` name: the transition opens (carrying `announced`, the
/// sentence a REPLACEMENT opens with), the create is initiated in the owning service, and the
/// resource finishes. None of them carries a detailed status.
fn accepted_create(
    opening: &'static str,
    completed: &'static str,
    announced: Reason,
) -> Vec<Expected> {
    vec![
        Expected {
            status: opening,
            reason: announced,
            detailed_status: None,
        },
        Expected {
            status: opening,
            reason: Reason::Fixed(RESOURCE_CREATION_INITIATED),
            detailed_status: None,
        },
        Expected {
            status: completed,
            reason: Reason::None,
            detailed_status: None,
        },
    ]
}

/// The same, for a type whose create leaves the resource becoming CONSISTENT in the service
/// that owns it: the configured record — the one carrying a detailed status — stands between
/// the initiation and the end of the transition.
fn accepted_create_of_a_consistency_stage_type(
    opening: &'static str,
    completed: &'static str,
    announced: Reason,
) -> Vec<Expected> {
    let mut records = accepted_create(opening, completed, announced);
    records.insert(
        2,
        Expected {
            status: opening,
            reason: Reason::Fixed(RESOURCE_EVENTUAL_CONSISTENCY_CHECK),
            detailed_status: Some(CONFIGURATION_COMPLETE),
        },
    );
    records
}

/// One row: a template, the status the stack settles in, and the records each resource of it
/// must report.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    settles_in: &'static str,
    /// Per logical id, the records that resource must report, oldest first.
    resources: Vec<(&'static str, Vec<Expected>)>,
}

/// A template declaring one SQS queue — the type whose create leaves the resource becoming
/// consistent in the service that owns it.
const ONE_QUEUE: &str = r#"{"Resources":{"Queue":{"Type":"AWS::SQS::Queue",
    "Properties":{"QueueName":"configured-events-queue"}}}}"#;

/// ...one SNS topic, a type whose create leaves the resource usable.
const ONE_TOPIC: &str = r#"{"Resources":{"Topic":{"Type":"AWS::SNS::Topic",
    "Properties":{"TopicName":"configured-events-topic"}}}}"#;

/// ...one over two services, plus a type no owning service holds.
const THREE_RESOURCES: &str = r#"{"Resources":{
    "Queue":{"Type":"AWS::SQS::Queue","Properties":{"QueueName":"configured-events-trio"}},
    "Param":{"Type":"AWS::SSM::Parameter",
      "Properties":{"Name":"/configured-events/param","Type":"String","Value":"v1"}},
    "Handle":{"Type":"AWS::CloudFormation::WaitConditionHandle"}}}"#;

/// ...and one whose queue Amazon SQS REFUSES: a FIFO queue whose name does not carry the
/// suffix that service requires of one.
const REFUSED_QUEUE: &str = r#"{"Resources":{"Queue":{"Type":"AWS::SQS::Queue",
    "Properties":{"QueueName":"configured-events-refused","FifoQueue":true}}}}"#;

/// The queue the replacement case deploys first, and then renames: a queue's `QueueName` is a
/// create-only property, so a revision asking for another one REPLACES the resource.
const QUEUE_BEFORE: &str = r#"{"Resources":{"Queue":{"Type":"AWS::SQS::Queue",
    "Properties":{"QueueName":"configured-events-before"}}}}"#;
const QUEUE_AFTER: &str = r#"{"Resources":{"Queue":{"Type":"AWS::SQS::Queue",
    "Properties":{"QueueName":"configured-events-after"}}}}"#;

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue Amazon SQS creates",
            stack: "configured-one",
            template: ONE_QUEUE,
            settles_in: status::CREATE_COMPLETE,
            resources: vec![(
                "Queue",
                accepted_create_of_a_consistency_stage_type(
                    resource_status::CREATE_IN_PROGRESS,
                    resource_status::CREATE_COMPLETE,
                    Reason::None,
                ),
            )],
        },
        Row {
            // A type the owning service holds usable as soon as it answers: there is no
            // consistency stage to report, so the provisioning is the opening record, the
            // initiation and the completion.
            case: "a topic Amazon SNS creates",
            stack: "configured-topic",
            template: ONE_TOPIC,
            settles_in: status::CREATE_COMPLETE,
            resources: vec![(
                "Topic",
                accepted_create(
                    resource_status::CREATE_IN_PROGRESS,
                    resource_status::CREATE_COMPLETE,
                    Reason::None,
                ),
            )],
        },
        Row {
            case: "three resources: one with a consistency stage, one without, and a type no \
                   service holds",
            stack: "configured-three",
            template: THREE_RESOURCES,
            settles_in: status::CREATE_COMPLETE,
            resources: vec![
                (
                    "Queue",
                    accepted_create_of_a_consistency_stage_type(
                        resource_status::CREATE_IN_PROGRESS,
                        resource_status::CREATE_COMPLETE,
                        Reason::None,
                    ),
                ),
                (
                    "Param",
                    accepted_create(
                        resource_status::CREATE_IN_PROGRESS,
                        resource_status::CREATE_COMPLETE,
                        Reason::None,
                    ),
                ),
                (
                    "Handle",
                    accepted_create(
                        resource_status::CREATE_IN_PROGRESS,
                        resource_status::CREATE_COMPLETE,
                        Reason::None,
                    ),
                ),
            ],
        },
        Row {
            // Nothing accepted this create, so nothing was configured — and this is the type
            // that WOULD have reported a consistency stage had the create been accepted: the
            // resource's records are the one that opened its transition and the failure
            // carrying that service's own refusal, and neither carries a detailed status.
            case: "a queue Amazon SQS refuses",
            stack: "configured-refused",
            template: REFUSED_QUEUE,
            settles_in: status::ROLLBACK_COMPLETE,
            resources: vec![(
                "Queue",
                vec![
                    Expected {
                        status: resource_status::CREATE_IN_PROGRESS,
                        reason: Reason::None,
                        detailed_status: None,
                    },
                    Expected {
                        status: resource_status::CREATE_FAILED,
                        reason: Reason::OwningService,
                        detailed_status: None,
                    },
                    // ...and the rollback of the failed create disposes of the record,
                    // which configures nothing either.
                    Expected {
                        status: resource_status::DELETE_COMPLETE,
                        reason: Reason::None,
                        detailed_status: None,
                    },
                ],
            )],
        },
    ]
}

/// Every row: the records a resource reports are the ones the rule owes, and the detailed
/// status is on exactly the configured record — in both readers of the log.
#[tokio::test]
async fn an_accepted_create_reports_its_configuration_applied() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own deployment.
        let router = router();
        let (code, body) = create_stack(&router, row.stack, row.template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, row.settles_in,
            "case {case:?}: expected the stack to settle {}, got {settled:?}",
            row.settles_in
        );

        for (logical_id, expected) in &row.resources {
            let reported = records_of(&router, case, row.stack, logical_id).await;
            reports(case, logical_id, &reported, expected);
        }

        // The detailed status belongs to the EVENT and not to a reader of the log: the two
        // readers of the stack's events report it on the same events — and the only events
        // carrying one are the configured records of the creates that were accepted.
        let from_stack = carried_by(&router, case, "DescribeStackEvents", row.stack).await;
        let from_operations = carried_by(&router, case, "DescribeEvents", row.stack).await;
        assert_eq!(
            from_stack, from_operations,
            "case {case:?}: expected DescribeEvents to report the same detailed statuses as \
             DescribeStackEvents, got {from_operations:?} against {from_stack:?}"
        );
        let mut carriers: Vec<(String, String)> = row
            .resources
            .iter()
            .filter(|(_, records)| {
                records
                    .iter()
                    .any(|record| record.detailed_status.is_some())
            })
            .map(|(logical_id, _)| {
                ((*logical_id).to_string(), CONFIGURATION_COMPLETE.to_string())
            })
            .collect();
        carriers.sort();
        assert_eq!(
            from_stack, carriers,
            "case {case:?}: expected exactly the configured records to carry a detailed \
             status, got {from_stack:?}"
        );
    }
}

/// An update that REPLACES a resource creates a new physical resource for it, so that create
/// owes the same configured record — under the UPDATE's own statuses, behind the record that
/// says why the resource is being created at all.
#[tokio::test]
async fn a_replacing_update_reports_its_configuration_applied() {
    let case = "a queue renamed by an update";
    let stack = "configured-replacement";
    let router = router();
    let (code, body) = create_stack(&router, stack, QUEUE_BEFORE, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to be created, got {settled:?}"
    );

    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", QUEUE_AFTER),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected UpdateStack to be accepted, got {code} {body}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the replacing update to complete, got {settled:?}"
    );

    // The resource's records: its create's four, then the replacement's four under the
    // update's own statuses, and then the removal of the resource it replaced.
    let reported = records_of(&router, case, stack, "Queue").await;
    let mut expected = accepted_create_of_a_consistency_stage_type(
        resource_status::CREATE_IN_PROGRESS,
        resource_status::CREATE_COMPLETE,
        Reason::None,
    );
    expected.extend(accepted_create_of_a_consistency_stage_type(
        resource_status::UPDATE_IN_PROGRESS,
        resource_status::UPDATE_COMPLETE,
        Reason::Fixed(RESOURCE_REPLACEMENT_IN_PROGRESS),
    ));
    expected.extend([
        Expected {
            status: resource_status::DELETE_IN_PROGRESS,
            reason: Reason::None,
            detailed_status: None,
        },
        Expected {
            status: resource_status::DELETE_COMPLETE,
            reason: Reason::None,
            detailed_status: None,
        },
    ]);
    reports(case, "Queue", &reported, &expected);
}

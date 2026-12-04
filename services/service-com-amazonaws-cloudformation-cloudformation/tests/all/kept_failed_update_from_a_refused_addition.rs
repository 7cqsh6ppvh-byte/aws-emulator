// SPDX-License-Identifier: CC0-1.0

//! An update that cannot create a resource it ADDS, submitted with the rollback disabled —
//! end to end over the awsQuery wire, with the services that own the resources mounted beside
//! CloudFormation.
//!
//! RULE: a request that deploys a template OPENS a stack operation, and a resource the
//! deployment cannot create fails INSIDE that opened operation rather than refusing the call:
//! the stack leaves the status its previous operation left, goes `UPDATE_IN_PROGRESS`, records
//! a `*_FAILED` event on the offending logical id carrying the refusal as its
//! `ResourceStatusReason`, and settles in `UPDATE_FAILED` where the caller asked for the failed
//! state to be kept (`UpdateStackInput$DisableRollback`: "preserve the state of previously
//! provisioned resources when an operation fails", and the `DeploymentConfig$DisableRollback`
//! that says the same thing) — the status `RollbackStack` and `ContinueUpdateRollback` act on —
//! and in `UPDATE_ROLLBACK_COMPLETE` where it did not. Whose refusal it is does not change any
//! of that: CloudFormation's own, for a physical name a resource of the same stack already
//! holds, and the type schema's read-only rule, reported in the envelope a handler refusal is
//! quoted in, both fail the
//! resource and not the request.
//!
//! The rows differ along what the rule generalises over: WHOSE refusal fails the resource
//! (CloudFormation's own name-collision reason, and a refusal reported in the handler
//! envelope),
//! which service owns the added resource (AWS Systems Manager, Amazon SQS), HOW the request
//! asked for the failed state to be kept (the top-level flag, the one inside
//! `DeploymentConfig`), and WHICH call deployed the revised template (`UpdateStack`, and the
//! execution of an `UPDATE` change set). The control row leaves the rollback enabled, so no row
//! passes against a stack that parks in `UPDATE_FAILED` whatever the caller asked for.
//!
//! Every row's stack already holds an `AWS::SQS::Queue` whose `VisibilityTimeout` the revised
//! template raises — an in-place change the owning service accepts — so each row also reads
//! back, in Amazon SQS itself, what the failed update left behind: the raised value where the
//! failed state is kept, and the value before it where the stack rolled back.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{
    call, create_stack, envelope_parts, failed_resource_reason, member, settled_stack_status,
    stack_event_reasons, stack_own_events, xml_text, REGION,
};
use crate::imported_resource_reconciliation::router_with_the_owning_services;
use crate::update_rollback_recovery::parameter_value;

/// The logical id of the queue every row's stack is created with, and the two visibility
/// timeouts the create and the revised template declare for it.
const QUEUE_ID: &str = "Queue";
const TIMEOUT_BEFORE: u64 = 30;
const TIMEOUT_AFTER: u64 = 60;

/// The logical ids of the two parameters a collision row adds: the one that gets the name, and
/// the one that asks for it a second time through a `Ref` to the first.
const HOLDER_ID: &str = "Parameter";
const COLLIDING_ID: &str = "SecondParameter";

/// The logical id of the second queue the handler-refusal row adds.
const REFUSED_QUEUE_ID: &str = "RefusedQueue";

/// The `HandlerErrorCode` class a provider reports a refused REQUEST under. Source: the model's
/// `HandlerErrorCode` enum (`smithy_query(query="shape",shape="HandlerErrorCode")`).
const INVALID_REQUEST: &str = "InvalidRequest";

/// Whose refusal the row's added resource fails on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusedBy {
    /// CLOUDFORMATION's own: a physical name a resource of the same stack already holds, which
    /// is asked of no owning service at all.
    Cloudformation,
    /// The type SCHEMA's own rule, reported in the envelope a handler refusal is quoted in: a
    /// property the schema marks read-only, which is no input to any call of the type.
    TheTypesSchema,
}

/// Which call deploys the row's revised template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Driver {
    UpdateStack,
    /// `CreateChangeSet` with the revised body, then `ExecuteChangeSet` — which carries the
    /// same `DisableRollback` member.
    ExecutedChangeSet,
}

/// One row of the table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The queue the create declares, addressed in Amazon SQS by this name.
    queue: &'static str,
    refused_by: RefusedBy,
    driver: Driver,
    /// The members that ask for the failed state to be kept, exactly as the request carries
    /// them — empty for the control row, which leaves the rollback enabled.
    keep_the_failure: Vec<(String, String)>,
    /// The logical id whose own event must carry the refusal, and the status that event is
    /// recorded in.
    failing_id: &'static str,
    failing_status: &'static str,
    /// The status the stack must settle in.
    settles_to: &'static str,
}

impl Row {
    /// Whether the row asked for the failed state to be kept at all.
    fn keeps_the_failure(&self) -> bool {
        !self.keep_the_failure.is_empty()
    }

    /// The name the row's added parameter asks for — a name of the row's own, so no two rows
    /// contend for one parameter in Parameter Store.
    fn parameter_name(&self) -> String {
        format!("/{}/added", self.stack)
    }

    /// The visibility timeout Amazon SQS must report for the row's queue once the stack has
    /// settled: the raised value where the failed update's state is kept, and the value the
    /// create declared where the stack rolled back.
    fn settled_timeout(&self) -> u64 {
        if self.keeps_the_failure() {
            TIMEOUT_AFTER
        } else {
            TIMEOUT_BEFORE
        }
    }
}

/// The class the rule covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two added parameters asking for one name, DisableRollback=true",
            stack: "kept-update-collision",
            queue: "kept-update-collision-queue",
            refused_by: RefusedBy::Cloudformation,
            driver: Driver::UpdateStack,
            keep_the_failure: vec![member("DisableRollback", "true")],
            failing_id: COLLIDING_ID,
            failing_status: resource_status::CREATE_FAILED,
            settles_to: status::UPDATE_FAILED,
        },
        // The same refusal reached through the other call that deploys a template, whose own
        // `DisableRollback` says the same thing.
        Row {
            case: "the same collision executed as an UPDATE change set",
            stack: "kept-update-collision-change-set",
            queue: "kept-update-collision-change-set-queue",
            refused_by: RefusedBy::Cloudformation,
            driver: Driver::ExecutedChangeSet,
            keep_the_failure: vec![member("DisableRollback", "true")],
            failing_id: COLLIDING_ID,
            failing_status: resource_status::CREATE_FAILED,
            settles_to: status::UPDATE_FAILED,
        },
        // Another service's refusal, asked for with the flag inside `DeploymentConfig`.
        Row {
            case: "an added queue carrying a read-only property, \
                   DeploymentConfig.DisableRollback=true",
            stack: "kept-update-handler-refusal",
            queue: "kept-update-handler-refusal-queue",
            refused_by: RefusedBy::TheTypesSchema,
            driver: Driver::UpdateStack,
            keep_the_failure: vec![member("DeploymentConfig.DisableRollback", "true")],
            failing_id: REFUSED_QUEUE_ID,
            failing_status: resource_status::CREATE_FAILED,
            settles_to: status::UPDATE_FAILED,
        },
        // The CONTROL: the same failed update with the rollback left enabled rolls the stack
        // back instead of parking it.
        Row {
            case: "the same collision with the rollback left enabled",
            stack: "rolled-back-update-collision",
            queue: "rolled-back-update-collision-queue",
            refused_by: RefusedBy::Cloudformation,
            driver: Driver::UpdateStack,
            keep_the_failure: Vec::new(),
            failing_id: COLLIDING_ID,
            failing_status: resource_status::CREATE_FAILED,
            settles_to: status::UPDATE_ROLLBACK_COMPLETE,
        },
    ]
}

/// A router carrying CloudFormation and the two services that own the resources these templates
/// declare, on ONE engine — the ONE such router of this target, which
/// `imported_resource_reconciliation.rs` publishes for the suites that drive those three
/// services. Nothing here inspects the store, so the engine handle it answers with is dropped.
fn router() -> MultiServiceRouter {
    router_with_the_owning_services().0
}

/// The queue declaration every template carries: the row's own name and the stated timeout.
fn queue(name: &str, visibility_timeout: u64) -> Value {
    json!({
        "Type": "AWS::SQS::Queue",
        "Properties": {"QueueName": name, "VisibilityTimeout": visibility_timeout},
    })
}

/// The template the row's stack is CREATED with: the queue alone.
fn created_template(row: &Row) -> String {
    json!({"Resources": {QUEUE_ID: queue(row.queue, TIMEOUT_BEFORE)}}).to_string()
}

/// The template the row's failing update submits: the same queue with its timeout raised, plus
/// the additions the row's refusal is about.
///
/// A collision row adds two parameters whose names resolve to ONE string — the second takes
/// `Ref` of the first, which "returns the parameter name" — and makes the second depend on the
/// first so the holder is the declaration that gets the name. A handler-refusal row adds a
/// second queue carrying `QueueUrl`, a property the type's schema marks read-only and a
/// declaration stating one is refused for.
fn revised_template(row: &Row) -> String {
    let mut resources = Map::new();
    resources.insert(QUEUE_ID.to_string(), queue(row.queue, TIMEOUT_AFTER));
    match row.refused_by {
        RefusedBy::Cloudformation => {
            resources.insert(
                HOLDER_ID.to_string(),
                json!({
                    "Type": "AWS::SSM::Parameter",
                    "Properties": {
                        "Name": row.parameter_name(),
                        "Type": "String",
                        "Value": "the holder of the name",
                    },
                }),
            );
            resources.insert(
                COLLIDING_ID.to_string(),
                json!({
                    "Type": "AWS::SSM::Parameter",
                    "DependsOn": [HOLDER_ID, QUEUE_ID],
                    "Properties": {
                        "Name": {"Ref": HOLDER_ID},
                        "Type": "String",
                        "Value": "the second declaration",
                    },
                }),
            );
        }
        RefusedBy::TheTypesSchema => {
            resources.insert(
                REFUSED_QUEUE_ID.to_string(),
                json!({
                    "Type": "AWS::SQS::Queue",
                    "DependsOn": [QUEUE_ID],
                    "Properties": {
                        "QueueName": format!("{}-refused", row.queue),
                        // Read-only: "the URL of the created Amazon SQS queue" is the owning
                        // service's own value, so it is no input to any call of the type and a
                        // declaration stating one is refused.
                        "QueueUrl": format!(
                            "https://sqs.{REGION}.amazonaws.com/000000000000/{}-refused",
                            row.queue
                        ),
                    },
                }),
            );
        }
    }
    json!({"Resources": Value::Object(resources)}).to_string()
}

/// The `VisibilityTimeout` Amazon SQS itself reports for `name`, read through that service's
/// own wire as a client reads it.
async fn visibility_timeout(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let (code, located) = sqs(router, "GetQueueUrl", &json!({"QueueName": name})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueUrl({name:?}) must answer 200, got {code} with {located}"
    );
    let url = located
        .get("QueueUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (code, reported) = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["VisibilityTimeout"]}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes({url:?}) must answer 200, got {code} with {reported}"
    );
    reported
        .pointer("/Attributes/VisibilityTimeout")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Submit the row's failing update and assert it was ACCEPTED — the deployment is what fails,
/// not the call.
async fn submit_the_failing_update(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let body = revised_template(row);
    match row.driver {
        Driver::UpdateStack => {
            let mut members = vec![member("StackName", row.stack), member("TemplateBody", &body)];
            members.extend_from_slice(&row.keep_the_failure);
            let (code, answered) = call(router, "UpdateStack", &members).await;
            assert_eq!(
                code, 200,
                "case {case:?}: UpdateStack must OPEN the update rather than refuse it, got \
                 {code} with {answered}"
            );
        }
        Driver::ExecutedChangeSet => {
            let (code, answered) = call(
                router,
                "CreateChangeSet",
                &[
                    member("StackName", row.stack),
                    member("ChangeSetName", "the-revision"),
                    member("ChangeSetType", "UPDATE"),
                    member("TemplateBody", &body),
                ],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: CreateChangeSet must answer 200, got {code} with {answered}"
            );
            let change_set = xml_text(&answered, "Id").unwrap_or_default();
            let reviewed = crate::harness::SETTLE_POLL_INTERVAL;
            // The plan has to be available before it can be executed, which is a status this
            // service records at an instant — so it is polled for, never waited out.
            let deadline = std::time::Instant::now() + crate::harness::SETTLE_DEADLINE;
            loop {
                let (code, described) = call(
                    router,
                    "DescribeChangeSet",
                    &[member("ChangeSetName", &change_set)],
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: DescribeChangeSet must answer 200, got {code} with \
                     {described}"
                );
                let reported = xml_text(&described, "Status").unwrap_or_default();
                if reported != "CREATE_PENDING" && reported != "CREATE_IN_PROGRESS" {
                    assert_eq!(
                        reported, "CREATE_COMPLETE",
                        "case {case:?}: expected the plan to be reviewable, got {reported:?} \
                         with {described}"
                    );
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "case {case:?}: the change set never became reviewable, last {reported:?}"
                );
                tokio::time::sleep(reviewed).await;
            }
            let mut members = vec![member("ChangeSetName", &change_set)];
            members.extend_from_slice(&row.keep_the_failure);
            let (code, answered) = call(router, "ExecuteChangeSet", &members).await;
            assert_eq!(
                code, 200,
                "case {case:?}: ExecuteChangeSet must OPEN the update rather than refuse it, \
                 got {code} with {answered}"
            );
        }
    }
}

/// THE RULE: see the module header. A resource the deployment cannot create fails the OPENED
/// update, which settles in `UPDATE_FAILED` exactly where its caller asked for the failed state
/// to be kept.
#[tokio::test]
async fn an_addition_nothing_will_create_fails_the_opened_update() {
    for row in rows() {
        let case = row.case;
        let router = router();

        let (code, answered) = create_stack(&router, row.stack, &created_template(&row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} with {answered}"
        );
        let created = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the create to complete before the update, got {created:?}; \
             the stack reports {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        let held = visibility_timeout(case, &router, row.queue).await;
        assert_eq!(
            held,
            TIMEOUT_BEFORE.to_string(),
            "case {case:?}: expected Amazon SQS to hold the declared timeout after the create, \
             got {held:?}"
        );

        submit_the_failing_update(&router, &row).await;

        // The stack LEFT the status its create had reached: the transition was opened, which is
        // what every recovery path keyed on a failed update needs.
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, row.settles_to,
            "case {case:?}: expected the failed update to settle the stack at {}, got \
             {settled:?}; the stack reports {:?}",
            row.settles_to,
            stack_event_reasons(&router, REGION, row.stack).await
        );

        // ...and it went through `UPDATE_IN_PROGRESS` to get there, with its own
        // `UPDATE_FAILED` event recorded exactly where the stack RESTS in the failure.
        let own = stack_own_events(&router, case, row.stack).await;
        let reported: Vec<&str> = own
            .iter()
            .map(|event| event.resource_status.as_str())
            .collect();
        assert!(
            reported.contains(&status::UPDATE_IN_PROGRESS),
            "case {case:?}: expected the update to open the stack transition, got {reported:?}"
        );
        assert_eq!(
            reported.contains(&status::UPDATE_FAILED),
            row.keeps_the_failure(),
            "case {case:?}: expected the stack's own {} event exactly where the failed state is \
             kept, got {reported:?}",
            status::UPDATE_FAILED
        );

        // The offending resource has its own event, carrying the refusal as its reason.
        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            row.failing_id,
            row.failing_status,
        )
        .await;
        match row.refused_by {
            // CloudFormation's own words, whose two variable parts are the contested name
            // (from the request's own template) and the id of the stack that holds it (from
            // the emulator's state).
            RefusedBy::Cloudformation => {
                let (code, described) =
                    call(&router, "DescribeStacks", &[member("StackName", row.stack)]).await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: DescribeStacks must answer 200, got {code} with {described}"
                );
                let stack_id = xml_text(&described, "StackId").unwrap_or_default();
                let expected =
                    format!("{} already exists in stack {stack_id}", row.parameter_name());
                assert_eq!(
                    reason, expected,
                    "case {case:?}: expected the collision reason {expected:?}, got {reason:?}"
                );
            }
            // The type schema's read-only rule, reported in the envelope every handler
            // refusal is quoted in.
            RefusedBy::TheTypesSchema => {
                let (quoted, _, class) = envelope_parts(case, &reason);
                assert_eq!(
                    quoted, "QueueUrl is a read-only property.",
                    "case {case:?}: expected the handler's own sentence, got {reason:?}"
                );
                assert_eq!(
                    class, INVALID_REQUEST,
                    "case {case:?}: expected the refusal classified {INVALID_REQUEST}, got \
                     {reason:?}"
                );
            }
        }

        // What the failed update left in the services that own the resources: the in-place
        // change it had already made stands where the failed state is kept, and is put back
        // where the stack rolled back.
        let settled_timeout = visibility_timeout(case, &router, row.queue).await;
        assert_eq!(
            settled_timeout,
            row.settled_timeout().to_string(),
            "case {case:?}: expected Amazon SQS to hold {} once the stack had settled, got \
             {settled_timeout:?}",
            row.settled_timeout()
        );
        if row.refused_by == RefusedBy::Cloudformation {
            let added = parameter_value(&router, &row.parameter_name()).await;
            let expected = row
                .keeps_the_failure()
                .then(|| "the holder of the name".to_string());
            assert_eq!(
                added, expected,
                "case {case:?}: expected Parameter Store to hold {expected:?} under {:?} once \
                 the stack had settled, got {added:?}",
                row.parameter_name()
            );
        }
    }
}

/// The other half of the rule: `UPDATE_FAILED` is the status the recovery paths act on, so a
/// stack the kept failure parked there takes `RollbackStack` and reaches
/// `UPDATE_ROLLBACK_COMPLETE` — with the resource the failed update added removed in the
/// service that owns it and the in-place change it made put back.
#[tokio::test]
async fn the_kept_failed_update_is_a_stack_rollback_stack_acts_on() {
    let case = "a kept failed update, then rolled back on request";
    let row = Row {
        case,
        stack: "kept-update-then-rolled-back",
        queue: "kept-update-then-rolled-back-queue",
        refused_by: RefusedBy::Cloudformation,
        driver: Driver::UpdateStack,
        keep_the_failure: vec![member("DisableRollback", "true")],
        failing_id: COLLIDING_ID,
        failing_status: resource_status::CREATE_FAILED,
        settles_to: status::UPDATE_FAILED,
    };
    let router = router();

    let (code, answered) = create_stack(&router, row.stack, &created_template(&row), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} with {answered}"
    );
    let created = settled_stack_status(case, &router, REGION, row.stack).await;
    assert_eq!(
        created,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the create to complete before the update, got {created:?}"
    );

    submit_the_failing_update(&router, &row).await;
    let parked = settled_stack_status(case, &router, REGION, row.stack).await;
    assert_eq!(
        parked,
        status::UPDATE_FAILED,
        "case {case:?}: expected the kept failure to park the stack, got {parked:?}; the stack \
         reports {:?}",
        stack_event_reasons(&router, REGION, row.stack).await
    );

    // The recovery path every client that deploys with the rollback disabled reaches for.
    let (code, answered) = call(&router, "RollbackStack", &[member("StackName", row.stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: RollbackStack must take a stack parked in {}, got {code} with \
         {answered}",
        status::UPDATE_FAILED
    );
    let rolled_back = settled_stack_status(case, &router, REGION, row.stack).await;
    assert_eq!(
        rolled_back,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: expected the requested rollback to complete, got {rolled_back:?}; the \
         stack reports {:?}",
        stack_event_reasons(&router, REGION, row.stack).await
    );

    // The rollback was PERFORMED in the services that own the resources: the parameter the
    // failed update added is gone, and the queue carries the timeout it had before.
    let added = parameter_value(&router, &row.parameter_name()).await;
    assert_eq!(
        added, None,
        "case {case:?}: expected the rollback to remove the parameter the failed update added, \
         got {added:?}"
    );
    let reverted = visibility_timeout(case, &router, row.queue).await;
    assert_eq!(
        reverted,
        TIMEOUT_BEFORE.to_string(),
        "case {case:?}: expected the rollback to put the previous visibility timeout back in \
         Amazon SQS, got {reverted:?}"
    );
}

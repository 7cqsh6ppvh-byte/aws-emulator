// SPDX-License-Identifier: CC0-1.0

//! An output that READS an attribute the resource type does not publish, end to end over the
//! awsQuery wire.
//!
//! RULE: `Fn::GetAtt` "returns the value of an attribute from a resource in the template", and
//! which attributes a resource has is a property of its TYPE's schema — so a read naming an
//! attribute neither the resource answers nor its type's published set declares can never
//! resolve, whatever the resources do.
//! CloudFormation cannot carry such a deployment through: the stage that would install the
//! stack's outputs fails it, so the resources the template declares are CREATED first, the
//! stack reports `Requested attribute <attribute> does not exist in schema for <type>` as its
//! reason, and the failed create rolls back to `ROLLBACK_COMPLETE`, taking them down again. A
//! read the resource DOES answer resolves to the value the owning service reports.
//!
//! The rows differ along what the rule generalises over: WHICH unresolvable name is read (a
//! name of no resource type, the right name in the wrong case, a near miss of a published one,
//! a settable property the declaration does not state), the SPELLING of the read
//! (`Fn::GetAtt` in both its forms and the `${Logical.Attribute}` of an `Fn::Sub`, "which is
//! an `Fn::GetAtt` by another spelling"), WHERE in the output's value it stands (the value
//! itself, and nested inside another intrinsic), whether the output is one the stack HAS (a
//! true and a false `Condition`, and the two branches of an `Fn::If`) and — as the controls —
//! every attribute the type really publishes, the uniform `Arn`/`Id`/`Name` names this
//! emulator answers for every type, and the DOTTED read it deliberately leaves alone.
//!
//! The published set under test is `AWS::SQS::Queue`'s (`Arn`, `QueueName`, `QueueUrl`), which
//! `state::template::published_attribute_names` records from that type's "Return values"
//! section; `QueueName` is one the report that led here did not cite.
//!
//! The second test is the same rule where a RESOURCE's property carries the read: the untaken
//! branch of an `Fn::If` is no read the deployment makes there either, so the resource is
//! created from the branch the condition chose.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{
    call, create_stack, member, settled_stack, xml_blocks, xml_text, REGION,
};
use crate::stack_outputs::wire_outputs;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical id every template below declares its queue under.
const LOGICAL_ID: &str = "Queue";

/// The resource type whose published attribute set the rows are about.
const QUEUE_TYPE: &str = "AWS::SQS::Queue";

/// How CloudFormation reports a read of an attribute a type's schema does not declare: fixed
/// text around the attribute the template asked for and the type that does not have it.
/// Written out here rather than read off the emulator's own formatter, so the assertion pins
/// the wording.
fn unsupported_attribute(attribute: &str) -> String {
    format!("Requested attribute {attribute} does not exist in schema for {QUEUE_TYPE}")
}

/// A router carrying CloudFormation and Amazon SQS on ONE engine.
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
    router
}

/// What one row's outputs must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The read cannot resolve, so the deployment fails naming THIS attribute.
    Fails(&'static str),
    /// The deployment is carried out and every output it publishes carries a value of the
    /// queue the stack created — which is what the owning service answers for it.
    Publishes,
    /// The deployment is carried out and the output is reported with NO value: the read is
    /// one this stage deliberately leaves alone, so nothing refuses it and nothing resolves
    /// it either.
    PublishesNothing,
}

impl Expect {
    /// The attribute the stack's reason must name, for a read that cannot resolve.
    fn unresolvable(self) -> Option<&'static str> {
        match self {
            Self::Fails(attribute) => Some(attribute),
            _ => None,
        }
    }
}

/// One row: the outputs a template declares, and what the deployment owes them.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    /// The `Outputs` section the template declares.
    outputs: fn() -> Value,
    expect: Expect,
}

const ROWS: &[Row] = &[
    Row {
        case: "an output reading a name no resource type publishes",
        stack: "getatt-unknown-name",
        queue: "getatt-unknown-name-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "NotAnAttribute"]}}}),
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output reading a published attribute in the wrong case",
        stack: "getatt-wrong-case",
        queue: "getatt-wrong-case-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "arn"]}}}),
        expect: Expect::Fails("arn"),
    },
    Row {
        case: "an output reading an attribute the uniform naming answers for every type",
        stack: "getatt-conventional-name",
        queue: "getatt-conventional-name-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "QueueArn"]}}}),
        expect: Expect::Publishes,
    },
    Row {
        case: "an output reading the owning service's own spelling of that attribute",
        stack: "getatt-service-spelling",
        queue: "getatt-service-spelling-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "QueueUrls"]}}}),
        expect: Expect::Fails("QueueUrls"),
    },
    Row {
        case: "an output reading a settable property the declaration does not state",
        stack: "getatt-settable-property",
        queue: "getatt-settable-property-queue",
        outputs: || {
            json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "MessageRetentionPeriod"]}}})
        },
        expect: Expect::Fails("MessageRetentionPeriod"),
    },
    Row {
        case: "an output reading an unknown attribute in the dotted single-argument form",
        stack: "getatt-dotted-argument",
        queue: "getatt-dotted-argument-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": "Queue.NotAnAttribute"}}}),
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output whose Fn::Sub substitutes an unknown attribute",
        stack: "getatt-substituted",
        queue: "getatt-substituted-queue",
        outputs: || json!({"Read": {"Value": {"Fn::Sub": "the queue is ${Queue.NotAnAttribute}"}}}),
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output whose unresolvable read is nested inside another intrinsic",
        stack: "getatt-nested-read",
        queue: "getatt-nested-read-queue",
        outputs: || {
            json!({"Read": {"Value": {"Fn::Join": [
                "|",
                [{"Ref": "Queue"}, {"Fn::GetAtt": ["Queue", "NotAnAttribute"]}],
            ]}}})
        },
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output reading an unknown attribute beside one the type publishes",
        stack: "getatt-one-of-two",
        queue: "getatt-one-of-two-queue",
        outputs: || {
            json!({
                "Known": {"Value": {"Fn::GetAtt": ["Queue", "Arn"]}},
                "Unknown": {"Value": {"Fn::GetAtt": ["Queue", "NotAnAttribute"]}},
            })
        },
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "outputs reading every attribute the type publishes",
        stack: "getatt-published-set",
        queue: "getatt-published-set-queue",
        outputs: || {
            json!({
                "Arn": {"Value": {"Fn::GetAtt": ["Queue", "Arn"]}},
                "Name": {"Value": {"Fn::GetAtt": ["Queue", "QueueName"]}},
                "Url": {"Value": {"Fn::GetAtt": ["Queue", "QueueUrl"]}},
            })
        },
        expect: Expect::Publishes,
    },
    Row {
        case: "an output reading a published attribute through Fn::Sub",
        stack: "getatt-substituted-known",
        queue: "getatt-substituted-known-queue",
        outputs: || json!({"Read": {"Value": {"Fn::Sub": "${Queue.Arn}"}}}),
        expect: Expect::Publishes,
    },
    Row {
        case: "an output reading a DOTTED path, which this stage leaves alone",
        stack: "getatt-dotted-path",
        queue: "getatt-dotted-path-queue",
        outputs: || json!({"Read": {"Value": {"Fn::GetAtt": ["Queue", "Arn.0"]}}}),
        expect: Expect::PublishesNothing,
    },
    Row {
        case: "an output the template's own Condition excludes, which is never evaluated",
        stack: "getatt-false-condition",
        queue: "getatt-false-condition-queue",
        outputs: || {
            json!({"Read": {
                "Condition": "Never",
                "Value": {"Fn::GetAtt": ["Queue", "NotAnAttribute"]},
            }})
        },
        // The stack reports no such output at all, the condition having excluded it.
        expect: Expect::PublishesNothing,
    },
    Row {
        case: "an output a TRUE Condition reports, reading an unresolvable attribute",
        stack: "getatt-true-condition",
        queue: "getatt-true-condition-queue",
        outputs: || {
            json!({"Read": {
                "Condition": "Always",
                "Value": {"Fn::GetAtt": ["Queue", "NotAnAttribute"]},
            }})
        },
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output whose Fn::If takes the branch that reads a published attribute",
        stack: "getatt-if-taken-branch",
        queue: "getatt-if-taken-branch-queue",
        outputs: || {
            json!({"Read": {"Value": {"Fn::If": [
                "Always",
                {"Fn::GetAtt": ["Queue", "Arn"]},
                {"Fn::GetAtt": ["Queue", "NotAnAttribute"]},
            ]}}})
        },
        expect: Expect::Publishes,
    },
    Row {
        case: "an output whose Fn::If takes the branch that reads an unresolvable one",
        stack: "getatt-if-untaken-branch",
        queue: "getatt-if-untaken-branch-queue",
        outputs: || {
            json!({"Read": {"Value": {"Fn::If": [
                "Never",
                {"Fn::GetAtt": ["Queue", "Arn"]},
                {"Fn::GetAtt": ["Queue", "NotAnAttribute"]},
            ]}}})
        },
        expect: Expect::Fails("NotAnAttribute"),
    },
    Row {
        case: "an output that reads no attribute at all",
        stack: "getatt-no-read",
        queue: "getatt-no-read-queue",
        outputs: || json!({"Read": {"Value": {"Ref": "Queue"}}}),
        expect: Expect::Publishes,
    },
];

/// The template one row deploys: one queue under the row's own name, the two conditions the
/// rows reach for, and the row's outputs.
fn template(row: &Row) -> String {
    json!({
        // `Fn::Equals` of two literals: a condition that holds and one that cannot, so a row
        // can state an output the stack HAS and one it does not without a parameter.
        "Conditions": {
            "Always": {"Fn::Equals": ["a", "a"]},
            "Never": {"Fn::Equals": ["a", "b"]},
        },
        "Resources": {
            LOGICAL_ID: {
                "Type": QUEUE_TYPE,
                "Properties": {"QueueName": row.queue, "VisibilityTimeout": 45},
            },
        },
        "Outputs": (row.outputs)(),
    })
    .to_string()
}

/// Every `ResourceStatusReason` the stack's events carry, and the statuses its events report
/// for the declared resource, in the order the stream reports them.
async fn events(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> (Vec<String>, Vec<String>) {
    let (code, body) = call(
        router,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's events must be readable, got {code} {body}"
    );
    let blocks = xml_blocks(&body, "member");
    let reasons = blocks
        .iter()
        .filter_map(|event| xml_text(event, "ResourceStatusReason"))
        .collect();
    let about_the_resource = blocks
        .iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(LOGICAL_ID))
        .filter_map(|event| xml_text(event, "ResourceStatus"))
        .collect();
    (reasons, about_the_resource)
}

/// Every row: an output reading an attribute the type does not publish fails the deployment in
/// CloudFormation's own words — the resources the template declares are created first, and the
/// failed create then rolls back and takes them down again; a read of a published attribute
/// resolves to the value the owning service reports.
#[tokio::test]
async fn an_output_reading_an_attribute_the_type_does_not_publish_rolls_the_stack_back() {
    for row in ROWS {
        let case = row.case;
        // A router of its own per row: what each case is about is its own template.
        let router = router();

        let (code, created) = create_stack(&router, row.stack, &template(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} {created}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();
        let reason = xml_text(&described, "StackStatusReason").unwrap_or_default();
        let expected_status = match row.expect {
            Expect::Fails(_) => status::ROLLBACK_COMPLETE,
            _ => status::CREATE_COMPLETE,
        };
        assert_eq!(
            settled, expected_status,
            "case {case:?}: expected the stack to settle {expected_status}, got {settled:?} \
             ({reason:?})"
        );

        let (reasons, about_the_resource) = events(&router, case, row.stack).await;
        let (code, located) = sqs(&router, "GetQueueUrl", &json!({"QueueName": row.queue})).await;
        if let Some(attribute) = row.expect.unresolvable() {
            assert_eq!(
                reason,
                unsupported_attribute(attribute),
                "case {case:?}: expected the unresolvable read's own reason, got {reason:?}"
            );
            assert!(
                reasons
                    .iter()
                    .any(|carried| carried.contains(&unsupported_attribute(attribute))),
                "case {case:?}: expected the failure on the event stream, got {reasons:?}"
            );
            // The resource the template declares was CREATED and then taken down again by
            // the rollback: CloudFormation evaluates the outputs once the resources are
            // up, so the queue is built, the operation fails on the read and the rollback
            // deletes it.
            assert!(
                about_the_resource.contains(&"CREATE_COMPLETE".to_string())
                    && about_the_resource.contains(&"DELETE_COMPLETE".to_string()),
                "case {case:?}: expected {LOGICAL_ID} to be created and then deleted by \
                 the rollback, got {about_the_resource:?}"
            );
            assert_ne!(
                code, 200,
                "case {case:?}: the rollback must leave no queue behind, got {code} {located}"
            );
            continue;
        }

        assert_eq!(
            code, 200,
            "case {case:?}: the deployed queue must be readable, got {code} {located}"
        );
        let url = located
            .get("QueueUrl")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            url.ends_with(row.queue),
            "case {case:?}: expected Amazon SQS to serve the declared queue, got {url:?}"
        );
        // What the stack PUBLISHED, read through the ONE reader of a `DescribeStacks`
        // `Outputs` block this target has ([`crate::stack_outputs::wire_outputs`]): every
        // value is one of the owning service's own, which for this queue is a value carrying
        // its name — while a read this stage deliberately leaves alone resolves to nothing,
        // so its output carries no value at all rather than failing the stack.
        let published: Vec<(String, String)> = wire_outputs(&described)
            .into_iter()
            .map(|output| {
                (
                    output.key.unwrap_or_default(),
                    output.value.unwrap_or_default(),
                )
            })
            .collect();
        match row.expect {
            Expect::PublishesNothing => {
                assert!(
                    published.iter().all(|(_, value)| value.is_empty()),
                    "case {case:?}: expected the read this stage leaves alone to resolve to \
                     nothing, got {published:?}"
                );
            }
            _ => {
                assert!(
                    !published.is_empty()
                        && published
                            .iter()
                            .all(|(_, value)| value.contains(row.queue)),
                    "case {case:?}: expected every output to carry a value of the queue the \
                     stack created, got {published:?}"
                );
            }
        }
    }
}

/// The same rule on a RESOURCE's property, which is where the read of an untaken `Fn::If`
/// branch also stands: the branch the condition does not choose is no part of the value the
/// declaration states, so a resource whose property reads an unresolvable attribute THERE is
/// created from the branch that was chosen — and the deployment completes.
#[tokio::test]
async fn an_untaken_branch_of_a_resource_property_is_not_a_read_the_deployment_makes() {
    let case = "a queue whose visibility timeout is the chosen branch of an Fn::If";
    let router = router();
    let stack = "getatt-resource-untaken-branch";
    let queue = "getatt-resource-untaken-branch-queue";
    let reader = "getatt-resource-untaken-branch-reader";
    let template = json!({
        "Conditions": {"Never": {"Fn::Equals": ["a", "b"]}},
        "Resources": {
            LOGICAL_ID: {
                "Type": QUEUE_TYPE,
                "Properties": {"QueueName": queue},
            },
            "Reader": {
                "Type": QUEUE_TYPE,
                "Properties": {
                    "QueueName": reader,
                    // The condition is false, so the chosen branch is the second value: the
                    // read of the other queue's unresolvable attribute in the first is one
                    // this deployment never makes.
                    "VisibilityTimeout": {"Fn::If": [
                        "Never",
                        {"Fn::GetAtt": [LOGICAL_ID, "NotAnAttribute"]},
                        55,
                    ]},
                },
            },
        },
    })
    .to_string();

    let (code, created) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to settle {}, got {settled:?} ({described})",
        status::CREATE_COMPLETE
    );

    // ...and the queue carries the value the chosen branch states, read back in the service
    // that owns it.
    let (code, located) = sqs(&router, "GetQueueUrl", &json!({"QueueName": reader})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the deployed queue must be readable, got {code} {located}"
    );
    let url = located
        .get("QueueUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (code, reported) = sqs(
        &router,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["All"]}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes must answer 200, got {code} {reported}"
    );
    assert_eq!(
        reported
            .pointer("/Attributes/VisibilityTimeout")
            .and_then(Value::as_str),
        Some("55"),
        "case {case:?}: expected the chosen branch's value on the queue, got {reported}"
    );
}

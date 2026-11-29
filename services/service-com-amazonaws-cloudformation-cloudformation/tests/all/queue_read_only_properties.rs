// SPDX-License-Identifier: CC0-1.0

//! What a deployment does with a READ-ONLY property a template carries, end to end over the
//! awsQuery wire and read back in the service that owns the resource.
//!
//! RULE: a property a resource type's schema marks read-only is a value the OWNING service
//! computes, so it is no input to any call of the type and a deployment never sends it there:
//! the declaration is deployed as though it had not carried the member, and what every reader
//! of the resource reports for it is that service's own value. Whether the type's own HANDLER
//! then REFUSES the declaration for carrying one is that handler's, and a handler that does
//! refuses the request — the resource fails with the handler's own sentence
//! `<Property> is a read-only property.`, quoted in the envelope every handler refusal is
//! reported in and classified `InvalidRequest`, and the stack rolls back with nothing created.
//!
//! `AWS::SQS::Queue` publishes both answers: its `Arn` is ignored, and the `QueueUrl` its
//! create would mint is refused (`state::template::REFUSED_READ_ONLY_PROPERTIES` records
//! which). The rows differ along what the rule generalises over: WHICH read-only property the
//! declaration carries, the FORM of the value it states for it (a well-formed identifier of
//! another resource, one that is no identifier at all), both of them at once, and — as the
//! control — a declaration carrying neither. Every deployed row is proved by reading the queue
//! back in Amazon SQS and comparing the stack's own `Ref` and `Fn::GetAtt` against what that
//! service reports.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The Amazon SQS caller this target already writes ONCE, in the suite that first needed it.
use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{
    call, create_stack, member, quoted_and_class, settled_stack, xml_blocks, xml_text, REGION,
};
use crate::stack_outputs::wire_outputs;
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

/// The logical id every template below declares its queue under.
const LOGICAL_ID: &str = "Queue";

/// The `HandlerErrorCode` class a provider reports a refused REQUEST under. Source: the
/// model's `HandlerErrorCode` enum, through
/// `state::provisioning::HANDLER_ERROR_INVALID_REQUEST`.
const INVALID_REQUEST: &str = "InvalidRequest";

/// A router carrying CloudFormation and Amazon SQS on ONE engine — the shape
/// `core/router/src/lib.rs` mounts every service in.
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

/// One row: the read-only properties a queue declaration carries beside its name, and the
/// property its handler must refuse it for — `None` for a declaration that is deployed.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    /// The read-only members the template states, as `(property, value)`.
    read_only: &'static [(&'static str, &'static str)],
    /// The property the handler must name, for a declaration it refuses.
    refused: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a queue carrying the ARN Amazon SQS computes, as another queue's ARN",
        stack: "read-only-arn-ignored",
        queue: "read-only-arn-ignored-queue",
        read_only: &[("Arn", "arn:aws:sqs:us-west-2:000000000000:some-other-queue")],
        refused: None,
    },
    Row {
        case: "a queue carrying an Arn that is no ARN at all",
        stack: "read-only-arn-nonsense",
        queue: "read-only-arn-nonsense-queue",
        read_only: &[("Arn", "not-an-arn")],
        refused: None,
    },
    Row {
        case: "a queue carrying the url Amazon SQS serves it at",
        stack: "read-only-url-refused",
        queue: "read-only-url-refused-queue",
        read_only: &[(
            "QueueUrl",
            "https://sqs.us-west-2.amazonaws.com/000000000000/some-other-queue",
        )],
        refused: Some("QueueUrl"),
    },
    Row {
        case: "a queue carrying a QueueUrl that is no url at all",
        stack: "read-only-url-nonsense",
        queue: "read-only-url-nonsense-queue",
        read_only: &[("QueueUrl", "not-a-url")],
        refused: Some("QueueUrl"),
    },
    Row {
        case: "a queue carrying both read-only properties",
        stack: "read-only-both",
        queue: "read-only-both-queue",
        read_only: &[
            ("Arn", "arn:aws:sqs:us-west-2:000000000000:some-other-queue"),
            (
                "QueueUrl",
                "https://sqs.us-west-2.amazonaws.com/000000000000/some-other-queue",
            ),
        ],
        refused: Some("QueueUrl"),
    },
    Row {
        case: "a queue carrying neither of them",
        stack: "read-only-neither",
        queue: "read-only-neither-queue",
        read_only: &[],
        refused: None,
    },
];

/// The template one row deploys: one queue under the row's own name, carrying the row's
/// read-only members, plus the outputs that publish what the stack resolved for it.
fn template(row: &Row) -> String {
    let mut properties = json!({"QueueName": row.queue, "VisibilityTimeout": 45});
    for (property, value) in row.read_only {
        properties[*property] = Value::String((*value).to_string());
    }
    json!({
        "Resources": {LOGICAL_ID: {"Type": "AWS::SQS::Queue", "Properties": properties}},
        "Outputs": {
            "QueueRef": {"Value": {"Ref": LOGICAL_ID}},
            "QueueArn": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Arn"]}},
            "QueueName": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "QueueName"]}},
            "QueueUrl": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "QueueUrl"]}},
        },
    })
    .to_string()
}

/// The stack's outputs as `(OutputKey, OutputValue)`, in key order — read through the ONE
/// reader of a `DescribeStacks` `Outputs` block this target has
/// ([`crate::stack_outputs::wire_outputs`]), so no suite spells that scan again.
fn published_outputs(described: &str) -> Vec<(String, String)> {
    let mut published: Vec<(String, String)> = wire_outputs(described)
        .into_iter()
        .map(|output| {
            (
                output.key.unwrap_or_default(),
                output.value.unwrap_or_default(),
            )
        })
        .collect();
    published.sort();
    published
}

/// The `ResourceStatusReason` of every `CREATE_FAILED` event about the declared resource.
async fn resource_failures(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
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
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| {
            xml_text(event, "LogicalResourceId").as_deref() == Some(LOGICAL_ID)
                && xml_text(event, "ResourceStatus").as_deref()
                    == Some(resource_status::CREATE_FAILED)
        })
        .map(|event| xml_text(event, "ResourceStatusReason").unwrap_or_default())
        .collect()
}

/// Every row: a read-only property the handler IGNORES does not block the create, and the
/// identifiers the stack publishes for the queue are the ones Amazon SQS itself reports —
/// never the values the template stated; a read-only property the handler REFUSES fails the
/// resource with the handler's own sentence and leaves no queue behind.
#[tokio::test]
async fn a_read_only_property_is_ignored_or_refused_as_its_handler_decides() {
    for row in ROWS {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration.
        let router = router();

        let (code, created) = create_stack(&router, row.stack, &template(row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} {created}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();
        let expected_status = match row.refused {
            Some(_) => status::ROLLBACK_COMPLETE,
            None => status::CREATE_COMPLETE,
        };
        assert_eq!(
            settled, expected_status,
            "case {case:?}: expected the stack to settle {expected_status}, got {settled:?} \
             ({described})"
        );

        let failures = resource_failures(&router, case, row.stack).await;
        if let Some(property) = row.refused {
            let reported: Vec<(String, String)> = failures
                .iter()
                .map(|reason| quoted_and_class(case, reason))
                .collect();
            assert_eq!(
                reported,
                vec![(
                    format!("{property} is a read-only property."),
                    INVALID_REQUEST.to_string()
                )],
                "case {case:?}: expected exactly one CREATE_FAILED carrying the handler's \
                 read-only sentence, got {failures:?}"
            );
            // Nothing was created: the handler refused the model it was handed before it
            // called Amazon SQS at all.
            let (code, located) =
                sqs(&router, "GetQueueUrl", &json!({"QueueName": row.queue})).await;
            assert_ne!(
                code, 200,
                "case {case:?}: a refused declaration must leave no queue behind, got {code} \
                 {located}"
            );
            continue;
        }

        assert!(
            failures.is_empty(),
            "case {case:?}: expected no resource failure, got {failures:?}"
        );
        // The queue exists in the service that owns it, and what IT reports is what the
        // stack publishes: the url its `Ref` resolves to and the ARN its `Fn::GetAtt` reads,
        // neither of them the value the template stated for the read-only member.
        let (code, located) = sqs(&router, "GetQueueUrl", &json!({"QueueName": row.queue})).await;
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
        let arn = reported
            .pointer("/Attributes/QueueArn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let published = published_outputs(&described);
        let wanted = vec![
            ("QueueArn".to_string(), arn.clone()),
            ("QueueName".to_string(), row.queue.to_string()),
            ("QueueRef".to_string(), url.clone()),
            ("QueueUrl".to_string(), url.clone()),
        ];
        assert_eq!(
            published, wanted,
            "case {case:?}: expected the stack to publish Amazon SQS's own values {wanted:?}, \
             got {published:?}"
        );
        // ...and the declared value reached nobody: the attribute the template stated is not
        // what the queue carries.
        for (property, value) in row.read_only {
            assert_ne!(
                arn, *value,
                "case {case:?}: expected the {property} of the queue to be Amazon SQS's own, \
                 got the declared {value:?}"
            );
            assert_ne!(
                url, *value,
                "case {case:?}: expected the url of the queue to be Amazon SQS's own, got the \
                 declared {value:?}"
            );
        }
        // The queue was configured from the properties that are NOT read-only, so the
        // declaration deployed as a whole rather than being emptied.
        assert_eq!(
            reported
                .pointer("/Attributes/VisibilityTimeout")
                .and_then(Value::as_str),
            Some("45"),
            "case {case:?}: expected the declared visibility timeout on the queue, got \
             {reported}"
        );
    }
}

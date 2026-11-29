// SPDX-License-Identifier: CC0-1.0

//! What a stack UPDATE that re-declares a MUTABLE property of a resource the stack already
//! created does to that resource, and what every read of it reports afterwards.
//!
//! The RULE under test: **a deployment that re-declares a resource the stack created with a
//! new value for a property the owning service can change on the live resource applies that
//! change in place through that service's own update call — the resource keeps its identity
//! and everything it holds, the stack reaches `UPDATE_COMPLETE`, and every read of the
//! resource reports the new value; only a value outside what the owning service publishes for
//! the property fails the resource, and such a failure rolls the stack back leaving the
//! resource exactly as it was.** For an `AWS::SQS::Queue` the mutable properties ARE the
//! queue's own settable attributes under their own names, so the change is one
//! `SetQueueAttributes` and never a replacement.
//!
//! Three crates have to agree for that to hold — CloudFormation diffs the declaration and
//! makes the call, Amazon SQS owns the queue and decides what each attribute accepts, and
//! Cloud Control API is the facade over the type's handlers that reports the resource model —
//! so the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: WHICH attribute the one changed
//! property is, the DIRECTION of the change (raised, lowered), where the new value sits in the
//! range the attribute publishes (its published minimum, its published maximum, a value
//! between them), and the FORM the template spells the value in (a JSON number, and the text
//! of one, which a template carries a value through a parameter as). The refusal half uses one
//! value past each published bound. No row changes the queue's NAME, which is what makes every
//! change an in-place one rather than a replacement.
//!
//! Overlap, stated rather than hidden: the sibling suite `cloudformation_provisions_sqs_queues`
//! holds the CloudFormation/Amazon SQS half of the in-place update (that the change is a
//! `SetQueueAttributes` plus a `TagQueue`/`UntagQueue`, and that a property an update stops
//! declaring is refused rather than dropped) over those two services alone. What only this suite
//! reaches is the same update READ BACK through the facade over the type's handlers, the range
//! the owning service publishes for the property as the one thing that can fail the resource,
//! and the teardown's handler not-found — the flow a client drives when it retunes a queue
//! through a template and then observes the resource.
//!
//! Nothing here sleeps for a span: every wait is a poll for the CONDITION with a generous
//! deadline, so a loaded host is slow rather than wrong.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE spelling of a CloudFormation and a Cloud Control API call in this test target, and
// the Region every call here is addressed in: the suite that owns all three declares them
// `pub(crate)`, so neither wire form nor the Region is written twice — and the SigV4 header
// that routes a request comes from the one exported spelling of it.
use crate::cloudformation_apigatewayv2_api_schema_properties::{
    cloud_control, cloudformation, REGION,
};
use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text, xml_texts};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::authorization;

/// The registry type under test, whose resources live in the Amazon SQS service's own store
/// and whose primary identifier is the queue url that service assigned.
const QUEUE_TYPE: &str = "AWS::SQS::Queue";

/// The logical id every template below declares its queue under, so the template and the
/// assertions cannot name two different resources.
const QUEUE_LOGICAL_ID: &str = "Queue";

/// The `OutputKey` every template publishes the queue's url under — `Ref` on this type returns
/// the queue url.
const URL_OUTPUT: &str = "QueueUrl";

/// The terminal statuses a stack operation of this suite settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const UPDATE_ROLLBACK_COMPLETE: &str = "UPDATE_ROLLBACK_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The attribute the queue's creation instant is reported under, which a REPLACED queue could
/// not carry unchanged.
const CREATED_TIMESTAMP: &str = "CreatedTimestamp";

/// The suffix every status a stack operation is still running carries, so a status without it is
/// the operation having settled.
const IN_PROGRESS_SUFFIX: &str = "_IN_PROGRESS";

/// How long a case polls for a stack operation's terminal status, and for the probe message to
/// be receivable again.
///
/// GENEROUS on purpose: what is under test is WHICH status an operation reaches and what the
/// reads then report, never how fast — so the deadline leaves room for a loaded host while
/// still failing a status that never settles.
const STATUS_DEADLINE: Duration = Duration::from_secs(120);
const MESSAGE_DEADLINE: Duration = Duration::from_secs(30);

/// How long each poll below waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudcontrol_cloudapiservice::EmulatedService::new(engine),
    );
    router
}

/// One CloudFormation operation that must be served, answering its body.
async fn cloudformation_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = cloudformation(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with body \
         {body}"
    );
    body
}

/// Call one Amazon SQS operation over its awsJson1_0 wire.
async fn sqs(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs", REGION))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Amazon SQS call that must be served.
async fn sqs_ok(router: &MultiServiceRouter, case: &str, operation: &str, request: Value) -> Value {
    let (status, parsed) = sqs(router, operation, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// Every attribute Amazon SQS reports for the queue at `url`, as the map a client reads it as.
async fn reported_attributes(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> BTreeMap<String, String> {
    let reported = sqs_ok(
        router,
        case,
        "GetQueueAttributes",
        json!({"QueueUrl": url, "AttributeNames": ["All"]}),
    )
    .await;
    reported
        .get("Attributes")
        .and_then(Value::as_object)
        .map(|attributes| {
            attributes
                .iter()
                .filter_map(|(name, value)| {
                    value.as_str().map(|value| (name.clone(), value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The resource model Cloud Control API reports for the queue at `url`: its `Properties`
/// member carries the model as JSON text.
async fn resource_model(router: &MultiServiceRouter, case: &str, url: &str) -> Value {
    let (status, body) = cloud_control(
        router,
        "GetResource",
        json!({"TypeName": QUEUE_TYPE, "Identifier": url}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetResource for {url}, got {status} with {body}"
    );
    let properties = body["ResourceDescription"]["Properties"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    serde_json::from_str(&properties).unwrap_or(Value::Null)
}

/// Hold BOTH reads of the queue at `url` to reporting `value` for `attribute`: the owning
/// service's own attribute read, which carries it as the text an attribute is on that wire, and
/// Cloud Control API's resource model, which carries it as the number the property is declared.
async fn assert_both_reads(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    attribute: &str,
    value: i64,
) {
    let attributes = reported_attributes(router, case, url).await;
    let expected = value.to_string();
    assert_eq!(
        attributes.get(attribute).map(String::as_str),
        Some(expected.as_str()),
        "case {case:?}: expected Amazon SQS to report {attribute}={expected}, got {attributes:?}"
    );
    let model = resource_model(router, case, url).await;
    assert_eq!(
        model.get(attribute),
        Some(&json!(value)),
        "case {case:?}: expected the resource model to report {attribute}={value}, got {model}"
    );
}

/// Poll `DescribeStacks` until the stack rests in `wanted`, exactly as an SDK or CLI waiter
/// does, and answer the body that reported it.
///
/// The CONDITION is what is waited for, never a span. A NAME stops resolving the moment a
/// deletion completes ("Deleted stacks: you must specify the unique stack ID"), so the stack's
/// own record under the id the create answered is what says which status a teardown reached.
///
/// A status that is no longer in progress and is not `wanted` is the operation having SETTLED
/// somewhere else, which no further poll can change: the operation that started the wait has
/// already put the stack in its own `*_IN_PROGRESS` status by the time it answered, so such a
/// status fails the case at once with the record that reported it, rather than being waited out.
async fn stack_resting_in(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    stack_id: &str,
    wanted: &str,
) -> String {
    let deadline = Instant::now() + STATUS_DEADLINE;
    loop {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        let described = if status == 200 {
            body
        } else {
            cloudformation_ok(router, case, "DescribeStacks", &[("StackName", stack_id)]).await
        };
        let reported = xml_text(&described, "StackStatus").unwrap_or_default();
        if reported == wanted {
            return described;
        }
        assert!(
            reported.ends_with(IN_PROGRESS_SUFFIX),
            "case {case:?}: expected the stack to publish {wanted:?} to the read a waiter polls, \
             it settled in {reported:?} with body {described}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack to publish {wanted:?} to the read a waiter polls, \
             got {reported:?} with body {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The stack id `CreateStack` answered for `stack`, which addresses the stack's record whether
/// it is live or deleted.
async fn created_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> String {
    let body = cloudformation_ok(
        router,
        case,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    let stack_id = xml_text(&body, "StackId").unwrap_or_default();
    assert!(
        !stack_id.is_empty(),
        "case {case:?}: expected CreateStack to answer the stack's id, got {body}"
    );
    stack_id
}

/// The template a row deploys: one queue of the declared name carrying ONE attribute property,
/// publishing its url under [`URL_OUTPUT`]. `value` is the property's value as the template
/// spells it, so a row can state the same seconds as a number or as the text of one.
fn one_queue_template(queue: &str, attribute: &str, value: &str) -> String {
    format!(
        r#"{{"Resources":{{"{QUEUE_LOGICAL_ID}":{{"Type":"{QUEUE_TYPE}","Properties":{{"QueueName":"{queue}","{attribute}":{value}}}}}}},"Outputs":{{"{URL_OUTPUT}":{{"Value":{{"Ref":"{QUEUE_LOGICAL_ID}"}}}}}}}}"#
    )
}

/// The queue url the stack published, read out of its `Outputs`.
fn published_url(case: &str, described: &str) -> String {
    let outputs = outputs_of(described);
    outputs
        .get(URL_OUTPUT)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {URL_OUTPUT} output in {described}"))
}

/// One row of the in-place update table: the queue one stack declares, the property whose value
/// the update changes, and the value each revision states.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    /// The property the update re-declares, which for this type IS one of the queue's own
    /// settable attributes under the same name.
    attribute: &'static str,
    /// The value the CREATE declares, as the template spells it, and the number it states.
    declared_before: &'static str,
    before: i64,
    /// The value the UPDATE declares, as the template spells it, and the number it states.
    declared_after: &'static str,
    after: i64,
}

/// Source for every bound named below: the `Attributes` member of Amazon SQS's own
/// `SetQueueAttributes` request, which publishes the range of each attribute beside it
/// (`smithy_query(query="doc", shape="SetQueueAttributesRequest", member="Attributes",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`).
const ROWS: &[Row] = &[
    // "MessageRetentionPeriod – … Valid values: An integer representing seconds, from 60 (1
    // minute) to 1,209,600 (14 days). Default: 345,600 (4 days)": the documented default raised
    // to the documented maximum.
    Row {
        case: "the retention period raised from its default to its published maximum",
        stack: "in-place-retention-raised",
        queue: "in-place-retention-raised-queue",
        attribute: "MessageRetentionPeriod",
        declared_before: "345600",
        before: 345_600,
        declared_after: "1209600",
        after: 1_209_600,
    },
    // The same attribute LOWERED, to the other published bound.
    Row {
        case: "the retention period lowered from its published maximum to its published minimum",
        stack: "in-place-retention-lowered",
        queue: "in-place-retention-lowered-queue",
        attribute: "MessageRetentionPeriod",
        declared_before: "1209600",
        before: 1_209_600,
        declared_after: "60",
        after: 60,
    },
    // "VisibilityTimeout – … Valid values: An integer from 0 to 43,200 (12 hours). Default: 30",
    // with both revisions stating the value as the TEXT of the integer — the form a value that
    // travelled through a template parameter reaches a property in.
    Row {
        case: "the visibility timeout raised to its published maximum, declared as text",
        stack: "in-place-visibility-text",
        queue: "in-place-visibility-text-queue",
        attribute: "VisibilityTimeout",
        declared_before: "\"30\"",
        before: 30,
        declared_after: "\"43200\"",
        after: 43_200,
    },
    // "DelaySeconds – … Valid values: An integer from 0 to 900 (15 minutes). Default: 0."
    Row {
        case: "the delivery delay raised from its published minimum to its published maximum",
        stack: "in-place-delay-raised",
        queue: "in-place-delay-raised-queue",
        attribute: "DelaySeconds",
        declared_before: "0",
        before: 0,
        declared_after: "900",
        after: 900,
    },
    // "MaximumMessageSize – … Valid values: An integer from 1,024 bytes (1 KiB) up to 1,048,576
    // bytes (1 MiB). Default: 1,048,576 bytes (1 MiB)" — a bound that is not a duration, lowered
    // to its published minimum.
    Row {
        case: "the maximum message size lowered to its published minimum",
        stack: "in-place-message-size",
        queue: "in-place-message-size-queue",
        attribute: "MaximumMessageSize",
        declared_before: "1048576",
        before: 1_048_576,
        declared_after: "1024",
        after: 1_024,
    },
    // "ReceiveMessageWaitTimeSeconds – … Valid values: An integer from 0 to 20 (seconds).
    // Default: 0."
    Row {
        case: "the receive wait raised to its published maximum",
        stack: "in-place-receive-wait",
        queue: "in-place-receive-wait-queue",
        attribute: "ReceiveMessageWaitTimeSeconds",
        declared_before: "0",
        before: 0,
        declared_after: "20",
        after: 20,
    },
];

/// RULE: an update whose only change is a mutable property of a resource the stack created is
/// applied in place — the stack reaches `UPDATE_COMPLETE`, the resource keeps its identity and
/// its contents, and both reads report the new value.
#[tokio::test]
async fn an_update_of_a_mutable_property_is_applied_in_place_and_reported_by_both_reads() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();

        let stack_id = created_stack(
            &router,
            case,
            row.stack,
            &one_queue_template(row.queue, row.attribute, row.declared_before),
        )
        .await;
        let described =
            stack_resting_in(&router, case, row.stack, &stack_id, CREATE_COMPLETE).await;
        let url = published_url(case, &described);

        // What the create deployed, as the baseline the update changes.
        assert_both_reads(&router, case, &url, row.attribute, row.before).await;
        let created_at = reported_attributes(&router, case, &url)
            .await
            .get(CREATED_TIMESTAMP)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no {CREATED_TIMESTAMP} for {url}"));
        // One message the queue holds across the update: a REPLACED queue would carry none.
        let probe = format!("probe for {case}");
        sqs_ok(
            &router,
            case,
            "SendMessage",
            json!({"QueueUrl": url, "MessageBody": probe}),
        )
        .await;

        // The update that re-declares the one property with a new value.
        cloudformation_ok(
            &router,
            case,
            "UpdateStack",
            &[
                ("StackName", row.stack),
                (
                    "TemplateBody",
                    &one_queue_template(row.queue, row.attribute, row.declared_after),
                ),
            ],
        )
        .await;
        let described =
            stack_resting_in(&router, case, row.stack, &stack_id, UPDATE_COMPLETE).await;
        let reason = xml_text(&described, "StackStatusReason").unwrap_or_default();
        assert!(
            reason.is_empty(),
            "case {case:?}: expected the applied update to state no failure reason, got \
             {reason:?}"
        );

        // The new value, through both reads.
        assert_both_reads(&router, case, &url, row.attribute, row.after).await;

        // The SAME queue, not a new one: the name still resolves to the url the stack
        // published, the queue was created at the same instant, and the message it held
        // before the update is still there.
        let resolved = sqs_ok(
            &router,
            case,
            "GetQueueUrl",
            json!({"QueueName": row.queue}),
        )
        .await;
        assert_eq!(
            resolved.get("QueueUrl").and_then(Value::as_str),
            Some(url.as_str()),
            "case {case:?}: expected the update to keep the queue's url, got {resolved}"
        );
        let attributes = reported_attributes(&router, case, &url).await;
        assert_eq!(
            attributes.get(CREATED_TIMESTAMP).map(String::as_str),
            Some(created_at.as_str()),
            "case {case:?}: expected the queue the stack created rather than a replacement, got \
             {attributes:?}"
        );
        let received = awaited_message(&router, case, &url).await;
        assert_eq!(
            received, probe,
            "case {case:?}: expected the in-place update to keep the queue's message, got \
             {received:?}"
        );
    }
}

/// The body of the one message the queue at `url` holds, polled for rather than waited out.
async fn awaited_message(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let deadline = Instant::now() + MESSAGE_DEADLINE;
    loop {
        let answer = sqs_ok(
            router,
            case,
            "ReceiveMessage",
            json!({"QueueUrl": url, "MaxNumberOfMessages": 1}),
        )
        .await;
        let body = answer
            .get("Messages")
            .and_then(Value::as_array)
            .and_then(|messages| messages.first())
            .and_then(|message| message.get("Body"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(body) = body {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the queue to still hold the message sent before the update, \
             got {answer}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The fixed text the handler-wrapped not-found a resource-level operation refuses an absent
/// resource with brackets the owning handler's verdict with, and the handler error code it
/// reports — the rest of the sentence is the type and the identifier the request named.
const WRAPPER_OPENING: &str = " Handler returned status FAILED: ";
const WRAPPER_VERDICT: &str = " (HandlerErrorCode: NotFound, RequestToken: ";

/// The class a resource-level operation refuses a resource it cannot find with, and the status
/// this service answers it with.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const REFUSAL_STATUS: u16 = 400;

/// RULE, the teardown half: once the stack that owns the queue is deleted the resource is gone
/// from the service that owned it, so the facade over the type's handlers reports it as one that
/// cannot be found — the read handler's own not-found verdict, in the handler envelope that
/// carries the error code and the failing invocation.
#[tokio::test]
async fn the_deleted_stacks_queue_is_reported_as_a_resource_that_cannot_be_found() {
    let case = "the retention period raised, then the stack deleted";
    let stack = "in-place-retention-teardown";
    let queue = "in-place-retention-teardown-queue";
    let router = build_router();

    let stack_id = created_stack(
        &router,
        case,
        stack,
        &one_queue_template(queue, "MessageRetentionPeriod", "345600"),
    )
    .await;
    let described = stack_resting_in(&router, case, stack, &stack_id, CREATE_COMPLETE).await;
    let url = published_url(case, &described);
    assert_both_reads(&router, case, &url, "MessageRetentionPeriod", 345_600).await;

    cloudformation_ok(
        &router,
        case,
        "UpdateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &one_queue_template(queue, "MessageRetentionPeriod", "1209600"),
            ),
        ],
    )
    .await;
    stack_resting_in(&router, case, stack, &stack_id, UPDATE_COMPLETE).await;
    assert_both_reads(&router, case, &url, "MessageRetentionPeriod", 1_209_600).await;

    cloudformation_ok(&router, case, "DeleteStack", &[("StackName", stack)]).await;
    stack_resting_in(&router, case, stack, &stack_id, DELETE_COMPLETE).await;

    let (status, body) = cloud_control(
        &router,
        "GetResource",
        json!({"TypeName": QUEUE_TYPE, "Identifier": url}),
    )
    .await;
    let class = body["__type"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        (status, class.contains(RESOURCE_NOT_FOUND)),
        (REFUSAL_STATUS, true),
        "case {case:?}: expected HTTP {REFUSAL_STATUS} {RESOURCE_NOT_FOUND} for the deleted \
         stack's queue, got {status} with {body}"
    );
    let stated = body["Message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or_default()
        .to_string();
    // The whole sentence but the token minted for this invocation: the handler envelope around
    // the uniform not-found diagnostic, which names the type and the identifier the request
    // carried and nothing else.
    let expected = format!(
        "{QUEUE_TYPE}{WRAPPER_OPENING}Resource of type '{QUEUE_TYPE}' with identifier '{url}' \
         was not found.{WRAPPER_VERDICT}"
    );
    assert!(
        stated.starts_with(&expected) && stated.ends_with(')'),
        "case {case:?}: expected a message opening {expected:?} and closed by the invocation's \
         token, got {stated:?}"
    );
    let token = stated[expected.len()..].trim_end_matches(')');
    assert!(
        !token.is_empty(),
        "case {case:?}: expected the refusal to name the failing handler invocation, got \
         {stated:?}"
    );
}

/// One row of the refusal table: the value the create declares for the attribute, and the one
/// the update declares that the owning service publishes no room for.
struct RefusedRow {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    attribute: &'static str,
    /// The value the create declares, which is inside the published range, and the number it
    /// states.
    declared: &'static str,
    held: i64,
    /// The value the update declares, one step outside a published bound.
    rejected: &'static str,
}

/// One value past each published bound of the attribute the recorded update changes, and one
/// past the upper bound of another attribute of the same type — the bounds themselves are
/// deployed as ACCEPTED values by [`ROWS`], so these rows are what say the range is a range.
/// Same source as [`ROWS`].
const REFUSED_ROWS: &[RefusedRow] = &[
    RefusedRow {
        case: "a retention period one second below the published minimum",
        stack: "refused-retention-under",
        queue: "refused-retention-under-queue",
        attribute: "MessageRetentionPeriod",
        declared: "345600",
        held: 345_600,
        rejected: "59",
    },
    RefusedRow {
        case: "a retention period one second above the published maximum",
        stack: "refused-retention-over",
        queue: "refused-retention-over-queue",
        attribute: "MessageRetentionPeriod",
        declared: "345600",
        held: 345_600,
        rejected: "1209601",
    },
    RefusedRow {
        case: "a visibility timeout one second above the published maximum",
        stack: "refused-visibility-over",
        queue: "refused-visibility-over-queue",
        attribute: "VisibilityTimeout",
        declared: "30",
        held: 30,
        rejected: "43201",
    },
];

/// RULE, the refusal half: a value outside what the owning service publishes for the property
/// fails the resource, so the stack rolls back — and the resource keeps the value it has, since
/// a declaration the owning service refused was never applied.
#[tokio::test]
async fn a_value_outside_the_published_range_fails_the_resource_and_rolls_the_stack_back() {
    for row in REFUSED_ROWS {
        let case = row.case;
        let router = build_router();

        let stack_id = created_stack(
            &router,
            case,
            row.stack,
            &one_queue_template(row.queue, row.attribute, row.declared),
        )
        .await;
        let described =
            stack_resting_in(&router, case, row.stack, &stack_id, CREATE_COMPLETE).await;
        let url = published_url(case, &described);
        assert_both_reads(&router, case, &url, row.attribute, row.held).await;

        cloudformation_ok(
            &router,
            case,
            "UpdateStack",
            &[
                ("StackName", row.stack),
                (
                    "TemplateBody",
                    &one_queue_template(row.queue, row.attribute, row.rejected),
                ),
            ],
        )
        .await;
        stack_resting_in(
            &router,
            case,
            row.stack,
            &stack_id,
            UPDATE_ROLLBACK_COMPLETE,
        )
        .await;

        // The failing resource's own event carries the owning service's refusal, which names
        // the attribute whose value it would not take.
        let events =
            cloudformation_ok(&router, case, "DescribeStackEvents", &[("StackName", row.stack)])
                .await;
        assert!(
            xml_texts(&events, "ResourceStatusReason")
                .iter()
                .any(|reported| reported.contains(row.attribute)),
            "case {case:?}: expected the failing resource's event to name the property the \
             owning service refused, got {events}"
        );

        // ...and the queue is exactly as it was: nothing of the refused update was applied.
        assert_both_reads(&router, case, &url, row.attribute, row.held).await;
    }
}

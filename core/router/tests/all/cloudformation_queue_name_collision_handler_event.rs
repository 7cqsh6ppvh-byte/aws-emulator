// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack whose `AWS::SQS::Queue` declares a `QueueName` Amazon SQS ALREADY
//! holds.
//!
//! The rule under test: **a queue is known by the url Amazon SQS reports, which is no value a
//! template fixes, so CloudFormation's pre-deployment existence stage has nothing to ask about
//! for this type and the declaration is deployed. The queue's own resource provider is what
//! finds the collision, and a create it will not make is reported as THAT RESOURCE's
//! `CREATE_FAILED` event — exactly one, carrying the provider's message quoted beside the token
//! of the resource request and the `HandlerErrorCode` class the refusal falls in — before the
//! stack rolls back. The queue that was already there is left exactly as it was.**
//!
//! Two crates have to agree for that to hold — CloudFormation deploys the stack and records the
//! events, Amazon SQS owns the queue and is the only side that can say whether one was created
//! or left alone — so the suite lives here rather than in either of them.
//!
//! The rows differ along what the rule generalises over: whether the declaration asks for
//! anything DIFFERENT about the queue that is already there (a differing visibility timeout, a
//! differing delay, nothing at all), which variant of the type it declares (standard, and a FIFO
//! queue whose name carries the suffix Amazon SQS requires), and — as the control — a name
//! Amazon SQS holds no queue under, which deploys.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{elements, form_encode, is_minted_uuid, members_of, opt_element};

/// The Region every request here is signed for, and so the Region every queue lives in.
const REGION: &str = "us-east-1";

/// How long a stack operation is given to leave `*_IN_PROGRESS` before the suite fails rather
/// than hangs. The wait below is on the CONDITION — it looks again until the stack has settled —
/// so this is only the point at which nothing settled it at all. Generous, so a loaded host
/// cannot decide the outcome; nothing here asserts how long anything took.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long between two looks at a stack that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(25);

/// The logical id every template below declares its queue under.
const QUEUE: &str = "Queue";

/// The statuses these stacks reach.
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The resource status an event about a resource whose create FAILED carries.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The `HandlerErrorCode` class a provider reports a resource that is ALREADY THERE under.
const ALREADY_EXISTS: &str = "AlreadyExists";

/// How the `AWS::SQS::Queue` provider words a create it will not make because the queue is
/// already there. Source: the cloudformation crate's
/// `state::provisioner::application_services::sqs_queue_collision::QUEUE_ALREADY_EXISTS`.
const QUEUE_ALREADY_EXISTS: &str = "Queue creation failed because the queue already exists";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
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
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from. The signature is never checked: this
/// router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One CloudFormation call that must be accepted.
async fn cloudformation_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = cloudformation(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with {body}"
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
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Amazon SQS call that must be accepted.
async fn sqs_ok(router: &MultiServiceRouter, case: &str, operation: &str, request: Value) -> Value {
    let (status, parsed) = sqs(router, operation, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// Every attribute Amazon SQS reports for the queue called `name`, or `None` where it holds no
/// such queue.
async fn held_attributes(
    router: &MultiServiceRouter,
    name: &str,
) -> Option<BTreeMap<String, String>> {
    let (status, url) = sqs(router, "GetQueueUrl", &json!({"QueueName": name})).await;
    if status != 200 {
        return None;
    }
    let url = url.get("QueueUrl")?.as_str()?.to_string();
    let (status, reported) = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["All"]}),
    )
    .await;
    if status != 200 {
        return None;
    }
    Some(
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
            .unwrap_or_default(),
    )
}

/// The stack's status once it has left `*_IN_PROGRESS`, waited for by LOOKING AGAIN rather than
/// by sleeping a fixed time.
async fn settled_status(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = cloudformation_ok(router, case, "DescribeStacks", &[("StackName", stack)]).await;
        let status = opt_element(&body, "StackStatus").unwrap_or_default();
        if !status.ends_with("_IN_PROGRESS") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never left {status:?}"
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// `(ResourceStatus, ResourceStatusReason)` for every event `DescribeStackEvents` reports about
/// `logical_id`.
async fn resource_events(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> Vec<(String, String)> {
    let body =
        cloudformation_ok(router, case, "DescribeStackEvents", &[("StackName", stack)]).await;
    members_of(&body)
        .into_iter()
        .filter(|event| {
            elements(event, "LogicalResourceId")
                .first()
                .is_some_and(|id| id == logical_id)
        })
        .map(|event| {
            (
                elements(event, "ResourceStatus")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
                elements(event, "ResourceStatusReason")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// The three parts of the envelope CloudFormation reports a resource provider's answer in —
/// `Resource handler returned message: "<message>" (RequestToken: <token>, HandlerErrorCode:
/// <class>)` — or `None` for a reason that is not of that shape.
fn handler_reason(reason: &str) -> Option<(String, String, String)> {
    let rest = reason.strip_prefix("Resource handler returned message: \"")?;
    let (message, rest) = rest.split_once("\" (RequestToken: ")?;
    let (token, rest) = rest.split_once(", HandlerErrorCode: ")?;
    let class = rest.strip_suffix(')')?;
    Some((
        message.to_string(),
        token.to_string(),
        class.to_string(),
    ))
}

/// One row: the queue Amazon SQS already holds, and the declaration the stack deploys over it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The queue a CLIENT creates before the stack, and the attributes it is created with —
    /// `None` for the control row, where Amazon SQS holds no such queue.
    held: Option<Value>,
    /// The name the template states, which is the name the row's queue was created under.
    queue_name: &'static str,
    /// The `Properties` the stack declares the queue with, beside that name.
    declared: Value,
    /// Whether the create is expected to be refused on the resource.
    collides: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a declaration asking for a different visibility timeout",
            stack: "queue-collision-visibility",
            held: Some(json!({"VisibilityTimeout": "45"})),
            queue_name: "collision-visibility",
            declared: json!({"VisibilityTimeout": 99}),
            collides: true,
        },
        Row {
            case: "a declaration asking for a different delay",
            stack: "queue-collision-delay",
            held: Some(json!({"DelaySeconds": "30"})),
            queue_name: "collision-delay",
            declared: json!({"DelaySeconds": 5}),
            collides: true,
        },
        Row {
            case: "a declaration asking for nothing different at all",
            stack: "queue-collision-identical",
            held: Some(json!({"VisibilityTimeout": "45"})),
            queue_name: "collision-identical",
            declared: json!({"VisibilityTimeout": 45}),
            collides: true,
        },
        Row {
            case: "a FIFO queue whose name carries the suffix Amazon SQS requires",
            stack: "queue-collision-fifo",
            held: Some(json!({"FifoQueue": "true"})),
            queue_name: "collision-ordered.fifo",
            declared: json!({"FifoQueue": true, "VisibilityTimeout": 17}),
            collides: true,
        },
        Row {
            case: "the control: a name Amazon SQS holds no queue under",
            stack: "queue-collision-free",
            held: None,
            queue_name: "collision-free",
            declared: json!({"VisibilityTimeout": 99}),
            collides: false,
        },
    ]
}

/// The template a row deploys: one queue, declared under the row's name and properties.
fn template(queue_name: &str, declared: &Value) -> String {
    let mut properties = declared.as_object().cloned().unwrap_or_default();
    properties.insert("QueueName".to_string(), json!(queue_name));
    json!({
        "Resources": {
            QUEUE: {"Type": "AWS::SQS::Queue", "Properties": Value::Object(properties)}
        }
    })
    .to_string()
}

/// RULE: a queue whose declared name Amazon SQS already holds is refused by the queue's own
/// provider, and that refusal is reported as exactly one `CREATE_FAILED` event for the failing
/// logical resource — the provider's message quoted beside the resource request's token and the
/// already-exists class — before the stack rolls back; the queue that was there is untouched,
/// while a name nothing holds deploys.
#[tokio::test]
async fn a_declared_queue_name_already_held_fails_on_the_resource() {
    for row in rows() {
        let case = row.case;
        let router = build_router();
        if let Some(attributes) = &row.held {
            sqs_ok(
                &router,
                case,
                "CreateQueue",
                json!({"QueueName": row.queue_name, "Attributes": attributes}),
            )
            .await;
        }
        let before = held_attributes(&router, row.queue_name).await;
        assert_eq!(
            before.is_some(),
            row.held.is_some(),
            "case {case:?}: expected Amazon SQS to hold the queue: {}, got {before:?}",
            row.held.is_some()
        );

        let body = template(row.queue_name, &row.declared);
        cloudformation_ok(
            &router,
            case,
            "CreateStack",
            &[("StackName", row.stack), ("TemplateBody", &body)],
        )
        .await;
        let status = settled_status(&router, case, row.stack).await;
        let events = resource_events(&router, case, row.stack, QUEUE).await;

        if !row.collides {
            assert_eq!(
                status, CREATE_COMPLETE,
                "case {case:?}: expected the stack to deploy, got {status:?} with {events:?}"
            );
            let held = held_attributes(&router, row.queue_name).await;
            assert!(
                held.is_some(),
                "case {case:?}: expected Amazon SQS to hold the queue the stack created, got \
                 {held:?}"
            );
            assert!(
                events
                    .iter()
                    .all(|(resource_status, _)| resource_status != CREATE_FAILED),
                "case {case:?}: expected no failed resource event, got {events:?}"
            );
            continue;
        }

        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?}: expected the stack to roll back, got {status:?} with {events:?}"
        );
        let failed: Vec<&(String, String)> = events
            .iter()
            .filter(|(resource_status, _)| resource_status == CREATE_FAILED)
            .collect();
        assert_eq!(
            failed.len(),
            1,
            "case {case:?}: expected exactly one {CREATE_FAILED} event for {QUEUE}, got \
             {events:?}"
        );
        let reason = failed[0].1.clone();
        let Some((message, token, class)) = handler_reason(&reason) else {
            panic!(
                "case {case:?}: expected the handler envelope on the failed resource, got \
                 {reason:?}"
            );
        };
        assert_eq!(
            message, QUEUE_ALREADY_EXISTS,
            "case {case:?}: expected the provider's own message, got {message:?}"
        );
        assert_eq!(
            class, ALREADY_EXISTS,
            "case {case:?}: expected the already-exists class, got {class:?}"
        );
        assert!(
            is_minted_uuid(&token),
            "case {case:?}: expected the resource request's token to be a minted id, got \
             {token:?}"
        );

        // The queue that was already there kept everything whoever made it gave it: the refused
        // deployment created nothing and took nothing down.
        let after = held_attributes(&router, row.queue_name).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the queue that was already there to be untouched, got \
             {after:?}"
        );
    }
}
